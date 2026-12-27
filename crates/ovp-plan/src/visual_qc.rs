//! Streaming visual QC detector for straight RGBA8 video.
//!
//! Feeds consecutive timeline frames via [`VisualQc::push`] and collects
//! coalesced [`Finding`] ranges with [`VisualQc::finish`]. Standard library
//! only; no dependencies; memory is O(1) per frame (a 64-byte luminance grid
//! plus a few scalars — full frames are never retained).
//!
//! # Heuristics and thresholds
//!
//! * **black**: a frame is black when mean luma < 5.0 (of 255) and more than
//!   95% of sampled pixels have max(R,G,B) < 16. Consecutive black frames
//!   merge into one `black` range. A lone black frame between similar
//!   neighbors is left to the `flash` detector instead (`push` skips flash
//!   windows touching black frames, and black runs still win, so each frame
//!   is explained once).
//! * **freeze**: consecutive frames are "same" when mean luma differs by < 6
//!   and the 8x8 luminance-grid SAD averages <= 3 per cell. A run of >=
//!   `max(5, ceil(0.2 * fps))` same frames (6 at 30 fps) emits one `freeze`
//!   range. Runs that are mostly black are suppressed (already `black`).
//! * **flash**: with consecutive frame numbers, a middle frame (or middle
//!   pair) is a flash when its mean luma differs by > 30 from *both*
//!   neighbors while the outer neighbors are "same" as each other. Only 1-
//!   or 2-frame outliers qualify; detection lags by up to 2 frames via a
//!   4-summary window so both neighbors are known.
//! * **contrast**: the union of the supplied normalized `[x,y,w,h]` rects is
//!   sampled per frame; a frame is low-contrast when the sampled luma range
//!   (max-min) < 30. Rects smaller than 2x2 px or with < 8 samples are
//!   ignored. A text run (consecutive frames with usable rects) where at
//!   least half the frames are low-contrast and the run is >= 3 frames emits
//!   one `contrast` range. Black frames pause text runs (readability cannot
//!   be judged there; the `black` finding covers the range).
//! * **reading**: a text run shorter than 1.0 s (`run_len / fps`) emits one
//!   `reading` range (title too short to read). Use [`reading_issue`] with
//!   the caption string for a per-caption speed check.
//! * **dedup**: every detector merges consecutive frames into a single
//!   `start..end` (exclusive) range, and findings are sorted by
//!   `(start, end, kind)`; there is one finding per phenomenon, never one
//!   per frame.
//!
//! Frame sampling is capped (~2048 pixels/frame for the grid, ~1024 for
//! rects) via a stride, so cost per frame is bounded. Duplicate or
//! out-of-order frame numbers are ignored; a gap in frame numbers closes all
//! open runs and clears the flash window.

use std::collections::VecDeque;

/// One coalesced QC observation. `start..end` is a frame range with an
/// exclusive end. `kind` is one of
/// `"black" | "freeze" | "flash" | "contrast" | "reading"`.
#[derive(Debug, Clone)]
pub struct Finding {
    pub kind: &'static str,
    pub start: i64,
    pub end: i64,
    pub detail: String,
}

// ---- tuning constants (see module docs) ----
const GRID_N: usize = 8;
const GRID_CELLS: usize = GRID_N * GRID_N;
const MAX_FRAME_SAMPLES: usize = 2048;
const MAX_RECT_SAMPLES: usize = 1024;
const BLACK_MEAN_MAX: f32 = 5.0;
const BLACK_DARK_FRAC_MIN: f32 = 0.95;
const DARK_PIXEL_MAX: u8 = 16;
const SIM_MEAN_MAX: f32 = 6.0;
const SIM_SAD_MAX: u32 = GRID_CELLS as u32 * 3;
const FLASH_MEAN_MIN: f32 = 30.0;
const CONTRAST_RANGE_MIN: f32 = 30.0;
const CONTRAST_MIN_FRAMES: i64 = 3;
const MIN_TITLE_SECS: f64 = 1.0;
/// Guideline ceiling for caption reading speed (broadcast practice ~20 cps).
pub const MAX_READING_CPS: f64 = 20.0;
const FREEZE_MIN_FRAMES_ABS: i64 = 5;
const FREEZE_MIN_SECS: f64 = 0.2;

