//! Deterministic vector graphic / particle drawing library.
//!
//! Target: supplied straight (non-premultiplied) RGBA8 surface.
//! Pure `std` only, deterministic, seekable, alpha-correct.
//!
//! Unit canvas: `x`/`y` are the graphic center in `0..1` canvas units,
//! `w`/`h` are extents in the same units. Pixel mapping is
//! `px = x_unit * width`, `py = y_unit * height`.
//! `points` are normalized `0..1` positions inside the bounding box.

/// Public graphic description.
#[derive(Debug, Clone)]
pub struct Graphic {
    /// Exact kind name: badge, bubble, lowerThird, endCard, arrow,
    /// diagram, bars, particles.
    pub kind: String,
    /// Center on the unit canvas.
    pub x: f32,
    /// Center on the unit canvas.
    pub y: f32,
    /// Width in unit-canvas units.
    pub w: f32,
    /// Height in unit-canvas units.
    pub h: f32,
    /// Primary straight RGBA color.
    pub color: [u8; 4],
    /// Secondary straight RGBA color.
    pub accent: [u8; 4],
    /// Reveal amount `0..1`.
    pub progress: f32,
    /// Deterministic seed.
    pub seed: u32,
    /// Particle / bar count hint.
    pub count: u32,
    /// Local seekable time in seconds.
    pub time: f32,
    /// Normalized points inside the bounding box.
    pub points: Vec<[f32; 2]>,
}

/// Draw `graphic` onto the straight RGBA8 `rgba` surface.
///
/// Out-of-range, offscreen, empty, or unknown inputs are safely ignored.
pub fn draw(rgba: &mut [u8], width: u32, height: u32, graphic: &Graphic) {
    if width == 0 || height == 0 {
        return;
    }
    let expect = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if rgba.len() < expect {
        return;
    }
    let gx = sanitize_center(graphic.x);
    let gy = sanitize_center(graphic.y);
    let gw = sanitize_nonneg(graphic.w);
    let gh = sanitize_nonneg(graphic.h);
    if gw <= 0.0 || gh <= 0.0 {
        return;
    }
    let progress = sanitize_unit(graphic.progress);
    if progress <= 0.0 {
        return;
    }
    let time = if graphic.time.is_finite() {
        graphic.time
    } else {
        0.0
    };
    // Bound per-draw work for hostile inputs.
    let count = graphic.count.min(4096) as usize;
    let mut pts: Vec<[f32; 2]> = Vec::new();
    pts.reserve(graphic.points.len().min(512));
    for p in graphic.points.iter().take(512) {
        pts.push([sanitize_unit(p[0]), sanitize_unit(p[1])]);
    }

    let bbox = Bbox {
        x0u: gx - gw * 0.5,
        y0u: gy - gh * 0.5,
        x1u: gx + gw * 0.5,
        y1u: gy + gh * 0.5,
    };
    let mut ctx = Ctx {
        buf: rgba,
        width,
        height,
        bbox,
        color: graphic.color,
        accent: graphic.accent,
        progress,
        seed: graphic.seed,
        count,
        time,
        points: &pts,
    };
    match graphic.kind.as_str() {
        "badge" => draw_badge(&mut ctx),
        "bubble" => draw_bubble(&mut ctx),
        "lowerThird" => draw_lower_third(&mut ctx),
        "endCard" => draw_end_card(&mut ctx),
        "arrow" => draw_arrow(&mut ctx),
        "diagram" => draw_diagram(&mut ctx),
        "bars" => draw_bars(&mut ctx),
        "particles" => draw_particles(&mut ctx),
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Internal geometry / raster helpers.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Bbox {
    x0u: f32,
    y0u: f32,
    x1u: f32,
    y1u: f32,
}

struct Ctx<'a> {
    buf: &'a mut [u8],
    width: u32,
    height: u32,
    bbox: Bbox,
    color: [u8; 4],
    accent: [u8; 4],
    progress: f32,
    seed: u32,
    count: usize,
    time: f32,
    points: &'a [[f32; 2]],
}

impl Ctx<'_> {
    fn bx0(&self) -> f32 {
        self.bbox.x0u * self.width as f32
    }
    fn by0(&self) -> f32 {
        self.bbox.y0u * self.height as f32
    }
    fn bx1(&self) -> f32 {
        self.bbox.x1u * self.width as f32
    }
    fn by1(&self) -> f32 {
        self.bbox.y1u * self.height as f32
    }
    fn cx(&self) -> f32 {
        (self.bx0() + self.bx1()) * 0.5
    }
    fn cy(&self) -> f32 {
        (self.by0() + self.by1()) * 0.5
    }
    /// Absolute pixel position of a normalized bbox point.
    fn abs_point(&self, p: [f32; 2]) -> [f32; 2] {
        [
            self.bx0() + p[0].clamp(0.0, 1.0) * (self.bx1() - self.bx0()),
            self.by0() + p[1].clamp(0.0, 1.0) * (self.by1() - self.by0()),
        ]
    }
    fn pixel(&mut self, px: i32, py: i32, src: [u8; 4], coverage: f32) {
        let (w, h) = (self.width, self.height);
        blend_pixel(self.buf, w, h, px, py, src, coverage);
    }
}

