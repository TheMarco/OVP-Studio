//! Bounce entry point: full mix, single-track solo, or cleaned single clip.
//!
//! Every kind writes an exact 48 kHz WAV through the same atomic publish
//! rules as [`super::bounce_guarded`] (staged tempfile, `sync_all`,
//! [`media_path::check_output`] before and after, `protect` at the start,
//! per chunk, and before publication) and returns a JSON report with
//! `samples`, `peak`, and friends. Clip `start`/`length` are already 48 kHz
//! samples on audio tracks.

use ovp_audio::{creator, AudioBuffer48k};
use ovp_format::{media_path, ErrorCode, OvpError, OvpResult, Project, Sequence, TrackKind};
use serde_json::{json, Value};
use std::path::Path;

/// Ten-minute cap for `clean` renders (samples at 48 kHz).
pub const CLEAN_MAX_SAMPLES: i64 = 10 * 60 * 48_000;
/// High-pass applied by `clean` renders.
const CLEAN_HIGHPASS_HZ: f64 = 80.0;
/// Loudness target applied by `clean` renders.
const CLEAN_TARGET_LUFS: f64 = -16.0;
/// Peak ceiling applied by `clean` renders.
const CLEAN_CEILING_DB: f64 = -1.0;

fn err(s: impl Into<String>) -> OvpError {
    OvpError::new(ErrorCode::InvalidInput, s.into())
}

fn sequence_of<'p>(p: &'p Project, sid: &str) -> OvpResult<&'p Sequence> {
    p.sequences
        .get(sid)
        .ok_or_else(|| err(format!("unknown sequence {sid}")))
}

/// Use the same exclusive video-frame boundary as a checked master.
/// Clip positions and durations on audio tracks are already samples.
fn full_length(seq: &Sequence) -> OvpResult<i64> {
    use ovp_time::{frame_sample, Rational};
    let fps = Rational::from_wire_positive(seq.fps)?;
    let mut frames = 0;
    for c in seq.clips.values() {
        let end = c
            .start
            .checked_add(c.length)
            .ok_or_else(|| err("Clip end overflow"))?;
        let frame = if seq
            .tracks
            .get(&c.track_id)
            .is_some_and(|t| t.kind == TrackKind::Audio)
        {
            Rational::from_i64(end)
                .checked_mul(fps)?
                .checked_div(Rational::from_i64(48000))?
                .ceil_i64()?
        } else {
            end
        };
        frames = frames.max(frame);
    }
    if frames == 0 {
        return Err(err("The sequence is empty"));
    }
    Ok(frame_sample(frames, fps)?)
}

fn peak_db(peak: f32) -> Option<f64> {
    if peak > 0.0 {
        Some(20.0 * (peak as f64).log10())
    } else {
        None
    }
}

/// Bounce `sid` to 48 kHz WAV `out`.
///
/// `kind` is `mix` (full sequence; `id` ignored), `track` (`id` selects the
/// soloed audio track; every other track is muted but the full sequence
/// extent is kept), or `clean` (`id` selects one audio clip, rendered alone
/// at exactly its own length through [`creator::clean`}). `protect` is the
/// caller's cancellation/lease hook, polled at the start, per chunk, and
/// before publication.
pub fn bounce(
    p: &Project,
    sid: &str,
    dir: &Path,
    out: &Path,
    kind: &str,
    id: &str,
    mut protect: impl FnMut() -> OvpResult<()>,
) -> OvpResult<Value> {
    match kind {
        "mix" => bounce_full(p, sid, dir, out, None, &mut protect),
        "track" => bounce_full(p, sid, dir, out, Some(id), &mut protect),
        "bus" | "musicEffects" => {
            let isolated = selection(p, sid, kind, id)?;
            let mut result = bounce_full(&isolated, sid, dir, out, None, &mut protect)?;
            result["kind"] = json!(kind);
            result["target"] = json!(id);
            Ok(result)
        }
        "clean" => bounce_clean(p, sid, dir, out, id, &mut protect),
        _ => Err(err(format!(
            "unknown bounce kind {kind}: use mix, track, bus, musicEffects or clean"
        ))),
    }
}

