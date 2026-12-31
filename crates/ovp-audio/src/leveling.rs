//! Offline stereo gain automation. Only 100 ms measurements survive each
//! mixer chunk, and the absolute clip clock is independent of playback seeks.
use super::{gated_integrated, AudioAnalyzer, AudioBuffer48k, ANALYZER_BLOCK, ANALYZER_STEP};

#[derive(Default)]
struct Block {
    energy: f64,
    peak: f64,
    count: usize,
}

impl Block {
    fn power(&self) -> f64 {
        self.energy / self.count as f64
    }
}

pub struct LevelMeter {
    filters: AudioAnalyzer,
    blocks: Vec<Block>,
}

impl Default for LevelMeter {
    fn default() -> Self {
        Self {
            filters: AudioAnalyzer::new(0),
            blocks: Vec::new(),
        }
    }
}

impl LevelMeter {
    pub fn push(&mut self, buf: &AudioBuffer48k) {
        let f = &mut self.filters;
        for (&l, &r) in buf.left.iter().zip(&buf.right) {
            if self.blocks.last().is_none_or(|b| b.count == ANALYZER_STEP) {
                self.blocks.push(Block::default());
            }
            let b = self.blocks.last_mut().unwrap();
            let (l, r) = (f64::from(l), f64::from(r));
            let kl = f.s2_l.process(f.s1_l.process(l));
            let kr = f.s2_r.process(f.s1_r.process(r));
            b.energy += kl * kl + kr * kr;
            b.count += 1;
            // Keep the FIR history across block boundaries. Include the raw
            // samples as well as the four interpolated true-peak phases.
            f.true_peak = l.abs().max(r.abs());
            f.observe_peak(l, r);
            b.peak = b.peak.max(f.true_peak);
        }
    }

