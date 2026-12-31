//! Dialogue editor: take alignment, music fitting and voice-driven ducking.
//!
//! The DSP lives in [`ovp_audio::creator`]; this module only fetches bounded
//! clip audio, runs the detectors, and compiles ordinary V5 operations for
//! the caller's existing review path. Take cleanup
//! ([`ovp_audio::creator::clean`]) is intentionally *not* a studio action: it
//! renders a new processed take, i.e. an audio file write, and a request
//! never writes media files.

use ovp_audio::creator;
use ovp_format::{
    media_path, Clip, ClipSource, Effect, ErrorCode, Interpolation, Keyframe, Operation, OvpError,
    OvpResult, ParamCurve, ParamValue, Project, Sequence, Stream, TrackKind,
};
use ovp_time::Rational;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
mod level;
mod remix;
pub use remix::music_fit_source;

/// First-45-seconds cap for `syncAudio` clip audio (samples at 48 kHz).
const SYNC_CAP_SAMPLES: i64 = 45 * 48_000;
/// Longest duckable voice/music overlap (10 minutes at 48 kHz).
const DUCK_CAP_SAMPLES: i64 = 600 * 48_000;
/// `audio.gain` `db` range from `ovp_domain::param_spec`.
const MIN_DB: f64 = -96.0;
const MAX_DB: f64 = 24.0;

fn err(s: impl Into<String>) -> OvpError {
    OvpError::new(ErrorCode::InvalidInput, s.into())
}

fn req_str<'a>(a: &'a Value, key: &str) -> OvpResult<&'a str> {
    a[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| err(format!("missing {key}")))
}

fn clip_of<'s>(seq: &'s Sequence, id: &str, role: &str) -> OvpResult<&'s Clip> {
    seq.clips
        .get(id)
        .ok_or_else(|| err(format!("unknown {role} clip {id}")))
}

fn require_audio(seq: &Sequence, clip: &Clip, role: &str) -> OvpResult<()> {
    let track = seq
        .tracks
        .get(&clip.track_id)
        .ok_or_else(|| err(format!("{role} clip is not on a track")))?;
    if track.kind != TrackKind::Audio {
        return Err(err(format!("{role} clip must sit on an audio track")));
    }
    Ok(())
}

/// Exact sample-to-frame rounding: `round(sample * fps / 48000)`.
fn sample_to_frame(sample: i64, fps: Rational) -> OvpResult<i64> {
    let num = sample as i128 * fps.numer();
    let den = 48_000i128 * fps.denom();
    let f = if num >= 0 {
        (num + den / 2) / den
    } else {
        (num - den / 2) / den
    };
    if f.abs() > ovp_time::MAX_SAFE_INT as i128 {
        return Err(err("frame out of range"));
    }
    Ok(f as i64)
}

/// Dispatch the dialogue actions owned by this module.
pub fn compile(
    p: &Project,
    dir: &Path,
    sid: &str,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let seq = p
        .sequences
        .get(sid)
        .ok_or_else(|| err("unknown sequence"))?;
    let fps = Rational::from_wire_positive(seq.fps)?;
    match a.get("action").and_then(Value::as_str).unwrap_or("") {
        "syncAudio" => sync_audio(p, dir, sid, seq, fps, a, ops),
        "duckMusic" => duck_music(p, dir, sid, seq, fps, a, ops),
        "levelAudio" => level::compile_level(p, dir, sid, seq, a, ops),
        "remixMusic" => remix::compile_remix(p, dir, sid, seq, a, ops),
        _ => Err(err("unknown dialogue action")),
    }
}

/// Recording time at the current trim. A camera clock starts at its first picture.
fn recording_time(p: &Project, clip: &Clip) -> OvpResult<Rational> {
    let ClipSource::Asset { asset_id, .. } = &clip.source else {
        return Err(err("Choose two recorded sources"));
    };
    if clip.speed.n != 1 || clip.speed.d != 1 {
        return Err(err("Align the original takes before retiming"));
    }
    let asset = p
        .assets
        .get(asset_id)
        .ok_or_else(|| err("Missing recording"))?;
    let origin = if let Some(tc) = &asset.source_timecode {
        let start = asset
            .streams
            .values()
            .filter_map(|s| match s {
                Stream::Video {
                    index,
                    start_offset,
                    ..
                } => Some((*index, *start_offset)),
                _ => None,
            })
            .min_by_key(|v| v.0)
            .and_then(|(_, v)| v)
            .map(Rational::from_wire_nonneg)
            .transpose()?
            .unwrap_or(Rational::ZERO);
        Rational::from_i64(tc.start_frame)
            .checked_div(Rational::from_wire_positive(tc.rate)?)?
            .checked_sub(start)?
    } else {
        let clock = asset
            .extensions
            .as_ref()
            .and_then(|x| x.get("ovp.probe"))
            .and_then(|x| x.get("sampleClock"))
            .ok_or_else(|| {
                err(format!(
                    "{} has no recording time. Try waveform or clap alignment.",
                    asset.name
                ))
            })?;
        Rational::from_wire_nonneg(
            serde_json::from_value(clock.clone()).map_err(|_| err("Invalid recorder clock"))?,
        )?
    };
    Ok(origin.checked_add(Rational::from_wire_nonneg(clip.source_in)?)?)
}

fn recording_lag(p: &Project, reference: &Clip, take: &Clip) -> OvpResult<i64> {
    let t = recording_time(p, reference)?.checked_sub(recording_time(p, take)?)?;
    let samples = t
        .checked_mul(Rational::from_i64(48000))?
        .checked_add(Rational::new(1, 2)?)?
        .floor_i64()?;
    if samples >= take.length || samples <= -reference.length {
        return Err(err(
            "Recording clocks do not overlap. Check the clocks or align by clap.",
        ));
    }
    Ok(samples)
}