/// Compact per-frame summary. ~80 bytes; full frames are never stored.
#[derive(Debug, Clone)]
struct FrameStats {
    frame: i64,
    mean: f32,
    grid: [u8; GRID_CELLS],
    black: bool,
    has_text: bool,
    low_contrast: bool,
    range: f32,
}

#[derive(Debug)]
struct BlackRun {
    start: i64,
    end: i64,
    max_mean: f32,
}

#[derive(Debug)]
struct FreezeRun {
    start: i64,
    end: i64,
    len: i64,
    blacks: i64,
}

#[derive(Debug)]
struct TextRun {
    start: i64,
    end: i64,
    len: i64,
    low: i64,
    min_range: f32,
}

/// Streaming visual QC detector. See module docs for heuristics.
#[derive(Debug)]
pub struct VisualQc {
    fps: f64,
    freeze_min: i64,
    window: VecDeque<FrameStats>,
    prev: Option<FrameStats>,
    last_frame: Option<i64>,
    black_run: Option<BlackRun>,
    freeze_run: Option<FreezeRun>,
    text_run: Option<TextRun>,
    findings: Vec<Finding>,
}

#[inline]
fn luma(r: u8, g: u8, b: u8) -> u8 {
    ((77 * r as u16 + 150 * g as u16 + 29 * b as u16) >> 8) as u8
}

fn grid_sad(a: &[u8; GRID_CELLS], b: &[u8; GRID_CELLS]) -> u32 {
    let mut s = 0u32;
    for i in 0..GRID_CELLS {
        s += a[i].abs_diff(b[i]) as u32;
    }
    s
}

/// "Same picture" gate shared by freeze and flash-neighbor checks.
fn similar(a: &FrameStats, b: &FrameStats) -> bool {
    (a.mean - b.mean).abs() < SIM_MEAN_MAX && grid_sad(&a.grid, &b.grid) <= SIM_SAD_MAX
}

fn outlier_vs(a: &FrameStats, b: &FrameStats) -> bool {
    (a.mean - b.mean).abs() > FLASH_MEAN_MIN
}