/// Isolate a post-fader bus before its parent or a music-and-effects mix
/// through the master. Keep all clips so stems share the master duration.
fn selection(p: &Project, sid: &str, kind: &str, id: &str) -> OvpResult<Project> {
    let seq = sequence_of(p, sid)?;
    ovp_domain::routing::validate(seq)?;
    let mut copy = p.clone();
    if kind == "mix" {
        return Ok(copy);
    }
    let graph = seq.extensions.as_ref().and_then(|e| e.get("ovp.routing"));
    let buses = graph
        .and_then(|g| g.get("buses"))
        .and_then(Value::as_object);
    let tracks = graph
        .and_then(|g| g.get("tracks"))
        .and_then(Value::as_object);
    let out = copy.sequences.get_mut(sid).unwrap();
    if kind == "bus" && !buses.is_some_and(|b| b.contains_key(id)) {
        return Err(err("Choose a mixer bus"));
    }
    let mut found = false;
    for (tid, track) in &mut out.tracks {
        if track.kind != TrackKind::Audio {
            continue;
        }
        let mut route = tracks
            .and_then(|t| t.get(tid))
            .and_then(|node| node["output"].as_str())
            .unwrap_or("master");
        let mut include = kind == "track" && id == tid;
        while route != "master" {
            if kind == "bus" && route == id
                || kind == "musicEffects" && matches!(route, "music" | "effects")
            {
                include = true;
            }
            route = buses
                .and_then(|b| b.get(route))
                .and_then(|node| node["output"].as_str())
                .unwrap_or("master");
        }
        found |= include;
        track.enabled &= include;
    }
    if !found {
        return Err(err("No tracks are routed to this output"));
    }
    if kind == "bus" {
        let g = out
            .extensions
            .as_mut()
            .unwrap()
            .get_mut("ovp.routing")
            .unwrap();
        g.remove("master");
        g.get_mut("buses").unwrap()[id]["output"] = json!("master");
    }
    Ok(copy)
}

pub fn meter(
    p: &Project,
    sid: &str,
    dir: &Path,
    kind: &str,
    id: &str,
    at: i64,
) -> OvpResult<Value> {
    let project = selection(p, sid, kind, id)?;
    let n = full_length(sequence_of(p, sid)?)?;
    if at < 0 || at >= n {
        return Err(err("Move the playhead into the mix"));
    }
    let (pcm, _) = super::mix_sequence_from_files(&project, sid, at, n.min(at + 48000), dir)?;
    let channel = |samples: &[f32]| {
        peak_db(samples.iter().map(|s| s.abs()).fold(0.0, f32::max)).unwrap_or(-96.)
    };
    Ok(json!({"left":channel(&pcm.left),"right":channel(&pcm.right),"samples":pcm.left.len()}))
}

pub fn audition(
    p: &Project,
    sid: &str,
    dir: &Path,
    id: &str,
    at: i64,
    clean: bool,
) -> OvpResult<AudioBuffer48k> {
    let mut isolated = p.clone();
    let s = isolated
        .sequences
        .get_mut(sid)
        .ok_or_else(|| err("Missing sequence"))?;
    let clip = s.clips.get(id).ok_or_else(|| err("Select an audio clip"))?;
    if s.tracks[&clip.track_id].kind != TrackKind::Audio
        || !clip.enabled
        || !s.tracks[&clip.track_id].enabled
    {
        return Err(err("Select an enabled audio clip"));
    }
    let end = clip.start + clip.length;
    let start = if at >= clip.start && at < end {
        at
    } else {
        clip.start
    };
    s.clips.retain(|key, _| key == id);
    s.transitions.clear();
    let (mut pcm, _) =
        super::mix_sequence_from_files(&isolated, sid, start, end.min(start + 5 * 48000), dir)?;
    if clean {
        creator::clean(
            &mut pcm,
            CLEAN_HIGHPASS_HZ,
            CLEAN_TARGET_LUFS,
            CLEAN_CEILING_DB,
        )?;
    }
    Ok(pcm)
}

