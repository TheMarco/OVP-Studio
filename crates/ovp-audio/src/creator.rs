//! Creator take helpers: alignment (`sync`), music ducking (`duck`) and
//! take cleanup (`clean`). All functions assume mono/stereo 48 kHz `f32`
//! audio and are deterministic for identical inputs.

use crate::{analyze_audio, AudioBuffer48k};
use ovp_format::{ErrorCode, OvpError, OvpResult};

/// Sample rate every helper in this module assumes.
pub const SAMPLE_RATE_F64: f64 = 48_000.0;

/// Minimum normalized-correlation peak accepted by [`sync`].
const SYNC_MIN_CONFIDENCE: f64 = 0.30;
/// RMS below this counts as silence for [`sync`] (-80 dBFS).
const SYNC_SILENCE_RMS: f64 = 1e-4;
/// Decimated signals stay at or below this length during coarse search.
const SYNC_COARSE_BUDGET: usize = 8192;

/// Align `take` against `reference` (both mono, 48 kHz).
///
/// Returns `(lag, confidence)`: `lag` is the timeline sample adjustment for
/// the second clip, so a `take` that starts LATER than `reference` yields a
/// positive lag. `confidence` is the normalized cross-correlation peak in
/// `0..=1`. Long inputs are first matched on a bounded decimated coarse
/// grid, then refined at full resolution around the coarse peak. Silence on
/// either side and weak peaks return `None`.
pub fn sync(reference: &[f32], take: &[f32], max_lag_samples: usize) -> Option<(i64, f64)> {
    let n = reference.len();
    let m = take.len();
    if n == 0 || m == 0 {
        return None;
    }
    if rms(reference) < SYNC_SILENCE_RMS || rms(take) < SYNC_SILENCE_RMS {
        return None;
    }
    let max_lag = (max_lag_samples as u64).min((n + m) as u64) as i64;

    // Zero-mean copies so DC offsets cannot fake a match.
    let a = remove_mean(reference);
    let b = remove_mean(take);
    if total_energy(&a) <= f64::MIN_POSITIVE || total_energy(&b) <= f64::MIN_POSITIVE {
        return None;
    }
    let min_overlap = (n.min(m) / 8).clamp(4, 4096).min(n.min(m));

    let mut factor: usize = 1;
    while n.max(m) / factor > SYNC_COARSE_BUDGET && factor < (1 << 20) {
        factor *= 2;
    }
    while max_lag / factor as i64 > 2048 && n.max(m) / (factor * 2) >= 256 {
        factor *= 2;
    }

    // Coarse pass on box-averaged decimation of the zero-mean signals.
    let coarse_min = (min_overlap / factor).clamp(4, 4096);
    let da = decimate(&a, factor);
    let db = decimate(&b, factor);
    let max_coarse = max_lag / factor as i64;
    let mut best_coarse: i64 = 0;
    let mut found = false;
    for lag in -max_coarse..=max_coarse {
        if ncc(&da, &db, lag, coarse_min).is_some() {
            found = true;
            break;
        }
    }
    if !found {
        return None;
    }
    let mut best_val = f64::NEG_INFINITY;
    for lag in -max_coarse..=max_coarse {
        if let Some(v) = ncc(&da, &db, lag, coarse_min) {
            if v > best_val {
                best_val = v;
                best_coarse = lag;
            }
        }
    }

    // Refine at full resolution around the coarse peak.
    let span = 2 * factor as i64 + 8;
    let lo = (best_coarse * factor as i64 - span).max(-max_lag);
    let hi = (best_coarse * factor as i64 + span).min(max_lag);
    let mut best_lag = best_coarse * factor as i64;
    let mut best = f64::NEG_INFINITY;
    for lag in lo..=hi {
        if let Some(v) = ncc(&a, &b, lag, min_overlap) {
            if v > best {
                best = v;
                best_lag = lag;
            }
        }
    }
    if best < SYNC_MIN_CONFIDENCE {
        return None;
    }
    Some((best_lag, best.clamp(0.0, 1.0)))
}

// Retain room for attacks and releases throughout the ten-minute overlap
// supported by the editor. Short excerpts keep their original budget.
fn duck_key_budget(samples: usize) -> usize {
    (samples.div_ceil(48_000) * 8).clamp(512, 4_800)
}
/// Minimum spacing between automation keys (240 samples = 5 ms at 48 kHz).
const DUCK_MIN_SPACING: usize = 240;
/// Smallest gain change worth a new key, in dB.
const DUCK_MIN_DELTA_DB: f64 = 0.2;

