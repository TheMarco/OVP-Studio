//! Shot detection and stabilization for one flattened picture clip.
//!
//! Both actions render the selected clip in isolation (a working project with
//! every other clip disabled, mirroring `vision::analyze`) and keep only
//! low-resolution luma thumbnails in memory. Pure frame math between the
//! `--pure` markers is dependency-free so it can be unit-tested on synthetic
//! frames without a renderer.
use super::*;
use ovp_time::frame_sample;

const MAX_FRAMES: i64 = 3600;
const THUMB_W: i32 = 48;
const THUMB_H: i32 = 27;
const SEARCH: i32 = 6;
const CROP_CAP: f64 = 1.15;
const CROP_REJECT: f64 = 1.5;

// --pure-start
fn luma_thumb(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    // Box-averaged downsample so sub-thumbnail motion (ordinary handheld shake
    // is a fraction of a 48x27 pixel) still moves thumb values instead of
    // aliasing between point samples. One pass over the source pixels, so cost
    // stays bounded by the ~480p working render times MAX_FRAMES.
    let (w, h) = (w.max(1) as usize, h.max(1) as usize);
    let mut out = vec![0u8; (THUMB_W * THUMB_H) as usize];
    for ty in 0..THUMB_H as usize {
        let y0 = ty * h / THUMB_H as usize;
        let y1 = ((ty + 1) * h / THUMB_H as usize).max(y0 + 1).min(h);
        for tx in 0..THUMB_W as usize {
            let x0 = tx * w / THUMB_W as usize;
            let x1 = ((tx + 1) * w / THUMB_W as usize).max(x0 + 1).min(w);
            let mut sum = 0u64;
            let mut n = 0u64;
            for sy in y0..y1 {
                let row = sy * w * 4;
                for sx in x0..x1 {
                    let o = row + sx * 4;
                    sum += rgba[o] as u64 * 2126
                        + rgba[o + 1] as u64 * 7152
                        + rgba[o + 2] as u64 * 722;
                    n += 1;
                }
            }
            out[ty * THUMB_W as usize + tx] = ((sum + n * 5000) / (n.max(1) * 10_000)) as u8;
        }
    }
    out
}

fn mean_abs(a: &[u8], b: &[u8]) -> f32 {
    let mut sum = 0u64;
    for (x, y) in a.iter().zip(b.iter()) {
        sum += x.abs_diff(*y) as u64;
    }
    sum as f32 / a.len().max(1) as f32 / 255.
}

/// Cut boundaries (first frame index of each new shot) with single-frame
/// flash frames suppressed: a lone frame that differs from both neighbours
/// while the neighbours match is a flash, not a cut.
fn detect_cuts(frames: &[Vec<u8>], sensitivity: f32) -> (Vec<usize>, usize) {
    let t = 0.30 - 0.28 * sensitivity.clamp(0., 1.);
    let n = frames.len();
    if n < 2 {
        return (vec![], 0);
    }
    let diff: Vec<f32> = (1..n)
        .map(|i| mean_abs(&frames[i - 1], &frames[i]))
        .collect();
    let mut cuts = vec![];
    let mut flashes = 0;
    let mut skip = 0;
    for i in 1..n {
        if i <= skip {
            continue;
        }
        if diff[i - 1] > t {
            let flash =
                i + 1 < n && diff[i] > t * 0.5 && mean_abs(&frames[i - 1], &frames[i + 1]) < t;
            if flash {
                flashes += 1;
                skip = i + 1;
            } else {
                cuts.push(i);
            }
        }
    }
    (cuts, flashes)
}

fn shift_offsets() -> Vec<(i32, i32)> {
    let mut v = vec![];
    for r in 0..=SEARCH {
        for dy in -r..=r {
            for dx in -r..=r {
                if dx.abs().max(dy.abs()) == r {
                    v.push((dx, dy));
                }
            }
        }
    }
    v
}

/// Mean squared difference over the full thumbnail overlap for a candidate
/// integer shift. Full sampling (not the stride-2 coarse scan) so the
/// refinement below sees the true score landscape.
fn mean_ssd(prev: &[u8], cur: &[u8], dx: i32, dy: i32) -> f64 {
    let mut sum = 0u64;
    let mut count = 0u64;
    for y in 0..THUMB_H {
        for x in 0..THUMB_W {
            let (sx, sy) = (x + dx, y + dy);
            if sx >= 0 && sy >= 0 && sx < THUMB_W && sy < THUMB_H {
                let d = prev[(y * THUMB_W + x) as usize] as i32
                    - cur[(sy * THUMB_W + sx) as usize] as i32;
                sum += (d * d) as u64;
                count += 1;
            }
        }
    }
    sum as f64 / count.max(1) as f64
}

