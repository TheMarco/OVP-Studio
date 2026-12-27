//! Shared RGBA title generator. The font fallback travels with the binary.
use super::{parse_rgba_hex, TextAlign, TextStyle};
use std::sync::OnceLock;
use swash::{
    scale::{image::Content, Render, ScaleContext, Source, StrikeWith},
    shape::{Direction, ShapeContext},
    text::{Codepoint, Script},
    FontRef,
};

pub(crate) struct Motion<'a> {
    pub mode: &'a str,
    pub progress: f32,
    pub phase: f32,
    pub amount: f32,
    pub tracking: f32,
    pub weight: f32,
    pub width: f32,
    pub accent: [u8; 4],
    pub word: Option<usize>,
    pub center: [f32; 2],
    pub max_width: f32,
}
impl Default for Motion<'_> {
    fn default() -> Self {
        Self {
            mode: "plain",
            progress: 1.,
            phase: 0.,
            amount: 0.35,
            tracking: 0.,
            weight: 700.,
            width: 100.,
            accent: [255, 218, 52, 255],
            word: None,
            center: [0.5, 0.5],
            max_width: 0.88,
        }
    }
}

const MANROPE: &[u8] = include_bytes!("../native/Manrope-Bold.ttf");

fn resolve(family: &str, weight: f32) -> Option<(&'static fontdb::Database, fontdb::ID)> {
    static DB: OnceLock<fontdb::Database> = OnceLock::new();
    if family == "OVP Manrope" {
        return None;
    }
    let db = DB.get_or_init(|| {
        let mut fonts = fontdb::Database::new();
        fonts.load_system_fonts();
        fonts
    });
    let id = db
        .faces()
        .find(|f| f.post_script_name.eq_ignore_ascii_case(family))
        .map(|f| f.id)
        .or_else(|| {
            db.query(&fontdb::Query {
                families: &[fontdb::Family::Name(family)],
                weight: fontdb::Weight(weight.round() as u16),
                ..Default::default()
            })
        });
    Some((db, id?))
}