/// Build music gain automation from a mono 48 kHz `voice` signal.
///
/// Returns compressed `(sample_offset, gain_db)` keys with non-positive
/// `gain_db`: `0.0` while the voice is absent, diving toward
/// `-reduction_db.abs()` while it is present. Detection adapts to the
/// voice peak (`max(0.02, peak * 0.15)` with a smooth lower/upper band),
/// and the envelope follows `attack_ms`/`release_ms` one-pole smoothing so
/// keys ramp instead of stepping. Keys are spaced at least 5 ms apart,
/// quantized to 0.1 dB and simplified by interpolation error with a
/// duration-dependent limit. The first and last samples are always kept.
/// Silence, empty input or a negligible reduction yields no keys (nothing
/// to duck).
pub fn duck(voice: &[f32], reduction_db: f64, attack_ms: f64, release_ms: f64) -> Vec<(i64, f64)> {
    let depth = if reduction_db.is_finite() {
        reduction_db.abs()
    } else {
        0.0
    }
    .clamp(0.0, 24.0);
    if voice.is_empty() || depth < 0.05 {
        return Vec::new();
    }
    let attack_ms = if attack_ms.is_finite() {
        attack_ms.clamp(0.5, 1000.0)
    } else {
        10.0
    };
    let release_ms = if release_ms.is_finite() {
        release_ms.clamp(5.0, 5000.0)
    } else {
        250.0
    };
    let attack_c = 1.0 - (-1.0 / (attack_ms * 48.0)).exp();
    let release_c = 1.0 - (-1.0 / (release_ms * 48.0)).exp();

    let mut peak = 0.0f64;
    for &s in voice {
        peak = peak.max((s as f64).abs());
    }
    if peak < 1e-4 {
        return Vec::new();
    }
    // Adaptive voice gate: quiet below half the threshold, fully ducked at
    // twice it, smoothstepped between for click-free ramps.
    let thr = (peak * 0.15).max(0.02);
    let (lo, hi) = (thr * 0.5, thr * 2.0);

    let mut env = 0.0f64;
    let mut gains = Vec::with_capacity(voice.len());
    for &s in voice {
        let x = (s as f64).abs();
        env += if x >= env { attack_c } else { release_c } * (x - env);
        let t = ((env - lo) / (hi - lo)).clamp(0.0, 1.0);
        let smooth = t * t * (3.0 - 2.0 * t);
        gains.push((-depth * smooth).clamp(-depth, 0.0));
    }

    let quant = |g: f64| ((g * 10.0).round() / 10.0).clamp(-depth, 0.0);
    let mut keys = vec![(0i64, quant(gains[0]))];
    let mut last_idx = 0usize;
    let mut last_g = keys[0].1;
    for (i, &g) in gains.iter().enumerate().skip(1) {
        if i - last_idx >= DUCK_MIN_SPACING && (g - last_g).abs() >= DUCK_MIN_DELTA_DB {
            keys.push((i as i64, quant(g)));
            last_idx = i;
            last_g = keys[keys.len() - 1].1;
        }
    }
    let last = voice.len() - 1;
    if last_idx != last {
        keys.push((last as i64, quant(gains[last])));
    }
    let budget = duck_key_budget(voice.len());
    if keys.len() > budget {
        keys = simplify_duck_keys(&keys, budget);
    }
    keys
}

