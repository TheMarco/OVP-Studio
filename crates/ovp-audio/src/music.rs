//! Pure-std streaming music analysis over 48 kHz stereo PCM samples.
//!
//! The analyzer never retains raw audio: [`MusicAnalyzer::push`] mixes each
//! chunk down to mono, keeps only the unfinished tail (< 960 samples), and
//! immediately folds every complete 960-sample hop into one [`Feature`]
//! frame. That yields exactly 50 frames per second.
//!
//! # Algorithms
//!
//! * **Frames:** each hop is Hann-windowed and projected onto 48
//!   log-spaced DFT frequencies from 40 Hz to 16 kHz (direct DFT, no FFT
//!   dependency). Magnitudes are scaled to an amplitude estimate
//!   (`mag * 4 / N`, exact for a bin-centred sine under a Hann window) and
//!   compressed with `a / (a + 1)` into `[0, 1]`.
//! * **Envelopes:** every band runs through an attack/release follower
//!   (attack 0.7, release 0.06 per frame), so percussive hits register fast
//!   while the decay trails naturally. `kick`/`snare`/`hat` are means of
//!   the low (40-145 Hz), mid (300 Hz-1.4 kHz), and high (3.9-16 kHz)
//!   smoothed bands.
//! * **Onsets/beats:** combine adaptive spectral flux with peak picking on per-hop RMS against twice the median
//!   of the previous 8 frames, with an absolute floor (0.008) and a local
//!   maximum requirement plus 0.16 s minimum spacing. Each beat is reported
//!   at the refined peak-sample offset (`frame_start + argmax|x|`), i.e.
//!   the actual transient, never a quantised grid position, so clock drift
//!   cannot accumulate.
//! * **Tempo:** median inter-onset interval converted with
//!   `bpm = 60 * 48000 / median_ioi`, octave-folded into 50-200 BPM and
//!   rejected (0.0) when fewer than 4 onsets exist or the interval
//!   coefficient of variation exceeds 0.3. Only measured transients are
//!   returned, so silence, short clips, and steady sine waves produce no
//!   fake beats.
//! * **Sections:** mean RMS over 1 s blocks; a rise of >= 1.8x opens a
//!   `"drop"`, a fall of >= 1.8x opens a `"break"`, a change of >= 1.35x
//!   opens a `"section"`. The track always starts with `"intro"` at 0.

/// Fixed sample rate this analyzer is designed for.
pub const SAMPLE_RATE_HZ: f32 = 48_000.0;
/// Samples per analysis hop: 960 at 48 kHz == exactly 50 frames/second.
pub const HOP_SAMPLES: usize = 960;
/// Number of log-spaced frequency bands per frame.
pub const NUM_BANDS: usize = 48;

const FMIN_HZ: f32 = 40.0;
const FMAX_HZ: f32 = 16_000.0;
const ATTACK: f32 = 0.7;
const RELEASE: f32 = 0.06;
const NOISE_FLOOR: f32 = 0.008;
const ONSET_RATIO: f32 = 2.0;
const MIN_ONSET_GAP_FRAMES: usize = 8;
const SECTION_BLOCK_FRAMES: usize = 50;

/// One analysis boundary with a coarse structural label.
#[derive(Debug, Clone)]
pub struct Section {
    /// Sample offset of the section start.
    pub sample: u64,
    /// e.g. `"intro"`, `"drop"`, `"break"`, `"section"`.
    pub kind: String,
}

/// Per-frame (≈50 Hz) timbral/energy descriptor. All floats are in `[0, 1]`.
#[derive(Debug, Clone)]
pub struct Feature {
    /// Sample offset of the first sample in this hop.
    pub sample: u64,
    /// Root-mean-square level of the hop.
    pub rms: f32,
    /// Low-band energy (40-145 Hz).
    pub kick: f32,
    /// Mid-band energy (300 Hz-1.4 kHz).
    pub snare: f32,
    /// High-band energy (3.9-16 kHz).
    pub hat: f32,
    /// 48 log-spaced band energies, low to high frequency.
    pub bands: [f32; NUM_BANDS],
}

/// Final result of analysing a whole stream.
#[derive(Debug, Clone)]
pub struct MusicReport {
    /// Estimated tempo in BPM, or 0.0 when no regular pulse was found.
    pub bpm: f32,
    /// Sample offsets of measured transients (never synthesised grid points).
    pub beats: Vec<u64>,
    /// Structural boundaries, starting with `"intro"` at 0 when non-empty.
    pub sections: Vec<Section>,
    /// One entry per 960-sample hop (≈50 Hz).
    pub frames: Vec<Feature>,
}