/// Content shift of `cur` relative to `prev`, in thumbnail pixels, with
/// sub-pixel resolution: the coarse integer scan is unchanged, then a
/// parabolic fit of full-sampling SSD scores around the winner recovers the
/// fractional part so ordinary handheld shake (a fraction of a thumbnail
/// pixel) is tracked instead of rounded to zero. Near-uniform frames carry no
/// motion information, so a flat frame or a far-away winner that barely beats
/// no motion reports zero instead of a coarse noise jump.
fn estimate_shift(prev: &[u8], cur: &[u8]) -> [f32; 2] {
    let at = |f: &[u8], x: i32, y: i32| f[(y * THUMB_W + x) as usize] as i32;
    let mut best = (0, 0, u64::MAX);
    for (dx, dy) in shift_offsets() {
        let mut sum = 0u64;
        let mut count = 0u64;
        let mut y = 0;
        while y < THUMB_H {
            let mut x = 0;
            while x < THUMB_W {
                let (sx, sy) = (x + dx, y + dy);
                if sx >= 0 && sy >= 0 && sx < THUMB_W && sy < THUMB_H {
                    sum += at(prev, x, y).abs_diff(at(cur, sx, sy)) as u64;
                    count += 1;
                }
                x += 2;
            }
            y += 2;
        }
        let mean = sum * 1000 / count.max(1);
        if mean < best.2 {
            best = (dx, dy, mean);
        }
    }
    let zero = mean_ssd(prev, cur, 0, 0);
    if zero == 0. {
        return [0., 0.];
    }
    let (mut lo, mut hi) = (u8::MAX, u8::MIN);
    for v in prev.iter().chain(cur.iter()) {
        lo = lo.min(*v);
        hi = hi.max(*v);
    }
    if hi - lo <= 2 {
        return [0., 0.];
    }
    let center = mean_ssd(prev, cur, best.0, best.1);
    if center == 0. {
        // Exact integer match needs no refinement; also keeps the whole-pixel
        // contract for clean synthetic shifts.
        return [best.0 as f32, best.1 as f32];
    }
    if (best.0 != 0 || best.1 != 0) && center >= zero * 0.98 {
        // A distant winner barely better than no motion is noise, not a jump.
        return [0., 0.];
    }
    let mut out = [best.0 as f32, best.1 as f32];
    for axis in 0..2 {
        let (mdx, mdy, pdx, pdy) = if axis == 0 {
            (best.0 - 1, best.1, best.0 + 1, best.1)
        } else {
            (best.0, best.1 - 1, best.0, best.1 + 1)
        };
        if mdx < -SEARCH || pdx > SEARCH || mdy < -SEARCH || pdy > SEARCH {
            continue;
        }
        let sm = mean_ssd(prev, cur, mdx, mdy);
        let sp = mean_ssd(prev, cur, pdx, pdy);
        let denom = sm - 2. * center + sp;
        if denom > 1e-6 {
            let off = 0.5 * (sm - sp) / denom;
            out[axis] += (off as f32).clamp(-1., 1.);
        }
    }
    out
}

// Keep only the preceding working frame. Small details can vanish entirely
// in the 48x27 average, so also search near zero at monitor resolution.
#[derive(Default)]
struct CameraPath {
    last: Option<(Vec<u8>, Vec<u8>)>,
    positions: Vec<[f32; 2]>,
}
impl CameraPath {
    fn push(&mut self, rgba: &[u8], w: u32, h: u32) {
        let thumb = luma_thumb(rgba, w, h);
        let (w, h) = (w as usize, h as usize);
        let gray = crate::flow::to_gray(rgba, w, h);
        let mut position = self.positions.last().copied().unwrap_or_default();
        if let Some((prior, prev)) = &self.last {
            let coarse = estimate_shift(prior, &thumb);
            let stride = (w.max(h) / 64).max(1);
            let (sx, sy) = (w as f32 / THUMB_W as f32, h as f32 / THUMB_H as f32);
            let cx = (coarse[0] * sx).round() as i32;
            let cy = (coarse[1] * sy).round() as i32;
            let mut best = crate::flow::refine_strided(prev, &gray, w, h, 0, 0, 3, stride);
            if cx != 0 || cy != 0 {
                let wide = crate::flow::refine_strided(prev, &gray, w, h, cx, cy, 3, stride);
                if wide.2 < best.2 {
                    best = wide;
                }
            }
            let (x, y, center) = best;
            let cost =
                |a, b| crate::flow::overlap_mean(prev, &gray, w, h, a, b, stride).unwrap_or(center);
            let fit = |lo: f64, hi: f64| {
                let d = lo + hi - 2. * center;
                if center == 0. || d <= 1e-6 {
                    0.
                } else {
                    (0.5 * (lo - hi) / d).clamp(-0.5, 0.5) as f32
                }
            };
            if (x == 0 && y == 0) || center < cost(0, 0) * 0.98 {
                position[0] += (x as f32 + fit(cost(x - 1, y), cost(x + 1, y))) / sx;
                position[1] += (y as f32 + fit(cost(x, y - 1), cost(x, y + 1))) / sy;
            }
        }
        self.positions.push(position);
        self.last = Some((thumb, gray));
    }
}

