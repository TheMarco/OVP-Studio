//! Single authoritative 48 kHz planar f32 OVP audio mixer, BS.1770 loudness & RMS silence analyzer,
//! waveform tile generator, PCM WAV writer, and lock-free CPAL playback clock.

pub mod creator;
pub mod leveling;
pub mod music;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use ovp_domain::{eval_param, parse_param_value, routing};
use ovp_format::{
    ClipSource, ErrorCode, OvpError, OvpResult, ParamValue, Project, Stream, TrackKind,
    TransitionKind,
};
use ovp_time::{Rational, AUDIO_RATE};
use ringbuf::{
    traits::{Consumer, Producer, Split},
    HeapRb,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::f64::consts::FRAC_PI_2;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering},
    Arc,
};

mod stretch;

/// Extra decoded source samples a bounded window must carry beyond the
/// nominal linear span on each side for a retimed asset clip at `speed`.
/// Re-exported for window collectors (e.g. media `collect_audio_windows`).
pub use stretch::{halo_for_speed, MAX_SPEED, MIN_SPEED};

/// Decoded 48 kHz planar stereo source buffer (mono sources duplicate into L=R with `is_mono=true`).
#[derive(Debug, Clone)]
pub struct AudioBuffer48k {
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    pub is_mono: bool,
}

impl AudioBuffer48k {
    pub fn silence(samples: usize) -> Self {
        Self {
            left: vec![0.0; samples],
            right: vec![0.0; samples],
            is_mono: false,
        }
    }

    pub fn len(&self) -> usize {
        self.left.len()
    }

    pub fn is_empty(&self) -> bool {
        self.left.is_empty()
    }
}

/// Apply V4 §8.3 mono equal-power pan `(pan+1)*π/4` or stereo balance `cos(|pan|*π/2)`.
#[inline]
pub fn track_pan_gains(is_mono: bool, pan: f64) -> (f32, f32) {
    let p = pan.clamp(-1.0, 1.0);
    if is_mono {
        let angle = (p + 1.0) * std::f64::consts::FRAC_PI_4;
        (angle.cos() as f32, angle.sin() as f32)
    } else if p >= 0.0 {
        ((p * FRAC_PI_2).cos() as f32, 1.0)
    } else {
        (1.0, ((-p) * FRAC_PI_2).cos() as f32)
    }
}

#[inline]
pub fn db_to_linear(db: f64) -> f32 {
    10.0_f64.powf(db / 20.0) as f32
}

/// A decoded source window for the mixer: `buffer.left[0]` is the 48 kHz
/// source sample `base_sample` (0 for fully-decoded buffers). Lets
/// long asset-backed intervals decode only the needed window.
#[derive(Debug, Clone)]
pub struct WindowedSource {
    pub buffer: AudioBuffer48k,
    pub base_sample: i64,
}

#[derive(Clone, Copy)]
struct Src<'a> {
    buf: &'a AudioBuffer48k,
    base: i64,
    segments: &'a [WindowedSource],
}

/// Maximum nested-sequence recursion depth (cycle-safe: deeper nests render silence).
const MAX_NEST_DEPTH: u32 = 16;

fn stream_start_offset_sec(project: &Project, asset_id: &str, stream_id: &str) -> f64 {
    let off = project
        .assets
        .get(asset_id)
        .and_then(|a| a.streams.get(stream_id))
        .and_then(|s| match s {
            Stream::Audio { start_offset, .. } => *start_offset,
            _ => None,
        });
    off.and_then(|w| Rational::from_wire_nonneg(w).ok())
        .map(|r| r.to_f64())
        .unwrap_or(0.0)
}

#[inline]
fn fade_gain(head: Option<i64>, tail: Option<i64>, length: i64, local_idx: i64) -> f32 {
    let mut g = 1.0f64;
    if let Some(h) = head {
        if h > 0 && local_idx < h {
            let v = ((local_idx.max(0) as f64) + 0.5) / (h as f64);
            g *= v.clamp(0.0, 1.0);
        }
    }
    if let Some(t) = tail {
        let from_end = length - 1 - local_idx;
        if t > 0 && from_end < t {
            let v = ((from_end.max(0) as f64) + 0.5) / (t as f64);
            g *= v.clamp(0.0, 1.0);
        }
    }
    g as f32
}

#[inline]
fn direct_gain(gains: &[ParamValue], local_sample: i64) -> f32 {
    let mut g = 1.0f32;
    for pv in gains {
        g *= db_to_linear(eval_param(pv, local_sample));
    }
    g
}

enum ClipSrc {
    Silent,
    Asset {
        buf: usize,
        base: f64,
        step: f64,
        stretch: Option<stretch::StretchPlan>,
    },
    Nested {
        seq: usize,
        base: f64,
        step: f64,
    },
    Rendered {
        window: WindowedSource,
        base: f64,
        step: f64,
        stretch: stretch::StretchPlan,
    },
}

struct ClipPlan {
    start: i64,
    end: i64,
    src: ClipSrc,
    gains: Vec<ParamValue>,
    fade_head: Option<i64>,
    fade_tail: Option<i64>,
    length: i64,
    lut: Vec<f32>,
    lut_base: i64,
}

struct TransPlan {
    t_start: i64,
    t_end: i64,
    span: f64,
    left: usize,
    right: usize,
}

struct TrackPlan {
    gain: f32,
    pan_mono: (f32, f32),
    pan_stereo: (f32, f32),
    route: [[f32; 2]; 2],
    clips: Vec<ClipPlan>,
    transitions: Vec<TransPlan>,
}

struct SeqPlan {
    tracks: Vec<TrackPlan>,
}

#[inline]
fn clip_gain_at(clip: &ClipPlan, local: i64) -> f32 {
    let rel = local - clip.lut_base;
    if rel >= 0 && (rel as usize) < clip.lut.len() {
        clip.lut[rel as usize]
    } else {
        direct_gain(&clip.gains, local)
            * fade_gain(clip.fade_head, clip.fade_tail, clip.length, local)
    }
}

/// Pick the decoded buffer covering fractional source index `idx_f`.
/// Returns `None` when the index misses decoded audio (gap/silence).
#[inline]
fn src_for_index<'b>(s: &'b Src, idx_f: f64) -> Option<(&'b AudioBuffer48k, i64)> {
    let (encoded, offset) = if s.segments.is_empty() {
        (s.buf, s.base)
    } else {
        let i = s
            .segments
            .partition_point(|x| x.base_sample as f64 <= idx_f);
        let win = &s.segments[i.saturating_sub(1)];
        (&win.buffer, win.base_sample)
    };
    let rel = idx_f.floor() as i64 - offset;
    if rel < 0 || (rel as usize) >= encoded.len() {
        return None;
    }
    Some((encoded, offset))
}

/// Sample one decoded 48 kHz source at fractional source index `idx_f`.
/// Returns `None` when the index misses decoded audio (gap/silence).
#[inline]
fn sample_src(buf: &AudioBuffer48k, base: i64, idx_f: f64) -> Option<(f32, f32)> {
    let idx = idx_f.floor() as i64;
    let rel = idx - base;
    if rel < 0 || (rel as usize) >= buf.len() {
        return None;
    }
    let i0 = rel as usize;
    let frac = (idx_f - (idx as f64)) as f32;
    if frac > 1e-6 && i0 + 1 < buf.len() {
        Some((
            buf.left[i0] * (1.0 - frac) + buf.left[i0 + 1] * frac,
            buf.right[i0] * (1.0 - frac) + buf.right[i0 + 1] * frac,
        ))
    } else {
        Some((buf.left[i0], buf.right[i0]))
    }
}

/// Nearest-sample fetch through the windowed/direct segment map (no lerp),
/// for phase detection. `None` outside decoded audio.
#[inline]
fn fetch_nearest(s: &Src, idx_f: f64) -> Option<(f32, f32)> {
    let (buf, base) = src_for_index(s, idx_f)?;
    let rel = (idx_f.floor() as i64 - base) as usize;
    Some((buf.left[rel], buf.right[rel]))
}

/// Pitch-preserving sample for a retimed asset clip at clip-local output
/// `local`. Overlap-adds Hann grains anchored to absolute output indices;
/// each grain reads around its snapped analysis center with the same offset
/// on both channels. Missing source reads contribute silence.
fn stretched_asset_sample(
    s: &Src,
    base: f64,
    speed: f64,
    local: i64,
    stretch: Option<&stretch::StretchPlan>,
) -> (f32, f32) {
    let (lo, hi) = stretch::grains_for_output(local);
    let mut acc_l = 0.0f32;
    let mut acc_r = 0.0f32;
    let mut wsum = 0.0f32;
    // Fixed increasing grain order keeps float summation deterministic.
    for k in lo.div_euclid(stretch::SYN_HOP).max(0)..=hi.div_euclid(stretch::SYN_HOP) {
        let c = k * stretch::SYN_HOP;
        if c < lo {
            continue;
        }
        let m = local - c;
        let w = stretch::hann(m);
        if w <= 0.0 {
            continue;
        }
        let center = stretch
            .and_then(|plan| plan.center(k))
            .unwrap_or_else(|| stretch::nominal_center(base, speed, k));
        match sample_src_at(s, center + m as f64) {
            Some((l, r)) => {
                acc_l += w * l;
                acc_r += w * r;
                wsum += w;
            }
            None => {}
        }
    }
    if wsum > 1e-6 {
        (acc_l / wsum, acc_r / wsum)
    } else {
        (0.0, 0.0)
    }
}

/// Lerp sample through the windowed/direct segment map.
#[inline]
fn sample_src_at(s: &Src, idx_f: f64) -> Option<(f32, f32)> {
    let (buf, base) = src_for_index(s, idx_f)?;
    sample_src(buf, base, idx_f)
}

fn seq_stereo(seq: &SeqPlan, plans: &[SeqPlan], bufs: &[Src], pos: i64, depth: u32) -> (f32, f32) {
    let mut l = 0.0f32;
    let mut r = 0.0f32;
    for t in &seq.tracks {
        // V5 routing applies after track pan and gains.
        let (tl, tr) = track_sample(t, plans, bufs, pos, depth);
        l += t.route[0][0] * tl + t.route[0][1] * tr;
        r += t.route[1][0] * tl + t.route[1][1] * tr;
    }
    (l, r)
}

fn clip_sample(
    clip: &ClipPlan,
    plans: &[SeqPlan],
    bufs: &[Src],
    pos: i64,
    depth: u32,
) -> (f32, f32, bool) {
    let local = pos - clip.start;
    match &clip.src {
        ClipSrc::Silent => (0.0, 0.0, false),
        ClipSrc::Asset {
            buf,
            base,
            step,
            stretch,
        } => {
            let s = &bufs[*buf];
            // Unity speed keeps the original linear interpolator bit-exact.
            let sample = if stretch::is_unity_speed(*step) {
                sample_src_at(s, base + (local as f64) * step)
            } else {
                Some(stretched_asset_sample(
                    s,
                    *base,
                    *step,
                    local,
                    stretch.as_ref(),
                ))
            };
            match sample {
                None => (0.0, 0.0, s.buf.is_mono),
                Some((l, r)) => {
                    let g = clip_gain_at(clip, local);
                    (l * g, r * g, s.buf.is_mono)
                }
            }
        }
        ClipSrc::Rendered {
            window,
            base,
            step,
            stretch,
        } => {
            let src = Src {
                buf: &window.buffer,
                base: window.base_sample,
                segments: &[],
            };
            let (l, r) = stretched_asset_sample(&src, *base, *step, local, Some(stretch));
            let g = clip_gain_at(clip, local);
            (l * g, r * g, false)
        }
        ClipSrc::Nested { seq, base, step } => {
            if depth >= MAX_NEST_DEPTH {
                return (0.0, 0.0, false);
            }
            let p_f = base + (local as f64) * step;
            let i0 = p_f.floor() as i64;
            let (mut l, mut r) = seq_stereo(&plans[*seq], plans, bufs, i0, depth + 1);
            let frac = (p_f - (i0 as f64)) as f32;
            if frac > 1e-6 {
                let (l1, r1) = seq_stereo(&plans[*seq], plans, bufs, i0 + 1, depth + 1);
                l = l * (1.0 - frac) + l1 * frac;
                r = r * (1.0 - frac) + r1 * frac;
            }
            let g = clip_gain_at(clip, local);
            (l * g, r * g, false)
        }
    }
}