/// Align `clipId` (take) against `referenceId` (reference).
///
/// Both clips contribute at most their first 45 seconds. The DSP lag is a
/// content offset; adding each clip's absolute timeline start turns it into
/// a sample shift for the take: `shift = (ref_start - take_start) - lag`, so
/// a delayed take (`lag > 0`) moves earlier. With `apply:true` the shift is
/// issued as validated `clip.move` operations for the take plus every clip
/// sharing its link group (linked picture), after rejecting negative starts
/// and locked tracks; the reducer re-validates everything downstream.
fn sync_audio(
    p: &Project,
    dir: &Path,
    sid: &str,
    seq: &Sequence,
    fps: Rational,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let ref_id = req_str(a, "referenceId")?;
    let take_id = req_str(a, "clipId")?;
    if ref_id == take_id {
        return Err(err("choose two different clips"));
    }
    let rc = clip_of(seq, ref_id, "reference")?;
    let tc = clip_of(seq, take_id, "take")?;
    require_audio(seq, rc, "reference")?;
    require_audio(seq, tc, "take")?;
    let max_seconds = match a.get("maxSeconds") {
        None | Some(Value::Null) => 8,
        Some(v) => v
            .as_i64()
            .filter(|&n| (1..=45).contains(&n))
            .ok_or_else(|| err("maxSeconds must be an integer 1-45"))?,
    };
    let manual = a.get("takeClap").is_some() || a.get("referenceClap").is_some();
    let method = match a.get("method").and_then(Value::as_str) {
        None if manual => "clap",
        None | Some("waveform") if !manual => "waveform",
        Some("timecode") if !manual => "timecode",
        Some("clap") => "clap",
        _ => return Err(err("Choose waveform, timecode or two clap positions")),
    };
    let (lag, confidence, inverted_take) = if method == "timecode" {
        (recording_lag(p, rc, tc)?, None, false)
    } else if method == "clap" {
        let clap = |key: &str, c: &Clip| {
            a[key]
                .as_i64()
                .filter(|at| *at >= 0 && *at < c.length)
                .ok_or_else(|| err("Choose both clap positions in samples from each clip start"))
        };
        (
            clap("takeClap", tc)? - clap("referenceClap", rc)?,
            None,
            false,
        )
    } else {
        let reference = clip_mono(p, dir, sid, fps, rc, SYNC_CAP_SAMPLES, 0)?;
        let take = clip_mono(p, dir, sid, fps, tc, SYNC_CAP_SAMPLES, 0)?;
        let (lag, confidence, inverted) =
            creator::sync_detailed(&reference, &take, (max_seconds * 48_000) as usize)
                .ok_or_else(|| err("No confident alignment. Use two clap positions instead."))?;
        (lag, Some(confidence), inverted)
    };
    let ref_s = rc.start;
    let take_s = tc.start;
    let shift = (ref_s - take_s) - lag;
    let new_take_s = take_s + shift;
    let apply = a.get("apply").and_then(Value::as_bool).unwrap_or(false);
    let mut warnings = Vec::new();
    if inverted_take {
        warnings.push(
            "The take appears to have inverted polarity. Alignment leaves the audio polarity unchanged.".to_string(),
        );
    }
    let mut residual = None;
    let mut tail_confidence = None;
    // Compare the final matching window after accounting for the initial lag.
    // A late mismatch is diagnostic only. Never stretch or retime either source.
    let (ref_skip, take_skip) = ((-lag).max(0), lag.max(0));
    let overlap = (rc.length - ref_skip).min(tc.length - take_skip);
    if overlap >= 60 * 48000 && !apply {
        const WINDOW: i64 = 5 * 48000;
        let end = overlap - WINDOW;
        let reference = clip_mono(p, dir, sid, fps, rc, WINDOW, end + ref_skip)?;
        let take = clip_mono(p, dir, sid, fps, tc, WINDOW, end + take_skip)?;
        if let Some((error, quality)) = creator::sync(&reference, &take, 48000) {
            residual = Some(error);
            tail_confidence = Some(quality);
            if error.abs() >= 960 {
                warnings.push(format!(
                    "Possible drift. The end differs by {:+.1} ms. Alignment moves the start only.",
                    error as f64 / 48.0
                ));
            }
        } else {
            warnings.push("No reliable match at the end. Check for drift by ear.".to_string());
        }
    }
    let mut moves = Vec::new();
    if apply {
        if new_take_s < 0 {
            return Err(err("The aligned take would start before zero"));
        }
        let delta = new_take_s - tc.start;
        if delta != 0 {
            let mut targets = vec![take_id.to_string()];
            if let Some(group) = tc.link_group.clone() {
                let mut linked: Vec<String> = seq
                    .clips
                    .iter()
                    .filter(|(id, c)| {
                        id.as_str() != take_id && c.link_group.as_deref() == Some(&group)
                    })
                    .map(|(id, _)| id.clone())
                    .collect();
                linked.sort();
                targets.extend(linked);
            }
            // Validate every move before pushing any op.
            let mut planned = Vec::new();
            for id in &targets {
                let c = clip_of(seq, id, "linked")?;
                if id == ref_id {
                    return Err(err("Unlink the reference before syncing"));
                }
                let delta = if seq.tracks[&c.track_id].kind == TrackKind::Audio {
                    delta
                } else {
                    sample_to_frame(delta, fps)?
                };
                let start = c
                    .start
                    .checked_add(delta)
                    .ok_or_else(|| err("move out of range"))?;
                if start < 0 {
                    return Err(err(format!("move would place clip {id} before zero")));
                }
                let track = seq
                    .tracks
                    .get(&c.track_id)
                    .ok_or_else(|| err(format!("clip {id} is not on a track")))?;
                if track.locked {
                    return Err(err(format!("track {} is locked", c.track_id)));
                }
                planned.push((id.clone(), c.track_id.clone(), start));
            }
            for (id, track_id, start) in planned {
                moves.push(json!({"clipId": id, "start": start}));
                ops.push(Operation::ClipMove {
                    sequence_id: sid.into(),
                    clip_id: id,
                    track_id,
                    start,
                });
            }
        }
    }
    Ok(json!({
        "method":method,
        "warnings":warnings,
        "endResidualSamples":residual,
        "endConfidence":tail_confidence,
        "offsetSamples": lag,
        "confidence": confidence,
        "shiftSamples": shift,
        "apply": apply,
        "moves": moves,
    }))
}

/// Duck `clipId` (music) under `voiceId` (voice) across their overlap.
///
/// The voice envelope is integrated over the overlap only and written as
/// duck-only offsets into a stable per-dialogue managed `audio.gain`
/// effect ([`duck_effect_id`]): `0.0` dB outside the ducked region, diving
/// toward `-reductionDb` while the voice is present. Reruns rebuild that
/// effect from scratch, so previous automation never accumulates; the
/// user's own gain effects and keys are never touched. When the music
/// continues past the overlap, a smooth release ramps back to `0.0` over
/// `releaseMs`, capped at the music end.
fn duck_music(
    p: &Project,
    dir: &Path,
    sid: &str,
    seq: &Sequence,
    fps: Rational,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let voice_id = req_str(a, "voiceId")?;
    let music_id = req_str(a, "clipId")?;
    if voice_id == music_id {
        return Err(err("choose two different clips"));
    }
    let vc = clip_of(seq, voice_id, "voice")?;
    let mc = clip_of(seq, music_id, "music")?;
    require_audio(seq, vc, "voice")?;
    require_audio(seq, mc, "music")?;
    let reduction = a.get("reductionDb").and_then(Value::as_f64).unwrap_or(12.0);
    if !reduction.is_finite() || reduction <= 0.0 || reduction > 24.0 {
        return Err(err("reductionDb must be within 0-24"));
    }
    let attack = a.get("attackMs").and_then(Value::as_f64).unwrap_or(80.0);
    let release = a.get("releaseMs").and_then(Value::as_f64).unwrap_or(320.0);
    for (name, v, hi) in [
        ("attackMs", attack, 5000.0),
        ("releaseMs", release, 10000.0),
    ] {
        if !v.is_finite() || v <= 0.0 || v > hi {
            return Err(err(format!("{name} must be within 0-{hi}")));
        }
    }
    let v_end = vc
        .start
        .checked_add(vc.length)
        .ok_or_else(|| err("voice clip out of range"))?;
    let m_end = mc
        .start
        .checked_add(mc.length)
        .ok_or_else(|| err("music clip out of range"))?;
    let (lo_f, hi_f) = (vc.start.max(mc.start), v_end.min(m_end));
    if hi_f <= lo_f {
        return Err(err("voice and music clips do not overlap"));
    }
    let (ov_lo, ov_hi) = (lo_f, hi_f);
    if ov_hi - ov_lo > DUCK_CAP_SAMPLES {
        return Err(err("overlap is too long; split the music clip"));
    }
    let full = clip_mono(p, dir, sid, fps, vc, ov_hi - ov_lo, ov_lo - vc.start)?;
    let voice = &full[..];
    let keys = creator::duck(voice, reduction, attack, release);
    if keys.is_empty() {
        return Err(err("no voice signal in the overlap: nothing to duck"));
    }
    let m_start_s = mc.start;
    let q_lo = ov_lo - m_start_s;
    let q_hi = q_lo + voice.len() as i64;
    let (effect_id, effect, index, key_count) =
        managed_duck_effect(mc, voice_id, q_lo, q_hi, &keys, release)?;
    if a["apply"] == false {
        let all = effect.params["db"]["keys"]
            .as_array()
            .ok_or_else(|| err("No ducking curve"))?;
        // Preview the same bounded envelope that the mixer receives.
        return Ok(json!({"keyCount":key_count,"curve":all,"overlapSamples":voice.len()}));
    }
    ops.push(Operation::EffectPut {
        sequence_id: sid.into(),
        clip_id: music_id.into(),
        effect_id: effect_id.clone(),
        effect,
        index,
    });
    Ok(json!({
        "clipId": music_id,
        "effectId": effect_id,
        "keyCount": key_count,
        "overlapSamples": voice.len(),
        "reductionDb": reduction,
    }))
}

