//! Deterministic CPU optical-flow motion-compensated RGBA8 interpolation.
//!
//! `interpolate` blends two frames at time `t`. Real translations are
//! motion-compensated (single image at the midpoint); hard cuts hold the
//! nearest endpoint. No dependencies beyond `std`.

/// Interpolate between two RGBA8 frames.
///
/// Returns `None` for malformed dimensions, mismatched lengths, or
/// non-finite `t`. `t <= 0` returns `a`, `t >= 1` returns `b` exactly.
pub(crate) fn interpolate(a: &[u8], b: &[u8], width: u32, height: u32, t: f32) -> Option<Vec<u8>> {
    if width == 0 || height == 0 {
        return None;
    }
    if !t.is_finite() {
        return None;
    }
    let pixels_u64 = (width as u64).checked_mul(height as u64)?;
    let expect_u64 = pixels_u64.checked_mul(4)?;
    if expect_u64 > usize::MAX as u64 {
        return None;
    }
    let expect = expect_u64 as usize;
    if a.len() != expect || b.len() != expect {
        return None;
    }
    if t <= 0.0 {
        return Some(a.to_vec());
    }
    if t >= 1.0 {
        return Some(b.to_vec());
    }
    if a == b {
        return Some(a.to_vec());
    }
    let w = width as usize;
    let h = height as usize;

    let ga = to_gray(a, w, h);
    let gb = to_gray(b, w, h);

    // Capped base resolution (~36864 px) bounds HD/4K work.
    let mut factor: usize = 1;
    while ceil_div(w, factor) * ceil_div(h, factor) > 36_864 && factor < 32 {
        factor *= 2;
    }
    let (ba, bw, bh) = downsample_box(&ga, w, h, factor);
    let (bb, _, _) = downsample_box(&gb, w, h, factor);

    // Hard-cut detection on the base: large mean change over a large
    // fraction of the frame means a cut, not motion.
    let (mean0, frac) = diff_stats(&ba, &bb);
    if is_cut(mean0, frac) {
        if t < 0.5 {
            return Some(a.to_vec());
        }
        return Some(b.to_vec());
    }

    // Coarse-to-fine global translation on the base pyramid.
    let (dx0, dy0, _) = global_shift(&ba, &bb, bw, bh);
    // Scale to full resolution and refine with strided sampling.
    let mut gx = dx0 * factor as i32;
    let mut gy = dy0 * factor as i32;
    let stride = factor.max(1);
    let refine_r = factor.min(8).max(2) as i32;
    let (rgx, rgy, rmean) = refine_strided(&ga, &gb, w, h, gx, gy, refine_r, stride);
    gx = rgx;
    gy = rgy;
    let best_mean = rmean;

    // Confidence: need a real improvement over zero and a good alignment.
    let zero_mean = overlap_mean(&ga, &gb, w, h, 0, 0, stride).unwrap_or(f64::MAX);
    let improves = zero_mean - best_mean > 1.5 && best_mean < zero_mean * 0.97;
    if !improves || best_mean > 50.0 {
        gx = 0;
        gy = 0;
    }
    if w < 2 || h < 2 {
        return Some(cross_dissolve(a, b, t));
    }

    // Bounded spatial grid of vectors, locally refined then smoothed.
    let (nx, ny, step) = grid_dims(w, h);
    let mut field = vec![(gx as f32, gy as f32); nx * ny];
    refine_grid(&ga, &gb, w, h, &mut field, nx, ny, step);
    if field.iter().all(|v| *v == (0., 0.)) {
        return Some(cross_dissolve(a, b, t));
    }
    smooth_field(&mut field, nx, ny);

    Some(warp_blend(a, b, w, h, &field, nx, ny, step, t))
}

fn ceil_div(n: usize, d: usize) -> usize {
    (n + d - 1) / d
}

pub(crate) fn to_gray(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut g = Vec::with_capacity(w * h);
    for px in rgba.chunks_exact(4) {
        let r = px[0] as u32;
        let gg = px[1] as u32;
        let bb = px[2] as u32;
        g.push(((77 * r + 150 * gg + 29 * bb) >> 8) as u8);
    }
    g
}