fn sanitize_unit(v: f32) -> f32 {
    if !v.is_finite() {
        0.0
    } else {
        v.clamp(0.0, 4.0)
    }
}

fn sanitize_center(v: f32) -> f32 {
    if !v.is_finite() {
        0.0
    } else {
        v.clamp(-16.0, 16.0)
    }
}

fn sanitize_nonneg(v: f32) -> f32 {
    if !v.is_finite() {
        0.0
    } else {
        v.clamp(0.0, 16.0)
    }
}

fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - clamp01(t);
    1.0 - u * u * u
}

fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

/// Deterministic hash in `[0,1)`. The value for index `i` never depends
/// on a total count, which keeps particle prefixes stable.
fn hash01(seed: u32, index: u32, channel: u32) -> f32 {
    let h = hash_u32(
        seed.wrapping_add(index.wrapping_mul(0x9e37_79b1))
            .wrapping_add(channel.wrapping_mul(0x85eb_ca6b)),
    );
    (h as f64 / 4294967296.0) as f32
}

/// Alpha-correct "over" blend of straight-RGBA `src` onto the pixel,
/// scaled by an antialiasing `coverage` in `0..1`.
fn blend_pixel(
    buf: &mut [u8],
    width: u32,
    height: u32,
    px: i32,
    py: i32,
    src: [u8; 4],
    coverage: f32,
) {
    if coverage <= 0.0 || src[3] == 0 {
        return;
    }
    if px < 0 || py < 0 {
        return;
    }
    let (w, h) = (width as i64, height as i64);
    if px as i64 >= w || py as i64 >= h {
        return;
    }
    let cov = clamp01(coverage);
    let sa = (src[3] as f32 / 255.0) * cov;
    if sa <= 0.0 {
        return;
    }
    let idx = (py as usize * width as usize + px as usize) * 4;
    if idx + 3 >= buf.len() {
        return;
    }
    let da = buf[idx + 3] as f32 / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 0.0 {
        buf[idx] = 0;
        buf[idx + 1] = 0;
        buf[idx + 2] = 0;
        buf[idx + 3] = 0;
        return;
    }
    for c in 0..3 {
        let sc = src[c] as f32 / 255.0;
        let dc = buf[idx + c] as f32 / 255.0;
        let out = (sc * sa + dc * da * (1.0 - sa)) / out_a;
        buf[idx + c] = (out.clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    buf[idx + 3] = (out_a.clamp(0.0, 1.0) * 255.0).round() as u8;
}

/// Clamp a float rect to integer pixel bounds. Returns `None` when empty.
fn clamp_rect(
    width: u32,
    height: u32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
) -> Option<(i32, i32, i32, i32)> {
    if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
        return None;
    }
    let (mut xa, mut xb) = (x0.min(x1), x0.max(x1));
    let (mut ya, mut yb) = (y0.min(y1), y0.max(y1));
    xa = xa.floor().clamp(0.0, width as f32);
    ya = ya.floor().clamp(0.0, height as f32);
    xb = xb.ceil().clamp(0.0, width as f32);
    yb = yb.ceil().clamp(0.0, height as f32);
    let (x0i, y0i, x1i, y1i) = (xa as i32, ya as i32, xb as i32, yb as i32);
    if x1i <= x0i || y1i <= y0i {
        return None;
    }
    Some((x0i, y0i, x1i, y1i))
}

fn fill_rect(ctx: &mut Ctx<'_>, x0: f32, y0: f32, x1: f32, y1: f32, color: [u8; 4]) {
    let Some((x0i, y0i, x1i, y1i)) = clamp_rect(ctx.width, ctx.height, x0, y0, x1, y1) else {
        return;
    };
    for py in y0i..y1i {
        for px in x0i..x1i {
            ctx.pixel(px, py, color, 1.0);
        }
    }
}

/// Filled circle with a 1px antialiased rim.
fn fill_circle(ctx: &mut Ctx<'_>, cx: f32, cy: f32, radius: f32, color: [u8; 4]) {
    if !radius.is_finite() || radius <= 0.0 || radius > 16384.0 {
        return;
    }
    let Some((x0i, y0i, x1i, y1i)) = clamp_rect(
        ctx.width,
        ctx.height,
        cx - radius - 1.0,
        cy - radius - 1.0,
        cx + radius + 1.0,
        cy + radius + 1.0,
    ) else {
        return;
    };
    for py in y0i..y1i {
        for px in x0i..x1i {
            let dx = px as f32 + 0.5 - cx;
            let dy = py as f32 + 0.5 - cy;
            let d = dx.hypot(dy);
            let cov = (0.5 + radius - d).clamp(0.0, 1.0);
            ctx.pixel(px, py, color, cov);
        }
    }
}

/// Thick segment with round caps and antialiased edges.
fn stroke_segment(ctx: &mut Ctx<'_>, p0: [f32; 2], p1: [f32; 2], half_width: f32, color: [u8; 4]) {
    if !half_width.is_finite() || half_width <= 0.0 || half_width > 4096.0 {
        return;
    }
    if !p0[0].is_finite() || !p0[1].is_finite() || !p1[0].is_finite() || !p1[1].is_finite() {
        return;
    }
    let pad = half_width + 1.0;
    let w = ctx.width;
    let h = ctx.height;
    let Some((x0i, y0i, x1i, y1i)) = clamp_rect(
        w,
        h,
        p0[0].min(p1[0]) - pad,
        p0[1].min(p1[1]) - pad,
        p0[0].max(p1[0]) + pad,
        p0[1].max(p1[1]) + pad,
    ) else {
        return;
    };
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let len2 = dx * dx + dy * dy;
    for py in y0i..y1i {
        for px in x0i..x1i {
            let cx = px as f32 + 0.5;
            let cy = py as f32 + 0.5;
            let t = if len2 <= 0.0 {
                0.0
            } else {
                (((cx - p0[0]) * dx + (cy - p0[1]) * dy) / len2).clamp(0.0, 1.0)
            };
            let nx = p0[0] + dx * t;
            let ny = p0[1] + dy * t;
            let d = (cx - nx).hypot(cy - ny);
            let cov = (0.5 + half_width - d).clamp(0.0, 1.0);
            ctx.pixel(px, py, color, cov);
        }
    }
}

fn point_in_polygon(poly: &[[f32; 2]], x: f32, y: f32) -> bool {
    let mut inside = false;
    let n = poly.len();
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        if (a[1] > y) != (b[1] > y) {
            let xin = a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if x < xin {
                inside = !inside;
            }
        }
    }
    inside
}