fn analyze(
    frame: i64,
    width: u32,
    height: u32,
    rgba: &[u8],
    text_rects: &[[f32; 4]],
) -> FrameStats {
    let w = width as usize;
    let h = height as usize;
    let blank = FrameStats {
        frame,
        mean: 0.0,
        grid: [0; GRID_CELLS],
        black: false,
        has_text: false,
        low_contrast: false,
        range: 0.0,
    };
    if w == 0 || h == 0 || rgba.len() < w.saturating_mul(h).saturating_mul(4) {
        return blank;
    }
    let total = w * h;
    let step = (total / MAX_FRAME_SAMPLES).max(1);
    let mut cell_sum = [0u32; GRID_CELLS];
    let mut cell_cnt = [0u32; GRID_CELLS];
    let mut sum = 0u64;
    let mut cnt = 0u64;
    let mut dark = 0u64;
    let mut idx = 0usize;
    while idx < total {
        let off = idx * 4;
        let (r, g, b) = (rgba[off], rgba[off + 1], rgba[off + 2]);
        let y = luma(r, g, b);
        let x = idx % w;
        let yy = idx / w;
        let cell = (yy * GRID_N / h).min(GRID_N - 1) * GRID_N + (x * GRID_N / w).min(GRID_N - 1);
        cell_sum[cell] += y as u32;
        cell_cnt[cell] += 1;
        sum += y as u64;
        cnt += 1;
        if r.max(g).max(b) < DARK_PIXEL_MAX {
            dark += 1;
        }
        idx += step;
    }
    if cnt == 0 {
        return blank;
    }
    let mean = sum as f32 / cnt as f32;
    let dark_frac = dark as f32 / cnt as f32;
    let mut grid = [0u8; GRID_CELLS];
    for c in 0..GRID_CELLS {
        grid[c] = if cell_cnt[c] > 0 {
            (cell_sum[c] / cell_cnt[c]).min(255) as u8
        } else {
            mean as u8
        };
    }
    let black = mean < BLACK_MEAN_MAX && dark_frac > BLACK_DARK_FRAC_MIN;

    // Overlay contrast over the union of normalized rects.
    let mut rmin = 255u8;
    let mut rmax = 0u8;
    let mut rcount = 0usize;
    for r in text_rects {
        let (mut x, mut y, mut rw, mut rh) = (r[0], r[1], r[2], r[3]);
        if !(x.is_finite() && y.is_finite() && rw.is_finite() && rh.is_finite()) {
            continue;
        }
        x = x.clamp(0.0, 1.0);
        y = y.clamp(0.0, 1.0);
        rw = rw.clamp(0.0, 1.0 - x);
        rh = rh.clamp(0.0, 1.0 - y);
        let x0 = (x * w as f32) as usize;
        let y0 = (y * h as f32) as usize;
        let x1 = ((x + rw) * w as f32).ceil() as usize;
        let y1 = ((y + rh) * h as f32).ceil() as usize;
        let (pw, ph) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
        if pw < 2 || ph < 2 {
            continue;
        }
        let area = pw * ph;
        let rstep = (area / MAX_RECT_SAMPLES).max(1);
        let mut k = 0usize;
        while k < area {
            let px = x0 + (k % pw);
            let py = y0 + (k / pw);
            if px < w && py < h {
                let off = (py * w + px) * 4;
                let lv = luma(rgba[off], rgba[off + 1], rgba[off + 2]);
                if lv < rmin {
                    rmin = lv;
                }
                if lv > rmax {
                    rmax = lv;
                }
                rcount += 1;
            }
            k += rstep;
        }
    }
    let has_text = rcount >= 8;
    let range = if has_text { (rmax - rmin) as f32 } else { 0.0 };
    let low_contrast = has_text && range < CONTRAST_RANGE_MIN;

    FrameStats {
        frame,
        mean,
        grid,
        black,
        has_text,
        low_contrast,
        range,
    }
}

/// Caption reading-speed check: `Some(reason)` when `text` cannot be read
/// comfortably in `seconds` (over [`MAX_READING_CPS`] chars/sec ignoring
/// whitespace, or a non-positive duration). Returns `None` for empty text.
pub fn reading_issue(text: &str, seconds: f64) -> Option<String> {
    let n = text.chars().filter(|c| !c.is_whitespace()).count();
    if n == 0 {
        return None;
    }
    if !seconds.is_finite() || seconds <= 0.0 {
        return Some(format!(
            "caption of {n} chars has non-positive duration {seconds:?}s"
        ));
    }
    let cps = n as f64 / seconds;
    if cps > MAX_READING_CPS {
        Some(format!(
            "{n} chars in {seconds:.2}s = {cps:.1} chars/sec exceeds {g:.0} chars/sec guideline; shorten text or extend duration",
            g = MAX_READING_CPS
        ))
    } else {
        None
    }
}

impl VisualQc {
    /// Create a detector. Non-finite/non-positive `fps` falls back to 30.0;
    /// `fps` scales the freeze-run minimum (`max(5, ceil(0.2*fps))`) and the
    /// title-duration check (`run_len / fps < 1.0 s`).
    pub fn new(fps: f64) -> Self {
        let fps = if fps.is_finite() && fps > 0.0 {
            fps
        } else {
            30.0
        };
        let freeze_min = FREEZE_MIN_FRAMES_ABS.max((fps * FREEZE_MIN_SECS).ceil() as i64);
        VisualQc {
            fps,
            freeze_min,
            window: VecDeque::with_capacity(4),
            prev: None,
            last_frame: None,
            black_run: None,
            freeze_run: None,
            text_run: None,
            findings: Vec::new(),
        }
    }