fn smooth_path(path: &[[f32; 2]], window: usize) -> Vec<[f32; 2]> {
    if window == 0 {
        return path.to_vec();
    }
    let r = window / 2;
    path.iter()
        .enumerate()
        .map(|(i, _)| {
            let (lo, hi) = (i.saturating_sub(r), (i + r + 1).min(path.len()));
            let mut acc = [0f32; 2];
            for p in &path[lo..hi] {
                acc[0] += p[0];
                acc[1] += p[1];
            }
            let n = (hi - lo) as f32;
            [acc[0] / n, acc[1] / n]
        })
        .collect()
}

/// Uniform zoom that keeps translated edges covered, from the largest
/// correction in frame fractions.
fn required_scale(max_x: f32, max_y: f32) -> f64 {
    1. + 2. * max_x.max(max_y) as f64
}
// --pure-end

fn scan_frames(
    p: &Project,
    dir: &Path,
    sid: &str,
    cid: &str,
    c: &Clip,
    n: i64,
    mut visit: impl FnMut(&[u8], u32, u32),
) -> OvpResult<()> {
    let mut working = p.clone();
    let seq = working.sequences.get_mut(sid).unwrap();
    for (id, clip) in &mut seq.clips {
        clip.enabled &= id == cid;
    }
    seq.transitions.clear();
    let scale = (seq.width.max(seq.height) as f64 / 480.).max(1.);
    seq.width = (seq.width as f64 / scale).round().max(16.) as i64;
    seq.height = (seq.height as f64 / scale).round().max(16.) as i64;
    let mut r = SceneRenderer::new(true)?;
    for i in 0..n {
        let (rgba, w, h, _) = r.render_monitor_rgba(&working, sid, c.start + i, dir)?;
        visit(&rgba, w, h);
    }
    Ok(())
}

fn picture_clip<'a>(seq: &'a Sequence, a: &Value) -> OvpResult<(String, &'a Clip)> {
    let cid = string(a, "clipId")?.to_owned();
    let c = seq
        .clips
        .get(&cid)
        .ok_or_else(|| err("select a picture clip"))?;
    if seq.tracks[&c.track_id].kind == TrackKind::Audio {
        return Err(err("choose a picture clip"));
    }
    Ok((cid, c))
}

fn bounded(c: &Clip, warnings: &mut Vec<Value>) -> i64 {
    if c.length > MAX_FRAMES {
        warnings.push(Value::from(format!(
            "analyzed the first {MAX_FRAMES} frames of {}",
            c.length
        )));
        MAX_FRAMES
    } else {
        c.length
    }
}

fn detect_scenes(
    p: &Project,
    dir: &Path,
    sid: &str,
    seq: &Sequence,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let (cid, c) = picture_clip(seq, a)?;
    let s = a["sensitivity"].as_f64().unwrap_or(0.5);
    if !s.is_finite() || !(0.0..=1.0).contains(&s) {
        return Err(err("sensitivity must be 0–1"));
    }
    let mut warnings: Vec<Value> = vec![];
    let mut frames = Vec::new();
    scan_frames(
        p,
        dir,
        sid,
        &cid,
        c,
        bounded(c, &mut warnings),
        |rgba, w, h| frames.push(luma_thumb(rgba, w, h)),
    )?;
    let (cuts, flashes) = detect_cuts(&frames, s as f32);
    if flashes > 0 {
        warnings.push(Value::from(format!(
            "ignored {flashes} single-frame flash frames"
        )));
    }
    let cuts: Vec<i64> = cuts.into_iter().map(|i| c.start + i as i64).collect();
    apply_cuts(p, sid, seq, a, &cid, c, &cuts, &mut warnings, ops)?;
    Ok(json!({"cuts":cuts,"warnings":warnings}))
}