fn dist_to_poly_edge(poly: &[[f32; 2]], x: f32, y: f32) -> f32 {
    let mut best = f32::INFINITY;
    let n = poly.len();
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len2 = dx * dx + dy * dy;
        let t = if len2 <= 0.0 {
            0.0
        } else {
            (((x - a[0]) * dx + (y - a[1]) * dy) / len2).clamp(0.0, 1.0)
        };
        let nx = a[0] + dx * t;
        let ny = a[1] + dy * t;
        let d = (x - nx).hypot(y - ny);
        if d < best {
            best = d;
        }
    }
    best
}

/// Filled polygon with ~1px antialiased edges.
fn fill_polygon(ctx: &mut Ctx<'_>, poly: &[[f32; 2]], color: [u8; 4]) {
    if poly.len() < 3 || poly.len() > 256 {
        return;
    }
    let mut x0 = f32::INFINITY;
    let mut y0 = f32::INFINITY;
    let mut x1 = f32::NEG_INFINITY;
    let mut y1 = f32::NEG_INFINITY;
    for p in poly {
        if !p[0].is_finite() || !p[1].is_finite() {
            return;
        }
        x0 = x0.min(p[0]);
        y0 = y0.min(p[1]);
        x1 = x1.max(p[0]);
        y1 = y1.max(p[1]);
    }
    let w = ctx.width;
    let h = ctx.height;
    let Some((x0i, y0i, x1i, y1i)) = clamp_rect(w, h, x0 - 1.0, y0 - 1.0, x1 + 1.0, y1 + 1.0)
    else {
        return;
    };
    // Bound worst-case raster work per polygon.
    if (x1i - x0i) as i64 * (y1i - y0i) as i64 > 16_777_216 {
        return;
    }
    for py in y0i..y1i {
        for px in x0i..x1i {
            let cx = px as f32 + 0.5;
            let cy = py as f32 + 0.5;
            let inside = point_in_polygon(poly, cx, cy);
            let edge = dist_to_poly_edge(poly, cx, cy);
            let sd = if inside { -edge } else { edge };
            let cov = (0.5 - sd).clamp(0.0, 1.0);
            ctx.pixel(px, py, color, cov);
        }
    }
}