fn track_sample(
    track: &TrackPlan,
    plans: &[SeqPlan],
    bufs: &[Src],
    pos: i64,
    depth: u32,
) -> (f32, f32) {
    let transition = track.transitions.partition_point(|tr| tr.t_end <= pos);
    if let Some(trn) = track.transitions.get(transition) {
        if pos >= trn.t_start && pos < trn.t_end {
            let w = ((pos - trn.t_start) as f64 + 0.5) / trn.span;
            let angle = w * FRAC_PI_2;
            let (gl, gr) = (angle.cos() as f32, angle.sin() as f32);
            let left = &track.clips[trn.left];
            let right = &track.clips[trn.right];
            let (ll, lr, lm) = clip_sample(left, plans, bufs, pos, depth);
            let (rl, rr, rm) = clip_sample(right, plans, bufs, pos, depth);
            let (pl, pr) = if lm && rm {
                track.pan_mono
            } else {
                track.pan_stereo
            };
            return (
                (ll * gl + rl * gr) * track.gain * pl,
                (lr * gl + rr * gr) * track.gain * pr,
            );
        }
    }
    let current = track.clips.partition_point(|clip| clip.end <= pos);
    if let Some(clip) = track.clips.get(current) {
        if pos >= clip.start && pos < clip.end {
            let (sl, sr, is_mono) = clip_sample(clip, plans, bufs, pos, depth);
            let (pl, pr) = if is_mono {
                track.pan_mono
            } else {
                track.pan_stereo
            };
            return (sl * track.gain * pl, sr * track.gain * pr);
        }
    }
    (0.0, 0.0)
}

/// Compile one sequence (and transitively nested ones) into sample-ready plans.
/// Gain curves are parsed once here; the per-sample loop performs no
/// Rational math, no string clones and no map lookups.
#[allow(clippy::too_many_arguments)]
fn compile_seq<'a>(
    project: &'a Project,
    sequence_id: &str,
    lookup: &HashMap<(&'a str, &'a str), usize>,
    start_sample: i64,
    end_sample: i64,
    plans: &mut Vec<SeqPlan>,
    visiting: &mut Vec<String>,
    depth: u32,
) -> OvpResult<Option<usize>> {
    if depth > MAX_NEST_DEPTH || visiting.iter().any(|v| v == sequence_id) {
        return Ok(None);
    }
    let seq = match project.sequences.get(sequence_id) {
        Some(s) => s,
        None => return Ok(None),
    };
    // V5 routing validates here too, so nested and top-level mixes share one gate.
    let routes = if project.schema_version == ovp_format::V5_SCHEMA_VERSION {
        routing::track_matrices(seq)?
    } else {
        BTreeMap::new()
    };
    visiting.push(sequence_id.to_string());
    let mut tracks = Vec::new();
    for track_id in &seq.track_order {
        let tr = match seq.tracks.get(track_id) {
            Some(t) if t.kind == TrackKind::Audio && t.enabled => t,
            _ => continue,
        };
        let mix = tr.mix.unwrap_or(ovp_format::TrackMix {
            gain_db: 0.0,
            pan: 0.0,
        });
        let gain = db_to_linear(mix.gain_db);
        let mut clips = Vec::new();
        let mut id_to_idx: HashMap<&str, usize> = HashMap::new();
        let mut lane: Vec<_> = seq
            .clips
            .iter()
            .filter(|(_, c)| &c.track_id == track_id)
            .collect();
        lane.sort_by_key(|(_, clip)| clip.start);
        for (clip_id, clip) in lane {
            let start = clip.start;
            let mut plan = ClipPlan {
                start,
                end: clip.start + clip.length,
                src: ClipSrc::Silent,
                gains: Vec::new(),
                fade_head: clip.fades.as_ref().and_then(|f| f.head),
                fade_tail: clip.fades.as_ref().and_then(|f| f.tail),
                length: clip.length,
                lut: Vec::new(),
                lut_base: 0,
            };
            if clip.enabled {
                match &clip.source {
                    ClipSource::Asset {
                        asset_id,
                        stream_id,
                    } => {
                        if let Some(&bi) = lookup.get(&(asset_id.as_str(), stream_id.as_str())) {
                            let origin = Rational::from_wire_nonneg(clip.source_in)
                                .unwrap_or(Rational::ZERO);
                            let speed =
                                Rational::from_wire_positive(clip.speed).unwrap_or(Rational::ONE);
                            let off = stream_start_offset_sec(project, asset_id, stream_id);
                            // Container time minus stream start: decoded buffer
                            // sample 0 is container `startOffset`.
                            let base = (origin.to_f64() - off) * AUDIO_RATE as f64;
                            plan.src = ClipSrc::Asset {
                                buf: bi,
                                base,
                                step: speed.to_f64(),
                                stretch: None,
                            };
                        }
                    }
                    ClipSource::Sequence {
                        sequence_id: nested,
                    } => {
                        let origin =
                            Rational::from_wire_nonneg(clip.source_in).unwrap_or(Rational::ZERO);
                        let speed =
                            Rational::from_wire_positive(clip.speed).unwrap_or(Rational::ONE);
                        let base = origin.to_f64() * AUDIO_RATE as f64;
                        let rate = speed.to_f64();
                        let halo = if rate == 1.0 { 0 } else { halo_for_speed(rate) };
                        let before = seq
                            .transitions
                            .values()
                            .filter(|t| t.right == *clip_id)
                            .map(|t| t.before)
                            .max()
                            .unwrap_or(0);
                        let after = seq
                            .transitions
                            .values()
                            .filter(|t| t.left == *clip_id)
                            .map(|t| t.after)
                            .max()
                            .unwrap_or(0);
                        let lo = (start_sample - start).max(-before);
                        let hi = (end_sample - start).min(clip.length + after);
                        let child_lo = ((base + lo as f64 * rate).floor() as i64)
                            .saturating_sub(halo)
                            .max(0);
                        let child_hi = ((base + hi as f64 * rate).ceil() as i64)
                            .saturating_add(halo + 2)
                            .max(child_lo);
                        if let Some(si) = compile_seq(
                            project,
                            nested,
                            lookup,
                            child_lo,
                            child_hi,
                            plans,
                            visiting,
                            depth + 1,
                        )? {
                            plan.src = ClipSrc::Nested {
                                seq: si,
                                base: origin.to_f64() * (AUDIO_RATE as f64),
                                step: speed.to_f64(),
                            };
                        }
                    }
                    _ => {}
                }
                if !matches!(plan.src, ClipSrc::Silent) {
                    for fx_id in &clip.effect_order {
                        if let Some(fx) = clip.effects.get(fx_id) {
                            if fx.enabled && fx.effect_type == "audio.gain" {
                                if let Some(raw) = fx.params.get("db") {
                                    if let Ok(pv) = parse_param_value(raw) {
                                        plan.gains.push(pv);
                                    }
                                }
                            }
                        }
                    }
                    let lo = (start_sample - start).max(0);
                    let hi = (end_sample - start).min(clip.length).max(lo);
                    plan.lut_base = lo;
                    plan.lut.reserve((hi - lo).max(0) as usize);
                    for local in lo..hi {
                        plan.lut.push(
                            direct_gain(&plan.gains, local)
                                * fade_gain(plan.fade_head, plan.fade_tail, clip.length, local),
                        );
                    }
                }
            }
            id_to_idx.insert(clip_id.as_str(), clips.len());
            clips.push(plan);
        }
        let mut transitions = Vec::new();
        for trn in seq.transitions.values().filter(|t| {
            t.kind == TransitionKind::EqualPower
                && seq
                    .clips
                    .get(&t.left)
                    .is_some_and(|c| &c.track_id == track_id)
        }) {
            if let (Some(&li), Some(&ri)) = (
                id_to_idx.get(trn.left.as_str()),
                id_to_idx.get(trn.right.as_str()),
            ) {
                let cut = seq.clips[&trn.left].start + seq.clips[&trn.left].length;
                let t_start = cut - trn.before;
                let t_end = cut + trn.after;
                if t_end > t_start {
                    transitions.push(TransPlan {
                        t_start,
                        t_end,
                        span: (trn.before + trn.after) as f64,
                        left: li,
                        right: ri,
                    });
                }
            }
        }
        transitions.sort_by_key(|tr| tr.t_start);
        tracks.push(TrackPlan {
            gain,
            pan_mono: track_pan_gains(true, mix.pan),
            pan_stereo: track_pan_gains(false, mix.pan),
            route: routes
                .get(track_id)
                .copied()
                .unwrap_or(routing::IDENTITY_MATRIX),
            clips,
            transitions,
        });
    }
    visiting.pop();
    plans.push(SeqPlan { tracks });
    Ok(Some(plans.len() - 1))
}

/// V4 retime gate: constant asset and nested clip speeds in [`MIN_SPEED`]`..=`[`MAX_SPEED`]
/// render through the deterministic pitch-preserving stretcher. Anything
/// else that changes source mapping (enabled
/// `core.timewarp` rate ramps, out-of-range or unparseable factors) stays
/// rejected — the mixer has no qualified variable-rate renderer for those.
pub fn check_audio_speed(project: &Project, sequence_id: &str) -> OvpResult<()> {
    let mut pending = vec![sequence_id.to_owned()];
    let mut visited = std::collections::HashSet::new();
    while let Some(id) = pending.pop() {
        if !visited.insert(id.clone()) {
            continue;
        }
        let seq = project
            .sequences
            .get(&id)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, &id))?;
        for (cid, clip) in &seq.clips {
            if !clip.enabled
                || !seq
                    .tracks
                    .get(&clip.track_id)
                    .is_some_and(|t| t.kind == TrackKind::Audio && t.enabled)
            {
                continue;
            }
            if clip
                .effects
                .values()
                .any(|fx| fx.enabled && fx.effect_type == "core.timewarp")
            {
                return Err(OvpError::new(ErrorCode::UnsupportedFeature,
                    format!("Variable-rate audio timewarp is unavailable. Remove the timewarp effect or mute the sound track for '{}'.", clip.name))
                    .with_path(format!("/sequences/{id}/clips/{cid}/speed")));
            }
            let unity = clip.speed.n == clip.speed.d;
            if !unity {
                let supported = match &clip.source {
                    ClipSource::Asset { .. } | ClipSource::Sequence { .. } => {
                        Rational::from_wire_positive(clip.speed)
                            .map(|r| stretch::supported_speed(r.to_f64()))
                            .unwrap_or(false)
                    }
                    _ => false,
                };
                if !supported {
                    return Err(OvpError::new(ErrorCode::UnsupportedFeature,
                        format!("Retimed audio is unavailable. Reset the speed or mute the sound track for '{}'.", clip.name))
                        .with_path(format!("/sequences/{id}/clips/{cid}/speed")));
                }
            }
            if let ClipSource::Sequence { sequence_id } = &clip.source {
                pending.push(sequence_id.clone());
            }
        }
    }
    Ok(())
}