/// Box-average downsample by integer `factor` (ceil dims). Deterministic.
fn downsample_box(gray: &[u8], w: usize, h: usize, factor: usize) -> (Vec<u8>, usize, usize) {
    if factor <= 1 {
        return (gray.to_vec(), w, h);
    }
    let bw = ceil_div(w, factor);
    let bh = ceil_div(h, factor);
    let mut out = vec![0u8; bw * bh];
    for oy in 0..bh {
        for ox in 0..bw {
            let x0 = ox * factor;
            let y0 = oy * factor;
            let x1 = (x0 + factor).min(w);
            let y1 = (y0 + factor).min(h);
            let mut sum: u32 = 0;
            let mut n: u32 = 0;
            for y in y0..y1 {
                for x in x0..x1 {
                    sum += gray[y * w + x] as u32;
                    n += 1;
                }
            }
            out[oy * bw + ox] = if n == 0 { 0 } else { ((sum + n / 2) / n) as u8 };
        }
    }
    (out, bw, bh)
}

fn half(gray: &[u8], w: usize, h: usize) -> (Vec<u8>, usize, usize) {
    let w1 = (w / 2).max(1);
    let h1 = (h / 2).max(1);
    let mut out = vec![0u8; w1 * h1];
    for y in 0..h1 {
        for x in 0..w1 {
            let sx = x * 2;
            let sy = y * 2;
            let mut sum: u32 = 0;
            let mut n: u32 = 0;
            for dy in 0..2 {
                for dx in 0..2 {
                    let px = (sx + dx).min(w - 1);
                    let py = (sy + dy).min(h - 1);
                    sum += gray[py * w + px] as u32;
                    n += 1;
                }
            }
            out[y * w1 + x] = ((sum + n / 2) / n) as u8;
        }
    }
    (out, w1, h1)
}

/// Mean absolute difference at zero shift + fraction of pixels with
/// abs-diff > 32.
fn diff_stats(a: &[u8], b: &[u8]) -> (f64, f64) {
    debug_assert_eq!(a.len(), b.len());
    if a.is_empty() {
        return (0.0, 0.0);
    }
    let mut sum: u64 = 0;
    let mut big: u64 = 0;
    for (&x, &y) in a.iter().zip(b.iter()) {
        let d = x.abs_diff(y) as u64;
        sum += d;
        if d > 32 {
            big += 1;
        }
    }
    let n = a.len() as f64;
    (sum as f64 / n, big as f64 / n)
}

fn is_cut(mean: f64, frac: f64) -> bool {
    // Robust: whole-frame large change (cut) vs. small moving object
    // (translation of a square is ~10-30 mean over ~10% of pixels).
    mean > 70.0 || (mean > 40.0 && frac > 0.40) || (frac > 0.75 && mean > 25.0)
}

/// Mean SAD over the overlapping region for shift (dx, dy).
fn overlap_sum(
    a: &[u8],
    b: &[u8],
    w: usize,
    h: usize,
    dx: i32,
    dy: i32,
    stride: usize,
) -> Option<(u64, u64)> {
    let st = stride.max(1) as i32;
    let x0 = 0.max(-dx);
    let y0 = 0.max(-dy);
    let x1 = (w as i32).min(w as i32 - dx);
    let y1 = (h as i32).min(h as i32 - dy);
    if x0 >= x1 || y0 >= y1 {
        return None;
    }
    let mut sum: u64 = 0;
    let mut n: u64 = 0;
    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        // Deterministic stride pattern anchored at 0.
        let use_row = (y % st) == 0;
        if use_row {
            while x < x1 {
                if (x % st) == 0 {
                    let ai = y as usize * w + x as usize;
                    let bi = (y + dy) as usize * w + (x + dx) as usize;
                    sum += a[ai].abs_diff(b[bi]) as u64;
                    n += 1;
                }
                x += 1;
            }
        }
        y += 1;
    }
    if n == 0 {
        return None;
    }
    Some((sum, n))
}