/// Filled rounded rect with antialiased edges.
fn fill_rounded_rect(
    ctx: &mut Ctx<'_>,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    radius: f32,
    color: [u8; 4],
) {
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let r = radius.clamp(0.0, ((x1 - x0).min(y1 - y0)) * 0.5);
    let w = ctx.width;
    let h = ctx.height;
    let Some((x0i, y0i, x1i, y1i)) = clamp_rect(w, h, x0 - 1.0, y0 - 1.0, x1 + 1.0, y1 + 1.0)
    else {
        return;
    };
    if (x1i - x0i) as i64 * (y1i - y0i) as i64 > 16_777_216 {
        return;
    }
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    let hx = (x1 - x0) * 0.5 - r;
    let hy = (y1 - y0) * 0.5 - r;
    for py in y0i..y1i {
        for px in x0i..x1i {
            let pxc = px as f32 + 0.5;
            let pyc = py as f32 + 0.5;
            let qx = (pxc - cx).abs() - hx;
            let qy = (pyc - cy).abs() - hy;
            let ax = qx.max(0.0);
            let ay = qy.max(0.0);
            let outside = ax.hypot(ay);
            let inside = qx.max(qy).min(0.0);
            let sd = outside + inside - r;
            let cov = (0.5 - sd).clamp(0.0, 1.0);
            ctx.pixel(px, py, color, cov);
        }
    }
}

// ---------------------------------------------------------------------------
// Shapes.
// ---------------------------------------------------------------------------

fn draw_badge(ctx: &mut Ctx<'_>) {
    let radius = (ctx.bx1() - ctx.bx0()).min(ctx.by1() - ctx.by0()) * 0.5;
    if !radius.is_finite() || radius <= 0.5 {
        return;
    }
    let scale = 0.35 + 0.65 * ease_out_cubic(ctx.progress);
    let outer = radius * scale;
    // Deterministic rotation from the seed so identical seeds match.
    let rot = hash01(ctx.seed, 0x5eed, 7) * core::f32::consts::TAU;
    let teeth = 16usize;
    let mut poly_o = Vec::with_capacity(teeth * 2);
    let mut poly_i = Vec::with_capacity(teeth * 2);
    let (ccx, ccy) = (ctx.cx(), ctx.cy());
    for k in 0..teeth * 2 {
        let a = rot + k as f32 * core::f32::consts::PI / teeth as f32;
        let rr = if k % 2 == 0 { outer } else { outer * 0.86 };
        poly_o.push([ccx + rr * a.cos(), ccy + rr * a.sin()]);
        let rr2 = rr * 0.80;
        poly_i.push([ccx + rr2 * a.cos(), ccy + rr2 * a.sin()]);
    }
    let (accent, color) = (ctx.accent, ctx.color);
    fill_polygon(ctx, &poly_o, accent);
    fill_polygon(ctx, &poly_i, color);
    // Soft glossy dot for an attractive sticker highlight.
    let (ccx, ccy) = (ctx.cx(), ctx.cy());
    fill_circle(
        ctx,
        ccx - outer * 0.18,
        ccy - outer * 0.22,
        (outer * 0.16).clamp(1.0, 24.0),
        [255, 255, 255, 70],
    );
}

fn draw_bubble(ctx: &mut Ctx<'_>) {
    let scale = 0.45 + 0.55 * ease_out_cubic(ctx.progress);
    let cx = ctx.cx();
    let cy = ctx.cy();
    let hw = (ctx.bx1() - ctx.bx0()) * 0.5 * scale;
    let hh = (ctx.bx1() - ctx.bx0()).min(ctx.by1() - ctx.by0()) * 0.5 * scale;
    if hw <= 0.5 || hh <= 0.5 {
        return;
    }
    // Tail tip: first normalized point when supplied, else a default.
    let tip = if let Some(p) = ctx.points.first() {
        ctx.abs_point(*p)
    } else {
        [
            ctx.bx0() + (ctx.bx1() - ctx.bx0()) * 0.30,
            ctx.by1() + hh * 0.55,
        ]
    };
    let base_y = cy + hh * 0.82;
    let tail_o = [
        [cx - hw * 0.28, base_y - 1.0],
        [cx - hw * 0.02, base_y - 1.0],
        tip,
    ];
    let (accent, color) = (ctx.accent, ctx.color);
    fill_polygon(ctx, &tail_o, accent);
    let r = (hw.min(hh) * 0.38).clamp(2.0, 64.0);
    fill_rounded_rect(ctx, cx - hw, cy - hh, cx + hw, cy + hh, r, accent);
    let inset = (hw.min(hh) * 0.10).clamp(1.5, 12.0);
    let tail_i = [
        [cx - hw * 0.24, base_y],
        [cx - hw * 0.06, base_y],
        [tip[0] + (cx - tip[0]) * 0.06, tip[1] + (cy - tip[1]) * 0.06],
    ];
    fill_polygon(ctx, &tail_i, color);
    fill_rounded_rect(
        ctx,
        cx - hw + inset,
        cy - hh + inset,
        cx + hw - inset,
        cy + hh - inset,
        (r - inset).max(1.0),
        color,
    );
    // Small glossy highlight, no text.
    fill_circle(
        ctx,
        cx - hw * 0.42,
        cy - hh * 0.42,
        (hw.min(hh) * 0.10).clamp(1.0, 16.0),
        [255, 255, 255, 60],
    );
}