fn apply_cuts(
    p: &Project,
    sid: &str,
    seq: &Sequence,
    a: &Value,
    cid: &str,
    c: &Clip,
    cuts: &[i64],
    warnings: &mut Vec<Value>,
    ops: &mut Vec<Operation>,
) -> OvpResult<()> {
    match a["apply"].as_str().unwrap_or("none") {
        "none" => {}
        "review" => {
            // Validate both lists before emitting any operations. The detector returns
            // timeline frames in ascending order and a split must run back to front.
            let mut assigned = std::collections::BTreeSet::new();
            let mut selected = |field: &str| -> OvpResult<Vec<i64>> {
                let mut frames = vec![];
                if let Some(value) = a.get(field) {
                    for f in value
                        .as_array()
                        .ok_or_else(|| err(format!("{field} must be a list of frames")))?
                    {
                        let n = f
                            .as_i64()
                            .ok_or_else(|| err("Use whole frame numbers for scene decisions"))?;
                        if cuts.binary_search(&n).is_err() {
                            return Err(err(format!(
                                "Frame {n} is no longer a candidate. Detect scenes again."
                            )));
                        }
                        if !assigned.insert(n) {
                            return Err(err(format!("Choose only one action for frame {n}")));
                        }
                        frames.push(n);
                    }
                }
                frames.sort_unstable();
                Ok(frames)
            };
            let split = selected("splitFrames")?;
            let mark = selected("markerFrames")?;
            if assigned.is_empty() || assigned.len() > 450 {
                return Err(err("Choose 1 to 450 cuts to split or mark"));
            }
            for (mode, frames) in [("markers", mark), ("split", split)] {
                if !frames.is_empty() {
                    apply_cuts(
                        p,
                        sid,
                        seq,
                        &json!({"apply":mode}),
                        cid,
                        c,
                        &frames,
                        warnings,
                        ops,
                    )?;
                }
            }
        }
        "markers" => {
            if cuts.len() > 450 {
                return Err(err("too many scenes for markers; lower sensitivity"));
            }
            let mut used: std::collections::BTreeSet<String> =
                seq.markers.keys().cloned().collect();
            for (i, cut) in cuts.iter().enumerate() {
                let mut id = format!("scene_{cut}");
                let mut n = 0;
                while used.contains(&id) {
                    n += 1;
                    id = format!("scene_{cut}_{n}");
                }
                used.insert(id.clone());
                ops.push(marker(
                    sid,
                    id,
                    format!("Scene {}", i + 1),
                    *cut,
                    MarkerKind::Scene,
                ));
            }
        }
        "split" => {
            if cuts.len() > 450 {
                return Err(err("too many scenes to split; lower sensitivity"));
            }
            if seq
                .transitions
                .values()
                .any(|x| x.left == cid || x.right == cid)
            {
                return Err(err("detach transitions before splitting clip"));
            }
            let fps = Rational::from_wire_positive(seq.fps)?;
            let group = c.link_group.clone();
            let token = &digest_json(&json!([cid, p.revision, cuts]))?[..16];
            // Find the linked lanes once, even for a full 450-cut review.
            let mut members = vec![(cid, c, false)];
            if let Some(link) = &group {
                for (name, m) in &seq.clips {
                    if name != cid && m.link_group.as_ref() == Some(link) {
                        members.push((
                            name.as_str(),
                            m,
                            seq.tracks[&m.track_id].kind == TrackKind::Audio,
                        ));
                    }
                }
            }
            // Split backwards so the original clip always contains the next cut.
            let mut splits = Vec::new();
            let mut assigned = std::collections::BTreeSet::new();
            for cut in cuts.iter().rev() {
                if *cut <= c.start || *cut >= c.start + c.length {
                    warnings.push(Value::from(format!("cut {cut} outside clip; skipped")));
                    continue;
                }
                for (index, &(name, member, audio)) in members.iter().enumerate() {
                    // Audio clips count samples. Picture clips count frames.
                    let at = if audio {
                        frame_sample(*cut, fps).map_err(|_| err("cut out of range"))?
                    } else {
                        *cut
                    };
                    if at <= member.start {
                        // In reverse order the first cut at or before the
                        // original member's start owns it. Later fragments
                        // have their own explicit right-hand groups below.
                        if assigned.insert(name) {
                            ops.push(Operation::ClipLink {
                                sequence_id: sid.into(),
                                clip_id: name.into(),
                                link_group: Some(format!("link_{token}_{cut}")),
                            });
                        }
                        continue;
                    }
                    if at >= member.start + member.length {
                        continue;
                    }
                    splits.push(SplitPoint {
                        clip_id: name.into(),
                        at,
                        right_id: format!("scene_{token}_{cut}_{index}"),
                        right_link_group: group.as_ref().map(|_| format!("link_{token}_{cut}")),
                    });
                }
            }
            // A linked decision can touch several audio lanes and require both
            // a split and a fresh link on each. Preserve the exact clock of each
            // member while keeping the whole review in one undoable transaction.
            let cost = splits.len() * if group.is_some() { 2 } else { 1 };
            if p.schema_version == V5_SCHEMA_VERSION && ops.len() + cost > 1000 {
                for batch in splits.chunks(500) {
                    ops.push(Operation::ClipSplitMany {
                        sequence_id: sid.into(),
                        splits: batch.to_vec(),
                    });
                }
            } else {
                for split in splits {
                    ops.push(Operation::ClipSplit {
                        sequence_id: sid.into(),
                        clip_id: split.clip_id,
                        at: split.at,
                        right_id: split.right_id.clone(),
                    });
                    if split.right_link_group.is_some() {
                        ops.push(Operation::ClipLink {
                            sequence_id: sid.into(),
                            clip_id: split.right_id,
                            link_group: split.right_link_group,
                        });
                    }
                }
            }
        }
        other => {
            return Err(err(format!(
                "unknown apply '{other}'; use markers, split or review"
            )))
        }
    }
    Ok(())
}