#[derive(Debug)]
struct PendingFrame {
    sample: u64,
    rms: f32,
    kick: f32,
    snare: f32,
    hat: f32,
    bands: [f32; NUM_BANDS],
    peak: u64,
}

/// Streaming music analyzer. Feed 48 kHz stereo with [`push`](Self::push),
/// collect the result with [`finish`](Self::finish).
#[derive(Debug)]
pub struct MusicAnalyzer {
    pending: Vec<f32>,
    consumed: u64,
    frames: Vec<PendingFrame>,
    env: [f32; NUM_BANDS],
}

impl MusicAnalyzer {
    /// Create a fresh analyzer.
    pub fn new() -> Self {
        Self {
            pending: Vec::new(),
            consumed: 0,
            frames: Vec::new(),
            env: [0.0; NUM_BANDS],
        }
    }

    /// Push one chunk of stereo samples. `left`/`right` may differ in
    /// length (the overlap is used) and chunks may split at any point:
    /// frames stay hop-aligned because only whole 960-sample hops are
    /// consumed and the remainder is buffered.
    pub fn push(&mut self, left: &[f32], right: &[f32]) {
        for (&l, &r) in left.iter().zip(right) {
            let sample = 0.5 * (l + r);
            self.pending
                .push(if sample.is_finite() { sample } else { 0. });
            if self.pending.len() == HOP_SAMPLES {
                let mut block = std::mem::take(&mut self.pending);
                self.ingest(&block);
                block.clear();
                self.pending = block;
            }
        }
    }

    /// Consume the analyzer and return the full report. A trailing partial
    /// hop is zero-padded into one final frame so short inputs still yield
    /// a frame; fully empty input yields empty `frames`/`beats`/`sections`.
    pub fn finish(mut self) -> MusicReport {
        if !self.pending.is_empty() {
            let mut block = vec![0.0f32; HOP_SAMPLES];
            let n = self.pending.len().min(HOP_SAMPLES);
            block[..n].copy_from_slice(&self.pending[..n]);
            self.pending.clear();
            self.ingest(&block);
        }
        let frames: Vec<Feature> = self
            .frames
            .iter()
            .map(|f| Feature {
                sample: f.sample,
                rms: f.rms,
                kick: f.kick,
                snare: f.snare,
                hat: f.hat,
                bands: f.bands,
            })
            .collect();
        let beats = detect_onsets(&self.frames);
        let bpm = estimate_bpm(&beats);
        let sections = detect_sections(&self.frames);
        MusicReport {
            bpm,
            beats,
            sections,
            frames,
        }
    }

    fn ingest(&mut self, block: &[f32]) {
        debug_assert_eq!(block.len(), HOP_SAMPLES);
        let n = HOP_SAMPLES as f32;
        let mut sum = 0.0f32;
        let mut peak_idx = 0usize;
        let mut peak_val = 0.0f32;
        for (i, &x) in block.iter().enumerate() {
            sum += x * x;
            let a = x.abs();
            if a > peak_val {
                peak_val = a;
                peak_idx = i;
            }
        }
        let rms = (sum / n).sqrt().clamp(0.0, 1.0);

        // Cache the 48 fixed Hann-windowed kernels. Running trig for every
        // sample of a full song was much more expensive than the dot products.
        static BASIS: std::sync::OnceLock<Vec<Vec<(f32, f32)>>> = std::sync::OnceLock::new();
        let basis = BASIS.get_or_init(|| {
            (0..NUM_BANDS)
                .map(|k| {
                    let freq =
                        FMIN_HZ * (FMAX_HZ / FMIN_HZ).powf(k as f32 / (NUM_BANDS - 1) as f32);
                    let step = std::f32::consts::TAU * freq / SAMPLE_RATE_HZ;
                    (0..HOP_SAMPLES)
                        .map(|i| {
                            let w = 0.5
                                - 0.5
                                    * (std::f32::consts::TAU * i as f32 / (HOP_SAMPLES - 1) as f32)
                                        .cos();
                            let (s, c) = (step * i as f32).sin_cos();
                            (w * c, w * s)
                        })
                        .collect()
                })
                .collect()
        });
        let mut bands = [0.0f32; NUM_BANDS];
        for (k, filter) in basis.iter().enumerate() {
            let (mut re, mut im) = (0.0, 0.0);
            for (&x, &(c, s)) in block.iter().zip(filter) {
                re += x * c;
                im += x * s;
            }
            let mag = (re * re + im * im).sqrt();
            let amp = mag * 4.0 / n;
            let target = (amp / (amp + 1.0)).clamp(0.0, 1.0);
            let e = self.env[k];
            self.env[k] = if target > e {
                e + ATTACK * (target - e)
            } else {
                e + RELEASE * (target - e)
            }
            .clamp(0.0, 1.0);
            bands[k] = self.env[k];
        }

        let kick = mean(&bands[0..10]);
        let snare = mean(&bands[16..28]);
        let hat = mean(&bands[36..48]);
        self.frames.push(PendingFrame {
            sample: self.consumed,
            rms,
            kick,
            snare,
            hat,
            bands,
            peak: self.consumed + peak_idx as u64,
        });
        self.consumed += HOP_SAMPLES as u64;
    }
}