fn draw_lower_third(ctx: &mut Ctx<'_>) {
    let x0 = ctx.bx0();
    let full_w = ctx.bx1() - x0;
    let span = ctx.by1() - ctx.by0();
    let y0 = ctx.by0() + span * 0.16;
    let y1 = ctx.by1() - span * 0.12;
    if y1 <= y0 {
        return;
    }
    let vis_w = full_w * ease_out_cubic(ctx.progress);
    if vis_w <= 0.5 {
        return;
    }
    let bar_w = (full_w * 0.028).clamp(2.0, 14.0);
    let plate_h = y1 - y0;
    let r = (plate_h * 0.24).clamp(1.0, 18.0);
    let (accent, color) = (ctx.accent, ctx.color);
    fill_rounded_rect(ctx, x0, y0, x0 + vis_w, y1, r, color);
    if vis_w > bar_w {
        fill_rect(ctx, x0, y0, x0 + bar_w.min(vis_w), y1, accent);
    }
    // Thin accent underline for a finished lower-third look.
    let uh = (plate_h * 0.07).clamp(1.0, 4.0);
    if vis_w > bar_w + 2.0 {
        fill_rect(ctx, x0 + bar_w + 2.0, y1 - uh, x0 + vis_w, y1, accent);
    }
}

fn draw_end_card(ctx: &mut Ctx<'_>) {
    let x0 = ctx.bx0();
    let y0 = ctx.by0();
    let x1 = ctx.bx1();
    let y1 = ctx.by1();
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    // Outer frame in accent.
    let (accent, color) = (ctx.accent, ctx.color);
    fill_rect(ctx, x0, y0, x1, y1, accent);
    let border = ((x1 - x0).min(y1 - y0) * 0.055).clamp(2.0, 18.0);
    // Wipe the inner field from the left with progress.
    let inner_w = (x1 - border) - (x0 + border);
    let vis_w = inner_w * clamp01(ctx.progress);
    if vis_w > 0.5 {
        let iy0 = y0 + border;
        let iy1 = y1 - border;
        let mid = iy0 + (iy1 - iy0) * 0.58;
        fill_rect(ctx, x0 + border, iy0, x0 + border + vis_w, mid, color);
        fill_rect(ctx, x0 + border, mid, x0 + border + vis_w, iy1, color);
        // Lower band keeps the two-color field visible.
        fill_rect(
            ctx,
            x0 + border,
            iy1 - (iy1 - iy0) * 0.16,
            x0 + border + vis_w,
            iy1,
            accent,
        );
    }
}

fn draw_arrow(ctx: &mut Ctx<'_>) {
    let (p0, p1) = if ctx.points.len() >= 2 {
        (ctx.abs_point(ctx.points[0]), ctx.abs_point(ctx.points[1]))
    } else {
        (
            [ctx.bx0() + (ctx.bx1() - ctx.bx0()) * 0.08, ctx.cy()],
            [ctx.bx1() - (ctx.bx1() - ctx.bx0()) * 0.08, ctx.cy()],
        )
    };
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let len = dx.hypot(dy);
    if !len.is_finite() || len <= 1.0 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let t = (ctx.bx1() - ctx.bx0())
        .abs()
        .min((ctx.by1() - ctx.by0()).abs());
    let thick = (t * 0.14).clamp(1.5, 28.0);
    let head_len = (thick * 3.2).clamp(6.0, 72.0);
    let head_half = head_len * 0.52;
    let progress = clamp01(ctx.progress);
    let tip = [p0[0] + dx * progress, p0[1] + dy * progress];
    let inset = head_len.min(len * progress * 0.9);
    let shaft_end = [tip[0] - ux * inset, tip[1] - uy * inset];
    let (accent, color) = (ctx.accent, ctx.color);
    // Shaft (skip when the reveal is still inside the head).
    if len * progress > head_len * 0.6 {
        stroke_segment(ctx, p0, shaft_end, thick * 0.5, color);
    }
    if progress > 0.02 {
        let base = [tip[0] - ux * head_len, tip[1] - uy * head_len];
        let nx = -uy;
        let ny = ux;
        let head = [
            tip,
            [base[0] + nx * head_half, base[1] + ny * head_half],
            [base[0] - nx * head_half, base[1] - ny * head_half],
        ];
        fill_polygon(ctx, &head, accent);
    }
}