pub(crate) fn overlap_mean(
    a: &[u8],
    b: &[u8],
    w: usize,
    h: usize,
    dx: i32,
    dy: i32,
    stride: usize,
) -> Option<f64> {
    overlap_sum(a, b, w, h, dx, dy, stride).map(|(s, n)| s as f64 / n as f64)
}

/// Exhaustive search around (0,0) with `radius`. Tie-break prefers the
/// smallest motion for determinism on flat frames.
fn best_shift_around(
    a: &[u8],
    b: &[u8],
    w: usize,
    h: usize,
    cx: i32,
    cy: i32,
    radius: i32,
    stride: usize,
    prefer_zero: bool,
) -> (i32, i32, f64) {
    let mut best_dx = cx;
    let mut best_dy = cy;
    let mut best_mean = overlap_mean(a, b, w, h, cx, cy, stride).unwrap_or(f64::MAX);
    // Fixed scan order for determinism.
    for dy in (cy - radius)..=(cy + radius) {
        for dx in (cx - radius)..=(cx + radius) {
            if dx == cx && dy == cy {
                continue;
            }
            let Some(m) = overlap_mean(a, b, w, h, dx, dy, stride) else {
                continue;
            };
            if m < best_mean - 1e-9 {
                best_mean = m;
                best_dx = dx;
                best_dy = dy;
            } else if (m - best_mean).abs() <= 1e-9 && prefer_zero {
                // Tie: smaller overall magnitude, then smaller adjustment.
                let cur_mag = dx.abs() + dy.abs();
                let best_mag = best_dx.abs() + best_dy.abs();
                let cur_adj = (dx - cx).abs() + (dy - cy).abs();
                let best_adj = (best_dx - cx).abs() + (best_dy - cy).abs();
                if (cur_mag, cur_adj, dx, dy) < (best_mag, best_adj, best_dx, best_dy) {
                    best_dx = dx;
                    best_dy = dy;
                }
            }
        }
    }
    (best_dx, best_dy, best_mean)
}

/// Coarse-to-fine global shift on the base image pyramid.
fn global_shift(a: &[u8], b: &[u8], w: usize, h: usize) -> (i32, i32, f64) {
    // Build pyramid: base -> half -> quarter while large enough.
    let mut levels: Vec<(Vec<u8>, usize, usize)> = Vec::new();
    levels.push((a.to_vec(), w, h));
    // Keep b's pyramid in parallel.
    let mut b_levels: Vec<(Vec<u8>, usize, usize)> = Vec::new();
    b_levels.push((b.to_vec(), w, h));
    while levels
        .last()
        .map(|(_, lw, lh)| *lw >= 32 && *lh >= 32)
        .unwrap_or(false)
        && levels.len() < 3
    {
        let (g, lw, lh) = levels.last().unwrap();
        let (h1, w1, hh1) = half(g, *lw, *lh);
        let (bg, blw, blh) = b_levels.last().unwrap();
        let (h2, w2, hh2) = half(bg, *blw, *blh);
        debug_assert_eq!((w1, hh1), (w2, hh2));
        levels.push((h1, w1, hh1));
        b_levels.push((h2, w2, hh2));
    }
    // Search coarsest first.
    let top = levels.len() - 1;
    let (_, tw, th) = &levels[top];
    let mut r = ((*tw).min(*th) / 4).clamp(4, 16) as i32;
    r = r.min((*tw).min(*th) as i32 - 1).max(1);
    let (ta, _, _) = &levels[top];
    let (tb, _, _) = &b_levels[top];
    let (mut dx, mut dy, _) = best_shift_around(ta, tb, *tw, *th, 0, 0, r, 1, true);
    // Propagate down, refining +-2 at each finer level.
    for li in (0..top).rev() {
        dx *= 2;
        dy *= 2;
        let (la, lw, lh) = &levels[li];
        let (lb, _, _) = &b_levels[li];
        // Clamp guess inside a sane range.
        let max_r = ((*lw).min(*lh) / 2).max(4) as i32;
        dx = dx.clamp(-max_r, max_r);
        dy = dy.clamp(-max_r, max_r);
        let (ndx, ndy, _) = best_shift_around(la, lb, *lw, *lh, dx, dy, 2, 1, true);
        dx = ndx;
        dy = ndy;
    }
    let (ba, bw2, bh2) = &levels[0];
    let (bb2, _, _) = &b_levels[0];
    let m = overlap_mean(ba, bb2, *bw2, *bh2, dx, dy, 1).unwrap_or(f64::MAX);
    (dx, dy, m)
}

