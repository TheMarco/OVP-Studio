//! Deterministic waveform-similarity overlap-add (WSOLA) on a 48 kHz grid.
//! Each fixed block starts at its nominal source position. Replaying at most
//! one block before a seek reproduces the same phase choices as a full render.
//! Both channels use the same shifts. Unity playback bypasses the stretcher.

pub const RESET_HOPS: i64 = 32;
/// Synthesis grain length in samples (covers ~21 ms at 48 kHz).
pub const GRAIN_LEN: i64 = 1024;
/// Grain radius on each side of the synthesis center.
pub const HALO_LOCAL: i64 = GRAIN_LEN / 2;
/// Synthesis hop: grain centers sit at multiples of this on the absolute
/// clip-local output grid.
pub const SYN_HOP: i64 = 256;
/// Snap search radius in source samples (covers a full period down to 50 Hz).
pub const SEARCH: i64 = 480;
/// Search + grain radius + lerp neighbour: source-side halo each side.
pub const HALO_SEARCH: i64 = SEARCH + HALO_LOCAL + 1;
/// Slowest supported constant retime factor.
pub const MIN_SPEED: f64 = 0.25;
/// Fastest supported constant retime factor.
pub const MAX_SPEED: f64 = 4.0;

/// Total extra source samples a window must carry beyond the nominal linear
/// span on each side for `speed` (grain radius scaled by speed plus
/// [`HALO_SEARCH`]).
#[inline]
pub fn halo_for_speed(speed: f64) -> i64 {
    ((HALO_LOCAL + SYN_HOP * RESET_HOPS) as f64 * speed).ceil() as i64 + HALO_SEARCH + SYN_HOP
}

/// True only for the exact unity factor, which bypasses retiming.
#[inline]
pub fn is_unity_speed(step: f64) -> bool {
    step == 1.0
}

/// Constant retime factors the stretcher qualifies for.
#[inline]
pub fn supported_speed(step: f64) -> bool {
    step.is_finite() && step >= MIN_SPEED && step <= MAX_SPEED
}

/// Hann window for an offset in `[-HALO_LOCAL, HALO_LOCAL]` (0 outside).
#[inline]
pub fn hann(offset: i64) -> f32 {
    if offset < -HALO_LOCAL || offset > HALO_LOCAL {
        return 0.0;
    }
    let x = (offset + HALO_LOCAL) as f64 / GRAIN_LEN as f64;
    (0.5 * (1.0 - (2.0 * std::f64::consts::PI * x).cos())) as f32
}

/// Grain indices whose grains overlap clip-local output `n`.
#[inline]
pub fn grains_for_output(n: i64) -> (i64, i64) {
    (n - HALO_LOCAL, n + HALO_LOCAL)
}

/// Inclusive grain index range covering clip-local output range `[lo, hi)`.
pub fn grain_range_for_locals(lo: i64, hi: i64) -> Option<(i64, i64)> {
    if hi <= lo {
        return None;
    }
    let k_min = div_ceil(lo - HALO_LOCAL, SYN_HOP).max(0);
    let k_max = div_floor(hi - 1 + HALO_LOCAL, SYN_HOP).max(-1);
    if k_max < k_min {
        None
    } else {
        Some((k_min, k_max))
    }
}

fn div_floor(a: i64, b: i64) -> i64 {
    let (q, r) = (a.div_euclid(b), a.rem_euclid(b));
    let _ = r;
    q
}

fn div_ceil(a: i64, b: i64) -> i64 {
    div_floor(a + b - 1, b)
}

/// Nominal (unsnapped) analysis center for grain `k`.
#[inline]
pub fn nominal_center(base: f64, speed: f64, k: i64) -> f64 {
    base + (k * SYN_HOP) as f64 * speed
}

/// Match the previous grain advanced by the synthesis hop. The score uses
/// normalized stereo error over the overlap, with a small distance penalty.
pub fn align(nominal: f64, previous: f64, sample: impl Fn(i64) -> Option<(f32, f32)>) -> f64 {
    let target = previous.round() as i64 + SYN_HOP;
    let origin = nominal.round() as i64;
    let mut reference = [(0.0f32, 0.0f32); 48];
    let mut power = 0.0;
    for (i, slot) in reference.iter_mut().enumerate() {
        *slot = sample(target + i as i64 * 5 - 240).unwrap_or_default();
        power += slot.0 * slot.0 + slot.1 * slot.1;
    }
    if power < 1e-10 {
        return nominal;
    }
    let score = |offset: i64| {
        let mut err = 0.0;
        let mut energy = power;
        for (i, &(a, b)) in reference.iter().enumerate() {
            let (l, r) = sample(origin + offset + i as i64 * 5 - 240).unwrap_or_default();
            err += (a - l) * (a - l) + (b - r) * (b - r);
            energy += l * l + r * r;
        }
        err / energy + 0.001 * (offset as f32 / SEARCH as f32).powi(2)
    };
    let mut best = (score(0), 0i64);
    for offset in (-SEARCH..=SEARCH).step_by(4) {
        let cost = score(offset);
        if cost < best.0 {
            best = (cost, offset);
        }
    }
    for offset in (best.1 - 3).max(-SEARCH)..=(best.1 + 3).min(SEARCH) {
        let cost = score(offset);
        if cost < best.0 {
            best = (cost, offset);
        }
    }
    (origin + best.1) as f64
}

/// Per-clip retime state: snapped analysis centers for grains
/// `k0..k0+snaps.len()`, each an absolute source sample position.
#[derive(Debug, Clone)]
pub struct StretchPlan {
    pub k0: i64,
    pub snaps: Vec<f64>,
}

impl StretchPlan {
    /// Snapped center for grain `k`, or `None` when outside the planned range.
    #[inline]
    pub fn center(&self, k: i64) -> Option<f64> {
        self.snaps.get((k - self.k0) as usize).copied()
    }
}