fn draw_diagram(ctx: &mut Ctx<'_>) {
    // Nodes: supplied points, else a deterministic ring of five.
    let mut nodes: Vec<[f32; 2]> = Vec::new();
    if ctx.points.is_empty() {
        let n = 5usize;
        for i in 0..n {
            let a = i as f32 * core::f32::consts::TAU / n as f32 - core::f32::consts::FRAC_PI_2;
            nodes.push(ctx.abs_point([0.5 + 0.34 * a.cos(), 0.5 + 0.34 * a.sin()]));
        }
    } else {
        for p in ctx.points.iter().take(256) {
            nodes.push(ctx.abs_point(*p));
        }
    }
    if nodes.len() < 2 {
        return;
    }
    let t = (ctx.bx1() - ctx.bx0())
        .abs()
        .min((ctx.by1() - ctx.by0()).abs());
    let half = (t * 0.035).clamp(1.0, 10.0) * 0.5 + 0.75;
    let segs = nodes.len() - 1;
    let rf = clamp01(ctx.progress) * segs as f32;
    let full = rf.floor() as usize;
    let frac = rf - full as f32;
    let color = ctx.color;
    for i in 0..full.min(segs) {
        stroke_segment(ctx, nodes[i], nodes[i + 1], half, color);
    }
    if full < segs && frac > 0.001 {
        let a = nodes[full];
        let b = nodes[full + 1];
        let mid = [a[0] + (b[0] - a[0]) * frac, a[1] + (b[1] - a[1]) * frac];
        stroke_segment(ctx, a, mid, half, color);
    }
    // Nodes up to the reveal head.
    let node_r = (t * 0.055).clamp(2.0, 18.0);
    let upto = full + if frac > 0.001 { 1 } else { 0 };
    let (accent, color) = (ctx.accent, ctx.color);
    for (i, n) in nodes.iter().enumerate() {
        if i > upto {
            continue;
        }
        if i == upto && frac <= 0.001 && full < segs {
            continue;
        }
        fill_circle(ctx, n[0], n[1], node_r, accent);
        fill_circle(ctx, n[0], n[1], node_r * 0.52, color);
    }
}

fn draw_bars(ctx: &mut Ctx<'_>) {
    // Bar values come from points' y (taller when y is smaller).
    let mut values: Vec<f32> = Vec::new();
    if ctx.points.is_empty() {
        let n = ctx.count.clamp(1, 64).max(1);
        for i in 0..n {
            values.push(hash01(ctx.seed, i as u32, 11));
        }
    } else {
        for p in ctx.points.iter().take(64) {
            values.push(1.0 - p[1].clamp(0.0, 1.0));
        }
    }
    if values.is_empty() {
        return;
    }
    let n = values.len();
    let x0 = ctx.bx0();
    let x1 = ctx.bx1();
    let y1 = ctx.by1();
    let top = ctx.by0();
    let slot = (x1 - x0) / n as f32;
    if !slot.is_finite() || slot <= 0.0 {
        return;
    }
    let time = ctx.time;
    let progress = clamp01(ctx.progress);
    let bar_w = (slot * 0.62).max(1.0);
    let vis = (progress * n as f32).ceil() as usize;
    let (accent, color) = (ctx.accent, ctx.color);
    // Baseline.
    fill_rect(ctx, x0, y1 - 2.0, x0 + (x1 - x0) * progress, y1, accent);
    for (i, v) in values.iter().enumerate() {
        if i >= vis {
            break;
        }
        // Gentle deterministic animation around the data value; seekable.
        let wob = 1.0 + 0.06 * (time * 2.0 + i as f32 * 1.7).sin();
        let frac = (v.clamp(0.02, 1.0) * wob).clamp(0.02, 1.0);
        let hpx = (y1 - top) * frac;
        let bx0 = x0 + i as f32 * slot + (slot - bar_w) * 0.5;
        let bx1 = bx0 + bar_w;
        fill_rect(ctx, bx0, y1 - hpx, bx1, y1 - 2.0, color);
        let cap_h = hpx.min((y1 - top) * 0.08 + 2.0);
        fill_rect(ctx, bx0, y1 - hpx, bx1, y1 - hpx + cap_h, accent);
    }
}