    /// Push one straight RGBA8 frame. `text_rects` are normalized
    /// `[x, y, w, h]` overlay boxes in 0..1. Calls must use increasing frame
    /// numbers; duplicates/past frames are ignored and gaps close open runs.
    pub fn push(
        &mut self,
        frame: i64,
        width: u32,
        height: u32,
        rgba: &[u8],
        text_rects: &[[f32; 4]],
    ) {
        if let Some(last) = self.last_frame {
            if frame <= last {
                return;
            }
            if frame != last + 1 {
                self.close_runs();
                self.window.clear();
                self.prev = None;
            }
        }
        self.last_frame = Some(frame);
        let s = analyze(frame, width, height, rgba, text_rects);

        // Black run-length tracking.
        if s.black {
            match self.black_run.as_mut() {
                Some(r) => {
                    r.end = frame + 1;
                    if s.mean > r.max_mean {
                        r.max_mean = s.mean;
                    }
                }
                None => {
                    self.black_run = Some(BlackRun {
                        start: frame,
                        end: frame + 1,
                        max_mean: s.mean,
                    })
                }
            }
        } else {
            self.close_black();
        }

        // Freeze run-length tracking against the previous frame.
        let continues = match &self.prev {
            Some(p) => p.frame + 1 == frame && similar(p, &s),
            None => false,
        };
        if continues {
            if let Some(r) = self.freeze_run.as_mut() {
                r.end = frame + 1;
                r.len += 1;
                r.blacks += i64::from(s.black);
            }
        } else {
            self.close_freeze();
            self.freeze_run = Some(FreezeRun {
                start: frame,
                end: frame + 1,
                len: 1,
                blacks: i64::from(s.black),
            });
        }

        // Text run-length tracking (black frames pause, not extend, runs).
        if s.black {
            self.close_text();
        } else if s.has_text {
            match self.text_run.as_mut() {
                Some(r) => {
                    r.end = frame + 1;
                    r.len += 1;
                    r.low += i64::from(s.low_contrast);
                    if s.range < r.min_range {
                        r.min_range = s.range;
                    }
                }
                None => {
                    self.text_run = Some(TextRun {
                        start: frame,
                        end: frame + 1,
                        len: 1,
                        low: i64::from(s.low_contrast),
                        min_range: s.range,
                    })
                }
            }
        } else {
            self.close_text();
        }

        self.prev = Some(s.clone());

        // Flash window: evaluate the middle pair once 4 summaries exist,
        // then the middle single of the remaining 3.
        self.window.push_back(s);
        if self.window.len() == 4 {
            let (a, b, c, d) = (
                &self.window[0],
                &self.window[1],
                &self.window[2],
                &self.window[3],
            );
            let consecutive =
                a.frame + 1 == b.frame && b.frame + 1 == c.frame && c.frame + 1 == d.frame;
            if consecutive
                && !a.black
                && !b.black
                && !c.black
                && !d.black
                && similar(a, d)
                && similar(b, c)
                && outlier_vs(a, b)
                && outlier_vs(a, c)
                && outlier_vs(d, b)
                && outlier_vs(d, c)
            {
                let delta = ((b.mean + c.mean) / 2.0 - (a.mean + d.mean) / 2.0).abs();
                self.findings.push(Finding {
                    kind: "flash",
                    start: b.frame,
                    end: c.frame + 1,
                    detail: format!(
                        "flash outlier frames {}..{}: luma jump {delta:.0} vs similar neighbors",
                        b.frame,
                        c.frame + 1
                    ),
                });
            }
            self.window.pop_front();
        }
        if self.window.len() == 3 {
            let (a, b, c) = (&self.window[0], &self.window[1], &self.window[2]);
            let consecutive = a.frame + 1 == b.frame && b.frame + 1 == c.frame;
            if consecutive
                && !a.black
                && !b.black
                && !c.black
                && similar(a, c)
                && outlier_vs(a, b)
                && outlier_vs(c, b)
            {
                let delta = (b.mean - (a.mean + c.mean) / 2.0).abs();
                self.findings.push(Finding {
                    kind: "flash",
                    start: b.frame,
                    end: b.frame + 1,
                    detail: format!(
                        "flash outlier frame {}: luma jump {delta:.0} vs similar neighbors",
                        b.frame
                    ),
                });
            }
        }
    }