fn stabilize(
    p: &Project,
    dir: &Path,
    sid: &str,
    seq: &Sequence,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let (cid, c) = picture_clip(seq, a)?;
    let s = a["strength"].as_f64().unwrap_or(0.5);
    if !s.is_finite() || !(0.0..=1.0).contains(&s) {
        return Err(err("strength must be 0–1"));
    }
    let mut warnings: Vec<Value> = vec![];
    if s == 0. {
        warnings.push(Value::from("strength 0 applies no correction"));
    }
    let mut path = CameraPath::default();
    scan_frames(
        p,
        dir,
        sid,
        &cid,
        c,
        bounded(c, &mut warnings),
        |rgba, w, h| path.push(rgba, w, h),
    )?;
    let path = path.positions;
    let smooth = smooth_path(&path, (s * 30.).round() as usize);
    let corr: Vec<[f32; 2]> = path
        .iter()
        .zip(&smooth)
        .map(|(r, m)| [(m[0] - r[0]) * s as f32, (m[1] - r[1]) * s as f32])
        .collect();
    let (mut mx, mut my) = (0f32, 0f32);
    for k in &corr {
        mx = mx.max(k[0].abs() / THUMB_W as f32);
        my = my.max(k[1].abs() / THUMB_H as f32);
    }
    let need = required_scale(mx, my);
    if need > CROP_REJECT {
        return Err(err(
            "excessive camera motion; split the shot or stabilize manually",
        ));
    }
    let scale = need.min(CROP_CAP);
    if need > CROP_CAP {
        warnings.push(Value::from(format!(
            "crop clamped to {}%; edges may show on large moves",
            ((CROP_CAP - 1.) * 100.).round()
        )));
    }
    let crop = ((scale - 1.) * 10000.).round() / 100.;
    if c.effects
        .values()
        .any(|f| f.effect_type == "core.transform")
    {
        warnings.push(Value::from(
            "kept the existing transform; remove it to apply stabilization",
        ));
        return Ok(json!({"clipId":cid,"cropPercent":crop,"warnings":warnings}));
    }
    let id = fresh(&c.effects, "stab");
    let fx = skill::core(
        "core.transform",
        json!({
            "scale": scale,
            "x": {"keys": corr.iter().enumerate().map(|(i,k)| key(i as i64, (k[0] / THUMB_W as f32) as f64)).collect::<Vec<_>>()},
            "y": {"keys": corr.iter().enumerate().map(|(i,k)| key(i as i64, (k[1] / THUMB_H as f32) as f64)).collect::<Vec<_>>()},
            "rotation": 0,
        }),
    );
    ops.push(put(sid, &cid, c, &id, fx));
    Ok(json!({"clipId":cid,"effectId":id,"cropPercent":crop,"warnings":warnings}))
}