fn bounce_full(
    p: &Project,
    sid: &str,
    dir: &Path,
    out: &Path,
    solo: Option<&str>,
    protect: &mut dyn FnMut() -> OvpResult<()>,
) -> OvpResult<Value> {
    let seq = sequence_of(p, sid)?;
    let mut owned;
    let project = match solo {
        Some(tid) => {
            let track = seq
                .tracks
                .get(tid)
                .ok_or_else(|| err(format!("unknown track {tid}")))?;
            if track.kind != TrackKind::Audio {
                return Err(err(format!("track {tid} is not audio")));
            }
            owned = p.clone();
            let s = owned
                .sequences
                .get_mut(sid)
                .ok_or_else(|| err(format!("unknown sequence {sid}")))?;
            for (other, t) in s.tracks.iter_mut() {
                t.enabled = other == tid;
            }
            &owned
        }
        None => p,
    };
    let end = full_length(seq)?;
    let peak = super::bounce_guarded(project, sid, 0, end, dir, out, || Ok(()), protect)?;
    Ok(json!({
        "kind": if solo.is_some() { "track" } else { "mix" },
        "target": solo,
        "samples": end,
        "peak": peak,
        "peakDb": peak_db(peak),
        "sampleRate": 48_000,
    }))
}

fn bounce_clean(
    p: &Project,
    sid: &str,
    dir: &Path,
    out: &Path,
    id: &str,
    protect: &mut dyn FnMut() -> OvpResult<()>,
) -> OvpResult<Value> {
    let seq = sequence_of(p, sid)?;
    let clip = seq
        .clips
        .get(id)
        .ok_or_else(|| err(format!("unknown clip {id}")))?;
    let track = seq
        .tracks
        .get(&clip.track_id)
        .ok_or_else(|| err(format!("clip {id} is not on a track")))?;
    if track.kind != TrackKind::Audio {
        return Err(err(format!("clip {id} is not on an audio track")));
    }
    if clip.length <= 0 {
        return Err(err(format!("clip {id} has no duration")));
    }
    if clip.length > CLEAN_MAX_SAMPLES {
        return Err(err(format!(
            "clip {id} exceeds ten minutes; split it first"
        )));
    }
    if !clip.enabled || !track.enabled {
        return Err(err("Enable this clip and track before cleaning."));
    }
    let (start, len) = (clip.start, clip.length);
    let end = start.saturating_add(len);
    // Isolate the clip: every other clip is muted and crossfades are
    // dropped, so the render holds this clip only.
    let mut owned = p.clone();
    let s = owned
        .sequences
        .get_mut(sid)
        .ok_or_else(|| err(format!("unknown sequence {sid}")))?;
    for (cid, c) in s.clips.iter_mut() {
        if cid != id {
            c.enabled = false;
        }
    }
    s.transitions.clear();
    protect()?;
    media_path::check_output(dir, p, out)?;
    let n = len as usize;
    let mut left = Vec::with_capacity(n);
    let mut right = Vec::with_capacity(n);
    for part in super::mix_chunks(&owned, sid, start, end, dir)? {
        protect()?;
        let (buf, _) = part?;
        left.extend(buf.left.iter());
        right.extend(buf.right.iter());
    }
    left.resize(n, 0.0);
    right.resize(n, 0.0);
    let mut mixed = AudioBuffer48k {
        left,
        right,
        is_mono: false,
    };
    creator::clean(
        &mut mixed,
        CLEAN_HIGHPASS_HZ,
        CLEAN_TARGET_LUFS,
        CLEAN_CEILING_DB,
    )?;
    let peak = mixed
        .left
        .iter()
        .chain(mixed.right.iter())
        .map(|s| s.abs())
        .fold(0.0f32, f32::max);
    // Atomic publish, mirroring `bounce_guarded`.
    let parent = out
        .parent()
        .filter(|q| !q.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let io = |e: std::io::Error| OvpError::new(ErrorCode::IoFailure, e.to_string());
    let staged = tempfile::NamedTempFile::new_in(parent).map_err(io)?;
    ovp_audio::write_wav_chunks(staged.path(), n, std::iter::once(Ok(mixed)))?;
    staged.as_file().sync_all().map_err(io)?;
    protect()?;
    media_path::check_output(dir, p, out)?;
    staged.persist(out).map_err(|e| io(e.error))?;
    Ok(json!({
        "kind": "clean",
        "target": id,
        "samples": len,
        "peak": peak,
        "peakDb": peak_db(peak),
        "sampleRate": 48_000,
        "highpassHz": CLEAN_HIGHPASS_HZ,
        "targetLufs": CLEAN_TARGET_LUFS,
        "ceilingDb": CLEAN_CEILING_DB,
    }))
}

#[cfg(test)]
mod tests {
    use super::super::{decode_audio_48k, sha256_file};
    use super::*;
    use ovp_audio::write_wav_f32;
    use ovp_format::{
        Asset, BlendSpace, Clip, ClipSource, ColorConfig, Provenance, ProvenanceOrigin, SdrView,
        Sequence, Stream, Track, TrackKind, TrackMix, SCHEMA_VERSION,
    };
    use ovp_time::WireRational;
    use std::cell::Cell;
    use std::collections::BTreeMap;

    fn wr(n: i64, d: i64) -> WireRational {
        let mut a = n.unsigned_abs();
        let mut b = d.unsigned_abs();
        while b != 0 {
            let r = a % b;
            a = b;
            b = r;
        }
        let g = a.max(1) as i64;
        WireRational::from_reduced(n / g, d / g)
    }

    fn tone(freq: f64, amp: f32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| (2.0 * std::f64::consts::PI * freq * i as f64 / 48_000.0).sin() as f32 * amp)
            .collect()
    }

    fn audio_track() -> Track {
        Track {
            name: "A".into(),
            kind: TrackKind::Audio,
            locked: false,
            enabled: true,
            mix: Some(TrackMix {
                gain_db: 0.0,
                pan: 0.0,
            }),
            extensions: None,
        }
    }

    fn clip(track: &str, asset: &str, start: i64, length: i64) -> Clip {
        Clip {
            name: "c".into(),
            track_id: track.into(),
            source: ClipSource::Asset {
                asset_id: asset.into(),
                stream_id: "sound".into(),
            },
            start,
            length,
            source_in: wr(0, 1),
            speed: wr(1, 1),
            enabled: true,
            effects: BTreeMap::new(),
            effect_order: vec![],
            link_group: None,
            extensions: None,
            fades: None,
        }
    }

    fn wav_asset(p: &mut Project, dir: &Path, name: &str, samples: &[f32]) {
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
        let n = samples.len() as i64;
        p.assets.insert(
            name.into(),
            Asset {
                name: name.into(),
                uri: name.into(),
                sha256: sha256_file(&file).unwrap(),
                streams: BTreeMap::from([(
                    "sound".into(),
                    Stream::Audio {
                        index: 0,
                        time_base: wr(1, 48_000),
                        duration: wr(n, 48_000),
                        sample_rate: 48_000,
                        channels: 2,
                        layout: "stereo".into(),
                        start_offset: None,
                        sample_count: None,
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
    }

    fn project() -> Project {
        Project {
            format: "ovp".into(),
            schema_version: SCHEMA_VERSION.into(),
            project_id: "b".into(),
            revision: 0,
            name: "Bounce".into(),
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

    fn sequence(tracks: &[&str], clips: Vec<(&str, Clip)>) -> Sequence {
        Sequence {
            name: "S".into(),
            fps: wr(24, 1),
            width: 320,
            height: 180,
            track_order: tracks.iter().map(|s| s.to_string()).collect(),
            tracks: tracks
                .iter()
                .map(|s| (s.to_string(), audio_track()))
                .collect(),
            clips: clips
                .into_iter()
                .map(|(id, c)| (id.to_string(), c))
                .collect(),
            markers: BTreeMap::new(),
            transitions: BTreeMap::new(),
            extensions: None,
        }
    }

    #[test]
    fn mix_bounce_covers_full_length_with_leading_silence() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = project();
        // 1 s of 0.5 tone starting 1 s in: the bounce holds both seconds.
        wav_asset(&mut p, dir.path(), "a.wav", &tone(440.0, 0.5, 48_000));
        p.sequences.insert(
            "main".into(),
            sequence(&["a1"], vec![("c1", clip("a1", "a.wav", 48_000, 48_000))]),
        );
        let out = dir.path().join("mix.wav");
        let report = bounce(&p, "main", dir.path(), &out, "mix", "", || Ok(())).unwrap();
        assert_eq!(report["samples"], 96_000);
        assert!(report["peak"].as_f64().unwrap() > 0.3);
        assert_eq!(report["sampleRate"], 48_000);
        let back = decode_audio_48k(&out, 0).unwrap();
        assert_eq!(back.left.len(), 96_000);
        assert!(back.left[..48_000].iter().all(|&s| s == 0.0));
        assert!(back.left[48_000..].iter().any(|&s| s.abs() > 0.3));
    }

    #[test]
    fn bus_stem_is_pre_master_music_effects_and_meters_follow_routing() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = project();
        p.schema_version = ovp_format::V5_SCHEMA_VERSION.into();
        wav_asset(&mut p, dir.path(), "a.wav", &tone(440., 0.5, 48000));
        wav_asset(&mut p, dir.path(), "b.wav", &tone(440., 0.25, 48000));
        let mut s = sequence(
            &["a1", "b1"],
            vec![
                ("a", clip("a1", "a.wav", 0, 48000)),
                ("b", clip("b1", "b.wav", 0, 48000)),
            ],
        );
        s.extensions = Some(
            serde_json::from_value(json!({"ovp.routing":{
                "buses":{"dialogue":{},"music":{"gainDb":-6},"synth":{"output":"music"}},
                "tracks":{"a1":{"output":"dialogue"},"b1":{"output":"synth"}},"master":{"gainDb":-6}
            }}))
            .unwrap(),
        );
        p.sequences.insert("main".into(), s);
        let mut peaks = vec![];
        for (kind, id) in [("bus", "music"), ("musicEffects", ""), ("mix", "")] {
            let r = bounce(
                &p,
                "main",
                dir.path(),
                &dir.path().join(format!("{kind}.wav")),
                kind,
                id,
                || Ok(()),
            )
            .unwrap();
            assert_eq!(r["samples"], 48000);
            let m = meter(&p, "main", dir.path(), kind, id, 0).unwrap();
            assert!((m["left"].as_f64().unwrap() - r["peakDb"].as_f64().unwrap()).abs() < 0.01);
            peaks.push(r["peakDb"].as_f64().unwrap());
        }
        assert!((peaks[0] - peaks[1] - 6.).abs() < 0.01 && peaks[2] > peaks[0]);
        assert!(selection(&p, "main", "bus", "missing").is_err());
        let original = audition(&p, "main", dir.path(), "b", 0, false).unwrap();
        let clean = audition(&p, "main", dir.path(), "b", 0, true).unwrap();
        assert_eq!(original.left.len(), clean.left.len());
        assert_ne!(original.left[200], clean.left[200]);
    }
    #[test]
    fn track_bounce_solos_one_track() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = project();
        wav_asset(&mut p, dir.path(), "a.wav", &tone(440.0, 0.5, 48_000));
        wav_asset(&mut p, dir.path(), "b.wav", &tone(440.0, 0.25, 48_000));
        p.sequences.insert(
            "main".into(),
            sequence(
                &["a1", "b1"],
                vec![
                    ("c1", clip("a1", "a.wav", 0, 48_000)),
                    ("c2", clip("b1", "b.wav", 0, 48_000)),
                ],
            ),
        );
        let out = dir.path().join("solo.wav");
        let report = bounce(&p, "main", dir.path(), &out, "track", "b1", || Ok(())).unwrap();
        assert_eq!(report["samples"], 48_000);
        // Mono 0.25 through unity pan lands near 0.177 per channel; the
        // unsoloed 0.5 tone must not leak in.
        let peak = report["peak"].as_f64().unwrap();
        assert!(peak > 0.1 && peak < 0.3, "solo peak {peak}");
    }

    #[test]
    fn clean_bounce_renders_clip_only_at_own_length() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = project();
        // Target: 2 s of 0.5 440 Hz starting 2 s in.
        wav_asset(
            &mut p,
            dir.path(),
            "take.wav",
            &[vec![0.0f32; 96_000], tone(440.0, 0.5, 96_000)].concat(),
        );
        // Distractor: loud 0.9 880 Hz over the same span, other track.
        wav_asset(&mut p, dir.path(), "loud.wav", &tone(880.0, 0.9, 96_000));
        p.sequences.insert(
            "main".into(),
            sequence(
                &["a1", "b1"],
                vec![
                    ("take", clip("a1", "take.wav", 96_000, 96_000)),
                    ("loud", clip("b1", "loud.wav", 96_000, 96_000)),
                ],
            ),
        );
        // The take asset holds 1 s of padding first; slip to the tone.
        p.sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("take")
            .unwrap()
            .source_in = wr(96_000, 48_000);
        let out = dir.path().join("clean.wav");
        let report = bounce(&p, "main", dir.path(), &out, "clean", "take", || Ok(())).unwrap();
        assert_eq!(report["samples"], 96_000);
        let back = decode_audio_48k(&out, 0).unwrap();
        assert_eq!(back.left.len(), 96_000);
        // Loudness matched near -16 LUFS and peak-limited to -1 dB.
        let analysis = ovp_audio::analyze_audio(&back, 0);
        let lufs = analysis.integrated_lufs.unwrap();
        assert!((lufs + 16.0).abs() < 1.5, "loudness match, got {lufs}");
        let ceiling = 10.0f32.powf(-1.0 / 20.0);
        let peak = back.left.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
        assert!(peak <= ceiling + 1e-3, "peak protected, got {peak}");
        assert_eq!(report["highpassHz"], 80.0);
        // Content check: the output is the 440 Hz take, not the distractor.
        let norm_corr = |freq: f64| {
            let (mut num, mut e_out, mut e_ref) = (0.0f64, 0.0f64, 0.0f64);
            for (i, &s) in back.left.iter().enumerate().take(48_000) {
                let r = (2.0 * std::f64::consts::PI * freq * i as f64 / 48_000.0).sin();
                num += s as f64 * r;
                e_out += (s as f64) * (s as f64);
                e_ref += r * r;
            }
            num / (e_out * e_ref).sqrt()
        };
        assert!(norm_corr(440.0) > 0.9, "take content preserved");
        assert!(norm_corr(880.0) < 0.1, "other clip excluded");
    }

    #[test]
    fn bounce_rejects_bad_kind_targets_and_oversize_clean() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = project();
        wav_asset(&mut p, dir.path(), "a.wav", &tone(440.0, 0.5, 48_000));
        let mut seq = sequence(&["a1"], vec![("c1", clip("a1", "a.wav", 0, 48_000))]);
        seq.tracks.insert(
            "v1".into(),
            Track {
                kind: TrackKind::Video,
                ..audio_track()
            },
        );
        seq.track_order.push("v1".into());
        // Oversize clean target: length is validated before any decode.
        seq.clips.insert(
            "huge".into(),
            Clip {
                length: CLEAN_MAX_SAMPLES + 1,
                ..clip("a1", "a.wav", 0, 48_000)
            },
        );
        p.sequences.insert("main".into(), seq);
        let out = dir.path().join("o.wav");
        let calls = Cell::new(0);
        let mut protect = || {
            calls.set(calls.get() + 1);
            Ok(())
        };
        assert!(bounce(&p, "main", dir.path(), &out, "stem", "", &mut protect).is_err());
        assert!(bounce(&p, "main", dir.path(), &out, "track", "nope", &mut protect).is_err());
        assert!(bounce(&p, "main", dir.path(), &out, "track", "v1", &mut protect).is_err());
        assert!(bounce(&p, "main", dir.path(), &out, "clean", "nope", &mut protect).is_err());
        assert!(bounce(&p, "main", dir.path(), &out, "clean", "huge", &mut protect).is_err());
        p.sequences.get_mut("main").unwrap().clips.remove("huge");
        // Protect hook runs for real bounces and media is defended.
        let report = bounce(&p, "main", dir.path(), &out, "mix", "", &mut protect).unwrap();
        assert_eq!(report["samples"], 48_000);
        assert!(calls.get() >= 2);
        assert!(bounce(
            &p,
            "main",
            dir.path(),
            &dir.path().join("a.wav"),
            "mix",
            "",
            || Ok(())
        )
        .is_err());
    }
}