fn with_font<T>(family: &str, weight: f32, draw: impl FnOnce(FontRef<'_>) -> T) -> T {
    let fallback = FontRef::from_index(MANROPE, 0).unwrap();
    let mut draw = Some(draw);
    if let Some((db, id)) = resolve(family, weight) {
        if let Some(result) = db.with_face_data(id, |bytes, index| {
            draw.take().unwrap()(FontRef::from_index(bytes, index as usize).unwrap_or(fallback))
        }) {
            return result;
        }
    }
    draw.unwrap()(fallback)
}

pub(crate) fn fingerprint(family: &str) -> String {
    static BUNDLED: OnceLock<String> = OnceLock::new();
    if family == "OVP Manrope" {
        return BUNDLED
            .get_or_init(|| ovp_format::sha256_hex(MANROPE))
            .clone();
    }
    let Some((db, id)) = resolve(family, 700.) else {
        return String::new();
    };
    if let Some(fontdb::Source::File(path)) = db.face(id).map(|f| &f.source) {
        return ovp_format::media_path::content_hash(path, true, |_, _| {}).unwrap_or_default();
    }
    db.with_face_data(id, |data, _| ovp_format::sha256_hex(data))
        .unwrap_or_default()
}

fn over(pixel: &mut [u8], rgb: [u8; 3], alpha: f32) {
    if alpha <= 0. {
        return;
    }
    let bg = (1. - alpha) * pixel[3] as f32 / 255.;
    let sum = alpha + bg;
    for k in 0..3 {
        pixel[k] = ((rgb[k] as f32 * alpha + pixel[k] as f32 * bg) / sum).round() as u8;
    }
    pixel[3] = (sum * 255.).round() as u8;
}

pub(crate) fn draw(w: u32, h: u32, text: &str, style: &TextStyle, m: &Motion<'_>) -> Vec<u8> {
    let mut out = vec![0; w as usize * h as usize * 4];
    if text.is_empty() || w == 0 || h == 0 {
        return out;
    }
    let (r, g, b, a) = parse_rgba_hex(&style.rgba);
    let axes = [("wght", m.weight), ("wdth", m.width)];
    with_font(&style.family, m.weight, |font| {
        let mut ctx = ShapeContext::new();
        let mut lines = Vec::new();
        let mut widest = 0f32;
        let mut total = 0;
        let mut words: usize = 0;
        // Shape once at a fixed em size. Scale positioned glyphs to fit the title-safe area.
        for line in text.split('\n') {
            let script = line
                .chars()
                .map(|c| c.script())
                .find(|s| !matches!(s, Script::Common | Script::Inherited))
                .unwrap_or(Script::Latin);
            let rtl = matches!(script, Script::Arabic | Script::Hebrew);
            let mut shape = ctx
                .builder(font)
                .script(script)
                .direction(if rtl {
                    Direction::RightToLeft
                } else {
                    Direction::LeftToRight
                })
                .size(100.)
                .variations(&axes)
                .build();
            shape.add_str(line);
            let mut clusters = Vec::new();
            let mut width = 0.;
            let mut spaced = true;
            shape.shape_with(|cluster| {
                let pos = cluster.source.start as usize;
                let space = line
                    .get(pos..)
                    .and_then(|s| s.chars().next())
                    .is_some_and(char::is_whitespace);
                if !space && spaced {
                    words += 1
                }
                spaced = space;
                let glyphs = cluster.glyphs.to_vec();
                width += glyphs.iter().map(|g| g.advance).sum::<f32>() + m.tracking;
                clusters.push((glyphs, total, words.saturating_sub(1usize)));
                total += 1;
            });
            if rtl {
                clusters.reverse()
            }
            let width = (width - m.tracking).max(0.);
            widest = widest.max(width);
            lines.push((clusters, width));
        }
        let size = (style.size_px as f32)
            .clamp(1., 1024.)
            .min(w as f32 * m.max_width * 100. / widest.max(1.))
            .min(h as f32 * 0.92 / (lines.len() as f32 * 1.2))
            .max(1.);
        let scale = size / 100.;
        let metrics = ctx
            .builder(font)
            .size(size)
            .variations(&axes)
            .build()
            .metrics();
        let mut raster = ScaleContext::new();
        let mut scaler = raster.builder(font).size(size).variations(&axes).build();
        let sources = [
            Source::ColorOutline(0),
            Source::ColorBitmap(StrikeWith::BestFit),
            Source::Outline,
        ];
        let render = Render::new(&sources);
        let baseline = m.center[1] * h as f32 - (lines.len() - 1) as f32 * size * 0.6
            + (metrics.ascent - metrics.descent) * 0.5;
        for (i, (clusters, width)) in lines.into_iter().enumerate() {
            let mut x = w as f32 * m.center[0]
                + match style.align {
                    TextAlign::Center => -width * scale * 0.5,
                    TextAlign::Left => -(w as f32) * m.max_width * 0.5,
                    TextAlign::Right => w as f32 * m.max_width * 0.5 - width * scale,
                };
            for (glyphs, n, word) in clusters {
                let t = (m.progress * total as f32 - n as f32).clamp(0., 1.);
                let (alpha, dy) = match m.mode {
                    "reveal" => (t, 0.),
                    "rise" => (t, (1. - t).powi(2) * m.amount * size),
                    "wave" => (
                        1.,
                        (m.phase * std::f32::consts::TAU + n as f32 * 0.52).sin() * m.amount * size,
                    ),
                    _ => (1., 0.),
                };
                let ink = if m.mode == "karaoke" && m.word == Some(word) {
                    m.accent
                } else {
                    [r, g, b, a]
                };
                for glyph in glyphs {
                    if let Some(im) = (alpha > 0.)
                        .then(|| render.render(&mut scaler, glyph.id))
                        .flatten()
                    {
                        let p = im.placement;
                        let x0 = (x + glyph.x * scale).round() as i32 + p.left;
                        let y0 = (baseline + i as f32 * size * 1.2 + dy - glyph.y * scale).round()
                            as i32
                            - p.top;
                        for row in 0..p.height as i32 {
                            let y = y0 + row;
                            if !(0..h as i32).contains(&y) {
                                continue;
                            }
                            for col in 0..p.width as i32 {
                                let px = x0 + col;
                                if !(0..w as i32).contains(&px) {
                                    continue;
                                }
                                let k = row as usize * p.width as usize + col as usize;
                                let (rgb, coverage) = match im.content {
                                    Content::Mask => ([ink[0], ink[1], ink[2]], im.data[k]),
                                    Content::Color => (
                                        [im.data[k * 4], im.data[k * 4 + 1], im.data[k * 4 + 2]],
                                        im.data[k * 4 + 3],
                                    ),
                                    Content::SubpixelMask => {
                                        ([ink[0], ink[1], ink[2]], im.data[k * 4 + 1])
                                    }
                                };
                                let offset = (y as usize * w as usize + px as usize) * 4;
                                over(
                                    &mut out[offset..offset + 4],
                                    rgb,
                                    alpha * coverage as f32 * ink[3] as f32 / 65025.,
                                );
                            }
                        }
                    }
                    x += glyph.advance * scale;
                }
                x += m.tracking * scale;
            }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portable_text_uses_glyphs_and_highlights_only_the_active_word() {
        let style = TextStyle {
            family: "OVP Manrope".into(),
            font_hash: "0".repeat(64),
            size_px: 50.,
            rgba: "#FFFFFFFF".into(),
            align: TextAlign::Center,
        };
        let render = |t, m: &Motion| draw(256, 120, t, &style, m);
        let normal = Motion::default();
        let text = render("T", &normal);
        let count = |b: &[u8]| b.chunks_exact(4).filter(|p| p[3] > 128).count();
        assert!(count(&text) > 100 && count(&text) < 2000);
        assert_ne!(text, render("I", &normal));
        let t = render(
            "One Two",
            &Motion {
                mode: "karaoke",
                word: Some(1),
                accent: [255, 0, 0, 255],
                ..Motion::default()
            },
        );
        let red: Vec<_> = t
            .chunks_exact(4)
            .enumerate()
            .filter(|(_, p)| p[0] > 200 && p[1] == 0)
            .map(|(i, _)| i % 256)
            .collect();
        assert!(red.len() > 25 && red.iter().all(|x| *x > 112));
        assert_eq!(
            count(&render(
                "ABC",
                &Motion {
                    mode: "rise",
                    progress: 0.,
                    ..Motion::default()
                }
            )),
            0
        );
    }
}
