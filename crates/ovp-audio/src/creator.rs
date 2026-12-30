//! Creator take helpers: alignment (`sync`), music ducking (`duck`) and
//! take cleanup (`clean`). All functions assume mono/stereo 48 kHz `f32`
//! audio and are deterministic for identical inputs.

use crate::{analyze_audio, AudioBuffer48k};
use ovp_format::{ErrorCode, OvpError, OvpResult};

use filmcraft_audio_dsp as filmcraft;

/// Analyze one bounded, verified 48 kHz clip. Playback uses ordinary OVP edits.
pub fn music_plan(samples: &[f32], target: i64) -> OvpResult<(f64, filmcraft::remix::Plan)> {
    let invalid =
        |e: filmcraft::remix::RemixError| OvpError::new(ErrorCode::InvalidInput, e.to_string());
    if !(1..=600 * 48_000).contains(&target) {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "Choose a duration up to ten minutes.",
        ));
    }
    let analysis = filmcraft::remix::analyze(&[samples], 48_000).map_err(invalid)?;
    let plan = plan_music_edits(&analysis, target).map_err(invalid)?;
    Ok((analysis.bpm, plan))
}

fn plan_music_edits(
    analysis: &filmcraft::remix::Analysis,
    target: i64,
) -> Result<filmcraft::remix::Plan, filmcraft::remix::RemixError> {
    use filmcraft::remix::{plan, Params, RemixError};
    let params = Params::default();
    match plan(analysis, target, params) {
        // A locally best first jump can leave no room for the second.
        // Try a single cut on the same beat grid, keeping both end guards.
        Err(RemixError::TargetTooShort) if target < analysis.len => plan(
            analysis,
            target,
            Params {
                segments: 0.,
                ..params
            },
        ),
        result => result,
    }
}

/// Sample rate every helper in this module assumes.
pub const SAMPLE_RATE_F64: f64 = 48_000.0;

/// Minimum normalized-correlation peak accepted by [`sync`].
const SYNC_MIN_CONFIDENCE: f64 = 0.30;
/// RMS below this counts as silence for [`sync`] (-80 dBFS).
const SYNC_SILENCE_RMS: f64 = 1e-4;
/// Nominal coarse search length for similar-sized recordings.
const SYNC_COARSE_BUDGET: usize = 8192;
/// Keep the search bounded when a short excerpt sits inside a long recording.
const SYNC_COARSE_PAIRS: usize = SYNC_COARSE_BUDGET * 4096;
/// Longer side at or above this prefers the robust FFT path.
const SYNC_FFT_MIN_SPAN: usize = 65_536;
/// Shorter side at or above this prefers the robust FFT path.
const SYNC_FFT_MIN_SHORT: usize = 16_384;

/// Align `take` against `reference` (both mono, 48 kHz).
///
/// Returns `(lag, confidence)`: `lag` is the timeline sample adjustment for
/// the second clip, so a `take` whose waveform is delayed relative to
/// `reference` yields a positive lag. `confidence` is the match strength in
/// `0..=1`. Longer inputs with enough shared overlap are matched with the
/// robust FilmCraft GCC-PHAT path ([`filmcraft::sync`]); shorter inputs keep
/// the original bounded decimated coarse grid refined at full resolution.
/// Silence on either side, weak or ambiguous matches, and lags beyond
/// `max_lag_samples` return `None`. Polarity is absorbed into the match, so
/// an inverted take still aligns; use [`sync_detailed`] to surface that.
pub fn sync(reference: &[f32], take: &[f32], max_lag_samples: usize) -> Option<(i64, f64)> {
    sync_detailed(reference, take, max_lag_samples).map(|(lag, confidence, _)| (lag, confidence))
}

/// Align like [`sync`] and also report polarity.
///
/// The third element is `true` when the take correlates negatively
/// (inverted polarity). The lag and confidence are identical to [`sync`]:
/// positive lag for a delayed take, confidence in `0..=1`, `None` for
/// silence and weak/ambiguous/out-of-bound matches.
pub fn sync_detailed(
    reference: &[f32],
    take: &[f32],
    max_lag_samples: usize,
) -> Option<(i64, f64, bool)> {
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
    // A millisecond of filtered sound at a clip edge can correlate almost
    // perfectly by chance. Require at least 5 ms, or half of a shorter take.
    let shorter = n.min(m);
    let min_overlap = (shorter / 8)
        .clamp(240, 4096)
        .min(shorter.div_ceil(2))
        .max(4);
    if n.max(m) >= SYNC_FFT_MIN_SPAN && n.min(m) >= SYNC_FFT_MIN_SHORT && max_lag >= 1024 {
        // The robust path is decisive on long inputs: an unreliable,
        // ambiguous or out-of-bound answer is `None`, never a legacy guess.
        return fft_sync(reference, take, &a, &b, max_lag, min_overlap);
    }
    legacy_sync(&a, &b, max_lag, min_overlap)
}