/// Stable per-dialogue managed ducking effect.
///
/// This is the only `audio.gain` effect this action writes. It holds pure
/// duck offsets (`0.0` outside the ducked region, non-positive inside), so
/// the user's own gain effects stack on top untouched and reruns can
/// rebuild this curve from scratch instead of sampling already-ducked
/// levels back as a new base.
fn duck_effect_id(voice_id: &str) -> String {
    format!(
        "duck_{}",
        &ovp_format::sha256_hex(voice_id.as_bytes())[..24]
    )
}

/// Build the managed duck curve over music-local samples.
///
/// `q_lo`/`q_hi` are the overlap bounds measured from the music clip start,
/// so trimmed sources and nonzero-offset overlaps map correctly. `keys` are
/// the [`creator::duck`] offsets from the overlap start. When the music
/// continues past `q_hi`, a linear release ramps from the final duck value
/// back to `0.0` over `release_ms`, capped at the music end so a short tail
/// never runs past the clip.
fn managed_duck_effect(
    clip: &Clip,
    voice_id: &str,
    q_lo: i64,
    q_hi: i64,
    keys: &[(i64, f64)],
    release_ms: f64,
) -> OvpResult<(String, Effect, i64, usize)> {
    let id = duck_effect_id(voice_id);
    let (mut effect, index) = match clip.effects.get(&id) {
        Some(fx) if fx.effect_type != "audio.gain" => return Err(err("Ducking effect ID in use")),
        Some(fx) => {
            let index = clip.effect_order.iter().position(|k| k == &id).unwrap_or(0) as i64;
            (fx.clone(), index)
        }
        None => (
            Effect {
                effect_type: "audio.gain".into(),
                version: "1.0.0".into(),
                enabled: true,
                params: BTreeMap::new(),
                package_hash: None,
            },
            clip.effect_order.len() as i64,
        ),
    };
    effect.enabled = true;
    let mut curve: Vec<Keyframe> = Vec::new();
    if q_lo > 0 {
        curve.push(Keyframe {
            generated: false,
            at: 0,
            value: 0.0,
            to_next: Interpolation::Linear,
        });
    }
    for &(off, gdb) in keys {
        curve.push(Keyframe {
            generated: false,
            at: q_lo + off,
            value: gdb.clamp(MIN_DB, MAX_DB),
            to_next: Interpolation::Linear,
        });
    }
    let clip_len = clip.length;
    if q_hi < clip_len {
        let tail = (release_ms * 48.0).round() as i64;
        let tail = tail.max(1);
        let tail_end = (q_hi + tail).min(clip_len);
        if tail_end > q_hi {
            curve.push(Keyframe {
                generated: false,
                at: tail_end,
                value: 0.0,
                to_next: Interpolation::Linear,
            });
            if tail_end < clip_len {
                curve.push(Keyframe {
                    generated: false,
                    at: clip_len,
                    value: 0.0,
                    to_next: Interpolation::Linear,
                });
            }
        }
    } else if !curve.iter().any(|k| k.at == clip_len) {
        curve.push(Keyframe {
            generated: false,
            at: clip_len,
            value: 0.0,
            to_next: Interpolation::Linear,
        });
    }
    curve.sort_by_key(|k| k.at);
    curve.dedup_by_key(|k| k.at);
    let key_count = curve.len();
    let value = serde_json::to_value(ParamValue::Curve(ParamCurve { keys: curve }))
        .map_err(|e| err(format!("gain curve encode failed: {e}")))?;
    effect.params.insert("db".into(), value);
    Ok((id, effect, index, key_count))
}

/// Fetch at most `cap_samples` of a clip's own mono audio from content zero.
///
/// Unity-speed asset clips decode a bounded window of the verified project
/// media (hash-checked via [`media_path::verified`]); anything else (nested
/// sequences, retimed clips) falls back to bounded 30 s mix windows, which
/// apply the clip's speed, fades and gain exactly as rendered.
fn clip_mono(
    p: &Project,
    dir: &Path,
    sid: &str,
    fps: Rational,
    clip: &Clip,
    cap_samples: i64,
    skip: i64,
) -> OvpResult<Vec<f32>> {
    if let ClipSource::Asset {
        asset_id,
        stream_id,
    } = &clip.source
    {
        if clip.speed.n == 1 && clip.speed.d == 1 {
            return decode_asset(
                p,
                dir,
                asset_id,
                stream_id,
                clip,
                cap_samples.min(clip.length - skip),
                skip,
            );
        }
    }
    let _ = fps;
    let start_s = clip.start + skip;
    let n = cap_samples.min(clip.length - skip);
    let mut isolated = p.clone();
    let sequence = isolated.sequences.get_mut(sid).unwrap();
    sequence.clips.retain(|_, c| c == clip);
    sequence.transitions.clear();
    if n <= 0 {
        return Err(err("clip has no duration"));
    }
    let end_s = start_s + n;
    let mut out = Vec::new();
    for part in ovp_media::mix_chunks(&isolated, sid, start_s, end_s, dir)? {
        let (buf, _) = part?;
        out.extend(
            buf.left
                .iter()
                .zip(buf.right.iter())
                .map(|(&l, &r)| (l + r) * 0.5),
        );
        if out.len() >= n as usize {
            break;
        }
    }
    out.truncate(n as usize);
    if out.is_empty() {
        return Err(err("no audio in clip"));
    }
    Ok(out)
}