    /// Linear-in-dB keys local to this clip. -50 LUFS gates room tone.
    /// Returns None for a silent or corrupt source.
    pub fn finish(mut self, target: f64, limit: f64) -> Option<Vec<(i64, f64)>> {
        let meter = &mut self.filters;
        let last = self.blocks.last_mut()?;
        for _ in 0..12 {
            meter.observe_peak(0., 0.);
        }
        last.peak = last.peak.max(meter.true_peak);
        let lufs = |z: f64| -0.691 + 10.0 * z.max(1e-20).log10();
        let active = |b: &Block| lufs(b.power()) > -50.;
        let blocks = self.blocks;
        let first = blocks.iter().position(active)?;
        if blocks.iter().any(|b| !b.energy.is_finite()) {
            return None;
        }
        let n = blocks.len();
        // Pool overlapping 400 ms loudness measurements over a short phrase
        // (3 seconds). A single syllable should not drive the whole curve.
        const WINDOW: usize = ANALYZER_BLOCK / ANALYZER_STEP;
        const PHRASE: usize = 3 * 48_000 / ANALYZER_STEP;
        let powers: Vec<_> = blocks
            .windows(WINDOW.min(n))
            .map(|window| {
                let energy = window.iter().map(|b| b.energy).sum::<f64>();
                let count = window.iter().map(|b| b.count).sum::<usize>();
                energy / count as f64
            })
            .collect();
        let gain_at = |i: usize| {
            // Include the window starting here for a little look-ahead.
            let start = i.saturating_sub(PHRASE - WINDOW);
            let end = (i + 1).min(powers.len());
            let audible = powers[start..end]
                .iter()
                .copied()
                .filter(|&z| lufs(z) > -50.);
            let level =
                gated_integrated(audible.collect()).unwrap_or_else(|| lufs(blocks[i].power()));
            (target - level).clamp(-limit, limit)
        };
        // Prime the first word even after a long lead-in. Hold the last
        // speech gain across gaps, independently of the peak safety limit.
        let mut desired = gain_at(first);
        let mut gains = Vec::with_capacity(n);
        for i in 0..n {
            if i > first && active(&blocks[i]) {
                desired = gain_at(i);
            }
            // Both sides of each interpolated segment must respect its
            // peak. Include the next block for FIR group delay. The safety
            // ceiling can attenuate more than the normal leveling range.
            let peak = blocks[i.saturating_sub(1)..(i + 2).min(n)]
                .iter()
                .map(|b| b.peak)
                .fold(1e-12, f64::max);
            let ceiling = -1.1 - 20.0 * peak.log10();
            gains.push(desired.min(ceiling).max(-96.));
        }
        // Offline look-ahead avoids abrupt attacks. Limit gain reduction
        // to 6 dB/s and recovery to 3 dB/s without lifting any ceiling.
        for i in (1..n).rev() {
            gains[i - 1] = gains[i - 1].min(gains[i] + 0.6);
        }
        for i in 1..n {
            gains[i] = gains[i].min(gains[i - 1] + 0.3);
        }
        Some(
            gains
                .into_iter()
                .enumerate()
                .map(|(i, g)| ((i * ANALYZER_STEP) as i64, g))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{analyze_audio, db_to_linear};

    fn apply(audio: &mut AudioBuffer48k, keys: &[(i64, f64)]) {
        for i in 0..audio.len() {
            let j = i / ANALYZER_STEP;
            let t = (i % ANALYZER_STEP) as f64 / ANALYZER_STEP as f64;
            let g = db_to_linear(keys[j].1 * (1. - t) + keys[(j + 1).min(keys.len() - 1)].1 * t);
            audio.left[i] *= g;
            audio.right[i] *= g;
        }
    }

    #[test]
    fn leveling_lifts_quiet_speech_without_pause_reset() {
        use std::f32::consts::TAU;
        // Different pitches, syllabic envelopes and 250–600 ms pauses.
        // Keep speech boundaries off the 100 ms measurement grid.
        let bursts = [
            (33_711, 196., 16_813),
            (28_933, 271., 24_917),
            (41_107, 143., 12_097),
            (25_297, 329., 28_799),
            (36_521, 233., 15_811),
            (30_113, 311., 0),
        ];
        let mut audio = AudioBuffer48k::silence(bursts.iter().map(|(n, _, gap)| n + gap).sum());
        let mut pauses = vec![];
        let mut start = 0;
        for (n, freq, gap) in bursts {
            for i in start..start + n {
                let t = i as f32 / 48_000.;
                let p = TAU * freq * t;
                let voice = p.sin() + 0.35 * (2.02 * p + 0.6).sin() + 0.15 * (3.01 * p + 2.1).sin();
                let s = 0.053 * voice * (0.65 + 0.35 * (TAU * 3.7 * t).sin());
                audio.left[i] = s;
                audio.right[i] = 0.85 * s;
            }
            if gap > 0 {
                pauses.push((start + n + gap / 2) / ANALYZER_STEP);
            }
            start += n + gap;
        }
        let integrated = |buf: &AudioBuffer48k| analyze_audio(buf, 0).integrated_lufs.unwrap();
        let before = integrated(&audio);
        for cap in [9., 18.] {
            let mut meter = LevelMeter::default();
            meter.push(&audio);
            let keys = meter.finish(-18., cap).unwrap();
            let mut leveled = audio.clone();
            apply(&mut leveled, &keys);
            let after = integrated(&leveled);
            let expected = (before + cap).min(-18.);
            eprintln!("{cap} dB cap: {before:.2} -> {after:.2} LUFS");
            assert!(
                (after - expected).abs() < 1.,
                "{before} -> {after}, expected {expected}"
            );
            for &j in &pauses {
                assert!(
                    keys[j].1 >= expected - before - 1.5,
                    "pause at {j}: {:?}",
                    keys[j]
                );
            }
        }
    }

    #[test]
    fn leveling_links_channels_limits_peaks_and_ignores_silence() {
        let mut audio = AudioBuffer48k::silence(48_000 * 12);
        let mut meter = LevelMeter::default();
        meter.push(&audio);
        assert_eq!(meter.finish(-18., 9.), None);
        for i in 0..audio.len() {
            let amp = match i / 48_000 {
                0..=4 => 0.03,
                5..=9 => 0.38,
                _ => 0.,
            };
            audio.left[i] = amp * (i as f32 * std::f32::consts::TAU / 48.).sin();
            audio.right[i] = -audio.left[i];
        }
        audio.right[48_000 * 4 - 1] = 0.99;
        let mut meter = LevelMeter::default();
        meter.push(&audio);
        let keys = meter.finish(-18., 9.).unwrap();
        assert!(keys[0].1 > 6. && keys[80].1 < -6.);
        assert!(keys[110].1 <= 0.);
        for k in keys.windows(2) {
            assert!((-0.60001..=0.30001).contains(&(k[1].1 - k[0].1)));
        }
        apply(&mut audio, &keys);
        assert!(analyze_audio(&audio, 0).true_peak_dbtp.unwrap() <= -1.);
    }
}