/// Robust alignment via [`filmcraft::sync`].
///
/// `filmcraft` reports `L` with `take[n] ~= reference[n + L]`, the opposite
/// sign of this module's lag (positive here means the take waveform is
/// delayed), so the answer is negated and re-checked against `max_lag`.
fn fft_sync(
    reference: &[f32],
    take: &[f32],
    a: &[f64],
    b: &[f64],
    max_lag: i64,
    min_overlap: usize,
) -> Option<(i64, f64, bool)> {
    let opts = filmcraft::sync::SyncOptions {
        max_lag: Some(max_lag),
        ..Default::default()
    };
    let found = filmcraft::sync::find_offset(reference, take, 48_000, &opts)?;
    if !found.reliable() {
        return None;
    }
    let lag = -found.lag;
    if lag.abs() > max_lag {
        return None;
    }
    let signed = ncc(a, b, lag, min_overlap, SYNC_SILENCE_RMS)?;
    if signed.abs() < SYNC_MIN_CONFIDENCE {
        return None;
    }
    Some((
        lag,
        signed.abs().clamp(0.0, 1.0),
        found.inverted || signed < 0.0,
    ))
}

#[derive(Clone, Copy, Default)]
struct SyncPeak {
    lag: i64,
    coefficient: f64,
    score: f64,
}

/// Keep each polarity's candidate through both search passes. The strongest
/// normal match can be far outside the inverted peak's refinement window.
fn sync_peaks(
    a: &[f64],
    b: &[f64],
    lags: impl Iterator<Item = i64>,
    min_overlap: usize,
    min_confidence: f64,
) -> [SyncPeak; 2] {
    // Averaging sample blocks attenuates even a clean signal. Apply the
    // silence floor only on the full-rate pass.
    let min_rms = if min_confidence == 0.0 {
        0.
    } else {
        SYNC_SILENCE_RMS
    };
    let mut peaks = [SyncPeak::default(); 2];
    for lag in lags {
        let Some(coefficient) = ncc(a, b, lag, min_overlap, min_rms) else {
            continue;
        };
        // Short overlaps give large accidental peaks, especially on filtered
        // speech. Require stronger evidence below 100 ms. Coarse candidates
        // are never filtered here, only at the original sample rate.
        let (lo, hi) = overlap(a.len(), b.len(), lag);
        let required = min_confidence * (4800. / (hi - lo) as f64).max(1.).sqrt();
        if coefficient.abs() < required.min(0.9) {
            continue;
        }
        let best = &mut peaks[usize::from(coefficient < 0.0)];
        let score = match_score(coefficient, a.len(), b.len(), lag);
        if score > best.score {
            *best = SyncPeak {
                lag,
                coefficient,
                score,
            };
        }
    }
    peaks
}