fn decode_asset(
    p: &Project,
    dir: &Path,
    asset_id: &str,
    stream_id: &str,
    clip: &Clip,
    cap_samples: i64,
    skip: i64,
) -> OvpResult<Vec<f32>> {
    let asset = p
        .assets
        .get(asset_id)
        .ok_or_else(|| err(format!("unknown asset {asset_id}")))?;
    let index = match asset.streams.get(stream_id) {
        Some(Stream::Audio { index, .. }) => *index,
        _ => return Err(err(format!("stream {stream_id} is not audio"))),
    };
    let path = media_path::verified(dir, &asset.uri, &asset.sha256)?;
    let origin = match asset.streams.get(stream_id) {
        Some(Stream::Audio {
            start_offset: Some(start),
            ..
        }) => Rational::from_wire_nonneg(*start)?,
        _ => Rational::ZERO,
    };
    let src_off = Rational::from_wire_nonneg(clip.source_in)?
        .checked_sub(origin)?
        .checked_mul(Rational::from_i64(48000))?
        .floor_i64()?
        .max(0)
        + skip;
    let buf = ovp_media::decode_audio_48k_window(&path, index as i32, src_off, cap_samples)?;
    if buf.left.is_empty() {
        return Err(err("no audio in clip"));
    }
    Ok(buf
        .left
        .iter()
        .zip(buf.right.iter())
        .map(|(&l, &r)| (l + r) * 0.5)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ovp_audio::{write_wav_f32, AudioBuffer48k};
    use ovp_format::{BlendSpace, ColorConfig, Provenance, ProvenanceOrigin, SdrView, Track};

    fn xnoise(len: usize, seed: u64) -> Vec<f32> {
        let mut s = seed.max(1);
        (0..len)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                (s as f64 / u64::MAX as f64 * 2.0 - 1.0) as f32
            })
            .collect()
    }

    fn wire(n: i64, d: i64) -> ovp_time::WireRational {
        let mut a = n.unsigned_abs();
        let mut b = d.unsigned_abs();
        while b != 0 {
            let r = a % b;
            a = b;
            b = r;
        }
        let g = a.max(1) as i64;
        ovp_time::WireRational::new(n / g, d / g).unwrap()
    }

    fn project() -> Project {
        Project {
            format: "ovp".into(),
            schema_version: ovp_format::V5_SCHEMA_VERSION.into(),
            project_id: "dlg".into(),
            revision: 0,
            name: "dlg".into(),
            blend_space: BlendSpace::Linear,
            audio_rate: 48_000,
            color: ColorConfig::Sdr {
                working: "linear-rec709".into(),
                view: SdrView::Rec709Bt1886,
            },
            main_sequence_id: "main".into(),
            assets: BTreeMap::new(),
            sequences: BTreeMap::new(),
            styles: BTreeMap::new(),
            required_features: vec![],
            extensions: None,
        }
    }

    fn sequence() -> Sequence {
        let audio = Track {
            name: "A".into(),
            kind: TrackKind::Audio,
            locked: false,
            enabled: true,
            mix: Some(ovp_format::TrackMix {
                gain_db: 0.0,
                pan: 0.0,
            }),
            extensions: None,
        };
        let video = Track {
            name: "V".into(),
            kind: TrackKind::Video,
            locked: false,
            enabled: true,
            mix: None,
            extensions: None,
        };
        Sequence {
            name: "main".into(),
            fps: wire(24, 1),
            width: 320,
            height: 180,
            track_order: vec!["a".into(), "v".into()],
            tracks: BTreeMap::from([("a".into(), audio), ("v".into(), video)]),
            clips: BTreeMap::new(),
            markers: BTreeMap::new(),
            transitions: BTreeMap::new(),
            extensions: None,
        }
    }

    /// Write stereo WAV `name` under `dir`, register a verified asset.
    fn add_wav(p: &mut Project, dir: &Path, name: &str, samples: &[f32]) -> (String, String) {
        let file = dir.join(name);
        write_wav_f32(
            &file,
            &AudioBuffer48k {
                left: samples.to_vec(),
                right: samples.to_vec(),
                is_mono: true,
            },
        )
        .unwrap();
        let sha = media_path::content_hash(&file, true, |_, _| {}).unwrap();
        let aid = format!(
            "asset_{}",
            name.chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect::<String>()
        );
        let n = samples.len() as i64;
        p.assets.insert(
            aid.clone(),
            ovp_format::Asset {
                name: name.into(),
                uri: name.into(),
                sha256: sha,
                streams: BTreeMap::from([(
                    "s0".into(),
                    Stream::Audio {
                        index: 0,
                        time_base: wire(1, 48_000),
                        duration: wire(n, 48_000),
                        sample_rate: 48_000,
                        channels: 2,
                        layout: "stereo".into(),
                        start_offset: None,
                        sample_count: Some(n),
                    },
                )]),
                provenance: Provenance {
                    origin: ProvenanceOrigin::Import,
                    parents: vec![],
                    recipe_hash: None,
                    provider: None,
                    model: None,
                    take: None,
                },
                extensions: None,
                reel: None,
                source_timecode: None,
                fingerprint: None,
                essence_hash: None,
            },
        );
        (aid, "s0".into())
    }

    fn audio_clip(
        track: &str,
        asset: &str,
        stream: &str,
        start: i64,
        length: i64,
        link: Option<&str>,
    ) -> Clip {
        Clip {
            name: "c".into(),
            track_id: track.into(),
            source: ClipSource::Asset {
                asset_id: asset.into(),
                stream_id: stream.into(),
            },
            start: start * 2000,
            length: length * 2000,
            source_in: wire(0, 1),
            speed: wire(1, 1),
            enabled: true,
            effects: BTreeMap::new(),
            effect_order: vec![],
            link_group: link.map(str::to_string),
            extensions: None,
            fades: None,
        }
    }

    fn run(p: &Project, dir: &Path, a: Value) -> OvpResult<Value> {
        let mut ops = vec![];
        compile(p, dir, "main", &a, &mut ops).map(|report| json!({"report": report, "ops": ops}))
    }

    #[test]
    fn leveling_round_trip_preserves_automation_and_seeks() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = project();
        let signal: Vec<f32> = (0..48_000 * 5)
            .map(|i| {
                let amp = if i < 48_000 * 2 { 0.02 } else { 0.4 };
                amp * (i as f32 * std::f32::consts::TAU * 443. / 48000.).sin()
            })
            .collect();
        let (aid, stream) = add_wav(&mut p, dir.path(), "dialogue.wav", &signal);
        let mut seq = sequence();
        let mut c = audio_clip("a", &aid, &stream, 3, 96, None);
        c.source_in = wire(1, 2);
        c.effects.insert(
            "manual".into(),
            Effect {
                effect_type: "audio.gain".into(),
                version: "1.0.0".into(),
                enabled: true,
                params: BTreeMap::from([("db".into(), json!(-3.0))]),
                package_hash: None,
            },
        );
        c.effect_order.push("manual".into());
        seq.clips.insert("take".into(), c.clone());
        p.sequences.insert("main".into(), seq);
        let mut a = json!({"action":"levelAudio","clipId":"take"});
        let preview = run(&p, dir.path(), a.clone()).unwrap();
        assert_eq!(preview["ops"], json!([]));
        assert!(preview["report"]["minDb"].as_f64().unwrap() < 0.);
        assert!(preview["report"]["maxDb"].as_f64().unwrap() > 0.);
        a["apply"] = json!(true);
        // Exercise the same transaction validation and document round trip as a real edit.
        let response = crate::studio::request(&p, dir.path(), "main", &a).unwrap();
        let first = json!({"ops":response["transaction"]["operations"]});
        let apply = |p: &mut Project, result: &Value| {
            let op = serde_json::from_value(result["ops"][0].clone()).unwrap();
            ovp_domain::reducer::apply_operation(p, &op).unwrap();
        };
        apply(&mut p, &first);
        assert_eq!(
            p.sequences["main"].clips["take"].effects["manual"],
            c.effects["manual"]
        );
        let again = run(&p, dir.path(), a.clone()).unwrap();
        assert_eq!(again["ops"], first["ops"]);
        let mix = |start, end| {
            ovp_media::mix_sequence_from_files(
                &p,
                "main",
                c.start + start,
                c.start + end,
                dir.path(),
            )
            .unwrap()
            .0
        };
        let whole = mix(0, c.length);
        assert_eq!(mix(75_123, 103_999).left, whole.left[75_123..103_999]);
        let saved: Project = ovp_format::parse_dto(&serde_json::to_string(&p).unwrap()).unwrap();
        let movie = dir.path().join("leveled.mov");
        crate::SceneRenderer::new(false)
            .unwrap()
            .export_master(
                &saved,
                "main",
                dir.path(),
                &movie,
                crate::ExportPreset::LosslessPngMov,
                false,
            )
            .unwrap();
        let exported = ovp_media::decode_audio_48k(&movie, -1).unwrap();
        let left = &exported.left[c.start as usize..];
        assert_eq!(left.len(), whole.len());
        let delta = left
            .iter()
            .zip(&whole.left)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0_f32, f32::max);
        assert!(delta < 0.000001, "Mixed/exported peak error {delta}");
        a["remove"] = json!(true);
        let remove = run(&p, dir.path(), a).unwrap();
        apply(&mut p, &remove);
        assert_eq!(p.sequences["main"].clips["take"], c);
    }

    #[test]
    fn remix_music_accepts_opus_tail_padding_but_rejects_truncation() {
        let tmp = tempfile::tempdir().unwrap();
        let mut p = project();
        let mut signal = xnoise(16 * 48_000, 99);
        for (i, s) in signal.iter_mut().enumerate() {
            *s *= (1.0 - (i % 24000) as f32 / 3600.0).max(0.0);
        }
        add_wav(&mut p, tmp.path(), "input.wav", &signal);
        let path = tmp.path().join("take.opus");
        assert!(std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(tmp.path().join("input.wav"))
            .args(["-c:a", "libopus"])
            .arg(&path)
            .status()
            .unwrap()
            .success());
        let asset = ovp_media::probe_media_asset(&path, "take.opus", None)
            .unwrap()
            .asset;
        let (id, stream) = asset.streams.first_key_value().unwrap();
        let Stream::Audio { duration, .. } = stream else {
            panic!("expected audio")
        };
        let mut clip = audio_clip("a", "opus", id, 0, 384, None);
        clip.length = Rational::from_wire_positive(*duration)
            .unwrap()
            .checked_mul(Rational::from_i64(48000))
            .unwrap()
            .floor_i64()
            .unwrap();
        let advertised = clip.length;
        p.assets.insert("opus".into(), asset);
        let mut seq = sequence();
        seq.clips.insert("music".into(), clip);
        p.sequences.insert("main".into(), seq);
        let req = json!({"action":"remixMusic","clipId":"music","length":240,"apply":true});
        let fit = crate::studio::request(&p, tmp.path(), "main", &req).unwrap();
        assert!(fit["transaction"]["operations"].as_array().unwrap().len() > 1);
        assert_eq!(
            fit["report"]["tailPaddingSamples"],
            advertised - signal.len() as i64
        );
        let seq = p.sequences.get_mut("main").unwrap();
        seq.clips.get_mut("music").unwrap().length += 48000;
        assert!(crate::studio::request(&p, tmp.path(), "main", &req)
            .unwrap_err()
            .message
            .contains("decode"));
    }

    #[test]
    fn remix_music_compiles_editable_joins_without_changing_the_source() {
        let tmp = tempfile::tempdir().unwrap();
        let mut p = project();
        let mut signal = xnoise(16 * 48_000, 99);
        for (i, s) in signal.iter_mut().enumerate() {
            *s *= (1.0 - (i % 24000) as f32 / 3600.0).max(0.0);
        }
        let (asset, stream) = add_wav(&mut p, tmp.path(), "rhythm.wav", &signal);
        let mut seq = sequence();
        seq.clips.insert(
            "music".into(),
            audio_clip("a", &asset, &stream, 12, 384, None),
        );
        p.sequences.insert("main".into(), seq);
        let mut req = json!({"action":"remixMusic","clipId":"music","length":240});
        let preview = crate::studio::request(&p, tmp.path(), "main", &req).unwrap();
        assert!(preview.get("transaction").is_none());
        let report = &preview["report"];
        assert!(report["joins"].as_u64().unwrap() > 0);
        assert!((report["actualFrames"].as_i64().unwrap() - 240).abs() <= 12);
        req["apply"] = json!(true);
        let applied = crate::studio::request(&p, tmp.path(), "main", &req).unwrap();
        assert_eq!(applied["report"], *report);
        let tx = serde_json::from_value(applied["transaction"].clone()).unwrap();
        let (after, _) =
            ovp_domain::ProjectReducer::reduce_snapshot(&p, "main", &tx, "studio", true, None)
                .unwrap();
        assert_eq!(p.assets, after.assets);
        let remix = &after.sequences["main"];
        assert_eq!(remix.clips["music"].start, 24000);
        assert_eq!(remix.transitions.len() + 1, remix.clips.len());
        assert!(remix
            .transitions
            .values()
            .all(|t| t.kind == ovp_format::TransitionKind::EqualPower));
        assert_eq!(
            remix.clips.values().map(|c| c.length).sum::<i64>(),
            report["lengthSamples"].as_i64().unwrap()
        );
        p.sequences
            .get_mut("main")
            .unwrap()
            .tracks
            .get_mut("a")
            .unwrap()
            .locked = true;
        assert!(crate::studio::request(&p, tmp.path(), "main", &req).is_err());
    }

    #[test]
    fn sync_clocks_account_for_trims_and_report_late_drift_without_stretching() {
        let tmp = tempfile::tempdir().unwrap();
        let mut p = project();
        let reference = xnoise(62 * 48_000, 509);
        let mut take = reference[24_000..].to_vec();
        // A recorder started half a second later and slipped another 40 ms.
        let last = take.len() - 1920;
        take.copy_within(53 * 48_000..last, 53 * 48_000 + 1920);
        let (ra, rs) = add_wav(&mut p, tmp.path(), "cam.wav", &reference);
        let (ta, ts) = add_wav(&mut p, tmp.path(), "mic.wav", &take);
        let mut seq = sequence();
        let mut r = audio_clip("a", &ra, &rs, 0, 1482, None);
        r.source_in = wire(1, 4);
        seq.clips.insert("ref".into(), r);
        seq.clips
            .insert("take".into(), audio_clip("a", &ta, &ts, 0, 1476, None));
        p.sequences.insert("main".into(), seq);
        let a =
            json!({"action":"syncAudio","referenceId":"ref","clipId":"take","method":"timecode"});
        assert!(run(&p, tmp.path(), a.clone()).is_err());
        p.assets.get_mut(&ra).unwrap().source_timecode = Some(ovp_format::SourceTimecode {
            start_frame: 86400,
            rate: wire(24, 1),
            drop_frame: false,
        });
        p.assets.get_mut(&ta).unwrap().extensions = Some(BTreeMap::from([(
            "ovp.probe".into(),
            BTreeMap::from([("sampleClock".into(), json!(wire(7201, 2)))]),
        )]));
        let report = run(&p, tmp.path(), a).unwrap();
        assert_eq!(report["report"]["shiftSamples"], 12000);
        assert_eq!(report["report"]["endResidualSamples"], 1920);
        assert_eq!(report["report"]["warnings"].as_array().unwrap().len(), 1);
        assert!(report["ops"].as_array().unwrap().is_empty());
    }

    #[test]
    fn sync_delayed_take_reports_positive_offset_and_negative_shift() {
        let tmp = tempfile::tempdir().unwrap();
        let mut p = project();
        let reference = xnoise(48_000, 7);
        let mut take = vec![0.0f32; 48_000];
        take[4800..].copy_from_slice(&reference[..43_200]);
        let (ra, rs) = add_wav(&mut p, tmp.path(), "ref.wav", &reference);
        let (ta, ts) = add_wav(&mut p, tmp.path(), "take.wav", &take);
        let mut seq = sequence();
        seq.clips
            .insert("ref".into(), audio_clip("a", &ra, &rs, 0, 24, None));
        seq.clips
            .insert("take".into(), audio_clip("a", &ta, &ts, 0, 24, None));
        p.sequences.insert("main".into(), seq);
        let r = run(
            &p,
            tmp.path(),
            json!({"action": "syncAudio", "referenceId": "ref", "clipId": "take"}),
        )
        .unwrap();
        let manual=run(&p,tmp.path(),json!({"action":"syncAudio","referenceId":"ref","clipId":"take","referenceClap":240,"takeClap":5040})).unwrap();
        assert_eq!(
            manual["report"]["shiftSamples"],
            r["report"]["shiftSamples"]
        );
        assert!(manual["report"]["confidence"].is_null());
        assert_eq!(r["report"]["offsetSamples"], 4800);
        assert_eq!(r["report"]["shiftSamples"], -4800);
        assert!(r["report"]["confidence"].as_f64().unwrap() > 0.5);
        assert!(r["ops"].as_array().unwrap().is_empty());
    }

    #[test]
    fn sync_advanced_take_reports_negative_offset_and_positive_shift() {
        let tmp = tempfile::tempdir().unwrap();
        let mut p = project();
        let reference = xnoise(48_000, 99);
        let mut take = vec![0.0f32; 48_000];
        take[..43_200].copy_from_slice(&reference[4800..]);
        let (ra, rs) = add_wav(&mut p, tmp.path(), "ref.wav", &reference);
        let (ta, ts) = add_wav(&mut p, tmp.path(), "take.wav", &take);
        let mut seq = sequence();
        seq.clips
            .insert("ref".into(), audio_clip("a", &ra, &rs, 0, 24, None));
        seq.clips
            .insert("take".into(), audio_clip("a", &ta, &ts, 0, 24, None));
        p.sequences.insert("main".into(), seq);
        let r = run(
            &p,
            tmp.path(),
            json!({"action": "syncAudio", "referenceId": "ref", "clipId": "take"}),
        )
        .unwrap();
        assert_eq!(r["report"]["offsetSamples"], -4800);
        assert_eq!(r["report"]["shiftSamples"], 4800);
    }

    #[test]
    fn sync_apply_moves_take_and_linked_picture() {
        let tmp = tempfile::tempdir().unwrap();
        let mut p = project();
        let reference = xnoise(48_000, 7);
        let mut take = vec![0.0f32; 48_000];
        take[4800..].copy_from_slice(&reference[..43_200]);
        let (ra, rs) = add_wav(&mut p, tmp.path(), "ref.wav", &reference);
        let (ta, ts) = add_wav(&mut p, tmp.path(), "take.wav", &take);
        let mut seq = sequence();
        // Reference sits 4 s in so the delayed take lands on a valid frame.
        seq.clips
            .insert("ref".into(), audio_clip("a", &ra, &rs, 96, 24, None));
        seq.clips
            .insert("take".into(), audio_clip("a", &ta, &ts, 96, 24, Some("g")));
        seq.clips.insert(
            "pic".into(),
            Clip {
                track_id: "v".into(),
                start: 96,
                length: 24,
                link_group: Some("g".into()),
                ..audio_clip("a", &ta, &ts, 96, 24, None)
            },
        );
        // The picture clip is video: swap its source for a generator still.
        seq.clips.get_mut("pic").unwrap().source = ClipSource::Generator;
        p.sequences.insert("main".into(), seq);
        let r = run(
            &p,
            tmp.path(),
            json!({"action": "syncAudio", "referenceId": "ref", "clipId": "take", "apply": true}),
        )
        .unwrap();
        // shift -4800 samples = -2.4 frames -> frame 94.
        assert_eq!(r["report"]["shiftSamples"], -4800);
        let ops = r["ops"].as_array().unwrap();
        assert_eq!(ops.len(), 2, "take plus linked picture");
        for op in ops {
            assert_eq!(
                op["start"],
                if op["clipId"] == "take" { 187_200 } else { 94 }
            );
        }
        let ids: Vec<_> = ops
            .iter()
            .map(|o| o["clipId"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(ids, vec!["take".to_string(), "pic".to_string()]);
    }

    #[test]
    fn sync_apply_rejects_negative_start_and_locks() {
        let tmp = tempfile::tempdir().unwrap();
        let mut p = project();
        let reference = xnoise(48_000, 7);
        let mut take = vec![0.0f32; 48_000];
        take[4800..].copy_from_slice(&reference[..43_200]);
        let (ra, rs) = add_wav(&mut p, tmp.path(), "ref.wav", &reference);
        let (ta, ts) = add_wav(&mut p, tmp.path(), "take.wav", &take);
        let mut seq = sequence();
        seq.clips
            .insert("ref".into(), audio_clip("a", &ra, &rs, 0, 24, None));
        seq.clips
            .insert("take".into(), audio_clip("a", &ta, &ts, 0, 24, None));
        p.sequences.insert("main".into(), seq);
        let apply =
            json!({"action": "syncAudio", "referenceId": "ref", "clipId": "take", "apply": true});
        assert!(run(&p, tmp.path(), apply.clone()).is_err());
        // Shift the pair 4 s in: the move validates, then a lock rejects it.
        let seq = p.sequences.get_mut("main").unwrap();
        seq.clips.get_mut("ref").unwrap().start = 192_000;
        seq.clips.get_mut("take").unwrap().start = 192_000;
        let ok = run(&p, tmp.path(), apply.clone()).unwrap();
        assert_eq!(ok["report"]["shiftSamples"], -4800);
        p.sequences
            .get_mut("main")
            .unwrap()
            .tracks
            .get_mut("a")
            .unwrap()
            .locked = true;
        assert!(run(&p, tmp.path(), apply).is_err());
    }

    #[test]
    fn sync_rejects_weak_match() {
        let tmp = tempfile::tempdir().unwrap();
        let mut p = project();
        let (ra, rs) = add_wav(&mut p, tmp.path(), "ref.wav", &xnoise(8192, 1));
        let (ta, ts) = add_wav(&mut p, tmp.path(), "take.wav", &xnoise(8192, 2));
        let mut seq = sequence();
        seq.clips
            .insert("ref".into(), audio_clip("a", &ra, &rs, 0, 4, None));
        seq.clips
            .insert("take".into(), audio_clip("a", &ta, &ts, 0, 4, None));
        p.sequences.insert("main".into(), seq);
        assert!(run(
            &p,
            tmp.path(),
            json!({"action": "syncAudio", "referenceId": "ref", "clipId": "take"}),
        )
        .is_err());
    }

    #[test]
    fn sync_waveform_warns_on_inverted_take_without_flipping() {
        let tmp = tempfile::tempdir().unwrap();
        let mut p = project();
        let reference = xnoise(48_000, 7);
        let mut take = vec![0.0f32; 48_000];
        for (i, s) in reference[..43_200].iter().enumerate() {
            take[4800 + i] = -s;
        }
        let (ra, rs) = add_wav(&mut p, tmp.path(), "ref.wav", &reference);
        let (ta, ts) = add_wav(&mut p, tmp.path(), "take.wav", &take);
        let mut seq = sequence();
        seq.clips
            .insert("ref".into(), audio_clip("a", &ra, &rs, 0, 24, None));
        seq.clips
            .insert("take".into(), audio_clip("a", &ta, &ts, 0, 24, None));
        p.sequences.insert("main".into(), seq);
        let r = run(
            &p,
            tmp.path(),
            json!({"action": "syncAudio", "referenceId": "ref", "clipId": "take"}),
        )
        .unwrap();
        assert_eq!(r["report"]["offsetSamples"], 4800);
        assert_eq!(r["report"]["shiftSamples"], -4800);
        assert!(r["report"]["confidence"].as_f64().unwrap() > 0.5);
        let warnings = r["report"]["warnings"].as_array().unwrap();
        assert!(
            warnings
                .iter()
                .any(|w| w.as_str().unwrap().contains("inverted polarity")),
            "inverted take must warn, got {warnings:?}",
        );
    }

    #[test]
    fn duck_keeps_user_gain_and_adds_separate_envelope() {
        let tmp = tempfile::tempdir().unwrap();
        let mut p = project();
        // 2 s music bed; 1 s voice starting at 1 s with a mid burst.
        let music: Vec<f32> = (0..96_000)
            .map(|i| (2.0 * std::f64::consts::PI * 220.0 * i as f64 / 48_000.0).sin() as f32 * 0.3)
            .collect();
        let mut voice = vec![0.0f32; 48_000];
        for i in 12_000..36_000 {
            voice[i] =
                (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 48_000.0).sin() as f32 * 0.5;
        }
        let (ma, ms) = add_wav(&mut p, tmp.path(), "music.wav", &music);
        let (va, vs) = add_wav(&mut p, tmp.path(), "voice.wav", &voice);
        let mut seq = sequence();
        let mut music_clip = audio_clip("a", &ma, &ms, 0, 48, None);
        music_clip.effects.insert(
            "g1".into(),
            Effect {
                effect_type: "audio.gain".into(),
                version: "1.0.0".into(),
                enabled: true,
                params: BTreeMap::from([(
                    "db".into(),
                    json!({"keys": [
                        {"at": 0, "value": -2.0, "toNext": "linear"},
                        {"at": 96000, "value": -1.0, "toNext": "linear"},
                    ]}),
                )]),
                package_hash: None,
            },
        );
        music_clip.effect_order.push("g1".into());
        seq.clips.insert("music".into(), music_clip);
        seq.clips
            .insert("voice".into(), audio_clip("a", &va, &vs, 24, 24, None));
        p.sequences.insert("main".into(), seq);
        let r = run(
            &p,
            tmp.path(),
            json!({"action": "duckMusic", "voiceId": "voice", "clipId": "music", "reductionDb": 6.0}),
        )
        .unwrap();
        let preview=run(&p,tmp.path(),json!({"action":"duckMusic","voiceId":"voice","clipId":"music","reductionDb":6.0,"apply":false})).unwrap();
        assert_eq!(preview["ops"], json!([]));
        assert!(preview["report"]["curve"].as_array().unwrap().len() > 1);
        assert_eq!(r["report"]["overlapSamples"], 48_000);
        let ops = r["ops"].as_array().unwrap();
        assert_eq!(ops.len(), 1);
        // Ducking lives in its own managed effect; the user's gain is untouched.
        assert_eq!(ops[0]["effectId"], duck_effect_id("voice"));
        assert_eq!(ops[0]["effect"]["type"], "audio.gain");
        let curve = ops[0]["effect"]["params"]["db"]["keys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| (k["at"].as_i64().unwrap(), k["value"].as_f64().unwrap()))
            .collect::<Vec<_>>();
        assert!(curve.windows(2).all(|w| w[0].0 < w[1].0));
        // Duck-only offsets: silence outside, full depth inside.
        assert_eq!(curve[0], (0, 0.0));
        assert_eq!(*curve.last().unwrap(), (96_000, 0.0));
        // The envelope integrates over the overlap in sample-mapped keys.
        let inner: Vec<_> = curve
            .iter()
            .filter(|&&(at, _)| at > 48_000 && at < 96_000)
            .collect();
        assert!(!inner.is_empty());
        for &(at, v) in &curve {
            if (48_000..=96_000).contains(&at) {
                assert!(v <= 1e-9, "duck never boosts, got {v} at {at}");
                assert!(v >= -6.05, "duck bounded by depth, got {v} at {at}");
            }
        }
        let first_duck = curve.iter().find(|&&(at, _)| at == 48_000).unwrap().1;
        assert!(first_duck.abs() < 0.6);
        let min = curve.iter().map(|&(_, v)| v).fold(0.0f64, f64::min);
        assert!(min <= -5.0, "must reach near full depth, got {min}");
        for &(_, v) in &curve {
            assert!(v <= 0.0 && v >= -6.6, "duck-only level, got {v}");
        }
    }

    #[test]
    fn duck_rerun_replaces_automation_without_accumulation() {
        let tmp = tempfile::tempdir().unwrap();
        let mut p = project();
        let music: Vec<f32> = (0..96_000)
            .map(|i| (2.0 * std::f64::consts::PI * 220.0 * i as f64 / 48_000.0).sin() as f32 * 0.3)
            .collect();
        let mut voice = vec![0.0f32; 48_000];
        for i in 12_000..36_000 {
            voice[i] =
                (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 48_000.0).sin() as f32 * 0.5;
        }
        let (ma, ms) = add_wav(&mut p, tmp.path(), "music.wav", &music);
        let (va, vs) = add_wav(&mut p, tmp.path(), "voice.wav", &voice);
        let mut seq = sequence();
        let mut music_clip = audio_clip("a", &ma, &ms, 0, 48, None);
        music_clip.effects.insert(
            "g1".into(),
            Effect {
                effect_type: "audio.gain".into(),
                version: "1.0.0".into(),
                enabled: true,
                params: BTreeMap::from([(
                    "db".into(),
                    json!({"keys": [
                        {"at": 0, "value": -2.0, "toNext": "linear"},
                        {"at": 96000, "value": -1.0, "toNext": "linear"},
                    ]}),
                )]),
                package_hash: None,
            },
        );
        music_clip.effect_order.push("g1".into());
        seq.clips.insert("music".into(), music_clip);
        seq.clips
            .insert("voice".into(), audio_clip("a", &va, &vs, 24, 24, None));
        p.sequences.insert("main".into(), seq);
        // First pass at 12 dB, then apply it the way the reducer would.
        let r12 = run(
            &p,
            tmp.path(),
            json!({"action": "duckMusic", "voiceId": "voice", "clipId": "music", "reductionDb": 12.0}),
        )
        .unwrap();
        assert_eq!(r12["report"]["reductionDb"], 12.0);
        assert_eq!(r12["ops"][0]["effectId"], duck_effect_id("voice"));
        let first = serde_json::from_value(r12["ops"][0].clone()).unwrap();
        ovp_domain::apply_operation(&mut p, &first).unwrap();
        // Rerun at 6 dB on the ducked project: depth must follow the latest
        // pass, not stack on top of the previous one.
        let r6 = run(
            &p,
            tmp.path(),
            json!({"action": "duckMusic", "voiceId": "voice", "clipId": "music", "reductionDb": 6.0}),
        )
        .unwrap();
        assert_eq!(r6["ops"][0]["effectId"], duck_effect_id("voice"));
        let second = serde_json::from_value(r6["ops"][0].clone()).unwrap();
        ovp_domain::apply_operation(&mut p, &second).unwrap();
        let music = &p.sequences["main"].clips["music"];
        assert_eq!(
            music.effect_order,
            vec![String::from("g1"), duck_effect_id("voice")]
        );
        let curve = music.effects[&duck_effect_id("voice")].params["db"]["keys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| (k["at"].as_i64().unwrap(), k["value"].as_f64().unwrap()))
            .collect::<Vec<_>>();
        let min = curve.iter().map(|&(_, v)| v).fold(0.0f64, f64::min);
        assert!(min <= -5.0, "rerun must still reach 6 dB depth, got {min}");
        assert!(
            min >= -6.6,
            "rerun must not accumulate 12 dB + 6 dB, got {min}"
        );
        // The user's own gain curve is preserved verbatim.
        let g1 = p.sequences["main"].clips["music"].effects["g1"].clone();
        let keys = g1.params["db"]["keys"].as_array().unwrap();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0]["value"], json!(-2.0));
        assert_eq!(keys[1]["value"], json!(-1.0));
    }

    #[test]
    fn duck_release_ramps_smoothly_after_trimmed_nonzero_offset_overlap() {
        let tmp = tempfile::tempdir().unwrap();
        let mut p = project();
        // 4 s music asset, trimmed 0.5 s; the clip plays 3 s from timeline 0.
        let music: Vec<f32> = (0..192_000)
            .map(|i| (2.0 * std::f64::consts::PI * 220.0 * i as f64 / 48_000.0).sin() as f32 * 0.3)
            .collect();
        // 1 s voice starting 1 s in with a burst sustained to its end, so the
        // overlap ends while the voice is still hot.
        let mut voice = vec![0.0f32; 48_000];
        for i in 12_000..48_000 {
            voice[i] =
                (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 48_000.0).sin() as f32 * 0.5;
        }
        let (ma, ms) = add_wav(&mut p, tmp.path(), "music.wav", &music);
        let (va, vs) = add_wav(&mut p, tmp.path(), "voice.wav", &voice);
        let mut seq = sequence();
        let mut music_clip = audio_clip("a", &ma, &ms, 0, 72, None);
        music_clip.source_in = wire(1, 2);
        seq.clips.insert("music".into(), music_clip);
        seq.clips
            .insert("voice".into(), audio_clip("a", &va, &vs, 24, 24, None));
        p.sequences.insert("main".into(), seq);
        // Overlap is music-local [48000, 96000); music runs on to 144000.
        let r = run(
            &p,
            tmp.path(),
            json!({"action": "duckMusic", "voiceId": "voice", "clipId": "music",
                   "reductionDb": 6.0, "releaseMs": 500.0}),
        )
        .unwrap();
        assert_eq!(r["report"]["overlapSamples"], 48_000);
        assert_eq!(r["ops"][0]["effectId"], duck_effect_id("voice"));
        let curve = r["ops"][0]["effect"]["params"]["db"]["keys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| (k["at"].as_i64().unwrap(), k["value"].as_f64().unwrap()))
            .collect::<Vec<_>>();
        assert!(curve.windows(2).all(|w| w[0].0 < w[1].0));
        // Music-local mapping despite the trim and nonzero offset.
        assert_eq!(curve[0], (0, 0.0));
        assert!(curve.iter().any(|&(at, _)| at == 48_000));
        let duck_end = curve
            .iter()
            .filter(|&&(at, _)| at < 96_000)
            .map(|&(_, v)| v)
            .fold(0.0f64, f64::min);
        assert!(
            duck_end <= -5.0,
            "must duck while the voice is hot, got {duck_end}"
        );
        // Smooth configured release: 500 ms = 24000 samples, capped at the end.
        let levels = ovp_domain::parse_param_value(&r["ops"][0]["effect"]["params"]["db"]).unwrap();
        let level = |at| ovp_domain::eval_param(&levels, at);
        assert!(level(95_999) < -5.0);
        assert!((level(96_000) - level(95_999)).abs() < 0.001);
        assert!((level(108_000) - level(95_999) / 2.0).abs() < 0.01);
        assert_eq!(level(120_000), 0.0);
        let tail: Vec<_> = curve.iter().filter(|&&(at, _)| at >= 95_999).collect();
        assert!(
            tail.len() >= 2,
            "release needs keys past the overlap, got {tail:?}"
        );
        assert_eq!(tail[0].0, 95_999, "release starts from the last duck key");
        let (last_at, last_v) = tail.last().unwrap();
        assert_eq!((*last_at, *last_v), (144_000, 0.0));
        let release_end = tail.iter().find(|t| t.1 == 0.0).unwrap().0;
        assert_eq!(release_end, 120_000);
        for w in tail.windows(2) {
            assert!(
                w[1].1 >= w[0].1 - 1e-9,
                "release never dips deeper, got {:?}",
                (w[0], w[1])
            );
            assert!(
                (w[1].1 - w[0].1).abs() <= 6.1,
                "no abrupt step at overlap end, got {:?}",
                (w[0], w[1])
            );
        }
    }

    #[test]
    fn duck_rejects_silent_voice_and_missed_overlap() {
        let tmp = tempfile::tempdir().unwrap();
        let mut p = project();
        let music: Vec<f32> = (0..48_000)
            .map(|i| (2.0 * std::f64::consts::PI * 220.0 * i as f64 / 48_000.0).sin() as f32 * 0.3)
            .collect();
        let (ma, ms) = add_wav(&mut p, tmp.path(), "music.wav", &music);
        let (va, vs) = add_wav(&mut p, tmp.path(), "voice.wav", &vec![0.0f32; 48_000]);
        let mut seq = sequence();
        seq.clips
            .insert("music".into(), audio_clip("a", &ma, &ms, 0, 24, None));
        seq.clips
            .insert("voice".into(), audio_clip("a", &va, &vs, 0, 24, None));
        p.sequences.insert("main".into(), seq);
        let args = json!({"action": "duckMusic", "voiceId": "voice", "clipId": "music"});
        assert!(run(&p, tmp.path(), args.clone()).is_err());
        p.sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("voice")
            .unwrap()
            .start = 24;
        assert!(run(&p, tmp.path(), args).is_err());
    }

    #[test]
    fn request_routes_dialogue_actions_through_validation() {
        let tmp = tempfile::tempdir().unwrap();
        let mut p = project();
        let reference = xnoise(48_000, 7);
        let mut take = vec![0.0f32; 48_000];
        take[4800..].copy_from_slice(&reference[..43_200]);
        let (ra, rs) = add_wav(&mut p, tmp.path(), "ref.wav", &reference);
        let (ta, ts) = add_wav(&mut p, tmp.path(), "take.wav", &take);
        let mut seq = sequence();
        seq.tracks.insert(
            "b".into(),
            ovp_format::Track {
                name: "B".into(),
                kind: TrackKind::Audio,
                locked: false,
                enabled: true,
                mix: Some(ovp_format::TrackMix {
                    gain_db: 0.0,
                    pan: 0.0,
                }),
                extensions: None,
            },
        );
        seq.track_order.push("b".into());
        seq.clips
            .insert("ref".into(), audio_clip("a", &ra, &rs, 300, 24, None));
        seq.clips
            .insert("take".into(), audio_clip("b", &ta, &ts, 96, 24, None));
        p.sequences.insert("main".into(), seq);
        let r = super::super::request(
            &p,
            tmp.path(),
            "main",
            &json!({"action": "syncAudio", "referenceId": "ref", "clipId": "take", "apply": true}),
        )
        .unwrap();
        assert_eq!(r["report"]["offsetSamples"], 4800);
        let tx = &r["transaction"];
        assert_eq!(tx["operations"].as_array().unwrap().len(), 2);
        assert_eq!(tx["operations"][0]["op"], "clip.move");
        let dependency = json!({"op":"clip.require","sequenceId":"main","clipId":"ref"});
        assert_eq!(tx["operations"][1], dependency);
        p.sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("take")
            .unwrap()
            .start = 300 * 2000;
        let duck = super::super::request(
            &p,
            tmp.path(),
            "main",
            &json!({"action":"duckMusic","clipId":"take","voiceId":"ref"}),
        )
        .unwrap();
        assert_eq!(duck["transaction"]["operations"][1], dependency);
    }
}