/// Seekable particle position in bbox-normalized units.
/// Depends only on `(seed, index, time)` so prefixes stay stable.
fn particle_uv(seed: u32, index: u32, time: f32) -> [f32; 2] {
    let bx = hash01(seed, index, 0);
    let by = hash01(seed, index, 1);
    let vx = (hash01(seed, index, 2) - 0.5) * 0.10;
    let vy = (hash01(seed, index, 3) - 0.5) * 0.10;
    let t = if time.is_finite() { time } else { 0.0 };
    let mut x = (bx + vx * t) % 1.0;
    let mut y = (by + vy * t) % 1.0;
    if x < 0.0 {
        x += 1.0;
    }
    if y < 0.0 {
        y += 1.0;
    }
    [x, y]
}

fn draw_particles(ctx: &mut Ctx<'_>) {
    if ctx.count == 0 {
        return;
    }
    // Cap per-particle raster cost and total count.
    let n = ctx.count.min(2048);
    let progress = clamp01(ctx.progress);
    let vis = ((progress * n as f32).floor() as usize)
        .min(n)
        .max(if progress > 0.0 { 1 } else { 0 });
    let bw = ctx.bx1() - ctx.bx0();
    let bh = ctx.by1() - ctx.by0();
    if !bw.is_finite() || !bh.is_finite() || bw <= 0.0 || bh <= 0.0 {
        return;
    }
    let seed = ctx.seed;
    let time = ctx.time;
    let (color, accent) = (ctx.color, ctx.accent);
    let px_scale = (bw.min(bh) / 160.0).clamp(0.75, 3.0);
    // Snapshot geometry first so the raster loops only borrow `ctx`.
    let (x0, y0) = (ctx.bx0(), ctx.by0());
    for i in 0..vis {
        let uv = particle_uv(seed, i as u32, time);
        let cx = x0 + uv[0] * bw;
        let cy = y0 + uv[1] * bh;
        let h4 = hash01(seed, i as u32, 4);
        let h5 = hash01(seed, i as u32, 5);
        let h6 = hash01(seed, i as u32, 6);
        let radius = (1.0 + 3.0 * h4) * px_scale;
        if !radius.is_finite() || radius < 0.4 || radius > 64.0 {
            continue;
        }
        let twinkle = 0.55 + 0.45 * (time * (1.5 + 2.0 * h5) + h6 * 6.283_185_5).sin();
        let alpha_scale = clamp01(twinkle).max(0.15);
        let mut outer = color;
        outer[3] = ((outer[3] as f32) * alpha_scale) as u8;
        if outer[3] == 0 {
            continue;
        }
        // Soft spark: radial falloff squared.
        let w = ctx.width;
        let h = ctx.height;
        let Some((x0i, y0i, x1i, y1i)) = clamp_rect(
            w,
            h,
            cx - radius - 1.0,
            cy - radius - 1.0,
            cx + radius + 1.0,
            cy + radius + 1.0,
        ) else {
            continue;
        };
        for py in y0i..y1i {
            for px in x0i..x1i {
                let dx = px as f32 + 0.5 - cx;
                let dy = py as f32 + 0.5 - cy;
                let d = dx.hypot(dy) / radius;
                if d >= 1.0 {
                    continue;
                }
                let fall = 1.0 - d;
                ctx.pixel(px, py, outer, fall * fall);
            }
        }
        let mut core = accent;
        core[3] = ((core[3] as f32) * alpha_scale) as u8;
        fill_circle(ctx, cx, cy, radius * 0.38, core);
    }
}