/// Reduce `keys` to at most `max` entries while preserving the automation
/// shape: endpoints are always kept and interior keys are dropped in order
/// of increasing linear-interpolation error, so peak dips and release
/// timing survive even when bursts are widely separated. Runs in
/// `O(n log n)` via a lazy min-heap over a linked list (no quadratic
/// rescans).
fn simplify_duck_keys(keys: &[(i64, f64)], max: usize) -> Vec<(i64, f64)> {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;

    let n = keys.len();
    if n <= max || max < 2 {
        return keys.to_vec();
    }
    let mut prev: Vec<Option<usize>> = (0..n).map(|i| i.checked_sub(1)).collect();
    let mut next: Vec<Option<usize>> = (0..n)
        .map(|i| if i + 1 < n { Some(i + 1) } else { None })
        .collect();
    let mut alive = vec![true; n];
    let mut version = vec![0u64; n];

    // Absolute dB error introduced at `i` if it were removed, i.e. the
    // distance from its gain to the linear ramp between its live
    // neighbours at its own offset.
    let removal_error =
        |i: usize, keys: &[(i64, f64)], prev: &[Option<usize>], next: &[Option<usize>]| -> f64 {
            let (Some(p), Some(q)) = (prev[i], next[i]) else {
                return f64::INFINITY;
            };
            let (t0, g0) = keys[p];
            let (t1, g1) = keys[q];
            let (t, g) = keys[i];
            if t1 <= t0 {
                return (g - g0).abs().max((g - g1).abs());
            }
            let frac = (t - t0) as f64 / (t1 - t0) as f64;
            (g - (g0 + frac * (g1 - g0))).abs()
        };

    let mut heap: BinaryHeap<(Reverse<u64>, usize, u64)> = BinaryHeap::new();
    for i in 1..n - 1 {
        heap.push((
            Reverse(quantized_error(removal_error(i, keys, &prev, &next))),
            i,
            0,
        ));
    }
    let mut live = n;
    while live > max {
        let Some((_, i, ver)) = heap.pop() else {
            break;
        };
        if !alive[i] || version[i] != ver || prev[i].is_none() || next[i].is_none() {
            continue;
        }
        // Unlink `i`; endpoints (no live neighbour on one side) never pop
        // because they are never pushed and never gain new entries.
        let (Some(p), Some(q)) = (prev[i], next[i]) else {
            continue;
        };
        alive[i] = false;
        next[p] = Some(q);
        prev[q] = Some(p);
        live -= 1;
        for &j in &[p, q] {
            if prev[j].is_some() && next[j].is_some() {
                version[j] += 1;
                heap.push((
                    Reverse(quantized_error(removal_error(j, keys, &prev, &next))),
                    j,
                    version[j],
                ));
            }
        }
    }
    (0..n).filter(|&i| alive[i]).map(|i| keys[i]).collect()
}

/// Totally-ordered quantization of a non-negative error for heap ranking.
fn quantized_error(e: f64) -> u64 {
    if e.is_nan() {
        u64::MAX
    } else if e <= 0.0 {
        0
    } else {
        (e * 1e9).round().clamp(1.0, u64::MAX as f64) as u64
    }
}

/// Q of the [`clean`] high-pass (second-order Butterworth).
const CLEAN_HP_Q: f64 = std::f64::consts::FRAC_1_SQRT_2;

/// Prepare a rendered stereo take in place: deterministic second-order
/// high-pass at `highpass_hz` (0 bypasses), loudness match to `target_lufs`
/// measured with the crate [`analyze_audio`] gate, then uniform peak
/// protection so neither channel exceeds `ceiling_db`.
///
/// Parameter ranges are `highpass_hz` in `0..=10000`, `target_lufs` in
/// `-70..=0` and `ceiling_db` in `-24..=0`; anything else (or NaN) is an
/// [`ErrorCode::InvalidInput`] error. Empty buffers are a no-op. Silence
/// skips the loudness stage (there is nothing to match) but still passes
/// the filter and peak stages.
pub fn clean(
    samples: &mut AudioBuffer48k,
    highpass_hz: f64,
    target_lufs: f64,
    ceiling_db: f64,
) -> OvpResult<()> {
    if !highpass_hz.is_finite() || !target_lufs.is_finite() || !ceiling_db.is_finite() {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "clean: parameters must be finite",
        ));
    }
    if !(0.0..=10_000.0).contains(&highpass_hz) {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "clean: highpass_hz must be within 0..=10000",
        ));
    }
    if !(-70.0..=0.0).contains(&target_lufs) {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "clean: target_lufs must be within -70..=0",
        ));
    }
    if !(-24.0..=0.0).contains(&ceiling_db) {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "clean: ceiling_db must be within -24..=0",
        ));
    }
    if samples.is_empty() {
        return Ok(());
    }
    if highpass_hz > 0.0 {
        apply_highpass(samples, highpass_hz);
    }
    if let Some(measured) = analyze_audio(samples, 0).integrated_lufs {
        let gain_db = (target_lufs - measured).clamp(-30.0, 30.0);
        let gain = 10.0f64.powf(gain_db / 20.0);
        if (gain - 1.0).abs() > 1e-9 {
            for s in samples.left.iter_mut() {
                *s = (*s as f64 * gain) as f32;
            }
            for s in samples.right.iter_mut() {
                *s = (*s as f64 * gain) as f32;
            }
        }
    }
    let mut peak = 0.0f64;
    for &s in samples.left.iter().chain(samples.right.iter()) {
        peak = peak.max((s as f64).abs());
    }
    let ceiling_lin = 10.0f64.powf(ceiling_db / 20.0);
    if peak > ceiling_lin && peak > 0.0 {
        let scale = ceiling_lin / peak;
        for s in samples.left.iter_mut() {
            *s = (*s as f64 * scale) as f32;
        }
        for s in samples.right.iter_mut() {
            *s = (*s as f64 * scale) as f32;
        }
    }
    Ok(())
}