pub(super) fn compile(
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
    match string(a, "action")? {
        "detectScenes" => detect_scenes(p, dir, sid, seq, a, ops),
        "stabilize" => stabilize(p, dir, sid, seq, a, ops),
        other => Err(err(format!("unknown studio action {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::{detect_cuts, estimate_shift, luma_thumb, required_scale, smooth_path, CameraPath};

    fn solid(v: u8, n: usize) -> Vec<Vec<u8>> {
        vec![vec![v; 48 * 27]; n]
    }

    #[test]
    fn cut_found_and_flash_suppressed() {
        let mut frames = solid(100, 5);
        frames.extend(solid(200, 5));
        let (cuts, flashes) = detect_cuts(&frames, 0.5);
        assert_eq!((cuts, flashes), (vec![5], 0));
        let mut flash = solid(100, 5);
        flash.push(vec![250; 48 * 27]);
        flash.extend(solid(100, 4));
        let (cuts, flashes) = detect_cuts(&flash, 0.9);
        assert_eq!((cuts, flashes), (vec![], 1));
    }

    #[test]
    fn thumb_downsamples_rgba8() {
        let mut rgba = vec![0u8; 8 * 8 * 4];
        for px in rgba.chunks_exact_mut(4) {
            px[0] = 255;
        }
        let t = luma_thumb(&rgba, 8, 8);
        assert_eq!(t.len(), 48 * 27);
        assert!(t.iter().all(|&v| (v as i16 - 54).abs() < 2));
    }

    #[test]
    fn shift_tracks_content_motion() {
        let base: Vec<u8> = (0..48 * 27)
            .map(|i| ((i % 48) * 3 + i / 48 * 5) as u8)
            .collect();
        let mut moved = vec![0u8; 48 * 27];
        for y in 0..27 {
            for x in 0..48 {
                moved[y * 48 + x] = base[y * 48 + (x + 48 - 2) % 48];
            }
        }
        assert_eq!(estimate_shift(&base, &moved), [2., 0.]);
        assert_eq!(estimate_shift(&base, &base), [0., 0.]);
    }

    #[test]
    fn shift_resolves_sub_thumbnail_shake_and_ignores_flat() {
        // Representative working resolution: `scan_frames` downscales HD footage to
        // ~480x270 before `luma_thumb`, so ordinary handheld shake of a few
        // pixels is a fraction of a 48x27 thumbnail pixel.
        let (w, h) = (480u32, 270u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let v = (128.0
                    + 90.0 * ((x as f64 / 17.0).sin())
                    + 60.0 * ((y as f64 / 11.0 + x as f64 / 43.0).sin()))
                .round()
                .clamp(0.0, 255.0) as u8;
                let o = ((y * w + x) * 4) as usize;
                rgba[o] = v;
                rgba[o + 1] = v;
                rgba[o + 2] = v;
                rgba[o + 3] = 255;
            }
        }
        // Shift content by (+3, -2) source pixels with edge clamp: with 10
        // source pixels per thumbnail pixel the true shift is (+0.3, -0.2).
        let (sx, sy) = (3i32, -2i32);
        let mut moved = vec![0u8; rgba.len()];
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let px = (x - sx).clamp(0, w as i32 - 1);
                let py = (y - sy).clamp(0, h as i32 - 1);
                let a = ((y * w as i32 + x) * 4) as usize;
                let b = ((py * w as i32 + px) * 4) as usize;
                moved[a..a + 4].copy_from_slice(&rgba[b..b + 4]);
            }
        }
        let t0 = luma_thumb(&rgba, w, h);
        let t1 = luma_thumb(&moved, w, h);
        let est = estimate_shift(&t0, &t1);
        assert!((est[0] - 0.3).abs() < 0.2, "x {est:?}");
        assert!((est[1] + 0.2).abs() < 0.2, "y {est:?}");
        assert!(est[0] > 0.05, "shake must not read as zero: {est:?}");
        // Flat footage carries no motion information and must not jump.
        let flat = solid(100, 2);
        assert_eq!(estimate_shift(&flat[0], &flat[1]), [0., 0.]);
        let mut path = CameraPath::default();
        path.push(&rgba, w, h);
        path.push(&moved, w, h);
        assert_eq!(path.positions[1], [0.3, -0.2]);
        let mut path = CameraPath::default();
        let still = vec![100; rgba.len()];
        path.push(&still, w, h);
        path.push(&still, w, h);
        assert_eq!(path.positions[1], [0., 0.]);
    }

    #[test]
    fn smoothing_and_crop_math() {
        let path = vec![[0., 0.], [0., 0.], [10., 0.], [10., 0.]];
        let s = smooth_path(&path, 4);
        assert!(s[2][0] > 0. && s[2][0] < 10.);
        assert!((required_scale(0., 0.) - 1.).abs() < 1e-9);
        assert!((required_scale(0.05, 0.02) - 1.1).abs() < 1e-6);
    }
}

#[test]
fn scene_review_skips_false_cuts_and_rejects_conflicting_or_stale_choices() {
    let p: Project = serde_json::from_str(include_str!(
        "../../../../OVP-Developer-Kit-v5/examples/project.json"
    ))
    .unwrap();
    let seq = &p.sequences["main"];
    let mut ops = vec![];
    let review = |a: Value, ops: &mut Vec<Operation>| {
        apply_cuts(
            &p,
            "main",
            seq,
            &a,
            "opening",
            &seq.clips["opening"],
            &[20, 35, 45, 80],
            &mut vec![],
            ops,
        )
    };
    for bad in [
        json!({"apply":"review","markerFrames":[35],"splitFrames":[35]}),
        json!({"apply":"review","markerFrames":[35],"splitFrames":[36]}),
        json!({"apply":"review","splitFrames":[20,20]}),
        json!({"apply":"review","splitFrames":[]}),
        json!({"apply":"review","splitFrames":"all"}),
    ] {
        assert!(review(bad, &mut ops).is_err());
        assert!(ops.is_empty());
    }
    review(
        json!({"apply":"review","markerFrames":[35],"splitFrames":[80,20]}),
        &mut ops,
    )
    .unwrap();
    let tx = Transaction {
        api_version: p.schema_version.clone(),
        project_id: p.project_id.clone(),
        branch_id: "main".into(),
        base_revision: p.revision,
        transaction_id: "review".into(),
        description: "Review scenes".into(),
        operations: ops,
    };
    let result = ovp_domain::ProjectReducer::reduce_snapshot(&p, "main", &tx, "human", false, None)
        .unwrap()
        .0;
    let main = &result.sequences["main"];
    assert_eq!(main.clips.len(), 3);
    assert!(main.markers.contains_key("scene_35"));
    assert!(!main.markers.contains_key("scene_45"));
    assert!(main.clips.values().any(|c| c.start == 20 && c.length == 60));
}

#[cfg(test)]
fn linked_scene_project() -> Project {
    let mut p: Project = serde_json::from_str(include_str!(
        "../../../../OVP-Developer-Kit-v5/examples/project.json"
    ))
    .unwrap();
    let seq = p.sequences.get_mut("main").unwrap();
    seq.fps = WireRational { n: 120, d: 1 };
    let c = seq.clips.get_mut("opening").unwrap();
    c.length = 902;
    c.link_group = Some("pair".into());
    let mut audio = c.clone();
    audio.source = ClipSource::Asset {
        asset_id: "roll".into(),
        stream_id: "sound".into(),
    };
    audio.length *= 400;
    audio.track_id = "a1".into();
    seq.tracks
        .insert("a1".into(), track("Dialogue", TrackKind::Audio));
    seq.track_order.push("a1".into());
    seq.clips.insert("mic".into(), audio);
    p.assets.get_mut("roll").unwrap().streams.insert(
        "sound".into(),
        Stream::Audio {
            index: 1,
            time_base: WireRational { n: 1, d: 48000 },
            duration: WireRational { n: 10, d: 1 },
            sample_rate: 48000,
            channels: 2,
            layout: "stereo".into(),
            start_offset: None,
            sample_count: Some(480000),
        },
    );
    p
}

#[test]
fn delayed_mic_follows_the_scene_containing_its_first_sample() {
    for (cuts, end) in [
        (vec![30], 100),
        (vec![15, 30, 70], 100),
        (vec![30, 50, 70], 100),
        // More than 500 splits with one delayed mic uses clip.splitMany.
        ((1..280).collect(), 285),
    ] {
        let mut p = linked_scene_project();
        let seq = p.sequences.get_mut("main").unwrap();
        seq.fps = WireRational { n: 30000, d: 1001 };
        let fps = Rational::from_wire_positive(seq.fps).unwrap();
        let sample = |f| frame_sample(f, fps).unwrap();
        let picture = seq.clips.get_mut("opening").unwrap();
        picture.source_in = WireRational { n: 0, d: 1 };
        picture.length = end;
        let mic = seq.clips.get_mut("mic").unwrap();
        mic.start = sample(50);
        mic.length = sample(end) - mic.start;
        let seq = &p.sequences["main"];
        let mut ops = vec![];
        apply_cuts(
            &p,
            "main",
            seq,
            &json!({"apply":"split"}),
            "opening",
            &seq.clips["opening"],
            &cuts,
            &mut vec![],
            &mut ops,
        )
        .unwrap();
        let tx = Transaction {
            api_version: p.schema_version.clone(),
            project_id: p.project_id.clone(),
            branch_id: "main".into(),
            base_revision: p.revision,
            transaction_id: "split_with_mic".into(),
            description: "Split with a late microphone".into(),
            operations: ops,
        };
        let after =
            ovp_domain::ProjectReducer::reduce_snapshot(&p, "main", &tx, "human", false, None)
                .unwrap()
                .0;
        let clips = &after.sequences["main"].clips;
        assert_eq!(clips["mic"].start, sample(50));
        let sounds: Vec<_> = clips.values().filter(|c| c.track_id == "a1").collect();
        assert_eq!(
            sounds.len(),
            1 + cuts.iter().filter(|&&cut| cut > 50).count()
        );
        for mic in sounds {
            let picture = clips
                .values()
                .find(|c| c.track_id == "v1" && c.link_group == mic.link_group)
                .unwrap();
            assert!(sample(picture.start) <= mic.start);
            assert_eq!(mic.start, sample(picture.start).max(sample(50)));
            assert_eq!(
                mic.start + mic.length,
                sample(picture.start + picture.length)
            );
        }
    }
}

#[test]
fn full_scene_review_splits_linked_sound_in_one_edit() {
    let mut p = linked_scene_project();
    let seq = &p.sequences["main"];
    let frames: Vec<i64> = (1..=450).map(|n| 2 * n).collect();
    let mut ops = vec![];
    apply_cuts(
        &p,
        "main",
        seq,
        &json!({"apply":"review","splitFrames":frames,"markerFrames":[]}),
        "opening",
        &seq.clips["opening"],
        &frames,
        &mut vec![],
        &mut ops,
    )
    .unwrap();
    assert!(
        ops.len() <= 1000,
        "{} operations for 450 scene choices",
        ops.len()
    );
    let tx = Transaction {
        api_version: p.schema_version.clone(),
        project_id: p.project_id.clone(),
        branch_id: "main".into(),
        base_revision: p.revision,
        transaction_id: "all_scenes".into(),
        description: "Split 450 scenes".into(),
        operations: ops,
    };
    ovp_domain::reducer::validate_transaction_value(&json!(tx)).unwrap();
    let mut reducer = ovp_domain::ProjectReducer::new(p.clone(), "main").unwrap();
    reducer.submit(&tx, "human", false, None).unwrap();
    let mut pairs = BTreeMap::new();
    for clip in reducer.project.sequences["main"].clips.values() {
        let unit = if clip.track_id == "a1" { 400 } else { 1 };
        assert_eq!(clip.length, 2 * unit);
        assert_eq!(clip.start % (2 * unit), 0);
        pairs
            .entry(clip.link_group.clone().unwrap())
            .or_insert_with(Vec::new)
            .push(clip.start / unit);
    }
    assert_eq!(pairs.len(), 451);
    assert!(pairs.values().all(|v| v.len() == 2 && v[0] == v[1]));
    reducer.restore(reducer.project.revision).unwrap();
    assert_eq!(reducer.project.sequences, p.sequences);
    p.sequences
        .get_mut("main")
        .unwrap()
        .tracks
        .get_mut("a1")
        .unwrap()
        .locked = true;
    let mut blocked = ovp_domain::ProjectReducer::new(p.clone(), "main").unwrap();
    assert!(blocked.submit(&tx, "human", false, None).is_err());
    assert_eq!(blocked.project, p);
}

#[test]
fn repeated_splits_preserve_all_sections_and_link_boundaries() {
    let mut p: Project = serde_json::from_str(include_str!(
        "../../../../OVP-Developer-Kit-v5/examples/project.json"
    ))
    .unwrap();
    p.sequences
        .get_mut("main")
        .unwrap()
        .clips
        .get_mut("opening")
        .unwrap()
        .link_group = Some("pair".into());
    let seq = &p.sequences["main"];
    let mut ops = vec![];
    apply_cuts(
        &p,
        "main",
        seq,
        &json!({"apply":"split"}),
        "opening",
        &seq.clips["opening"],
        &[20, 45, 80],
        &mut vec![],
        &mut ops,
    )
    .unwrap();
    let tx = Transaction {
        api_version: p.schema_version.clone(),
        project_id: p.project_id.clone(),
        branch_id: "main".into(),
        base_revision: p.revision,
        transaction_id: "scenes".into(),
        description: "Split scenes".into(),
        operations: ops,
    };
    let q = ovp_domain::ProjectReducer::reduce_snapshot(&p, "main", &tx, "human", false, None)
        .unwrap()
        .0;
    let clips = &q.sequences["main"].clips;
    assert_eq!(clips.values().map(|c| c.length).sum::<i64>(), 144);
    assert_eq!(
        clips
            .values()
            .map(|c| c.link_group.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        4
    );
}