/// Bounded coarse-to-fine normalized cross-correlation.
fn legacy_sync(a: &[f64], b: &[f64], max_lag: i64, min_overlap: usize) -> Option<(i64, f64, bool)> {
    let (n, m) = (a.len(), b.len());
    let mut factor: usize = 1;
    while n.max(m) / factor > SYNC_COARSE_BUDGET && factor < (1 << 20) {
        factor *= 2;
    }
    while max_lag / factor as i64 > 2048 && n.max(m) / (factor * 2) >= 256 {
        factor *= 2;
    }
    // Decimating solely by the longer clip can leave only a few dozen
    // points in the excerpt. Retain at least 256 when the work budget allows.
    while factor > 1 && n.min(m) / factor < 256 {
        let finer = factor / 2;
        let positions = (max_lag as usize).div_ceil(finer) * 2 + 1;
        if positions.saturating_mul(n.min(m).div_ceil(finer)) > SYNC_COARSE_PAIRS {
            break;
        }
        factor = finer;
    }

    let [normal, inverted] = if factor == 1 {
        sync_peaks(
            a,
            b,
            -max_lag..=max_lag,
            min_overlap.max(4),
            SYNC_MIN_CONFIDENCE,
        )
    } else {
        // The closest coarse bin can lie just beyond a non-aligned bound.
        // The refinement below still enforces the exact limit.
        let max_coarse = (max_lag as usize).div_ceil(factor) as i64;
        let coarse = sync_peaks(
            &decimate(a, factor),
            &decimate(b, factor),
            -max_coarse..=max_coarse,
            (min_overlap / factor).clamp(4, 4096),
            0.0,
        );
        let span = 2 * factor as i64 + 8;
        let lags = coarse.into_iter().filter(|p| p.score > 0.0).flat_map(|p| {
            let center = p.lag * factor as i64;
            (center - span).max(-max_lag)..=(center + span).min(max_lag)
        });
        sync_peaks(a, b, lags, min_overlap, SYNC_MIN_CONFIDENCE)
    };

    // match_score is squared. Require a 10% lead in overlap-weighted
    // correlation before reporting an inversion, and keep ties normal.
    let best = if inverted.score.sqrt() > 1.10 * normal.score.sqrt() {
        inverted
    } else {
        normal
    };
    (best.score > 0.0).then_some((best.lag, best.coefficient.abs(), best.coefficient < 0.0))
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
        attack_ms.clamp(0.5, 5000.0)
    } else {
        10.0
    };
    let release_ms = if release_ms.is_finite() {
        release_ms.clamp(0.5, 10_000.0)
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

    // Compress as we go. A ten-minute overlap would otherwise need
    // another 230 MB just for the per-sample gains.
    let quant = |g: f64| ((g * 10.0).round() / 10.0).clamp(-depth, 0.0);
    let delta = DUCK_MIN_DELTA_DB.min(depth * 0.5);
    let mut keys = Vec::new();
    let mut last_idx = 0;
    let mut last_g = 0.0;
    let mut held_until = 0;
    let mut env = 0.0f64;
    for (i, &s) in voice.iter().enumerate() {
        let x = (s as f64).abs();
        env += if x >= env { attack_c } else { release_c } * (x - env);
        let t = ((env - lo) / (hi - lo)).clamp(0.0, 1.0);
        let smooth = t * t * (3.0 - 2.0 * t);
        let g = -depth * smooth;
        if (g - last_g).abs() < 0.05 {
            held_until = i;
        }
        // A final fraction of a dB can be below the normal key threshold.
        // Still land exactly on unity or full depth when a ramp ends.
        let reached_limit = (t == 0.0 || t == 1.0) && quant(g) != last_g;
        if i == 0
            || i == voice.len() - 1
            || (i - last_idx >= DUCK_MIN_SPACING && (reached_limit || (g - last_g).abs() >= delta))
        {
            // Keep the end of a plateau. Otherwise the linear segment to
            // the next attack fades down across the preceding silence.
            let hold = held_until.min(i.saturating_sub(DUCK_MIN_SPACING));
            let next = quant(g);
            if hold >= last_idx + DUCK_MIN_SPACING && next != last_g {
                keys.push((hold as i64, last_g));
            }
            keys.push((i as i64, next));
            last_idx = i;
            held_until = i;
            last_g = next;
        }
    }
    if !keys.iter().any(|&(_, g)| g < 0.0) {
        return Vec::new();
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

    #[test]
    fn music_plan_keeps_a_valid_single_join_when_two_joins_do_not_fit() {
        use filmcraft::remix::{Analysis, RemixError};
        // A strong match at beat 12 -> 17 leaves four seconds to split.
        // Slightly late beats rule out a second join with both ends intact.
        let mut beats: Vec<_> = (0..32).map(|i| i * 24_000).collect();
        beats[21] += 1_000;
        beats[28] += 1_000;
        let mut sim = vec![0.; 32 * 32];
        for i in 8..16 {
            sim[i * 32 + i + 5] = 1.;
            sim[(i + 5) * 32 + i] = 1.;
        }
        let analysis = Analysis {
            sample_rate: 48_000,
            len: 16 * 48_000,
            beats,
            period: 24_000.,
            bpm: 120.,
            sim,
        };
        let plan = plan_music_edits(&analysis, 10 * 48_000).unwrap();
        assert_eq!(plan.pieces.len(), 2);
        assert_eq!(plan.len(), 10 * 48_000);
        assert_eq!(plan.pieces[0].src, 0);
        assert_eq!(plan.pieces[1].src + plan.pieces[1].len, analysis.len);
        assert_eq!(
            plan_music_edits(&analysis, 3 * 48_000),
            Err(RemixError::TargetTooShort)
        );
    }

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
    fn sync_short_requires_a_clear_inverted_peak_over_a_normal_match() {
        let reference = noise(16_384, 317);
        // Keep the peaks farther apart than the fine-search window.
        for (strength, expected) in [(1.02, (0, false)), (1.6, (128, true))] {
            let mut take = reference.clone();
            for (sample, delayed) in take[128..].iter_mut().zip(&reference) {
                *sample -= strength * delayed;
            }
            let (lag, _, inverted) = sync_detailed(&reference, &take, 256).unwrap();
            assert_eq!((lag, inverted), expected, "inverted strength {strength}");
        }
    }

    #[test]
    fn sync_short_prefers_a_full_match_over_an_inverted_edge() {
        let reference = noise(2048, 317);
        let mut take = reference.clone();
        // The last eighth is an inverted repeat of the opening. Looking only
        // at that small overlap yields a stronger but spurious negative peak.
        for i in 0..256 {
            take[1792 + i] = -reference[i];
        }
        let (lag, _, inverted) = sync_detailed(&reference, &take, 1792).unwrap();
        assert_eq!((lag, inverted), (0, false));
    }

    #[test]
    fn sync_advanced_short_take_can_use_its_entire_overlap() {
        let reference = noise(4096, 317);
        let (lag, _, inverted) = sync_detailed(&reference, &reference[2300..], 2400).unwrap();
        assert_eq!((lag, inverted), (-2300, false));
    }

    #[test]
    fn sync_preserves_quiet_recordings_through_coarse_search() {
        let reference: Vec<_> = noise(31_000, 27853)
            .into_iter()
            .map(|s| s * 0.0005)
            .collect();
        let start = reference.len() / 3;
        let (lag, _) = sync(&reference, &reference[start..], reference.len()).unwrap();
        assert_eq!(lag, -(start as i64));
    }

    #[test]
    fn sync_finds_a_short_excerpt_at_the_exact_search_limit() {
        let reference = noise(106_991, 224);
        let take: Vec<_> = reference[27_039..30_382]
            .iter()
            .map(|s| -0.75 * s)
            .collect();
        let (lag, confidence, inverted) = sync_detailed(&reference, &take, 27_039).unwrap();
        assert_eq!((lag, inverted), (-27_039, true));
        assert!(confidence > 0.99);
    }

    #[test]
    fn sync_scores_the_shared_audio_independently_of_the_surrounding_level() {
        let mut reference = noise(13_734, 7578);
        let excerpt = 12_044..12_544;
        for s in &mut reference[excerpt.clone()] {
            *s = 0.5 + *s * 0.1;
        }
        let take = &reference[excerpt];
        let (lag, strength, inverted) = sync_detailed(&reference, take, reference.len()).unwrap();
        assert_eq!((lag, inverted), (-12_044, false));
        assert!(strength > 0.999);
    }

    #[test]
    fn sync_rejects_a_short_accidental_match_between_unrelated_filtered_takes() {
        let filtered = |n, seed, passes| {
            let mut samples = noise(n, seed);
            for _ in 0..passes {
                let mut last = 0.;
                for v in &mut samples {
                    last = (last * 3. + *v) * 0.25;
                    *v = last;
                }
            }
            samples
        };
        for (n, m, seed, passes) in [
            (6507, 5697, 468u64, 2),
            (76384, 2387, 37999, 3),
            (6754, 500, 145821, 3),
        ] {
            let reference = filtered(n, seed + 99, passes);
            let take = filtered(m, !seed, passes);
            assert_eq!(sync_detailed(&reference, &take, n), None);
        }
    }

    #[test]
    fn sync_inverted_delayed_take_reports_positive_lag() {
        // Short path: polarity is absorbed, the lag sign is kept.
        let reference = noise(20_000, 0x1234_5678);
        let delay = 137i64;
        let mut take = vec![0.0f32; 20_000];
        for (i, s) in reference[..20_000 - delay as usize].iter().enumerate() {
            take[delay as usize + i] = -s;
        }
        let (lag, conf, inverted) =
            sync_detailed(&reference, &take, 2000).expect("inverted take must match");
        assert_eq!(lag, delay, "delayed take stays positive");
        assert!(conf > 0.7, "strong match, got {conf}");
        assert!((0.0..=1.0).contains(&conf));
        assert!(inverted, "negated take must flag inversion");
        // Long path (robust FFT): same lag, same flag, creator sign.
        let reference = noise(120_000, 0xabcdef);
        let delay = 5000i64;
        let mut take = vec![0.0f32; 120_000];
        for (i, s) in reference[..120_000 - delay as usize].iter().enumerate() {
            take[delay as usize + i] = -s;
        }
        let (lag, conf, inverted) =
            sync_detailed(&reference, &take, 8000).expect("long inverted take must match");
        assert_eq!(
            lag, delay,
            "FFT lag keeps creator sign (opposite of upstream)"
        );
        assert!(conf > 0.5, "got {conf}");
        assert!((0.0..=1.0).contains(&conf));
        assert!(inverted);
    }

    #[test]
    fn sync_rejects_unrelated_and_out_of_bound_lags() {
        // Independent long inputs share no alignment: weak, must be rejected.
        let reference = noise(100_000, 0x1e55);
        let other = noise(100_000, 0x5eed);
        assert!(sync(&reference, &other, 8000).is_none());
        // True delay beyond max_lag: the final answer stays bounded.
        let reference = noise(120_000, 0x51ab);
        let mut take = vec![0.0f32; 120_000];
        take[5000..].copy_from_slice(&reference[..115_000]);
        assert!(sync(&reference, &take, 1000).is_none());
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
    fn duck_uses_the_editors_full_attack_and_release_ranges() {
        let mut voice = vec![0.5; 48_000];
        let slow = duck(&voice, 12.0, 5000.0, 320.0);
        // After 1/5 of an attack time constant the envelope is 18.1%
        // of peak, roughly halfway between the 7.5% and 30% gates.
        let gain = duck_level_at(&slow, 47_999);
        assert!((-5.7..-5.2).contains(&gain), "{gain}");

        voice.resize(9 * 48_000, 0.0);
        let slow = duck(&voice, 12.0, 1.0, 10_000.0);
        // Eight seconds into a ten-second release the detector is still
        // at 44.9% of peak, above the fully ducked gate.
        assert_eq!(duck_level_at(&slow, 9 * 48_000 - 1), -12.0);
        let fast = duck(&voice, 12.0, 1.0, 1.0);
        assert_eq!(duck_level_at(&fast, 48_000 + 480), 0.0);
    }

    #[test]
    fn duck_leaves_silence_before_and_between_bursts_at_unity() {
        let mut voice = vec![0.0; 4 * 48_000];
        voice[3 * 48_000..].fill(0.5);
        let keys = duck(&voice, 12.0, 1.0, 100.0);
        assert_eq!(duck_level_at(&keys, 2 * 48_000), 0.0);
        assert_eq!(duck_level_at(&keys, 3 * 48_000 + 480), -12.0);
        voice[..48_000].fill(0.5);
        let keys = duck(&voice, 6.0, 1.0, 80.0);
        assert_eq!(duck_level_at(&keys, 2 * 48_000), 0.0);
        assert!(duck(&[0.002; 4800], 12.0, 80.0, 320.0).is_empty());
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

fn overlap(n: usize, m: usize, lag: i64) -> (i64, i64) {
    // Both indices must be in bounds: 0 <= i < n and 0 <= i + lag < m.
    ((-lag).max(0), (m as i64 - lag).min(n as i64))
}

// Rank by squared correlation times the number of supporting pairs. A
// coincidental edge match may have a perfect coefficient on very few samples.
// Keep the signed, unweighted coefficient for confidence and polarity.
fn match_score(ncc: f64, n: usize, m: usize, lag: i64) -> f64 {
    let (lo, hi) = overlap(n, m, lag);
    ncc * ncc * (hi - lo) as f64
}

/// Normalized cross-correlation at `lag`: pairs `a[i]` with `b[i + lag]`,
/// so a delayed `b` peaks at positive lag. `None` when the overlap is too
/// short or either side carries no energy there.
fn ncc(a: &[f64], b: &[f64], lag: i64, min_overlap: usize, min_rms: f64) -> Option<f64> {
    let (lo, hi) = overlap(a.len(), b.len(), lag);
    if hi - lo < min_overlap as i64 {
        return None;
    }
    let (lo, hi) = (lo as usize, hi as usize);
    let mut num = 0.0f64;
    let mut ea = 0.0f64;
    let mut eb = 0.0f64;
    let mut sum_a = 0.0;
    let mut sum_b = 0.0;
    for i in lo..hi {
        let x = a[i];
        let y = b[(i as i64 + lag) as usize];
        sum_a += x;
        sum_b += y;
        num += x * y;
        ea += x * x;
        eb += y * y;
    }
    // A whole recording's mean can be far from the mean of its excerpt.
    // Center both sides over the actual pairs, including at the search edges.
    let count = (hi - lo) as f64;
    num -= sum_a * sum_b / count;
    ea -= sum_a * sum_a / count;
    eb -= sum_b * sum_b / count;
    let silence = count * min_rms * min_rms;
    if ea <= silence || eb <= silence {
        return None;
    }
    Some((num / (ea * eb).sqrt()).clamp(-1.0, 1.0))
}