/// Forward second-order (RBJ cookbook, Butterworth Q) high-pass, applied
/// left channel then right with independent state.
fn apply_highpass(samples: &mut AudioBuffer48k, hz: f64) {
    let w0 = 2.0 * std::f64::consts::PI * hz / SAMPLE_RATE_F64;
    let cos_w = w0.cos();
    let alpha = w0.sin() / (2.0 * CLEAN_HP_Q);
    let a0 = 1.0 + alpha;
    let (b0, b1, b2) = (
        (1.0 + cos_w) / 2.0 / a0,
        -(1.0 + cos_w) / a0,
        (1.0 + cos_w) / 2.0 / a0,
    );
    let (a1, a2) = (-2.0 * cos_w / a0, (1.0 - alpha) / a0);
    for ch in [&mut samples.left, &mut samples.right] {
        let (mut z1, mut z2) = (0.0f64, 0.0f64);
        for s in ch.iter_mut() {
            let x = *s as f64;
            let y = b0 * x + z1;
            z1 = b1 * x - a1 * y + z2;
            z2 = b2 * x - a2 * y;
            *s = y as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic pseudo-random noise in [-1, 1] (xorshift64, fixed seed).
    fn noise(len: usize, seed: u64) -> Vec<f32> {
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

    #[test]
    fn sync_delayed_take_reports_positive_lag() {
        let reference = noise(20_000, 0x1234_5678);
        let delay = 137i64;
        let mut take = vec![0.0f32; 20_000];
        take[delay as usize..].copy_from_slice(&reference[..20_000 - delay as usize]);
        let (lag, conf) = sync(&reference, &take, 2000).expect("delayed take must match");
        assert_eq!(lag, delay, "take starting later must be positive");
        assert!(conf > 0.7, "strong match, got {conf}");
        assert!((0.0..=1.0).contains(&conf));
    }

    #[test]
    fn sync_advanced_take_reports_negative_lag() {
        let reference = noise(20_000, 0x9e37_79b9);
        let lead = 251i64;
        // Take holds what reference plays `lead` samples later: it starts earlier.
        let mut take = vec![0.0f32; 20_000];
        take[..20_000 - lead as usize].copy_from_slice(&reference[lead as usize..]);
        let (lag, conf) = sync(&reference, &take, 2000).expect("advanced take must match");
        assert_eq!(lag, -lead, "take starting earlier must be negative");
        assert!(conf > 0.7, "strong match, got {conf}");
    }

    #[test]
    fn sync_long_audio_uses_bounded_path_and_matches() {
        let reference = noise(200_000, 0xabcdef);
        let delay = 5000i64;
        let mut take = vec![0.0f32; 200_000];
        take[delay as usize..].copy_from_slice(&reference[..200_000 - delay as usize]);
        let (lag, conf) = sync(&reference, &take, 8000).expect("long match must succeed");
        assert_eq!(lag, delay);
        assert!(conf > 0.7, "got {conf}");
    }

    #[test]
    fn sync_rejects_silence_and_weak_matches() {
        let reference = noise(8192, 42);
        assert!(sync(&vec![0.0; 8192], &reference, 500).is_none());
        assert!(sync(&reference, &vec![0.0; 8192], 500).is_none());
        assert!(sync(&[], &reference, 500).is_none());
        // Independent noise shares no alignment: must be rejected as weak.
        let other = noise(8192, 0xdead_beef);
        assert!(sync(&reference, &other, 500).is_none());
    }

    #[test]
    fn duck_envelope_dips_and_recovers_within_bounds() {
        // 1 s voice: silence, 0.25 s burst, silence.
        let mut voice = vec![0.0f32; 48_000];
        for i in 12_000..24_000 {
            voice[i] =
                (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 48_000.0).sin() as f32 * 0.5;
        }
        let keys = duck(&voice, 6.0, 5.0, 120.0);
        assert!(!keys.is_empty());
        assert!(
            keys.len() <= 512,
            "keys must stay bounded, got {}",
            keys.len()
        );
        for w in keys.windows(2) {
            assert!(w[0].0 < w[1].0, "offsets must ascend");
        }
        for &(_, g) in &keys {
            assert!(
                g <= 0.0 && g >= -6.05,
                "non-positive, floored at depth, got {g}"
            );
        }
        assert!(keys[0].1.abs() < 0.6, "starts unducked, got {}", keys[0].1);
        let min = keys.iter().map(|&(_, g)| g).fold(0.0f64, f64::min);
        assert!(min <= -5.0, "must reach near full reduction, got {min}");
        assert!(
            keys.last().expect("non-empty").1.abs() < 0.6,
            "must recover"
        );
        // Attack: no deep ducking before the burst can physically register.
        let early_min = keys
            .iter()
            .filter(|&&(o, _)| o < 12_000)
            .map(|&(_, g)| g)
            .fold(0.0f64, f64::min);
        assert!(
            early_min > -5.0,
            "must not duck deep before speech, got {early_min}"
        );
    }

    #[test]
    fn duck_levels_follow_reduction_and_reject_silence() {
        let mut voice = vec![0.0f32; 24_000];
        for i in 0..24_000 {
            voice[i] =
                (2.0 * std::f64::consts::PI * 220.0 * i as f64 / 48_000.0).sin() as f32 * 0.7;
        }
        for depth in [3.0, 12.0] {
            let keys = duck(&voice, depth, 10.0, 250.0);
            let min = keys.iter().map(|&(_, g)| g).fold(0.0f64, f64::min);
            assert!((min + depth).abs() < 0.6, "depth {depth}: floor {min}");
        }
        assert!(duck(&vec![0.0; 8000], 6.0, 10.0, 250.0).is_empty());
        assert!(duck(&[], 6.0, 10.0, 250.0).is_empty());
        assert!(duck(&voice, 0.0, 10.0, 250.0).is_empty());
    }

    /// Linear-interpolated automation level at sample `t`.
    fn duck_level_at(keys: &[(i64, f64)], t: i64) -> f64 {
        assert!(!keys.is_empty());
        if t <= keys[0].0 {
            return keys[0].1;
        }
        for w in keys.windows(2) {
            if t <= w[1].0 {
                let (t0, g0) = w[0];
                let (t1, g1) = w[1];
                if t1 <= t0 {
                    return g1;
                }
                let frac = (t - t0) as f64 / (t1 - t0) as f64;
                return g0 + frac * (g1 - g0);
            }
        }
        keys.last().expect("non-empty").1
    }

    #[test]
    fn duck_long_speech_keeps_late_dips_and_gaps() {
        // 180 words over 144 s need more than 512 points to retain the
        // attacks, plateaus, releases and quiet gaps.
        const WORDS: usize = 180;
        const BURST: usize = 9_600; // 0.2 s at 48 kHz
        const GAP: usize = 28_800; // 0.6 s
        const PERIOD: usize = BURST + GAP;
        let mut voice = vec![0.0f32; WORDS * PERIOD];
        for w in 0..WORDS {
            for i in 0..BURST {
                let t = (w * PERIOD + i) as f64;
                voice[w * PERIOD + i] =
                    (2.0 * std::f64::consts::PI * 440.0 * t / 48_000.0).sin() as f32 * 0.5;
            }
        }
        let keys = duck(&voice, 6.0, 5.0, 120.0);
        // Simplification engaged: raw keys overflow the budget, output is
        // exactly the bounded count with endpoints preserved.
        assert_eq!(keys.len(), 144 * 8);
        assert_eq!(keys[0].0, 0);
        assert_eq!(keys.last().expect("non-empty").0, voice.len() as i64 - 1);
        for w in keys.windows(2) {
            assert!(w[0].0 < w[1].0, "offsets must ascend");
        }
        for &(_, g) in &keys {
            assert!(g <= 0.0 && g >= -6.05, "bounded dip, got {g}");
        }
        for w in 0..WORDS {
            let center = (w * PERIOD + BURST / 2) as i64;
            let dip = duck_level_at(&keys, center);
            assert!(dip <= -4.5, "word {w} must stay ducked, got {dip}");
            let gap_mid = (w * PERIOD + BURST + GAP / 2) as i64;
            if gap_mid < voice.len() as i64 {
                let gap = duck_level_at(&keys, gap_mid);
                assert!(gap > -0.8, "gap after word {w} must recover, got {gap}");
            }
        }
    }

    #[test]
    fn clean_hits_target_lufs_and_ceiling_deterministically() {
        let sine: Vec<f32> = (0..48_000)
            .map(|i| (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 48_000.0).sin() as f32 * 0.5)
            .collect();
        let mut a = AudioBuffer48k {
            left: sine.clone(),
            right: sine.clone(),
            is_mono: true,
        };
        clean(&mut a, 80.0, -16.0, -1.0).expect("clean must succeed");
        let analysis = analyze_audio(&a, 0);
        let lufs = analysis.integrated_lufs.expect("must stay measurable");
        assert!((lufs + 16.0).abs() < 1.0, "loudness match, got {lufs}");
        let ceiling_lin = 10.0f32.powf(-1.0 / 20.0);
        let peak: f32 = a
            .left
            .iter()
            .chain(a.right.iter())
            .map(|s| s.abs())
            .fold(0.0, f32::max);
        assert!(peak <= ceiling_lin + 1e-4, "peak protected, got {peak}");
        // Deterministic: a second identical run is bit-identical.
        let mut b = AudioBuffer48k {
            left: sine.clone(),
            right: sine,
            is_mono: true,
        };
        clean(&mut b, 80.0, -16.0, -1.0).expect("clean must succeed");
        assert_eq!(a.left, b.left);
        assert_eq!(a.right, b.right);
        // Bad params are rejected, not clamped silently.
        let mut c = AudioBuffer48k::silence(64);
        assert!(clean(&mut c, f64::NAN, -16.0, -1.0).is_err());
        assert!(clean(&mut c, 80.0, 5.0, -1.0).is_err());
        assert!(clean(&mut c, 80.0, -16.0, 3.0).is_err());
    }
}

#[inline]
fn rms(x: &[f32]) -> f64 {
    let sum: f64 = x.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum / (x.len() as f64)).sqrt()
}

fn remove_mean(x: &[f32]) -> Vec<f64> {
    let mean: f64 = x.iter().map(|&s| s as f64).sum::<f64>() / (x.len() as f64);
    x.iter().map(|&s| s as f64 - mean).collect()
}

fn total_energy(x: &[f64]) -> f64 {
    x.iter().map(|&s| s * s).sum()
}

fn decimate(x: &[f64], factor: usize) -> Vec<f64> {
    if factor <= 1 {
        return x.to_vec();
    }
    x.chunks(factor)
        .map(|c| c.iter().sum::<f64>() / (c.len() as f64))
        .collect()
}

/// Normalized cross-correlation at `lag`: pairs `a[i]` with `b[i + lag]`,
/// so a delayed `b` peaks at positive lag. `None` when the overlap is too
/// short or either side carries no energy there.
fn ncc(a: &[f64], b: &[f64], lag: i64, min_overlap: usize) -> Option<f64> {
    let n = a.len() as i64;
    let m = b.len() as i64;
    let lo = if lag < 0 { -lag } else { 0 };
    let hi = if lag < 0 {
        (m + lag).min(n)
    } else {
        (m - lag).min(n)
    };
    if hi - lo < min_overlap as i64 {
        return None;
    }
    let (lo, hi) = (lo as usize, hi as usize);
    let mut num = 0.0f64;
    let mut ea = 0.0f64;
    let mut eb = 0.0f64;
    for i in lo..hi {
        let x = a[i];
        let y = b[(i as i64 + lag) as usize];
        num += x * y;
        ea += x * x;
        eb += y * y;
    }
    if ea <= f64::MIN_POSITIVE || eb <= f64::MIN_POSITIVE {
        return None;
    }
    Some((num / (ea * eb).sqrt()).clamp(-1.0, 1.0))
}