    /// Flush open runs and return findings sorted by `(start, end, kind)`.
    pub fn finish(mut self) -> Vec<Finding> {
        self.close_runs();
        self.findings
            .sort_by(|a, b| (a.start, a.end, a.kind).cmp(&(b.start, b.end, b.kind)));
        self.findings
    }

    fn close_black(&mut self) {
        if let Some(r) = self.black_run.take() {
            let n = r.end - r.start;
            let secs = n as f64 / self.fps;
            self.findings.push(Finding {
                kind: "black",
                start: r.start,
                end: r.end,
                detail: format!(
                    "black {n} frame(s) {}..{} (~{secs:.2}s, peak mean luma {:.1})",
                    r.start, r.end, r.max_mean
                ),
            });
        }
    }

    fn close_freeze(&mut self) {
        if let Some(r) = self.freeze_run.take() {
            // Mostly-black runs are already reported as `black`.
            if r.len >= self.freeze_min && r.blacks * 2 <= r.len {
                let secs = r.len as f64 / self.fps;
                self.findings.push(Finding {
                    kind: "freeze",
                    start: r.start,
                    end: r.end,
                    detail: format!(
                        "frozen {} frame(s) {}..{} (~{secs:.2}s)",
                        r.len, r.start, r.end
                    ),
                });
            }
        }
    }

    fn close_text(&mut self) {
        if let Some(r) = self.text_run.take() {
            if r.len >= CONTRAST_MIN_FRAMES && r.low * 2 >= r.len {
                self.findings.push(Finding {
                    kind: "contrast",
                    start: r.start,
                    end: r.end,
                    detail: format!(
                        "low overlay contrast (min luma range {:.0}) over {} frames {}..{}",
                        r.min_range, r.len, r.start, r.end
                    ),
                });
            }
            let secs = r.len as f64 / self.fps;
            if secs < MIN_TITLE_SECS {
                self.findings.push(Finding {
                    kind: "reading",
                    start: r.start,
                    end: r.end,
                    detail: format!(
                        "title visible {} frame(s) {}..{} (~{secs:.2}s), below {MIN_TITLE_SECS:.1}s minimum",
                        r.len, r.start, r.end
                    ),
                });
            }
        }
    }