pub(crate) fn refine_strided(
    a: &[u8],
    b: &[u8],
    w: usize,
    h: usize,
    gx: i32,
    gy: i32,
    radius: i32,
    stride: usize,
) -> (i32, i32, f64) {
    let max_r = (w.min(h) / 2).max(2) as i32;
    let cx = gx.clamp(-max_r, max_r);
    let cy = gy.clamp(-max_r, max_r);
    best_shift_around(a, b, w, h, cx, cy, radius, stride, true)
}

fn grid_dims(w: usize, h: usize) -> (usize, usize, usize) {
    let area = (w as f64) * (h as f64);
    let mut step = (area / 768.0).sqrt().ceil() as usize;
    step = step.clamp(8, 128);
    let mut nx = ceil_div(w, step).max(1);
    let mut ny = ceil_div(h, step).max(1);
    while nx * ny > 768 {
        step += 8;
        nx = ceil_div(w, step).max(1);
        ny = ceil_div(h, step).max(1);
    }
    (nx.max(1), ny.max(1), step)
}

/// Locally refine each grid node with a small block match around the
/// global vector; flat blocks keep the global vector.
fn refine_grid(
    ga: &[u8],
    gb: &[u8],
    w: usize,
    h: usize,
    field: &mut [(f32, f32)],
    nx: usize,
    ny: usize,
    step: usize,
) {
    if w < 4 || h < 4 {
        return;
    }
    let bw = 8.min(w).min(step * 2).max(2);
    let bh = 8.min(h).min(step * 2).max(2);
    for gy in 0..ny {
        for gx in 0..nx {
            let cx = ((gx * step + step / 2).min(w - 1)) as i32;
            let cy = ((gy * step + step / 2).min(h - 1)) as i32;
            let (vx, vy) = field[gy * nx + gx];
            // Block origin in `a`, clamped to fit.
            let bx = (cx - bw as i32 / 2).clamp(0, w as i32 - bw as i32);
            let by = (cy - bh as i32 / 2).clamp(0, h as i32 - bh as i32);
            // Texture gate: skip flat blocks (ambiguous).
            let mut mn = 255u8;
            let mut mx = 0u8;
            for y in 0..bh {
                for x in 0..bw {
                    let v = ga[(by as usize + y) * w + (bx as usize + x)];
                    mn = mn.min(v);
                    mx = mx.max(v);
                }
            }
            if mx.saturating_sub(mn) < 16 {
                continue;
            }
            let base_dx = vx.round() as i32;
            let base_dy = vy.round() as i32;
            let base_sad = block_sad(ga, gb, w, h, bx, by, base_dx, base_dy, bw, bh);
            let mut best_dx = base_dx;
            let mut best_dy = base_dy;
            let mut best_sad = base_sad;
            for dy in -2..=2 {
                for dx in -2..=2 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let cdx = base_dx + dx;
                    let cdy = base_dy + dy;
                    let s = block_sad(ga, gb, w, h, bx, by, cdx, cdy, bw, bh);
                    // Strictly better wins; ties keep the global (smaller
                    // adjustment) for determinism.
                    if s < best_sad {
                        best_sad = s;
                        best_dx = cdx;
                        best_dy = cdy;
                    }
                }
            }
            field[gy * nx + gx] = (best_dx as f32, best_dy as f32);
        }
    }
}