/// Precompute snapped analysis centers for every retimed asset clip in all
/// compiled plans (including nested ones). Snaps are pure functions of the
/// absolute clip-local grain index and source content, so any chunk covering
/// the same grains computes identical centers. The planned range covers the
/// decoded interval plus transition handles that may read past clip ends;
/// grains outside the planned range fall back to the nominal center.
fn plan_stretch(plans: &mut [SeqPlan], bufs: &[Src]) {
    for pi in 0..plans.len() {
        // Children are compiled first. Flatten only the required input window
        // so a retimed parent preserves the pitch of the complete child mix.
        let (prior, remaining) = plans.split_at_mut(pi);
        for track in &mut remaining[0].tracks {
            let mut ranges: Vec<Option<(i64, i64)>> = vec![None; track.clips.len()];
            for (i, clip) in track.clips.iter().enumerate() {
                if !clip.lut.is_empty() {
                    ranges[i] = Some((clip.lut_base, clip.lut_base + clip.lut.len() as i64));
                }
            }
            for trn in &track.transitions {
                for &idx in &[trn.left, trn.right] {
                    let clip = &track.clips[idx];
                    let lo = trn.t_start - clip.start;
                    let hi = trn.t_end - clip.start;
                    ranges[idx] = Some(match ranges[idx] {
                        Some((a, b)) => (a.min(lo), b.max(hi)),
                        None => (lo, hi),
                    });
                }
            }
            for (i, range) in ranges.into_iter().enumerate() {
                let Some((lo, hi)) = range else { continue };
                let source = &mut track.clips[i].src;
                let (base, step) = match source {
                    ClipSrc::Asset { base, step, .. } | ClipSrc::Nested { base, step, .. } => {
                        (*base, *step)
                    }
                    _ => continue,
                };
                if step == 1.0 || !stretch::supported_speed(step) {
                    continue;
                }
                let child = if let ClipSrc::Nested { seq, .. } = source {
                    let halo = halo_for_speed(step);
                    let start = ((base + lo as f64 * step).floor() as i64 - halo).max(0);
                    let end = ((base + hi as f64 * step).ceil() as i64 + halo + 2).max(start);
                    let mut buffer = AudioBuffer48k::silence((end - start) as usize);
                    for (j, pos) in (start..end).enumerate() {
                        (buffer.left[j], buffer.right[j]) =
                            seq_stereo(&prior[*seq], prior, bufs, pos, 0);
                    }
                    Some(WindowedSource {
                        buffer,
                        base_sample: start,
                    })
                } else {
                    None
                };
                let s = match (&child, &*source) {
                    (Some(window), _) => Src {
                        buf: &window.buffer,
                        base: window.base_sample,
                        segments: &[],
                    },
                    (_, ClipSrc::Asset { buf, .. }) => bufs[*buf],
                    _ => continue,
                };
                let Some((k0, k1)) = stretch::grain_range_for_locals(lo, hi) else {
                    continue;
                };
                let k0 = k0.div_euclid(stretch::RESET_HOPS) * stretch::RESET_HOPS;
                let mut snaps = Vec::with_capacity((k1 - k0 + 1) as usize);
                for k in k0..=k1 {
                    let nominal = stretch::nominal_center(base, step, k);
                    let center = if k % stretch::RESET_HOPS == 0 {
                        nominal
                    } else {
                        stretch::align(nominal, snaps[snaps.len() - 1], |p| {
                            fetch_nearest(&s, p as f64)
                        })
                    };
                    snaps.push(center);
                }
                let aligned = stretch::StretchPlan { k0, snaps };
                if let Some(window) = child {
                    *source = ClipSrc::Rendered {
                        window,
                        base,
                        step,
                        stretch: aligned,
                    };
                } else if let ClipSrc::Asset { stretch, .. } = source {
                    *stretch = Some(aligned);
                }
            }
        }
    }
}

fn mix_inner(
    project: &Project,
    sequence_id: &str,
    start_sample: i64,
    end_sample: i64,
    lookup: &HashMap<(&str, &str), usize>,
    bufs: &[Src],
) -> OvpResult<(AudioBuffer48k, MixReport)> {
    if start_sample < 0 || end_sample < start_sample {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "invalid audio mix interval",
        ));
    }
    if !project.sequences.contains_key(sequence_id) {
        return Err(OvpError::new(
            ErrorCode::NotFound,
            format!("sequence {sequence_id} not found"),
        ));
    }
    check_audio_speed(project, sequence_id)?;
    let mut plans = Vec::new();
    let mut visiting = Vec::new();
    let root = compile_seq(
        project,
        sequence_id,
        lookup,
        start_sample,
        end_sample,
        &mut plans,
        &mut visiting,
        0,
    )?
    .ok_or_else(|| {
        OvpError::new(
            ErrorCode::NotFound,
            format!("sequence {sequence_id} not found"),
        )
    })?;
    plan_stretch(&mut plans, bufs);
    let count = (end_sample - start_sample) as usize;
    let mut out = AudioBuffer48k::silence(count);
    let seq = &plans[root];
    for track in &seq.tracks {
        for i in 0..count {
            let pos = start_sample + (i as i64);
            let (l, r) = track_sample(track, &plans, bufs, pos, 0);
            out.left[i] += track.route[0][0] * l + track.route[0][1] * r;
            out.right[i] += track.route[1][0] * l + track.route[1][1] * r;
        }
    }

    let mut peak = 0.0f32;
    let mut clipped = 0u64;
    for i in 0..count {
        let m = out.left[i].abs().max(out.right[i].abs());
        if m > peak {
            peak = m;
        }
        if m > 1.0 {
            clipped += 1;
        }
    }
    Ok((
        out,
        MixReport {
            start_sample,
            end_sample,
            peak_linear: peak,
            clipped_samples: clipped,
        },
    ))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MixReport {
    pub start_sample: i64,
    pub end_sample: i64,
    pub peak_linear: f32,
    pub clipped_samples: u64,
}

/// Mix an exact half-open sample interval `[start_sample, end_sample)` of `sequence_id`
/// using OVP v4 rules (48 kHz planar f32, clip gain curves, linear fades, equalPower crossfades, track gain & pan).
/// Decoded buffer sample 0 is container `startOffset` for streams that carry one (V4 §4.1).
pub fn mix_sequence_interval(
    project: &Project,
    sequence_id: &str,
    start_sample: i64,
    end_sample: i64,
    sources: &BTreeMap<(String, String), AudioBuffer48k>,
) -> OvpResult<(AudioBuffer48k, MixReport)> {
    let mut lookup: HashMap<(&str, &str), usize> = HashMap::new();
    let mut bufs: Vec<Src> = Vec::new();
    for ((asset_id, stream_id), buf) in sources.iter() {
        lookup.insert((asset_id.as_str(), stream_id.as_str()), bufs.len());
        bufs.push(Src {
            buf,
            base: 0,
            segments: &[],
        });
    }
    mix_inner(
        project,
        sequence_id,
        start_sample,
        end_sample,
        &lookup,
        &bufs,
    )
}

/// Mix like [`mix_sequence_interval`], but each source is a pre-decoded
/// window whose first sample is source sample `base_sample`. Lets long
/// asset-backed intervals decode only the needed window.
pub fn mix_sequence_interval_windowed(
    project: &Project,
    sequence_id: &str,
    start_sample: i64,
    end_sample: i64,
    sources: &BTreeMap<(String, String), Vec<WindowedSource>>,
) -> OvpResult<(AudioBuffer48k, MixReport)> {
    let mut lookup: HashMap<(&str, &str), usize> = HashMap::new();
    let mut bufs: Vec<Src> = Vec::new();
    for ((asset_id, stream_id), windows) in sources.iter() {
        let Some(win) = windows.first() else {
            continue;
        };
        lookup.insert((asset_id.as_str(), stream_id.as_str()), bufs.len());
        bufs.push(Src {
            buf: &win.buffer,
            base: win.base_sample,
            segments: windows,
        });
    }
    mix_inner(
        project,
        sequence_id,
        start_sample,
        end_sample,
        &lookup,
        &bufs,
    )
}