    fn close_runs(&mut self) {
        self.close_black();
        self.close_freeze();
        self.close_text();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 64;
    const H: u32 = 36;

    fn solid(w: u32, h: u32, r: u8, g: u8, b: u8) -> Vec<u8> {
        let mut v = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..w * h {
            v.extend_from_slice(&[r, g, b, 255]);
        }
        v
    }

    fn moving_frame(t: i64) -> Vec<u8> {
        let mut v = Vec::with_capacity((W * H * 4) as usize);
        for y in 0..H {
            for x in 0..W {
                let c = (x * 5 + y * 7 + (t as u32).wrapping_mul(53)) % 256;
                v.extend_from_slice(&[c as u8, (c / 2) as u8, (255 - c) as u8, 255]);
            }
        }
        v
    }

    /// Rect region split black (left) / white (right) on gray: high contrast.
    fn split_rect_frame() -> Vec<u8> {
        let mut v = solid(W, H, 128, 128, 128);
        for y in 0..H {
            for x in 0..W {
                let fx = x as f32 / W as f32;
                let fy = y as f32 / H as f32;
                if fx >= 0.2 && fx < 0.8 && fy >= 0.6 && fy < 0.8 {
                    let (r, g, b) = if fx < 0.5 { (0, 0, 0) } else { (255, 255, 255) };
                    let off = ((y * W + x) * 4) as usize;
                    v[off] = r;
                    v[off + 1] = g;
                    v[off + 2] = b;
                }
            }
        }
        v
    }

    fn kinds(fs: &[Finding]) -> Vec<(&str, i64, i64)> {
        fs.iter().map(|f| (f.kind, f.start, f.end)).collect()
    }

    #[test]
    fn moving_video_is_clean() {
        let mut q = VisualQc::new(30.0);
        for t in 0..12 {
            let f = moving_frame(t);
            q.push(t, W, H, &f, &[]);
        }
        assert!(q.finish().is_empty());
    }

    #[test]
    fn isolated_single_flash() {
        let gray = solid(W, H, 128, 128, 128);
        let white = solid(W, H, 255, 255, 255);
        let mut q = VisualQc::new(30.0);
        for t in 0..4 {
            q.push(t, W, H, &gray, &[]);
        }
        q.push(4, W, H, &white, &[]);
        for t in 5..9 {
            q.push(t, W, H, &gray, &[]);
        }
        let fs = q.finish();
        assert_eq!(kinds(&fs), vec![("flash", 4, 5)]);
    }

    #[test]
    fn isolated_double_flash() {
        let gray = solid(W, H, 128, 128, 128);
        let white = solid(W, H, 255, 255, 255);
        let mut q = VisualQc::new(30.0);
        for t in 0..4 {
            q.push(t, W, H, &gray, &[]);
        }
        q.push(4, W, H, &white, &[]);
        q.push(5, W, H, &white, &[]);
        for t in 6..10 {
            q.push(t, W, H, &gray, &[]);
        }
        let fs = q.finish();
        assert_eq!(kinds(&fs), vec![("flash", 4, 6)]);
    }

    #[test]
    fn black_range_without_freeze_echo() {
        let gray = solid(W, H, 128, 128, 128);
        let black = solid(W, H, 0, 0, 0);
        let mut q = VisualQc::new(30.0);
        for t in 0..3 {
            q.push(t, W, H, &gray, &[]);
        }
        for t in 3..8 {
            q.push(t, W, H, &black, &[]);
        }
        for t in 8..10 {
            q.push(t, W, H, &gray, &[]);
        }
        let fs = q.finish();
        assert_eq!(kinds(&fs), vec![("black", 3, 8)]);
    }

    #[test]
    fn sustained_freeze() {
        let gray = solid(W, H, 128, 128, 128);
        let mut q = VisualQc::new(30.0);
        for t in 0..10 {
            q.push(t, W, H, &gray, &[]);
        }
        let fs = q.finish();
        assert_eq!(kinds(&fs), vec![("freeze", 0, 10)]);
    }

    #[test]
    fn low_contrast_overlay_run() {
        // Alternating uniform backgrounds defeat the freeze gate while each
        // frame stays internally flat (range 0 < 30) inside the rect.
        let rect = [[0.2f32, 0.6, 0.6, 0.2]];
        let mut q = VisualQc::new(30.0);
        for t in 0..45 {
            let v = if t % 2 == 0 {
                solid(W, H, 110, 110, 110)
            } else {
                solid(W, H, 125, 125, 125)
            };
            q.push(t, W, H, &v, &rect);
        }
        let fs = q.finish();
        assert_eq!(kinds(&fs), vec![("contrast", 0, 45)]);
    }

    #[test]
    fn very_short_title_needs_reading() {
        let rect = [[0.2f32, 0.6, 0.6, 0.2]];
        let mut q = VisualQc::new(30.0);
        for t in 0..3 {
            let f = split_rect_frame(); // high contrast: no `contrast` finding
            q.push(t, W, H, &f, &rect);
        }
        for t in 3..8 {
            let f = solid(W, H, 128, 128, 128);
            q.push(t, W, H, &f, &[]);
        }
        let fs = q.finish();
        assert_eq!(kinds(&fs), vec![("reading", 0, 3)]);
    }

    #[test]
    fn reading_issue_speeds() {
        let fast = "a".repeat(100);
        assert!(reading_issue(&fast, 2.0).is_some());
        assert!(reading_issue("hello world", 2.0).is_none());
        assert!(reading_issue("", 0.1).is_none());
        assert!(reading_issue("some caption", 0.0).is_some());
    }
}