impl Default for MusicAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

fn mean(xs: &[f32]) -> f32 {
    if xs.is_empty() {
        return 0.0;
    }
    xs.iter().sum::<f32>() / xs.len() as f32
}

fn frame_median(frames: &[PendingFrame], upto: usize, width: usize) -> f32 {
    let start = upto.saturating_sub(width);
    let mut v: Vec<f32> = frames[start..upto].iter().map(|f| f.rms).collect();
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v[v.len() / 2]
}

fn detect_onsets(frames: &[PendingFrame]) -> Vec<u64> {
    // A lone frame carries no neighbourhood, so no transient can be claimed.
    if frames.len() < 2 {
        return Vec::new();
    }
    let mut beats = Vec::new();
    let mut last: Option<usize> = None;
    for i in 0..frames.len() {
        let rms = frames[i].rms;
        if rms < NOISE_FLOOR {
            continue;
        }
        // Background comes from earlier frames; frame 0 has no past, so it
        // is judged against the frames after it. This kills the startup
        // false positive (stream start looks like a rise from nothing)
        // while still catching a real click at sample 0, which the
        // following silence confirms via the drop check below.
        let bg = if i > 0 {
            frame_median(frames, i, 8)
        } else {
            forward_median(frames, i, 8)
        }
        .max(NOISE_FLOOR);
        let prev_ok = i == 0 || rms >= frames[i - 1].rms;
        // A genuine transient must decay afterwards; a steady tone never
        // drops, which is what rejects sine waves frame by frame.
        let drop_ok = i + 1 >= frames.len() || rms > 1.5 * frames[i + 1].rms;
        if rms > ONSET_RATIO * bg && rms - bg > NOISE_FLOOR && prev_ok && drop_ok {
            if last.map_or(true, |l| i - l >= MIN_ONSET_GAP_FRAMES) {
                beats.push(frames[i].peak);
                last = Some(i);
            }
        }
    }
    // Sustain and compression can hide the amplitude drop of a drum hit.
    // Compare positive spectral changes against a local baseline and keep
    // their original timestamps. Strong narrow transients take precedence.
    let mut flux = vec![0f32; frames.len()];
    for (i, window) in frames.windows(2).enumerate() {
        let (a, b) = (&window[0], &window[1]);
        let bands: f32 = b
            .bands
            .iter()
            .zip(a.bands)
            .enumerate()
            .map(|(j, (&new, old))| (new - old).max(0.) * if j < 10 { 1.4 } else { 1. })
            .sum();
        flux[i + 1] = bands + 0.8 * (b.rms - a.rms).max(0.);
    }
    let mut candidates = Vec::new();
    for (i, &v) in flux.iter().enumerate().skip(4) {
        if v < 0.025 || frames[i].rms < NOISE_FLOOR {
            continue;
        }
        let region = &flux[i.saturating_sub(12)..(i + 13).min(flux.len())];
        if v < mean(region) * 1.85 || v < flux[i - 1] || flux.get(i + 1).is_some_and(|&x| x > v) {
            continue;
        }
        candidates.push((frames[i].peak, v));
    }
    // Rank competing peaks without snapping them to a constant-BPM clock.
    let mut accepted = std::collections::BTreeSet::from_iter(beats);
    candidates.sort_by(|a, b| b.1.total_cmp(&a.1));
    let gap = (MIN_ONSET_GAP_FRAMES * HOP_SAMPLES) as u64;
    for (sample, _) in candidates {
        if accepted
            .range(sample.saturating_sub(gap)..=sample + gap)
            .next()
            .is_none()
        {
            accepted.insert(sample);
        }
    }
    accepted.into_iter().collect()
}