// ---- BS.1770-4 K-weighting + RMS silence analyzer (`audio_summary`) ----

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioSpan {
    pub start_sample: i64,
    pub end_sample: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioAnalysis {
    pub start_sample: i64,
    pub end_sample: i64,
    pub analysis_version: String,
    pub integrated_lufs: Option<f64>,
    pub true_peak_dbtp: Option<f64>,
    pub silence: Vec<AudioSpan>,
    pub speech: Vec<AudioSpan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_reason: Option<String>,
}

struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn new(b0: f64, b1: f64, b2: f64, a1: f64, a2: f64) -> Self {
        Self {
            b0,
            b1,
            b2,
            a1,
            a2,
            z1: 0.0,
            z2: 0.0,
        }
    }
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// Streaming BS.1770-4 analyzer: same math as [`analyze_audio`] over arbitrary chunks.
/// Windows stay aligned to the first pushed sample; spans use absolute sample positions.
pub struct AudioAnalyzer {
    start_sample: i64,
    total: usize,
    s1_l: Biquad,
    s2_l: Biquad,
    s1_r: Biquad,
    s2_r: Biquad,
    true_peak: f64,
    hist: [(f64, f64); 12],
    kw_tail: Vec<(f64, f64)>,
    next_block_start: usize,
    block_powers: Vec<f64>,
    sil_sq: f64,
    sil_n: usize,
    win_start: usize,
    in_silence: bool,
    sil_start: i64,
    silence: Vec<AudioSpan>,
}

const ANALYZER_BLOCK: usize = 19_200;
const ANALYZER_STEP: usize = 4_800;
const ANALYZER_WIN: usize = 960;
const ANALYZER_MIN_SILENCE: i64 = 12_000;

// ITU-R BS.1770-5 Annex 2, four 12-tap phases at 48 kHz, Q13.
// The second half is the time reversal of the first two phases.
const PEAK_PHASES: [[i16; 12]; 4] = [
    [
        14, 90, -161, 272, -487, 1125, 7964, -838, 390, -218, 122, -68,
    ],
    [
        -239, 240, -424, 730, -1364, 3810, 6388, -1641, 832, -477, 271, -155,
    ],
    [
        -155, 271, -477, 832, -1641, 6388, 3810, -1364, 730, -424, 240, -239,
    ],
    [
        -68, 122, -218, 390, -838, 7964, 1125, -487, 272, -161, 90, 14,
    ],
];

impl AudioAnalyzer {
    fn observe_peak(&mut self, l: f64, r: f64) {
        self.hist.rotate_left(1);
        self.hist[11] = (l, r);
        for phase in &PEAK_PHASES {
            let (mut a, mut b) = (0., 0.);
            for (&tap, &(x, y)) in phase.iter().zip(&self.hist) {
                a += x * f64::from(tap);
                b += y * f64::from(tap);
            }
            self.true_peak = self.true_peak.max(a.abs().max(b.abs()) / 8192.);
        }
    }
}

#[inline]
fn block_mean_power(samples: &[(f64, f64)]) -> f64 {
    let mut sum_l = 0.0f64;
    let mut sum_r = 0.0f64;
    for &(l, r) in samples {
        sum_l += l * l;
        sum_r += r * r;
    }
    (sum_l + sum_r) / (samples.len() as f64)
}

fn gated_integrated(block_powers: Vec<f64>) -> Option<f64> {
    if block_powers.is_empty() {
        return None;
    }
    let mean_abs = block_powers.iter().sum::<f64>() / (block_powers.len() as f64);
    let rel_thresh = -0.691 + 10.0 * mean_abs.max(1e-20).log10() - 10.0;
    let gated: Vec<f64> = block_powers
        .into_iter()
        .filter(|&z| (-0.691 + 10.0 * z.max(1e-20).log10()) >= rel_thresh)
        .collect();
    if gated.is_empty() {
        None
    } else {
        let m = gated.iter().sum::<f64>() / (gated.len() as f64);
        Some(-0.691 + 10.0 * m.max(1e-20).log10())
    }
}

impl AudioAnalyzer {
    pub fn new(start_sample: i64) -> Self {
        Self {
            start_sample,
            total: 0,
            s1_l: Biquad::new(
                1.53512485958697,
                -2.69169618940638,
                1.19839281085285,
                -1.69065929318241,
                0.73248077421585,
            ),
            s2_l: Biquad::new(1.0, -2.0, 1.0, -1.99004745483398, 0.99007225036621),
            s1_r: Biquad::new(
                1.53512485958697,
                -2.69169618940638,
                1.19839281085285,
                -1.69065929318241,
                0.73248077421585,
            ),
            s2_r: Biquad::new(1.0, -2.0, 1.0, -1.99004745483398, 0.99007225036621),
            true_peak: 0.0,
            hist: [(0.0, 0.0); 12],
            kw_tail: Vec::new(),
            next_block_start: 0,
            block_powers: Vec::new(),
            sil_sq: 0.0,
            sil_n: 0,
            win_start: 0,
            in_silence: false,
            sil_start: 0,
            silence: Vec::new(),
        }
    }

    pub fn push(&mut self, buf: &AudioBuffer48k) {
        for i in 0..buf.len() {
            let l = buf.left[i] as f64;
            let r = buf.right[i] as f64;
            let kl = self.s2_l.process(self.s1_l.process(l));
            let kr = self.s2_r.process(self.s1_r.process(r));
            self.kw_tail.push((kl, kr));
            self.total += 1;
            while self.total - self.next_block_start >= ANALYZER_BLOCK {
                let z = block_mean_power(&self.kw_tail[..ANALYZER_BLOCK]);
                let lufs = -0.691 + 10.0 * z.max(1e-20).log10();
                if lufs > -70.0 {
                    self.block_powers.push(z);
                }
                self.kw_tail.drain(..ANALYZER_STEP.min(self.kw_tail.len()));
                self.next_block_start += ANALYZER_STEP;
            }
            self.true_peak = self.true_peak.max(l.abs()).max(r.abs());
            self.observe_peak(l, r);
            self.sil_sq += 0.5 * (l * l + r * r);
            self.sil_n += 1;
            if self.sil_n == ANALYZER_WIN {
                self.observe_window(ANALYZER_WIN, self.win_start);
                self.sil_sq = 0.0;
                self.sil_n = 0;
                self.win_start += ANALYZER_WIN;
            }
        }
    }

    fn observe_window(&mut self, len: usize, window_start: usize) {
        let rms = (self.sil_sq / (len as f64)).sqrt();
        let dbfs = if rms > 1e-12 {
            20.0 * rms.log10()
        } else {
            -144.0
        };
        if !self.in_silence && dbfs < -45.0 {
            self.in_silence = true;
            self.sil_start = self.start_sample + window_start as i64;
        } else if self.in_silence && dbfs > -42.0 {
            let sil_end = self.start_sample + window_start as i64;
            if sil_end - self.sil_start >= ANALYZER_MIN_SILENCE {
                self.silence.push(AudioSpan {
                    start_sample: self.sil_start,
                    end_sample: sil_end,
                    confidence: None,
                });
            }
            self.in_silence = false;
        }
    }

    pub fn finish(mut self) -> AudioAnalysis {
        for _ in 0..11 {
            self.observe_peak(0., 0.);
        }
        let end_sample = self.start_sample + self.total as i64;
        if self.total == 0 {
            return AudioAnalysis {
                start_sample: self.start_sample,
                end_sample,
                analysis_version: "ovp-bs1770-4/1.0".into(),
                integrated_lufs: None,
                true_peak_dbtp: None,
                silence: Vec::new(),
                speech: Vec::new(),
                missing_reason: Some("empty interval".into()),
            };
        }
        if self.total < ANALYZER_BLOCK {
            let z = block_mean_power(&self.kw_tail);
            let lufs = -0.691 + 10.0 * z.max(1e-20).log10();
            if lufs > -70.0 {
                self.block_powers.push(z);
            }
        }
        if self.sil_n > 0 {
            let (len, start) = (self.sil_n, self.win_start);
            self.observe_window(len, start);
        }
        if self.in_silence && end_sample - self.sil_start >= ANALYZER_MIN_SILENCE {
            self.silence.push(AudioSpan {
                start_sample: self.sil_start,
                end_sample,
                confidence: None,
            });
        }
        let integrated_lufs = gated_integrated(self.block_powers);
        let true_peak_dbtp = if self.true_peak > 1e-12 {
            Some(20.0 * self.true_peak.log10())
        } else {
            Some(-144.0)
        };
        // Speech alignment is explicitly a separate model result per V4 §6.1 ("Never infer speech from a peak").
        AudioAnalysis {
            start_sample: self.start_sample,
            end_sample,
            analysis_version: "ovp-bs1770-4/1.0".into(),
            integrated_lufs,
            true_peak_dbtp,
            silence: self.silence,
            speech: Vec::new(),
            missing_reason: None,
        }
    }
}

/// Measure BS.1770-4 K-weighted loudness (LUFS), 4× interpolated true peak (dBTP),
/// and RMS silence intervals (20 ms window, -45 dBFS entry, 250 ms min, 3 dB exit hysteresis per V4 §6.2).
pub fn analyze_audio(buf: &AudioBuffer48k, start_sample: i64) -> AudioAnalysis {
    let mut analyzer = AudioAnalyzer::new(start_sample);
    analyzer.push(buf);
    analyzer.finish()
}

/// Write exact 48 kHz 32-bit IEEE float stereo WAV (for mastering & Audacity handoff).
pub fn write_wav_f32(path: impl AsRef<Path>, buf: &AudioBuffer48k) -> OvpResult<()> {
    write_wav_chunks(path, buf.len(), std::iter::once(Ok(buf)))
}

/// Stream a known number of stereo frames without retaining the complete mix.
pub fn write_wav_chunks<B: std::borrow::Borrow<AudioBuffer48k>>(
    path: impl AsRef<Path>,
    frames: usize,
    chunks: impl IntoIterator<Item = OvpResult<B>>,
) -> OvpResult<()> {
    let f = File::create(path).map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
    let mut w = BufWriter::new(f);
    let num_channels: u16 = 2;
    let bits_per_sample: u16 = 32;
    let byte_rate: u32 = (AUDIO_RATE as u32) * (num_channels as u32) * 4;
    let block_align: u16 = num_channels * 4;
    let data_bytes = (frames as u64).saturating_mul(8);
    if data_bytes > (u32::MAX as u64 - 64) {
        return Err(OvpError::new(
            ErrorCode::NumberRange,
            "WAV exceeds 4 GiB RIFF limit; use streaming muxer",
        ));
    }
    let data_size = data_bytes as u32;
    let riff_size = 36u32 + data_size;

    let mut write_err = |e: std::io::Error| OvpError::new(ErrorCode::IoFailure, e.to_string());
    w.write_all(b"RIFF").map_err(&mut write_err)?;
    w.write_all(&riff_size.to_le_bytes())
        .map_err(&mut write_err)?;
    w.write_all(b"WAVE").map_err(&mut write_err)?;
    w.write_all(b"fmt ").map_err(&mut write_err)?;
    w.write_all(&16u32.to_le_bytes()).map_err(&mut write_err)?;
    w.write_all(&3u16.to_le_bytes()).map_err(&mut write_err)?; // IEEE float = 3
    w.write_all(&num_channels.to_le_bytes())
        .map_err(&mut write_err)?;
    w.write_all(&(AUDIO_RATE as u32).to_le_bytes())
        .map_err(&mut write_err)?;
    w.write_all(&byte_rate.to_le_bytes())
        .map_err(&mut write_err)?;
    w.write_all(&block_align.to_le_bytes())
        .map_err(&mut write_err)?;
    w.write_all(&bits_per_sample.to_le_bytes())
        .map_err(&mut write_err)?;
    w.write_all(b"data").map_err(&mut write_err)?;
    w.write_all(&data_size.to_le_bytes())
        .map_err(&mut write_err)?;
    let mut remaining = frames;
    for chunk in chunks {
        let chunk = chunk?;
        let buf = chunk.borrow();
        if buf.left.len() != buf.right.len() || buf.len() > remaining {
            return Err(OvpError::new(ErrorCode::InvalidInput, "invalid WAV chunk"));
        }
        remaining -= buf.len();
        for i in 0..buf.len() {
            w.write_all(&buf.left[i].to_le_bytes())
                .map_err(&mut write_err)?;
            w.write_all(&buf.right[i].to_le_bytes())
                .map_err(&mut write_err)?;
        }
    }
    if remaining != 0 {
        return Err(OvpError::new(ErrorCode::InvalidInput, "short WAV mix"));
    }
    w.flush().map_err(&mut write_err)?;
    Ok(())
}

/// Generate multiresolution waveform peak + RMS tiles for the desktop timeline UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveformTile {
    pub samples_per_bin: usize,
    pub peaks: Vec<f32>,
    pub rms: Vec<f32>,
}

pub fn build_waveform_tile(buf: &AudioBuffer48k, bins: usize) -> WaveformTile {
    let bins = bins.max(1);
    let spb = (buf.len() / bins).max(1);
    let mut peaks = Vec::with_capacity(bins);
    let mut rms = Vec::with_capacity(bins);
    for b in 0..bins {
        let lo = b * spb;
        if lo >= buf.len() {
            break;
        }
        let hi = (lo + spb).min(buf.len());
        let mut pk = 0.0f32;
        let mut sq = 0.0f64;
        for i in lo..hi {
            let m = buf.left[i].abs().max(buf.right[i].abs());
            if m > pk {
                pk = m;
            }
            let l = buf.left[i] as f64;
            let r = buf.right[i] as f64;
            sq += 0.5 * (l * l + r * r);
        }
        peaks.push(pk.min(1.0));
        rms.push((sq / ((hi - lo) as f64)).sqrt().min(1.0) as f32);
    }
    WaveformTile {
        samples_per_bin: spb,
        peaks,
        rms,
    }
}

/// Real-time lock-free CPAL audio output + master playback clock.
/// Zero allocations, zero locks, zero file I/O inside the device callback.
pub struct AudioPlaybackClock {
    played_samples: Arc<AtomicI64>,
    underruns: Arc<AtomicU64>,
    playing: Arc<AtomicBool>,
    producer: ringbuf::HeapProd<[f32; 2]>,
    _stream: Option<cpal::Stream>,
    sample_rate: u32,
}

// Phase is integer, so the project clock remains in exact 48 kHz units
// independently of the output rate and device callback buffer length.
fn build_output<T: cpal::SizedSample + cpal::FromSample<f32>>(
    device: &cpal::Device,
    cfg: &cpal::StreamConfig,
    mut queue: ringbuf::HeapCons<[f32; 2]>,
    played: Arc<AtomicI64>,
    playing: Arc<AtomicBool>,
    underruns: Arc<AtomicU64>,
) -> Result<cpal::Stream, cpal::BuildStreamError> {
    let channels = cfg.channels as usize;
    let rate = u64::from(cfg.sample_rate.0);
    let mut phase = 0u64;
    let mut current = None;
    let mut next = None;
    device.build_output_stream(
        cfg,
        move |data: &mut [T], _| {
            data.fill(T::from_sample(0.0));
            if !playing.load(Ordering::Relaxed) {
                return;
            }
            let mut consumed = 0;
            for dest in data.chunks_exact_mut(channels) {
                if current.is_none() {
                    current = queue.try_pop();
                }
                let Some(pair) = current else {
                    underruns.fetch_add(1, Ordering::Relaxed);
                    continue;
                };
                if next.is_none() {
                    next = queue.try_pop();
                }
                let other = next.unwrap_or(pair);
                let t = phase as f32 / rate as f32;
                let l = pair[0] + (other[0] - pair[0]) * t;
                let r = pair[1] + (other[1] - pair[1]) * t;
                dest[0] = T::from_sample(if channels == 1 { (l + r) * 0.5 } else { l });
                if channels > 1 {
                    dest[1] = T::from_sample(r);
                }
                phase += AUDIO_RATE as u64;
                while phase >= rate {
                    phase -= rate;
                    if current.is_some() {
                        consumed += 1;
                    }
                    current = next.take().or_else(|| queue.try_pop());
                }
            }
            played.fetch_add(consumed, Ordering::Relaxed);
        },
        |e| eprintln!("Audio device error: {e}"),
        None,
    )
}

impl AudioPlaybackClock {
    pub fn open_default_device() -> OvpResult<Self> {
        let rb = HeapRb::<[f32; 2]>::new(AUDIO_RATE as usize * 2);
        let (producer, consumer) = rb.split();
        let played = Arc::new(AtomicI64::new(0));
        let underruns = Arc::new(AtomicU64::new(0));
        let playing = Arc::new(AtomicBool::new(false));

        let host = cpal::default_host();
        let device = host.default_output_device();
        let mut active_rate = AUDIO_RATE as u32;
        let stream = device.and_then(|dev| {
            let supported = dev
                .default_output_config()
                .map_err(|err| eprintln!("Audio device: {err}"))
                .ok()?;
            let cfg = supported.config();
            if cfg.channels == 0 || cfg.sample_rate.0 == 0 {
                return None;
            }
            macro_rules! output {
                ($sample:ty) => {
                    build_output::<$sample>(
                        &dev,
                        &cfg,
                        consumer,
                        played.clone(),
                        playing.clone(),
                        underruns.clone(),
                    )
                };
            }
            let stream = match supported.sample_format() {
                cpal::SampleFormat::F32 => output!(f32),
                cpal::SampleFormat::F64 => output!(f64),
                cpal::SampleFormat::I8 => output!(i8),
                cpal::SampleFormat::I16 => output!(i16),
                cpal::SampleFormat::I32 => output!(i32),
                cpal::SampleFormat::I64 => output!(i64),
                cpal::SampleFormat::U8 => output!(u8),
                cpal::SampleFormat::U16 => output!(u16),
                cpal::SampleFormat::U32 => output!(u32),
                cpal::SampleFormat::U64 => output!(u64),
                other => {
                    eprintln!("Unsupported audio format {other:?}");
                    return None;
                }
            }
            .map_err(|e| eprintln!("Cannot open audio output: {e}"))
            .ok()?;
            stream
                .play()
                .map_err(|e| eprintln!("Cannot start audio output: {e}"))
                .ok()?;
            active_rate = cfg.sample_rate.0;
            Some(stream)
        });

        Ok(Self {
            played_samples: played,
            underruns,
            playing,
            producer,
            _stream: stream,
            sample_rate: active_rate,
        })
    }

    pub fn seek_samples(&self, sample_pos: i64) {
        self.played_samples.store(sample_pos, Ordering::SeqCst);
    }