fn block_sad(
    ga: &[u8],
    gb: &[u8],
    w: usize,
    h: usize,
    bx: i32,
    by: i32,
    dx: i32,
    dy: i32,
    bw: usize,
    bh: usize,
) -> u64 {
    // Candidate block must fit in `b`; otherwise treat as infinitely bad.
    if bx + dx < 0 || by + dy < 0 {
        return u64::MAX;
    }
    if (bx + dx + bw as i32) > w as i32 || (by + dy + bh as i32) > h as i32 {
        return u64::MAX;
    }
    let ox = bx + dx;
    let oy = by + dy;
    let mut s: u64 = 0;
    for y in 0..bh {
        for x in 0..bw {
            let va = ga[(by as usize + y) * w + (bx as usize + x)];
            let vb = gb[(oy as usize + y) * w + (ox as usize + x)];
            s += va.abs_diff(vb) as u64;
        }
    }
    s
}

/// One 3x3 box smoothing pass over the vector field (deterministic).
fn smooth_field(field: &mut [(f32, f32)], nx: usize, ny: usize) {
    if nx * ny <= 1 {
        return;
    }
    let src = field.to_vec();
    for y in 0..ny {
        for x in 0..nx {
            let mut sx = 0.0f32;
            let mut sy = 0.0f32;
            let mut n = 0.0f32;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let xx = (x as i32 + dx).clamp(0, nx as i32 - 1) as usize;
                    let yy = (y as i32 + dy).clamp(0, ny as i32 - 1) as usize;
                    sx += src[yy * nx + xx].0;
                    sy += src[yy * nx + xx].1;
                    n += 1.0;
                }
            }
            field[y * nx + x] = (sx / n, sy / n);
        }
    }
}

fn cross_dissolve(a: &[u8], b: &[u8], t: f32) -> Vec<u8> {
    let u = 1.0 - t;
    let mut out = Vec::with_capacity(a.len());
    for (&x, &y) in a.iter().zip(b.iter()) {
        out.push(((u * x as f32 + t * y as f32).round().clamp(0.0, 255.0)) as u8);
    }
    out
}

fn sample_bilinear(rgba: &[u8], w: usize, h: usize, x: f32, y: f32, ch: usize) -> f32 {
    let xc = x.clamp(0.0, w as f32 - 1.0);
    let yc = y.clamp(0.0, h as f32 - 1.0);
    let x0 = xc.floor() as usize;
    let y0 = yc.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = xc - x0 as f32;
    let fy = yc - y0 as f32;
    let i00 = (y0 * w + x0) * 4 + ch;
    let i10 = (y0 * w + x1) * 4 + ch;
    let i01 = (y1 * w + x0) * 4 + ch;
    let i11 = (y1 * w + x1) * 4 + ch;
    let v00 = rgba[i00] as f32;
    let v10 = rgba[i10] as f32;
    let v01 = rgba[i01] as f32;
    let v11 = rgba[i11] as f32;
    let top = v00 + (v10 - v00) * fx;
    let bot = v01 + (v11 - v01) * fx;
    top + (bot - top) * fy
}

fn field_at(
    field: &[(f32, f32)],
    nx: usize,
    ny: usize,
    step: usize,
    x: usize,
    y: usize,
) -> (f32, f32) {
    if nx == 1 && ny == 1 {
        return field[0];
    }
    // Node centers at (i+0.5)*step; map pixel -> grid space.
    let fx = x as f32 / step as f32 - 0.5;
    let fy = y as f32 / step as f32 - 0.5;
    let ix0 = fx.floor() as i32;
    let iy0 = fy.floor() as i32;
    let tx = (fx - ix0 as f32).clamp(0.0, 1.0);
    let ty = (fy - iy0 as f32).clamp(0.0, 1.0);
    let ix0c = ix0.clamp(0, nx as i32 - 1) as usize;
    let iy0c = iy0.clamp(0, ny as i32 - 1) as usize;
    let ix1c = (ix0 + 1).clamp(0, nx as i32 - 1) as usize;
    let iy1c = (iy0 + 1).clamp(0, ny as i32 - 1) as usize;
    let (ax, ay) = field[iy0c * nx + ix0c];
    let (bx, by) = field[iy0c * nx + ix1c];
    let (cx, cy) = field[iy1c * nx + ix0c];
    let (dx, dy) = field[iy1c * nx + ix1c];
    let top_x = ax + (bx - ax) * tx;
    let top_y = ay + (by - ay) * tx;
    let bot_x = cx + (dx - cx) * tx;
    let bot_y = cy + (dy - cy) * tx;
    (top_x + (bot_x - top_x) * ty, top_y + (bot_y - top_y) * ty)
}