fn forward_median(frames: &[PendingFrame], from: usize, width: usize) -> f32 {
    let end = (from + 1 + width).min(frames.len());
    let mut v: Vec<f32> = frames[from + 1..end].iter().map(|f| f.rms).collect();
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v[v.len() / 2]
}

fn estimate_bpm(beats: &[u64]) -> f32 {
    if beats.len() < 4 {
        return 0.0;
    }
    let mut iois: Vec<f32> = beats.windows(2).map(|w| (w[1] - w[0]) as f32).collect();
    iois.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = if iois.len() % 2 == 1 {
        iois[iois.len() / 2]
    } else {
        0.5 * (iois[iois.len() / 2 - 1] + iois[iois.len() / 2])
    };
    if median <= 0.0 {
        return 0.0;
    }
    let mean_ioi = iois.iter().sum::<f32>() / iois.len() as f32;
    let var = iois
        .iter()
        .map(|x| (x - mean_ioi) * (x - mean_ioi))
        .sum::<f32>()
        / iois.len() as f32;
    if mean_ioi > 0.0 && var.sqrt() / mean_ioi > 0.3 {
        return 0.0;
    }
    let mut bpm = 60.0 * SAMPLE_RATE_HZ / median;
    while bpm < 50.0 {
        bpm *= 2.0;
    }
    while bpm > 200.0 {
        bpm /= 2.0;
    }
    if !(40.0..=220.0).contains(&bpm) {
        return 0.0;
    }
    bpm
}

fn detect_sections(frames: &[PendingFrame]) -> Vec<Section> {
    if frames.is_empty() {
        return Vec::new();
    }
    let mut sections = vec![Section {
        sample: frames[0].sample,
        kind: "intro".to_string(),
    }];
    let mut b = 1usize;
    let mut prev = block_energy(frames, 0);
    while b * SECTION_BLOCK_FRAMES < frames.len() {
        let cur = block_energy(frames, b);
        let ratio = cur / prev.max(1e-6);
        let kind = if cur.max(prev) < NOISE_FLOOR {
            None
        } else if ratio >= 1.8 {
            Some("drop")
        } else if ratio <= 1.0 / 1.8 {
            Some("break")
        } else if ratio >= 1.35 || ratio <= 1.0 / 1.35 {
            Some("section")
        } else {
            None
        };
        if let Some(kind) = kind {
            sections.push(Section {
                sample: frames[b * SECTION_BLOCK_FRAMES].sample,
                kind: kind.to_string(),
            });
            if sections.len() >= 16 {
                break;
            }
        }
        prev = cur;
        b += 1;
    }
    sections
}