    pub fn set_playing(&self, on: bool) {
        self.playing.store(on, Ordering::SeqCst);
    }

    pub fn position_samples(&self) -> i64 {
        self.played_samples.load(Ordering::Relaxed)
    }

    pub fn underruns(&self) -> u64 {
        self.underruns.load(Ordering::Relaxed)
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn push_interleaved(&mut self, buf: &AudioBuffer48k) -> usize {
        let mut pushed = 0usize;
        for i in 0..buf.len() {
            if self.producer.try_push([buf.left[i], buf.right[i]]).is_err() {
                break;
            }
            pushed += 1;
        }
        pushed
    }

    pub fn has_hardware_stream(&self) -> bool {
        self._stream.is_some()
    }
}

/// Thread-safe (`Send + Sync`) handle for controlling `AudioPlaybackClock` from async Tauri/UI threads.
/// Owns the CoreAudio `cpal::Stream` on a dedicated control thread while all hot-path reads are lock-free atomics.
pub struct AudioClockController {
    played_samples: Arc<AtomicI64>,
    underruns: Arc<AtomicU64>,
    playing: Arc<AtomicBool>,
    sample_rate: u32,
    hardware_active: bool,
    tx: std::sync::mpsc::Sender<AudioCmd>,
}

enum AudioCmd {
    Push(AudioBuffer48k),
    Stop,
}

impl AudioClockController {
    pub fn spawn() -> OvpResult<Self> {
        let (tx, rx) = std::sync::mpsc::channel::<AudioCmd>();
        let (init_tx, init_rx) = std::sync::mpsc::channel::<
            OvpResult<(Arc<AtomicI64>, Arc<AtomicU64>, Arc<AtomicBool>, u32, bool)>,
        >();
        std::thread::Builder::new()
            .name("ovp-audio-clock".into())
            .spawn(move || match AudioPlaybackClock::open_default_device() {
                Ok(mut clk) => {
                    let _ = init_tx.send(Ok((
                        clk.played_samples.clone(),
                        clk.underruns.clone(),
                        clk.playing.clone(),
                        clk.sample_rate(),
                        clk.has_hardware_stream(),
                    )));
                    while let Ok(cmd) = rx.recv() {
                        match cmd {
                            AudioCmd::Push(buf) => {
                                let _ = clk.push_interleaved(&buf);
                            }
                            AudioCmd::Stop => break,
                        }
                    }
                }
                Err(e) => {
                    let _ = init_tx.send(Err(e));
                }
            })
            .map_err(|e| OvpError::new(ErrorCode::WorkerCrash, e.to_string()))?;
        let (played_samples, underruns, playing, sample_rate, hardware_active) =
            init_rx
                .recv()
                .map_err(|e| OvpError::new(ErrorCode::WorkerCrash, e.to_string()))??;
        Ok(Self {
            played_samples,
            underruns,
            playing,
            sample_rate,
            hardware_active,
            tx,
        })
    }

    pub fn seek_samples(&self, sample_pos: i64) {
        self.played_samples.store(sample_pos, Ordering::SeqCst);
    }

    pub fn set_playing(&self, on: bool) {
        self.playing.store(on, Ordering::SeqCst);
    }

    pub fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Relaxed)
    }

    pub fn position_samples(&self) -> i64 {
        self.played_samples.load(Ordering::Relaxed)
    }

    pub fn underruns(&self) -> u64 {
        self.underruns.load(Ordering::Relaxed)
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn hardware_active(&self) -> bool {
        self.hardware_active
    }

    pub fn push_buffer(&self, buf: AudioBuffer48k) {
        let _ = self.tx.send(AudioCmd::Push(buf));
    }
}