// ---------------------------------------------------------------------------
// Tests (run: rustc --edition=2021 --test crates/ovp-plan/src/graphics.rs).
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn graphic(kind: &str) -> Graphic {
        Graphic {
            kind: kind.to_string(),
            x: 0.5,
            y: 0.5,
            w: 0.6,
            h: 0.4,
            color: [200, 40, 40, 255],
            accent: [40, 120, 255, 255],
            progress: 1.0,
            seed: 1234,
            count: 24,
            time: 1.5,
            points: vec![[0.1, 0.8], [0.4, 0.3], [0.7, 0.6], [0.9, 0.2]],
        }
    }

    fn render(kind: &str, w: u32, h: u32, mutate: impl FnOnce(&mut Graphic)) -> Vec<u8> {
        let mut g = graphic(kind);
        mutate(&mut g);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        // Opaque gray background for blend checks.
        for px in buf.chunks_exact_mut(4) {
            px[0] = 20;
            px[1] = 30;
            px[2] = 40;
            px[3] = 255;
        }
        draw(&mut buf, w, h, &g);
        buf
    }

    fn nonzero(buf: &[u8]) -> usize {
        buf.chunks_exact(4)
            .filter(|p| p[0] != 20 || p[1] != 30 || p[2] != 40)
            .count()
    }

    #[test]
    fn determinism_same_bytes() {
        for kind in [
            "badge",
            "bubble",
            "lowerThird",
            "endCard",
            "arrow",
            "diagram",
            "bars",
            "particles",
        ] {
            let a = render(kind, 96, 64, |_| {});
            let b = render(kind, 96, 64, |_| {});
            assert_eq!(a, b, "kind {kind} must be deterministic");
        }
    }

    #[test]
    fn blend_is_alpha_correct() {
        // 50% red over opaque gray must mix, not replace.
        let mut buf = vec![0u8; 4 * 8 * 8];
        for px in buf.chunks_exact_mut(4) {
            px[0] = 100;
            px[1] = 100;
            px[2] = 100;
            px[3] = 255;
        }
        let mut g = graphic("badge");
        g.x = 0.5;
        g.y = 0.5;
        g.w = 1.0;
        g.h = 1.0;
        g.color = [255, 0, 0, 128];
        g.accent = [255, 0, 0, 128];
        draw(&mut buf, 8, 8, &g);
        let center = &buf[(3 * 8 + 3) * 4..(3 * 8 + 3) * 4 + 4];
        assert!(
            center[0] > 100 && center[0] < 255,
            "red must partially cover, got {center:?}"
        );
        assert!(center[1] < 100, "green must drop, got {center:?}");
        assert_eq!(center[3], 255);
    }

    #[test]
    fn reveal_grows_coverage() {
        for kind in ["arrow", "diagram", "bars", "particles", "lowerThird"] {
            let z = nonzero(&render(kind, 96, 64, |g| g.progress = 0.0));
            let h = nonzero(&render(kind, 96, 64, |g| g.progress = 0.5));
            let f = nonzero(&render(kind, 96, 64, |g| g.progress = 1.0));
            assert_eq!(z, 0, "kind {kind} at progress 0 must draw nothing");
            assert!(f > 0, "kind {kind} at progress 1 must draw");
            assert!(h <= f, "kind {kind} reveal must be monotonic ({h} <= {f})");
        }
    }

    #[test]
    fn placement_follows_normalized_center() {
        let left = render("badge", 100, 60, |g| {
            g.x = 0.25;
            g.w = 0.2;
            g.h = 0.3;
        });
        let right = render("badge", 100, 60, |g| {
            g.x = 0.75;
            g.w = 0.2;
            g.h = 0.3;
        });
        let mass = |buf: &Vec<u8>| -> (usize, usize) {
            let mut l = 0;
            let mut r = 0;
            for (i, px) in buf.chunks_exact(4).enumerate() {
                if px[0] != 20 || px[1] != 30 || px[2] != 40 {
                    if (i % 100) < 50 {
                        l += 1
                    } else {
                        r += 1
                    }
                }
            }
            (l, r)
        };
        let (ll, lr) = mass(&left);
        let (rl, rr) = mass(&right);
        assert!(ll > lr, "left badge must paint mostly left ({ll} vs {lr})");
        assert!(
            rr > rl,
            "right badge must paint mostly right ({rr} vs {rl})"
        );
    }

    #[test]
    fn particles_prefix_stable_and_seekable() {
        // Positions must not depend on the total count.
        for i in [0, 1, 5, 23] {
            assert_eq!(particle_uv(99, i, 2.5), particle_uv(99, i, 2.5));
        }
        assert_ne!(particle_uv(7, 3, 0.0), particle_uv(7, 3, 5.0));
        // Huge counts are bounded and safe.
        let mut buf = vec![0u8; 4 * 32 * 32];
        let mut g = graphic("particles");
        g.count = 1_000_000;
        draw(&mut buf, 32, 32, &g);
    }

    #[test]
    fn offscreen_and_degenerate_inputs_are_safe() {
        let mut buf = vec![1u8; 4 * 16 * 16];
        let before = buf.clone();
        let mut g = graphic("diagram");
        g.x = 50.0;
        g.y = -50.0;
        g.w = 10.0;
        g.h = 10.0;
        draw(&mut buf, 16, 16, &g);
        assert_eq!(buf, before, "fully offscreen draw must not touch buffer");
        // Degenerate surface / buffer mismatch must not panic.
        let mut tiny = vec![0u8; 3];
        draw(&mut tiny, 16, 16, &graphic("badge"));
        let mut empty: Vec<u8> = vec![];
        draw(&mut empty, 0, 0, &graphic("badge"));
        let g2 = graphic("nope-unknown-kind");
        let mut buf2 = vec![5u8; 4 * 8 * 8];
        draw(&mut buf2, 8, 8, &g2);
        assert!(buf2.iter().all(|b| *b == 5));
    }
}