fn block_energy(frames: &[PendingFrame], block: usize) -> f32 {
    let start = block * SECTION_BLOCK_FRAMES;
    let end = ((block + 1) * SECTION_BLOCK_FRAMES).min(frames.len());
    mean(&frames[start..end].iter().map(|f| f.rms).collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: usize = 48_000;

    fn render_click_track(secs: usize, period: usize) -> (Vec<f32>, Vec<f32>) {
        let n = secs * SR;
        let mut mono = vec![0.0f32; n];
        let mut t = 0usize;
        while t < n {
            mono[t] = 1.0;
            if t + 1 < n {
                mono[t + 1] = 0.5;
            }
            t += period;
        }
        (mono.clone(), mono)
    }

    fn render_sine(freq: f32, secs: usize, amp: f32) -> (Vec<f32>, Vec<f32>) {
        let n = secs * SR;
        let mono: Vec<f32> = (0..n)
            .map(|i| amp * (2.0 * std::f32::consts::PI * freq * i as f32 / SR as f32).sin())
            .collect();
        (mono.clone(), mono)
    }

    fn feed(an: &mut MusicAnalyzer, left: &[f32], right: &[f32], chunk: usize) {
        let mut i = 0;
        while i < left.len() {
            let j = (i + chunk).min(left.len());
            an.push(&left[i..j], &right[i..j]);
            i = j;
        }
    }

    #[test]
    fn click_120bpm_detected() {
        // 120 BPM == one click every 24000 samples at 48 kHz.
        let (l, r) = render_click_track(4, 24_000);
        let mut an = MusicAnalyzer::new();
        feed(&mut an, &l, &r, 1000); // odd chunk size crosses hop boundaries
        let rep = an.finish();
        assert!((rep.bpm - 120.0).abs() < 2.0, "bpm={}", rep.bpm);
        assert_eq!(rep.beats.len(), 8, "beats={:?}", rep.beats);
        for (i, &b) in rep.beats.iter().enumerate() {
            let expect = (i * 24_000) as u64;
            assert!(
                b.abs_diff(expect) <= 1000,
                "beat {i} at {b}, expected {expect}"
            );
        }
        assert_eq!(rep.frames.len(), 200);
        assert_eq!(rep.sections.len(), 1);
        assert_eq!(rep.sections[0].kind, "intro");
        for f in &rep.frames {
            assert!((0.0..=1.0).contains(&f.rms));
            for &v in f.bands.iter() {
                assert!((0.0..=1.0).contains(&v));
            }
        }
    }

    #[test]
    fn moving_beats_over_a_sustained_bed() {
        let (mut l, _) = render_sine(440., 5, 0.22);
        let mut starts = vec![];
        let mut at = 10_560usize;
        for beat in 0..9 {
            starts.push(at as u64);
            for j in 0..6000 {
                l[at + j] += 0.33
                    * (1. - j as f32 / 6000.)
                    * (j as f32 * std::f32::consts::TAU * 88. / 48000.).sin();
            }
            at += 24000 + beat * 240;
        }
        let mut a = MusicAnalyzer::new();
        feed(&mut a, &l, &l, 1553);
        let m = a.finish();
        assert!(
            starts
                .iter()
                .all(|s| m.beats.iter().any(|t| t.abs_diff(*s) < 1600)),
            "{:?}",
            m.beats
        );
        assert!((110.0..125.).contains(&m.bpm), "{} {:?}", m.bpm, m.beats);
    }

    #[test]
    fn chunking_is_invariant() {
        let (l, r) = render_click_track(2, 24_000);
        let mut a = MusicAnalyzer::new();
        feed(&mut a, &l, &r, 997);
        let mut b = MusicAnalyzer::new();
        b.push(&l, &r);
        let (ra, rb) = (a.finish(), b.finish());
        assert_eq!(ra.beats, rb.beats);
        assert!((ra.bpm - rb.bpm).abs() < 1e-6);
        assert_eq!(ra.frames.len(), rb.frames.len());
    }

    #[test]
    fn silence_has_no_beats() {
        let l = vec![0.0f32; SR];
        let r = vec![0.0f32; SR];
        let mut an = MusicAnalyzer::new();
        feed(&mut an, &l, &r, 997);
        let rep = an.finish();
        assert_eq!(rep.bpm, 0.0);
        assert!(rep.beats.is_empty());
        assert!(rep.frames.iter().all(|f| f.rms == 0.0));
        assert!(rep.frames.iter().all(|f| f.bands.iter().all(|&v| v == 0.0)));
    }

    #[test]
    fn steady_sine_has_no_fake_beats_but_has_bands() {
        let (l, r) = render_sine(440.0, 2, 0.5);
        let mut an = MusicAnalyzer::new();
        feed(&mut an, &l, &r, 1500);
        let rep = an.finish();
        assert!(rep.beats.is_empty(), "beats={:?}", rep.beats);
        assert_eq!(rep.bpm, 0.0);
        let peak: f32 = rep
            .frames
            .iter()
            .map(|f| f.bands.iter().cloned().fold(0.0f32, f32::max))
            .fold(0.0f32, f32::max);
        assert!(peak > 0.05, "peak band energy {peak}");
    }

    #[test]
    fn short_and_empty_inputs() {
        let mut an = MusicAnalyzer::new();
        an.push(&[0.25f32; 100], &[0.25f32; 100]);
        let rep = an.finish();
        assert_eq!(rep.frames.len(), 1);
        assert!(rep.beats.is_empty());
        assert_eq!(rep.bpm, 0.0);
        assert_eq!(rep.sections.len(), 1);

        let rep = MusicAnalyzer::new().finish();
        assert!(rep.frames.is_empty());
        assert!(rep.beats.is_empty());
        assert!(rep.sections.is_empty());
        assert_eq!(rep.bpm, 0.0);
    }
}