impl Drop for AudioClockController {
    fn drop(&mut self) {
        let _ = self.tx.send(AudioCmd::Stop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ovp_format::*;
    use ovp_time::{frame_sample, WireRational};
    use tempfile::TempDir;

    #[test]
    fn exact_48k_mix_pan_fade_equal_power_and_bs1770() {
        // Build a 1-second 1 kHz sine at -12 dBFS + 0.5 s silence for BS.1770 and silence test.
        let mut buf = AudioBuffer48k::silence(72_000);
        let amp = db_to_linear(-12.0);
        for i in 0..48_000 {
            let s =
                amp * (2.0 * std::f64::consts::PI * 1000.0 * (i as f64) / 48_000.0).sin() as f32;
            buf.left[i] = s;
            buf.right[i] = s;
        }
        let analysis = analyze_audio(&buf, 0);
        // -12 dBFS sine stereo K-weighted should read near -12 LUFS (±1.5 dB) and peak near -12 dBTP.
        let lufs = analysis.integrated_lufs.unwrap();
        assert!((-14.0..=-10.0).contains(&lufs), "unexpected LUFS {lufs}");
        let peak = analysis.true_peak_dbtp.unwrap();
        assert!((-12.5..=-11.5).contains(&peak), "unexpected dBTP {peak}");
        // Trailing 0.5s (24,000 samples >= 12,000 min) must be detected as silence!
        assert_eq!(analysis.silence.len(), 1);
        assert!(analysis.silence[0].end_sample == 72_000);

        // Verify mono equal-power pan law (center = sqrt(0.5), full right = (0, 1))
        let (cl, cr) = track_pan_gains(true, 0.0);
        assert!((cl - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);
        assert!((cr - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);
        let (rl, rr) = track_pan_gains(false, 1.0);
        assert!(rl.abs() < 1e-6 && (rr - 1.0).abs() < 1e-6);

        // Verify exact B(96) = 192,192 sample bounce + WAV write
        let fps = Rational::new(24000, 1001).unwrap();
        let samples_96 = frame_sample(96, fps).unwrap();
        assert_eq!(samples_96, 192_192);
        let tmp = TempDir::new().unwrap();
        let wav = tmp.path().join("test.wav");
        write_wav_f32(&wav, &buf).unwrap();
        assert_eq!(
            std::fs::metadata(&wav).unwrap().len(),
            44 + (buf.len() as u64) * 8
        );

        // Build mini project and mix with equalPower audio transition
        let p = Project {
            format: "ovp".into(),
            schema_version: SCHEMA_VERSION.into(),
            project_id: "a".into(),
            revision: 0,
            name: "Audio test".into(),
            blend_space: BlendSpace::Linear,
            audio_rate: 48_000,
            color: ColorConfig::Sdr {
                working: "linear-rec709".into(),
                view: SdrView::Rec709Bt1886,
            },
            main_sequence_id: "main".into(),
            assets: BTreeMap::from([(
                "tone".into(),
                Asset {
                    name: "Tone".into(),
                    uri: "tone.wav".into(),
                    sha256: "a".repeat(64),
                    streams: BTreeMap::from([(
                        "s".into(),
                        Stream::Audio {
                            index: 0,
                            time_base: WireRational::from_reduced(1, 48_000),
                            duration: WireRational::from_reduced(3, 2),
                            sample_rate: 48_000,
                            channels: 2,
                            layout: "stereo".into(),
                            start_offset: None,
                            sample_count: Some(72_000),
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
            )]),
            sequences: BTreeMap::from([(
                "main".into(),
                Sequence {
                    name: "Main".into(),
                    fps: WireRational::from_reduced(24, 1),
                    width: 320,
                    height: 180,
                    track_order: vec!["a1".into()],
                    tracks: BTreeMap::from([(
                        "a1".into(),
                        Track {
                            name: "Voice".into(),
                            kind: TrackKind::Audio,
                            locked: false,
                            enabled: true,
                            mix: Some(TrackMix {
                                gain_db: 0.0,
                                pan: 0.0,
                            }),
                            extensions: None,
                        },
                    )]),
                    clips: BTreeMap::from([(
                        "c1".into(),
                        Clip {
                            name: "C1".into(),
                            track_id: "a1".into(),
                            source: ClipSource::Asset {
                                asset_id: "tone".into(),
                                stream_id: "s".into(),
                            },
                            start: 0,
                            length: 48_000,
                            source_in: WireRational::from_reduced(0, 1),
                            speed: WireRational::from_reduced(1, 1),
                            enabled: true,
                            effects: BTreeMap::new(),
                            effect_order: vec![],
                            link_group: None,
                            extensions: None,
                            fades: Some(ClipFades {
                                head: Some(100),
                                tail: Some(100),
                            }),
                        },
                    )]),
                    markers: BTreeMap::new(),
                    transitions: BTreeMap::new(),
                    extensions: None,
                },
            )]),
            styles: BTreeMap::new(),
            required_features: vec![],
            extensions: None,
        };
        let sources = BTreeMap::from([(("tone".into(), "s".into()), buf)]);
        let (mixed, rep) = mix_sequence_interval(&p, "main", 0, 48_000, &sources).unwrap();
        assert_eq!(mixed.len(), 48_000);
        assert_eq!(rep.clipped_samples, 0);
        assert!(
            mixed.left[0].abs() < 0.01,
            "head fade must attenuate sample 0"
        );
        assert!(rep.peak_linear > 0.24 && rep.peak_linear < 0.26);
    }

    fn audio_project(
        assets: Vec<(&str, &str, Option<WireRational>)>,
        sequences: BTreeMap<String, Sequence>,
        main: &str,
    ) -> Project {
        Project {
            format: "ovp".into(),
            schema_version: SCHEMA_VERSION.into(),
            project_id: "a".into(),
            revision: 0,
            name: "Audio test".into(),
            blend_space: BlendSpace::Linear,
            audio_rate: 48_000,
            color: ColorConfig::Sdr {
                working: "linear-rec709".into(),
                view: SdrView::Rec709Bt1886,
            },
            main_sequence_id: main.into(),
            assets: assets
                .into_iter()
                .map(|(id, stream, off)| {
                    (
                        id.to_string(),
                        Asset {
                            name: id.into(),
                            uri: format!("{id}.wav"),
                            sha256: "a".repeat(64),
                            streams: BTreeMap::from([(
                                stream.to_string(),
                                Stream::Audio {
                                    index: 0,
                                    time_base: WireRational::from_reduced(1, 48_000),
                                    duration: WireRational::from_reduced(3, 2),
                                    sample_rate: 48_000,
                                    channels: 2,
                                    layout: "stereo".into(),
                                    start_offset: off,
                                    sample_count: Some(72_000),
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
                    )
                })
                .collect(),
            sequences,
            styles: BTreeMap::new(),
            required_features: vec![],
            extensions: None,
        }
    }

    fn reduced(n: i64, d: i64) -> WireRational {
        fn gcd(mut a: i64, mut b: i64) -> i64 {
            while b != 0 {
                let t = a % b;
                a = b;
                b = t;
            }
            a.abs().max(1)
        }
        let g = gcd(n, d);
        WireRational::from_reduced(n / g, d / g)
    }

    fn audio_clip(
        track: &str,
        asset: &str,
        stream: &str,
        start: i64,
        length: i64,
        source_in: i64,
    ) -> Clip {
        Clip {
            name: "c".into(),
            track_id: track.into(),
            source: ClipSource::Asset {
                asset_id: asset.into(),
                stream_id: stream.into(),
            },
            start,
            length,
            source_in: reduced(source_in, 48_000),
            speed: WireRational::from_reduced(1, 1),
            enabled: true,
            effects: BTreeMap::new(),
            effect_order: vec![],
            link_group: None,
            extensions: None,
            fades: None,
        }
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

    #[test]
    fn delayed_audio_stream_start_offset_shifts_source() {
        // Ramp buffer: sample value equals its source index / 48_000.
        let mut buf = AudioBuffer48k::silence(48_000);
        for i in 0..48_000 {
            buf.left[i] = i as f32 / 48_000.0;
            buf.right[i] = i as f32 / 48_000.0;
        }
        // Stream starts 0.5 s late in the container: first decoded sample is container 0.5 s.
        let seq = Sequence {
            name: "Main".into(),
            fps: WireRational::from_reduced(24, 1),
            width: 320,
            height: 180,
            track_order: vec!["a1".into()],
            tracks: BTreeMap::from([("a1".into(), audio_track())]),
            clips: BTreeMap::from([("c1".into(), audio_clip("a1", "tone", "s", 0, 48_000, 0))]),
            markers: BTreeMap::new(),
            transitions: BTreeMap::new(),
            extensions: None,
        };
        let p = audio_project(
            vec![("tone", "s", Some(WireRational::from_reduced(1, 2)))],
            BTreeMap::from([("main".into(), seq)]),
            "main",
        );
        let sources = BTreeMap::from([(("tone".into(), "s".into()), buf)]);
        let (mixed, _) = mix_sequence_interval(&p, "main", 0, 48_000, &sources).unwrap();
        assert_eq!(mixed.len(), 48_000);
        // Container [0, 0.5 s) predates the stream: silence.
        for i in [0, 1, 12_000, 23_999] {
            assert_eq!(mixed.left[i], 0.0, "sample {i} must be silent");
            assert_eq!(mixed.right[i], 0.0, "sample {i} must be silent");
        }
        // From 0.5 s on, source sample `i - 24_000` is audible.
        for i in [24_000, 24_001, 36_000, 47_999] {
            let want = (i - 24_000) as f32 / 48_000.0;
            assert!(
                (mixed.left[i] - want).abs() < 1e-6,
                "sample {i}: got {}, want {want}",
                mixed.left[i]
            );
            assert!((mixed.right[i] - want).abs() < 1e-6, "sample {i}");
        }
    }

    fn speed_clip(
        track: &str,
        asset: &str,
        stream: &str,
        start: i64,
        length: i64,
        source_in: i64,
        n: i64,
        d: i64,
    ) -> Clip {
        let mut c = audio_clip(track, asset, stream, start, length, source_in);
        c.speed = reduced(n, d);
        c
    }

    fn tone_buffer(samples: usize, freq: f64, amp: f32, right_scale: f32) -> AudioBuffer48k {
        let mut buf = AudioBuffer48k::silence(samples);
        for i in 0..samples {
            let s = amp * (2.0 * std::f64::consts::PI * freq * (i as f64) / 48_000.0).sin() as f32;
            buf.left[i] = s;
            buf.right[i] = s * right_scale;
        }
        buf
    }

    fn positive_crossings(left: &[f32], lo: usize, hi: usize) -> usize {
        let mut n = 0;
        for i in lo.max(1)..hi.min(left.len()) {
            if left[i - 1] <= 0.0 && left[i] > 0.0 {
                n += 1;
            }
        }
        n
    }

    fn main_sequence_with(clips: BTreeMap<String, Clip>) -> Sequence {
        Sequence {
            name: "Main".into(),
            fps: WireRational::from_reduced(24, 1),
            width: 320,
            height: 180,
            track_order: vec!["a1".into()],
            tracks: BTreeMap::from([("a1".into(), audio_track())]),
            clips,
            markers: BTreeMap::new(),
            transitions: BTreeMap::new(),
            extensions: None,
        }
    }

    fn timewarp_effect() -> Effect {
        Effect {
            effect_type: "core.timewarp".into(),
            version: "1.0.0".into(),
            enabled: true,
            params: BTreeMap::new(),
            package_hash: None,
        }
    }

    #[test]
    fn supported_retime_mixes_unsupported_still_rejected() {
        // 2x asset retime now renders through the pitch-preserving stretcher.
        let buf = tone_buffer(100_000, 1000.0, 0.5, 1.0);
        let seq = main_sequence_with(BTreeMap::from([(
            "c1".into(),
            speed_clip("a1", "tone", "s", 0, 48_000, 0, 2, 1),
        )]));
        let p = audio_project(
            vec![("tone", "s", None)],
            BTreeMap::from([("main".into(), seq)]),
            "main",
        );
        let sources = BTreeMap::from([(("tone".into(), "s".into()), buf)]);
        check_audio_speed(&p, "main").unwrap();
        let (mixed, _) = mix_sequence_interval(&p, "main", 0, 48_000, &sources).unwrap();
        assert_eq!(mixed.len(), 48_000);

        // 8x is outside the qualified stretcher range: still rejected.
        let mut fast = p.clone();
        fast.sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("c1")
            .unwrap()
            .speed = reduced(8, 1);
        let err = mix_sequence_interval(&fast, "main", 0, 1, &sources).unwrap_err();
        assert_eq!(err.code, ErrorCode::UnsupportedFeature);
        assert!(check_audio_speed(&fast, "main").is_err());

        // A retimed nested mix uses the same pitch-preserving source map.
        let mut nested = p.clone();
        nested.sequences.insert(
            "sub".into(),
            main_sequence_with(BTreeMap::from([(
                "n1".into(),
                audio_clip("a1", "tone", "s", 0, 48_000, 0),
            )])),
        );
        nested.sequences.get_mut("main").unwrap().clips.clear();
        nested.sequences.get_mut("main").unwrap().clips.insert(
            "nest".into(),
            Clip {
                name: "n".into(),
                track_id: "a1".into(),
                source: ClipSource::Sequence {
                    sequence_id: "sub".into(),
                },
                start: 0,
                length: 48_000,
                source_in: WireRational::from_reduced(0, 1),
                speed: reduced(2, 1),
                enabled: true,
                effects: BTreeMap::new(),
                effect_order: vec![],
                link_group: None,
                extensions: None,
                fades: None,
            },
        );
        let (whole, _) = mix_sequence_interval(&nested, "main", 0, 20_000, &sources).unwrap();
        let (section, _) =
            mix_sequence_interval(&nested, "main", 10_000, 20_000, &sources).unwrap();
        assert_eq!(whole.left[10_000..], section.left);
        let cycles = positive_crossings(&whole.left, 2000, 18000);
        assert!((cycles as i64 - 333).abs() <= 6);

        // Enabled core.timewarp rate ramps are still rejected.
        let mut warp = p.clone();
        let clip = warp
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("c1")
            .unwrap();
        clip.speed = WireRational::from_reduced(1, 1);
        clip.effects.insert("tw".into(), timewarp_effect());
        clip.effect_order.push("tw".into());
        let err = mix_sequence_interval(&warp, "main", 0, 1, &sources).unwrap_err();
        assert_eq!(err.code, ErrorCode::UnsupportedFeature);

        // A muted track skips the gate entirely, even at 8x.
        fast.sequences
            .get_mut("main")
            .unwrap()
            .tracks
            .get_mut("a1")
            .unwrap()
            .enabled = false;
        check_audio_speed(&fast, "main").unwrap();
    }

    #[test]
    fn retimed_tone_preserves_pitch_count_and_stereo() {
        // 100 ksample 1 kHz source; R carries half of L.
        let buf = tone_buffer(100_000, 1000.0, 0.5, 0.5);
        for (n, d) in [(2, 1), (1, 2)] {
            let len = 48_000i64;
            let seq = main_sequence_with(BTreeMap::from([(
                "c1".into(),
                speed_clip("a1", "tone", "s", 0, len, 0, n, d),
            )]));
            let p = audio_project(
                vec![("tone", "s", None)],
                BTreeMap::from([("main".into(), seq)]),
                "main",
            );
            let sources = BTreeMap::from([(("tone".into(), "s".into()), buf.clone())]);
            let (mixed, _) = mix_sequence_interval(&p, "main", 0, len, &sources).unwrap();
            assert_eq!(
                mixed.len(),
                len as usize,
                "output count must equal clip length"
            );
            // 1 kHz over the interior span: naive resampling would give 2x/0.5x the cycles.
            let (lo, hi) = (2048usize, len as usize - 2048);
            let got = positive_crossings(&mixed.left, lo, hi);
            let want = 1000.0 * (hi - lo) as f64 / 48_000.0;
            assert!(
                (got as f64 - want).abs() <= 12.0,
                "speed {n}/{d}: {got} crossings, want ~{want:.0}"
            );
            // Stereo coherence: the same snap offset on both channels preserves L/R ratio.
            for i in (lo..hi).step_by(97) {
                assert!(
                    (mixed.right[i] - 0.5 * mixed.left[i]).abs() < 1e-5,
                    "speed {n}/{d} sample {i}: L={} R={}",
                    mixed.left[i],
                    mixed.right[i]
                );
            }
            let peak = mixed.left.iter().fold(0.0f32, |m, &v| m.max(v.abs()));
            assert!((0.3..0.7).contains(&peak), "speed {n}/{d}: peak {peak}");
        }
    }

    #[test]
    fn retimed_mapping_count_and_dc() {
        // Rising ramp: no zero crossings inside, so snaps stay nominal and the
        // linear source map must hold up to grain-scale bias (half a grain).
        let mut ramp = AudioBuffer48k::silence(200_000);
        for i in 0..200_000 {
            ramp.left[i] = i as f32 / 48_000.0;
            ramp.right[i] = ramp.left[i];
        }
        let len = 48_000i64;
        let seq = main_sequence_with(BTreeMap::from([(
            "c1".into(),
            speed_clip("a1", "tone", "s", 0, len, 0, 2, 1),
        )]));
        let p = audio_project(
            vec![("tone", "s", None)],
            BTreeMap::from([("main".into(), seq)]),
            "main",
        );
        let sources = BTreeMap::from([(("tone".into(), "s".into()), ramp)]);
        let (mixed, _) = mix_sequence_interval(&p, "main", 0, len, &sources).unwrap();
        assert_eq!(mixed.len(), len as usize);
        for i in [2048, 10_000, 24_000, 40_000, 45_951] {
            let want = 2.0 * i as f32 / 48_000.0;
            assert!(
                (mixed.left[i] - want).abs() < 0.015,
                "sample {i}: got {}, want {want}",
                mixed.left[i]
            );
        }
        // DC survives any supported speed near-exactly (OLA weights cancel).
        for (n, d) in [(1, 2), (2, 1), (4, 1)] {
            let dc = AudioBuffer48k {
                left: vec![0.25; 200_000],
                right: vec![0.25; 200_000],
                is_mono: false,
            };
            let seq = main_sequence_with(BTreeMap::from([(
                "c1".into(),
                speed_clip("a1", "tone", "s", 0, 24_000, 0, n, d),
            )]));
            let p = audio_project(
                vec![("tone", "s", None)],
                BTreeMap::from([("main".into(), seq)]),
                "main",
            );
            let sources = BTreeMap::from([(("tone".into(), "s".into()), dc)]);
            let (mixed, _) = mix_sequence_interval(&p, "main", 0, 24_000, &sources).unwrap();
            let worst = mixed.left[1024..23_976]
                .iter()
                .fold(0.0f32, |m, &v| m.max((v - 0.25).abs()));
            assert!(worst < 1e-5, "speed {n}/{d}: worst DC deviation {worst}");
        }
    }

    /// Tight window mirror of the media halo formula: nominal linear span for
    /// `[lo, hi)` widened by the grain radius (scaled) plus snap halo.
    fn tight_window(
        buf: &AudioBuffer48k,
        base: f64,
        speed: f64,
        lo: i64,
        hi: i64,
    ) -> WindowedSource {
        let halo = halo_for_speed(speed);
        let w_lo = ((base + lo as f64 * speed).floor() as i64 - halo).max(0);
        let w_hi = (base + (hi - 1) as f64 * speed).ceil() as i64 + halo + 2;
        let w_hi = w_hi.min(buf.len() as i64);
        WindowedSource {
            buffer: AudioBuffer48k {
                left: buf.left[w_lo as usize..w_hi as usize].to_vec(),
                right: buf.right[w_lo as usize..w_hi as usize].to_vec(),
                is_mono: false,
            },
            base_sample: w_lo,
        }
    }

    #[test]
    fn retimed_chunk_window_and_nested_invariance() {
        let mut ramp = AudioBuffer48k::silence(200_000);
        for i in 0..200_000 {
            ramp.left[i] = i as f32 / 48_000.0;
            ramp.right[i] = ramp.left[i];
        }
        let seq = main_sequence_with(BTreeMap::from([(
            "c1".into(),
            speed_clip("a1", "tone", "s", 0, 48_000, 0, 2, 1),
        )]));
        let p = audio_project(
            vec![("tone", "s", None)],
            BTreeMap::from([("main".into(), seq)]),
            "main",
        );
        let sources = BTreeMap::from([(("tone".into(), "s".into()), ramp.clone())]);
        let (full, _) = mix_sequence_interval(&p, "main", 0, 48_000, &sources).unwrap();
        // Chunk invariance: halves concatenate to the full mix bit-exactly.
        let (a, _) = mix_sequence_interval(&p, "main", 0, 20_000, &sources).unwrap();
        let (b, _) = mix_sequence_interval(&p, "main", 20_000, 48_000, &sources).unwrap();
        let mut left = a.left.clone();
        left.extend_from_slice(&b.left);
        let mut right = a.right.clone();
        right.extend_from_slice(&b.right);
        assert_eq!(left, full.left, "chunked left must equal full mix");
        assert_eq!(right, full.right, "chunked right must equal full mix");
        // Windowed tight-halo render of a sub-interval equals the direct slice.
        let win = tight_window(&ramp, 0.0, 2.0, 10_000, 30_000);
        let wsources = BTreeMap::from([(("tone".into(), "s".into()), vec![win])]);
        let (part, _) =
            mix_sequence_interval_windowed(&p, "main", 10_000, 30_000, &wsources).unwrap();
        assert_eq!(
            part.left,
            full.left[10_000..30_000].to_vec(),
            "windowed left"
        );
        assert_eq!(
            part.right,
            full.right[10_000..30_000].to_vec(),
            "windowed right"
        );

        // Nested: retimed asset inside a sub-sequence renders chunk-invariant
        // and matches the windowed path.
        let sub = main_sequence_with(BTreeMap::from([(
            "n1".into(),
            speed_clip("a1", "tone", "s", 0, 48_000, 0, 2, 1),
        )]));
        let mut main = main_sequence_with(BTreeMap::new());
        main.clips.insert(
            "nest".into(),
            Clip {
                name: "n".into(),
                track_id: "a1".into(),
                source: ClipSource::Sequence {
                    sequence_id: "sub".into(),
                },
                start: 0,
                length: 48_000,
                source_in: WireRational::from_reduced(0, 1),
                speed: WireRational::from_reduced(1, 1),
                enabled: true,
                effects: BTreeMap::new(),
                effect_order: vec![],
                link_group: None,
                extensions: None,
                fades: None,
            },
        );
        let np = audio_project(
            vec![("tone", "s", None)],
            BTreeMap::from([("main".into(), main), ("sub".into(), sub)]),
            "main",
        );
        let (nfull, _) = mix_sequence_interval(&np, "main", 0, 48_000, &sources).unwrap();
        let (na, _) = mix_sequence_interval(&np, "main", 0, 20_000, &sources).unwrap();
        let (nb, _) = mix_sequence_interval(&np, "main", 20_000, 48_000, &sources).unwrap();
        let mut nleft = na.left.clone();
        nleft.extend_from_slice(&nb.left);
        assert_eq!(nleft, nfull.left, "nested chunked left must equal full mix");
        let whole = WindowedSource {
            buffer: ramp.clone(),
            base_sample: 0,
        };
        let wsn = BTreeMap::from([(("tone".into(), "s".into()), vec![whole])]);
        let (nw, _) = mix_sequence_interval_windowed(&np, "main", 0, 48_000, &wsn).unwrap();
        assert_eq!(
            nw.left, nfull.left,
            "nested windowed left must equal direct"
        );
        assert_eq!(
            nw.right, nfull.right,
            "nested windowed right must equal direct"
        );
    }

    #[test]
    fn interval_equivalence_with_crossfade_and_nested() {
        // Rising ramp A and falling ramp B, 1 s each.
        let mut buf_a = AudioBuffer48k::silence(48_000);
        let mut buf_b = AudioBuffer48k::silence(48_000);
        for i in 0..48_000 {
            buf_a.left[i] = i as f32 / 48_000.0;
            buf_a.right[i] = i as f32 / 48_000.0;
            buf_b.left[i] = 1.0 - i as f32 / 48_000.0;
            buf_b.right[i] = 1.0 - i as f32 / 48_000.0;
        }
        let mut clips = BTreeMap::new();
        clips.insert("c1".into(), audio_clip("a1", "a", "s", 0, 30_000, 0));
        clips.insert("c2".into(), audio_clip("a1", "b", "s", 30_000, 30_000, 0));
        // Nested sequence clip reading B[24_000..36_000) at timeline [60_000..72_000).
        clips.insert(
            "c3".into(),
            Clip {
                name: "c3".into(),
                track_id: "a1".into(),
                source: ClipSource::Sequence {
                    sequence_id: "sub".into(),
                },
                start: 60_000,
                length: 12_000,
                source_in: WireRational::from_reduced(0, 1),
                speed: WireRational::from_reduced(1, 1),
                enabled: true,
                effects: BTreeMap::new(),
                effect_order: vec![],
                link_group: None,
                extensions: None,
                fades: None,
            },
        );
        let main = Sequence {
            name: "Main".into(),
            fps: WireRational::from_reduced(24, 1),
            width: 320,
            height: 180,
            track_order: vec!["a1".into()],
            tracks: BTreeMap::from([("a1".into(), audio_track())]),
            clips,
            markers: BTreeMap::new(),
            transitions: BTreeMap::from([(
                "t1".into(),
                Transition {
                    kind: TransitionKind::EqualPower,
                    left: "c1".into(),
                    right: "c2".into(),
                    before: 6_000,
                    after: 6_000,
                },
            )]),
            extensions: None,
        };
        let sub = Sequence {
            name: "Sub".into(),
            fps: WireRational::from_reduced(24, 1),
            width: 320,
            height: 180,
            track_order: vec!["a1".into()],
            tracks: BTreeMap::from([("a1".into(), audio_track())]),
            clips: BTreeMap::from([("n1".into(), audio_clip("a1", "b", "s", 0, 12_000, 24_000))]),
            markers: BTreeMap::new(),
            transitions: BTreeMap::new(),
            extensions: None,
        };
        let p = audio_project(
            vec![("a", "s", None), ("b", "s", None)],
            BTreeMap::from([("main".into(), main), ("sub".into(), sub)]),
            "main",
        );
        let sources = BTreeMap::from([
            (("a".into(), "s".into()), buf_a),
            (("b".into(), "s".into()), buf_b),
        ]);
        let (full, _) = mix_sequence_interval(&p, "main", 0, 72_000, &sources).unwrap();
        // Any sub-interval must equal the corresponding full-mix slice exactly.
        for (s, e) in [
            (0, 72_000),
            (20_000, 40_000),
            (24_000, 36_000),
            (55_000, 72_000),
            (60_000, 72_000),
        ] {
            let (part, rep) = mix_sequence_interval(&p, "main", s, e, &sources).unwrap();
            assert_eq!(rep.start_sample, s);
            assert_eq!(rep.end_sample, e);
            assert_eq!(
                part.left,
                full.left[s as usize..e as usize].to_vec(),
                "left mismatch [{s},{e})"
            );
            assert_eq!(
                part.right,
                full.right[s as usize..e as usize].to_vec(),
                "right mismatch [{s},{e})"
            );
        }
        // Crossfade window [24_000, 36_000): mid-blend mixes both ramps
        // (c1 local 30_000 from A, c2 local 0 from B) with ~cos(pi/4) each.
        let mid = full.left[30_000];
        let pure_a = 30_000f32 / 48_000.0;
        let pure_b = 1.0f32;
        let w = ((30_000 - 24_000) as f64 + 0.5) / 12_000.0;
        let gl = (w * std::f64::consts::FRAC_PI_2).cos() as f32;
        let gr = (w * std::f64::consts::FRAC_PI_2).sin() as f32;
        let want = pure_a * gl + pure_b * gr;
        assert!(
            (mid - want).abs() < 1e-6,
            "crossfade mid: got {mid}, want {want}"
        );
        // Nested region renders B[24_000..36_000).
        for i in [0, 1, 6_000, 11_999] {
            let want = 1.0 - (24_000 + i) as f32 / 48_000.0;
            assert!(
                (full.left[60_000 + i] - want).abs() < 1e-6,
                "nested {i}: got {}, want {want}",
                full.left[60_000 + i]
            );
        }
    }

    fn slice_buf(buf: &AudioBuffer48k, lo: usize, hi: usize) -> AudioBuffer48k {
        AudioBuffer48k {
            left: buf.left[lo..hi].to_vec(),
            right: buf.right[lo..hi].to_vec(),
            is_mono: false,
        }
    }

    fn run_streaming(buf: &AudioBuffer48k, start: i64, sizes: &[usize]) -> AudioAnalysis {
        let mut analyzer = AudioAnalyzer::new(start);
        let mut off = 0usize;
        for &s in sizes {
            analyzer.push(&slice_buf(buf, off, off + s));
            off += s;
        }
        assert_eq!(off, buf.len());
        analyzer.finish()
    }

    fn assert_analysis_eq(got: &AudioAnalysis, want: &AudioAnalysis) {
        assert_eq!(got.start_sample, want.start_sample);
        assert_eq!(got.end_sample, want.end_sample);
        assert_eq!(got.analysis_version, want.analysis_version);
        assert_eq!(got.missing_reason, want.missing_reason);
        assert_eq!(got.speech.len(), want.speech.len());
        match (got.integrated_lufs, want.integrated_lufs) {
            (Some(g), Some(w)) => assert!((g - w).abs() < 1e-9, "LUFS mismatch: {g} vs {w}"),
            (None, None) => {}
            (g, w) => panic!("LUFS presence mismatch: {g:?} vs {w:?}"),
        }
        match (got.true_peak_dbtp, want.true_peak_dbtp) {
            (Some(g), Some(w)) => assert!((g - w).abs() < 1e-9, "dBTP mismatch: {g} vs {w}"),
            (None, None) => {}
            (g, w) => panic!("dBTP presence mismatch: {g:?} vs {w:?}"),
        }
        assert_eq!(
            got.silence.len(),
            want.silence.len(),
            "silence count {:?}",
            got.silence
        );
        for (g, w) in got.silence.iter().zip(want.silence.iter()) {
            assert_eq!(g.start_sample, w.start_sample);
            assert_eq!(g.end_sample, w.end_sample);
        }
    }

    #[test]
    fn streaming_analyzer_matches_oneshot_across_chunks() {
        let n = 50_000usize;
        let mut buf = AudioBuffer48k::silence(n);
        let amp = db_to_linear(-12.0);
        for i in 0..n {
            let s =
                amp * (2.0 * std::f64::consts::PI * 1000.0 * (i as f64) / 48_000.0).sin() as f32;
            buf.left[i] = s;
            buf.right[i] = s;
        }
        // 960-aligned silence gap [28_800, 43_200): 14_400 samples, must report exactly.
        for i in 28_800..43_200 {
            buf.left[i] = 0.0;
            buf.right[i] = 0.0;
        }
        // Adjacent full-scale transients: Catmull-Rom overshoot straddles chunk splits.
        for (idx, val) in [
            (7_000, 1.0f32),
            (7_001, -1.0),
            (49_000, 0.9),
            (49_001, -0.9),
        ] {
            buf.left[idx] = val;
            buf.right[idx] = val;
        }
        let start = 1_000i64;
        let expected = analyze_audio(&buf, start);
        assert_eq!(expected.silence.len(), 1);
        assert_eq!(expected.silence[0].start_sample, start + 28_800);
        assert_eq!(expected.silence[0].end_sample, start + 43_200);
        assert!(
            expected.true_peak_dbtp.unwrap() > -0.6,
            "transient must dominate peak"
        );
        let chunkings: Vec<Vec<usize>> = vec![
            vec![n],
            vec![7_001, n - 7_001],
            vec![7_000, n - 7_000],
            vec![28_800, n - 28_800],
            vec![28_799, n - 28_799],
            vec![43_200, n - 43_200],
            vec![19_200, 4_800, n - 24_000],
            vec![1, 2, 3, 959, 961, 4_799, 4_801, 13, n - 11_539],
            vec![1_000; 50],
        ];
        for sizes in &chunkings {
            let got = run_streaming(&buf, start, sizes);
            assert_analysis_eq(&got, &expected);
        }
    }

    #[test]
    fn streaming_analyzer_empty_and_short_match() {
        let empty = AudioBuffer48k::silence(0);
        let want_empty = analyze_audio(&empty, 5);
        assert!(want_empty.missing_reason.is_some());
        let got_empty = AudioAnalyzer::new(5).finish();
        assert_analysis_eq(&got_empty, &want_empty);
        // Pushing an empty chunk must be a no-op.
        let mut analyzer = AudioAnalyzer::new(5);
        analyzer.push(&AudioBuffer48k::silence(0));
        assert_analysis_eq(&analyzer.finish(), &want_empty);

        // 500-sample tone: single short loudness block + partial silence window.
        let mut short = AudioBuffer48k::silence(500);
        let amp = db_to_linear(-12.0);
        for i in 0..500 {
            let s =
                amp * (2.0 * std::f64::consts::PI * 1000.0 * (i as f64) / 48_000.0).sin() as f32;
            short.left[i] = s;
            short.right[i] = s;
        }
        let want_short = analyze_audio(&short, 0);
        for sizes in [vec![500], vec![1, 499], vec![250, 250], vec![200, 0, 300]] {
            let got = run_streaming(&short, 0, &sizes);
            assert_analysis_eq(&got, &want_short);
        }
        // 961 silent samples: spans stay empty (under 12_000 minimum) on both paths.
        let quiet = AudioBuffer48k::silence(961);
        let want_quiet = analyze_audio(&quiet, 42);
        assert!(want_quiet.silence.is_empty());
        let got_quiet = run_streaming(&quiet, 42, &[960, 1]);
        assert_analysis_eq(&got_quiet, &want_quiet);
    }

    fn dc_buffer(left: f32, right: f32, n: usize) -> AudioBuffer48k {
        AudioBuffer48k {
            left: vec![left; n],
            right: vec![right; n],
            is_mono: false,
        }
    }

    fn routing_extensions(inner: &str) -> Extensions {
        parse_dto(&format!("{{\"ovp.routing\": {inner}}}")).unwrap()
    }

    fn routing_project(routing_json: Option<&str>, extra_tracks: bool) -> Project {
        let mut seq = main_sequence_with(BTreeMap::from([(
            "c1".into(),
            audio_clip("a1", "tone", "s", 0, 64, 0),
        )]));
        if let Some(inner) = routing_json {
            seq.extensions = Some(routing_extensions(inner));
        }
        if extra_tracks {
            seq.tracks.insert(
                "v1".into(),
                Track {
                    name: "V".into(),
                    kind: TrackKind::Video,
                    locked: false,
                    enabled: true,
                    mix: None,
                    extensions: None,
                },
            );
            seq.track_order.push("v1".into());
        }
        let mut project = audio_project(
            vec![("tone", "s", None)],
            BTreeMap::from([("main".into(), seq)]),
            "main",
        );
        project.schema_version = ovp_format::V5_SCHEMA_VERSION.into();
        project
    }

    #[test]
    fn routing_absent_preserves_default_mix() {
        let p = routing_project(None, false);
        ovp_domain::routing::validate(&p.sequences["main"]).unwrap();
        let sources = BTreeMap::from([(("tone".into(), "s".into()), dc_buffer(0.6, 0.3, 64))]);
        let (mixed, _) = mix_sequence_interval(&p, "main", 0, 64, &sources).unwrap();
        // No routing section: bit-exact passthrough of the default mix.
        for i in 0..64 {
            assert_eq!(mixed.left[i], 0.6);
            assert_eq!(mixed.right[i], 0.3);
        }
        // Empty routing object is also the identity.
        let mut p2 = routing_project(Some("{}"), false);
        let (m2, _) = mix_sequence_interval(&p2, "main", 0, 64, &sources).unwrap();
        assert_eq!(m2.left, mixed.left);
        assert_eq!(m2.right, mixed.right);
        p2.sequences.get_mut("main").unwrap().extensions = Some(routing_extensions(
            r#"{"tracks": {"a1": {}}, "master": {}}"#,
        ));
        ovp_domain::routing::validate(&p2.sequences["main"]).unwrap();
    }

    #[test]
    fn routing_bus_gain_and_chain_on_real_samples() {
        let sources = BTreeMap::from([(("tone".into(), "s".into()), dc_buffer(0.6, 0.3, 64))]);
        let one = routing_project(
            Some(
                r#"{"buses": {"dialogue": {"output": "master", "gainDb": -3.0}},
                         "tracks": {"a1": {"output": "dialogue"}}}"#,
            ),
            false,
        );
        ovp_domain::routing::validate(&one.sequences["main"]).unwrap();
        let (m1, _) = mix_sequence_interval(&one, "main", 0, 64, &sources).unwrap();
        let g = db_to_linear(-3.0);
        for i in 0..64 {
            assert!(
                (m1.left[i] - 0.6 * g).abs() < 1e-6,
                "bus gain L{i}: {}",
                m1.left[i]
            );
            assert!(
                (m1.right[i] - 0.3 * g).abs() < 1e-6,
                "bus gain R{i}: {}",
                m1.right[i]
            );
        }
        // A two-bus chain (-3 dB twice) reduces to the same -6 dB matrix.
        let two = routing_project(
            Some(
                r#"{"buses": {"b1": {"output": "b2", "gainDb": -3.0},
                                "b2": {"output": "master", "gainDb": -3.0}},
                         "tracks": {"a1": {"output": "b1"}}}"#,
            ),
            false,
        );
        let (m2, _) = mix_sequence_interval(&two, "main", 0, 64, &sources).unwrap();
        let g6 = db_to_linear(-6.0);
        for i in 0..64 {
            assert!((m2.left[i] - 0.6 * g6).abs() < 1e-6);
            assert!((m2.right[i] - 0.3 * g6).abs() < 1e-6);
        }
        // Track-level gainDb composes with the bus gain after pan and track mix.
        let both = routing_project(
            Some(
                r#"{"buses": {"dialogue": {"output": "master", "gainDb": -3.0}},
                         "tracks": {"a1": {"output": "dialogue", "gainDb": -3.0}}}"#,
            ),
            false,
        );
        let (m3, _) = mix_sequence_interval(&both, "main", 0, 64, &sources).unwrap();
        for i in 0..64 {
            assert!((m3.left[i] - m2.left[i]).abs() < 1e-6);
            assert!((m3.right[i] - m2.right[i]).abs() < 1e-6);
        }
    }

    #[test]
    fn routing_mono_downmix_folds_average() {
        let sources = BTreeMap::from([(("tone".into(), "s".into()), dc_buffer(0.8, 0.2, 64))]);
        let p = routing_project(
            Some(
                r#"{"buses": {"dialogue": {"output": "master", "layout": "mono"}},
                         "tracks": {"a1": {"output": "dialogue"}}}"#,
            ),
            false,
        );
        ovp_domain::routing::validate(&p.sequences["main"]).unwrap();
        let (mixed, _) = mix_sequence_interval(&p, "main", 0, 64, &sources).unwrap();
        let want = (0.8f32 + 0.2f32) * 0.5;
        for i in 0..64 {
            assert!(
                (mixed.left[i] - want).abs() < 1e-6,
                "mono L{i}: {}",
                mixed.left[i]
            );
            assert!(
                (mixed.right[i] - want).abs() < 1e-6,
                "mono R{i}: {}",
                mixed.right[i]
            );
        }
    }

    #[test]
    fn routing_track_matrix_applies_after_pan() {
        let sources = BTreeMap::from([(("tone".into(), "s".into()), dc_buffer(0.8, 0.2, 64))]);
        let p = routing_project(
            Some(r#"{"tracks": {"a1": {"matrix": [[0, 1], [1, 0]]}}}"#),
            false,
        );
        ovp_domain::routing::validate(&p.sequences["main"]).unwrap();
        let (mixed, _) = mix_sequence_interval(&p, "main", 0, 64, &sources).unwrap();
        for i in 0..64 {
            assert!(
                (mixed.left[i] - 0.2).abs() < 1e-6,
                "swap L{i}: {}",
                mixed.left[i]
            );
            assert!(
                (mixed.right[i] - 0.8).abs() < 1e-6,
                "swap R{i}: {}",
                mixed.right[i]
            );
        }
    }

    #[test]
    fn routing_nested_sequence_applies_own_graph() {
        // Sub-sequence carries its own -6 dB master routing; the top stays default.
        let mut sub = main_sequence_with(BTreeMap::from([(
            "n1".into(),
            audio_clip("a1", "tone", "s", 0, 64, 0),
        )]));
        sub.extensions = Some(routing_extensions(r#"{"master": {"gainDb": -6.0}}"#));
        let mut main = main_sequence_with(BTreeMap::new());
        main.clips.insert(
            "nest".into(),
            Clip {
                name: "n".into(),
                track_id: "a1".into(),
                source: ClipSource::Sequence {
                    sequence_id: "sub".into(),
                },
                start: 0,
                length: 64,
                source_in: WireRational::from_reduced(0, 1),
                speed: WireRational::from_reduced(1, 1),
                enabled: true,
                effects: BTreeMap::new(),
                effect_order: vec![],
                link_group: None,
                extensions: None,
                fades: None,
            },
        );
        let mut p = audio_project(
            vec![("tone", "s", None)],
            BTreeMap::from([("main".into(), main), ("sub".into(), sub)]),
            "main",
        );
        ovp_domain::routing::validate(&p.sequences["sub"]).unwrap();
        let sources = BTreeMap::from([(("tone".into(), "s".into()), dc_buffer(0.5, 0.5, 64))]);
        // A V4 extension is opaque. Only a V5 project may opt into this interpretation.
        p.schema_version = ovp_format::SCHEMA_VERSION.into();
        let (legacy, _) = mix_sequence_interval(&p, "main", 0, 64, &sources).unwrap();
        assert_eq!(legacy.left[0], 0.5);
        p.schema_version = ovp_format::V5_SCHEMA_VERSION.into();
        let (mixed, _) = mix_sequence_interval(&p, "main", 0, 64, &sources).unwrap();
        let want = 0.5 * db_to_linear(-6.0);
        for i in 0..64 {
            assert!(
                (mixed.left[i] - want).abs() < 1e-6,
                "nested L{i}: {}",
                mixed.left[i]
            );
            assert!((mixed.right[i] - want).abs() < 1e-6);
        }
    }

    #[test]
    fn routing_bad_graph_rejected() {
        // Cycle on the only path.
        let cyclic = routing_project(
            Some(
                r#"{"buses": {"a": {"output": "b"}, "b": {"output": "a"}},
                         "tracks": {"a1": {"output": "a"}}}"#,
            ),
            false,
        );
        let err = ovp_domain::routing::validate(&cyclic.sequences["main"]).unwrap_err();
        assert_eq!(err.code, ErrorCode::CycleOrDepth);
        // Disconnected cycle still rejected even though no track reaches it.
        let island = routing_project(
            Some(r#"{"buses": {"x": {"output": "y"}, "y": {"output": "x"}}}"#),
            false,
        );
        assert_eq!(
            ovp_domain::routing::validate(&island.sequences["main"])
                .unwrap_err()
                .code,
            ErrorCode::CycleOrDepth
        );
        // The mixer refuses a cyclic graph instead of rendering it.
        let sources = BTreeMap::from([(("tone".into(), "s".into()), dc_buffer(0.5, 0.5, 64))]);
        assert_eq!(
            mix_sequence_interval(&cyclic, "main", 0, 64, &sources)
                .unwrap_err()
                .code,
            ErrorCode::CycleOrDepth
        );
        // Unknown keys, bad references, invalid values, non-audio tracks.
        for (inner, extra) in [
            (r#"{"bogus": {}}"#, false),
            (
                r#"{"buses": {"a": {"output": "master", "nope": 1}}}"#,
                false,
            ),
            (r#"{"master": {"output": "master"}}"#, false),
            (r#"{"tracks": {"a1": {"output": "ghost"}}}"#, false),
            (r#"{"buses": {"a": {"output": "ghost"}}}"#, false),
            (r#"{"tracks": {"missing": {"output": "master"}}}"#, false),
            (
                r#"{"buses": {"a": {"output": "master", "gainDb": 30}}}"#,
                false,
            ),
            (
                r#"{"buses": {"a": {"output": "master", "gainDb": -100}}}"#,
                false,
            ),
            (r#"{"tracks": {"a1": {"matrix": [[5, 0], [0, 1]]}}}"#, false),
            (r#"{"tracks": {"a1": {"matrix": [[1, 0]]}}}"#, false),
            (
                r#"{"tracks": {"a1": {"matrix": [["x", 0], [0, 1]]}}}"#,
                false,
            ),
            (
                r#"{"buses": {"a": {"output": "master", "layout": "quad"}}}"#,
                false,
            ),
            (
                r#"{"tracks": {"a1": {"output": "master", "gainDb": "loud"}}}"#,
                false,
            ),
            (r#"{"tracks": {"v1": {"output": "master"}}}"#, true),
        ] {
            let p = routing_project(Some(inner), extra);
            assert!(
                ovp_domain::routing::validate(&p.sequences["main"]).is_err(),
                "routing must reject {inner}",
            );
        }
        // More than 64 buses rejected.
        let mut buses = String::from("{");
        for i in 0..65 {
            buses.push_str(&format!("\"b{i}\":{{\"output\":\"master\"}},"));
        }
        buses.pop();
        buses.push('}');
        let many = routing_project(Some(&format!("{{\"buses\":{buses}}}")), false);
        assert_eq!(
            ovp_domain::routing::validate(&many.sequences["main"])
                .unwrap_err()
                .code,
            ErrorCode::NumberRange
        );
        // Mistyped sections rejected.
        let mistyped = routing_project(Some(r#"{"buses": []}"#), false);
        assert!(ovp_domain::routing::validate(&mistyped.sequences["main"]).is_err());
    }
}