/// Compensated warp: sample `a` at q - v*t and `b` at q + v*(1-t),
/// then blend by `t`.
fn warp_blend(
    a: &[u8],
    b: &[u8],
    w: usize,
    h: usize,
    field: &[(f32, f32)],
    nx: usize,
    ny: usize,
    step: usize,
    t: f32,
) -> Vec<u8> {
    let u = 1.0 - t;
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let (vx, vy) = field_at(field, nx, ny, step, x, y);
            let ax = x as f32 - vx * t;
            let ay = y as f32 - vy * t;
            let bxp = x as f32 + vx * (1.0 - t);
            let byp = y as f32 + vy * (1.0 - t);
            for ch in 0..4 {
                let va = sample_bilinear(a, w, h, ax, ay, ch);
                let vb = sample_bilinear(b, w, h, bxp, byp, ch);
                out.push(((u * va + t * vb).round().clamp(0.0, 255.0)) as u8);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, px: [u8; 4]) -> Vec<u8> {
        let mut v = Vec::with_capacity(w as usize * h as usize * 4);
        for _ in 0..(w as usize * h as usize) {
            v.extend_from_slice(&px);
        }
        v
    }

    fn square(w: u32, h: u32, sx: u32, sy: u32, size: u32, fg: [u8; 4], bg: [u8; 4]) -> Vec<u8> {
        let mut v = solid(w, h, bg);
        for y in sy..(sy + size).min(h) {
            for x in sx..(sx + size).min(w) {
                let i = ((y as usize * w as usize) + x as usize) * 4;
                v[i..i + 4].copy_from_slice(&fg);
            }
        }
        v
    }

    fn luma(px: &[u8]) -> f32 {
        0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32
    }

    fn at(frame: &[u8], w: u32, x: u32, y: u32) -> &[u8] {
        let i = ((y as usize * w as usize) + x as usize) * 4;
        &frame[i..i + 4]
    }

    #[test]
    fn endpoints_exact() {
        let w = 16;
        let h = 16;
        let a = square(w, h, 2, 2, 6, [255, 255, 255, 255], [0, 0, 0, 255]);
        let b = square(w, h, 8, 8, 6, [255, 255, 255, 255], [0, 0, 0, 255]);
        assert_eq!(interpolate(&a, &b, w, h, 0.0).unwrap(), a);
        assert_eq!(interpolate(&a, &b, w, h, 1.0).unwrap(), b);
        assert_eq!(interpolate(&a, &b, w, h, -1.0).unwrap(), a);
        assert_eq!(interpolate(&a, &b, w, h, 2.0).unwrap(), b);
    }

    #[test]
    fn malformed_rejected() {
        let a = vec![0u8; 16];
        let b = vec![0u8; 16];
        assert!(interpolate(&a, &b, 0, 4, 0.5).is_none());
        assert!(interpolate(&a, &b, 2, 0, 0.5).is_none());
        assert!(interpolate(&a, &b, 2, 2, 0.5).is_some());
        assert!(interpolate(&a, &b, 2, 3, 0.5).is_none());
        assert!(interpolate(&a, &a, 2, 2, f32::NAN).is_none());
        assert!(interpolate(&a, &a, 2, 2, f32::INFINITY).is_none());
        let short = vec![0u8; 15];
        assert!(interpolate(&short, &a, 2, 2, 0.5).is_none());
    }

    #[test]
    fn midpoint_is_single_centered_square_not_ghost() {
        let (w, h) = (64, 64);
        let white = [255, 255, 255, 255];
        let black = [0, 0, 0, 255];
        let a = square(w, h, 8, 24, 16, white, black);
        let b = square(w, h, 32, 24, 16, white, black);
        let mid = interpolate(&a, &b, w, h, 0.5).expect("some");
        assert_eq!(mid.len(), (w * h * 4) as usize);
        // Expected midpoint square spans x=20..36; center bright.
        assert!(luma(at(&mid, w, 28, 32)) > 200.0, "center must be bright");
        // Old positions must be background, not ghostly gray.
        assert!(luma(at(&mid, w, 16, 32)) < 100.0, "a-site must not ghost");
        assert!(luma(at(&mid, w, 40, 32)) < 100.0, "b-site must not ghost");
        // Deterministic.
        let mid2 = interpolate(&a, &b, w, h, 0.5).unwrap();
        assert_eq!(mid, mid2);
    }

    #[test]
    fn cuts_hold_nearest() {
        let (w, h) = (32, 32);
        let black = solid(w, h, [0, 0, 0, 255]);
        let white = solid(w, h, [255, 255, 255, 255]);
        assert_eq!(interpolate(&black, &white, w, h, 0.25).unwrap(), black);
        assert_eq!(interpolate(&black, &white, w, h, 0.75).unwrap(), white);
        let red = solid(w, h, [255, 0, 0, 255]);
        let blue = solid(w, h, [0, 0, 255, 255]);
        assert_eq!(interpolate(&red, &blue, w, h, 0.25).unwrap(), red);
        assert_eq!(interpolate(&red, &blue, w, h, 0.75).unwrap(), blue);
    }

    #[test]
    fn tiny_frames_ok() {
        for (w, h) in [(1, 1), (2, 2), (3, 5), (4, 4), (7, 7)] {
            let a = solid(w, h, [10, 20, 30, 255]);
            let b = solid(w, h, [200, 210, 220, 255]);
            let m = interpolate(&a, &b, w, h, 0.5).expect("tiny some");
            assert_eq!(m.len(), (w * h * 4) as usize);
        }
        // 1x1 near-grays dissolve linearly (black/white 1px is a cut).
        let a = vec![100, 100, 100, 255];
        let b = vec![110, 110, 110, 255];
        let m = interpolate(&a, &b, 1, 1, 0.5).unwrap();
        assert!((m[0] as i32 - 105).abs() <= 1);
        assert_eq!(m[3], 255);
        // 1x1 hard cut holds nearest.
        let c = vec![0, 0, 0, 255];
        let d = vec![255, 255, 255, 255];
        assert_eq!(interpolate(&c, &d, 1, 1, 0.5).unwrap(), d);
    }

    #[test]
    fn flat_and_alpha() {
        let (w, h) = (24, 24);
        // Flat different grays dissolve tocmd middle gray.
        let a = solid(w, h, [100, 100, 100, 255]);
        let b = solid(w, h, [110, 110, 110, 255]);
        let m = interpolate(&a, &b, w, h, 0.5).unwrap();
        assert!((m[0] as i32 - 105).abs() <= 1);
        assert_eq!(m[3], 255);
        // Opaque alpha stays opaque through motion path.
        let white = [255, 255, 255, 255];
        let black = [0, 0, 0, 255];
        let a2 = square(w, h, 2, 8, 8, white, black);
        let b2 = square(w, h, 12, 8, 8, white, black);
        let m2 = interpolate(&a2, &b2, w, h, 0.5).unwrap();
        assert!(m2.chunks_exact(4).all(|p| p[3] == 255));
        // Transparent frames stay transparent.
        let t1 = solid(8, 8, [255, 0, 0, 0]);
        let t2 = solid(8, 8, [0, 0, 255, 0]);
        let mt = interpolate(&t1, &t2, 8, 8, 0.5).unwrap();
        assert!(mt.chunks_exact(4).all(|p| p[3] == 0));
    }

    #[test]
    fn hd_bounds_ok() {
        let (w, h) = (320, 180);
        let a = solid(w, h, [20, 40, 60, 255]);
        let b = solid(w, h, [200, 180, 160, 255]);
        let m = interpolate(&a, &b, w, h, 0.5).expect("hd some");
        assert_eq!(m.len(), (w * h * 4) as usize);
    }
}
