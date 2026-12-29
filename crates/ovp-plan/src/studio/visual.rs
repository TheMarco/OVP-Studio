//! Example-based visual similarity search across video and still sources.
//!
//! Renders low-resolution thumbnails in isolation (mirroring
//! `editor::preview`: a working project with unrelated clips cleared and the
//! sequence scaled so the long edge is at most 160px) with one reused
//! `SceneRenderer`, then compares spatial color + structure descriptors.
//! Pure descriptor math between the `--pure` markers is dependency-free so it
//! can be unit-tested on synthetic frames without a renderer.
use super::*;
use std::collections::BTreeMap;

const MAX_THUMBS: usize = 256;
const LONG_EDGE: f64 = 160.;
const GRID: usize = 8;
const CELLS: usize = GRID * GRID;
const COLOR_WEIGHT: f64 = 0.55;

// --pure-start

#[derive(Debug, Clone, PartialEq)]
struct Descriptor {
    rgb: [[f32; 3]; CELLS],
    luma: [f32; CELLS],
}

/// Average each thumbnail cell: per-cell RGB keeps layout, luma feeds structure.
fn describe(rgba: &[u8], w: u32, h: u32) -> Descriptor {
    let (w, h) = (w.max(1) as usize, h.max(1) as usize);
    let mut rgb = [[0f32; 3]; CELLS];
    let mut luma = [0f32; CELLS];
    let mut count = [0u32; CELLS];
    for y in 0..h {
        let gy = (y * GRID / h).min(GRID - 1);
        for x in 0..w {
            let gx = (x * GRID / w).min(GRID - 1);
            let o = (y * w + x) * 4;
            let px = |k: usize| rgba.get(o + k).copied().unwrap_or(0) as f32;
            let (r, g, b) = (px(0), px(1), px(2));
            let c = gy * GRID + gx;
            rgb[c][0] += r;
            rgb[c][1] += g;
            rgb[c][2] += b;
            luma[c] += r * 0.2126 + g * 0.7152 + b * 0.0722;
            count[c] += 1;
        }
    }
    for c in 0..CELLS {
        let n = count[c].max(1) as f32;
        for k in 0..3 {
            rgb[c][k] /= n * 255.;
        }
        luma[c] /= n * 255.;
    }
    Descriptor { rgb, luma }
}

fn mean(v: &[f32; CELLS]) -> f64 {
    v.iter().map(|&x| x as f64).sum::<f64>() / CELLS as f64
}

/// 0..1 similarity (high = similar): spatial color distance blended with
/// zero-mean luma correlation, so equal global color in another layout scores low.
fn similarity(a: &Descriptor, b: &Descriptor) -> f64 {
    let mut color = 0f64;
    for c in 0..CELLS {
        let mut d = 0f64;
        for k in 0..3 {
            let t = a.rgb[c][k] as f64 - b.rgb[c][k] as f64;
            d += t * t;
        }
        color += d.sqrt();
    }
    color /= CELLS as f64 * 3f64.sqrt();
    let (ma, mb) = (mean(&a.luma), mean(&b.luma));
    let (mut num, mut da, mut db) = (0f64, 0f64, 0f64);
    for c in 0..CELLS {
        let (x, y) = (a.luma[c] as f64 - ma, b.luma[c] as f64 - mb);
        num += x * y;
        da += x * x;
        db += y * y;
    }
    let denom = (da * db).sqrt();
    let corr = if denom < 1e-9 {
        if da < 1e-9 && db < 1e-9 {
            1.
        } else {
            0.
        }
    } else {
        (num / denom).clamp(-1., 1.)
    };
    (COLOR_WEIGHT * (1. - color.clamp(0., 1.)) + (1. - COLOR_WEIGHT) * ((corr + 1.) / 2.))
        .clamp(0., 1.)
}

/// Evenly spaced take-local frames in `[0, len)`, requested frame first.
fn sample_frames(len: i64, at: i64, n: usize) -> Vec<i64> {
    if len <= 0 || n == 0 {
        return vec![];
    }
    let at = at.clamp(0, len - 1);
    let n = n.min(len as usize).max(1);
    let mut out = vec![at];
    for k in 0..n {
        if out.len() >= n {
            break;
        }
        let f = k as i64 * len / n as i64;
        if f != at && !out.contains(&f) {
            out.push(f);
        }
    }
    let mut f = (at + 1) % len;
    while out.len() < n {
        if !out.contains(&f) {
            out.push(f);
        }
        f = (f + 1) % len;
    }
    out
}

/// Per-take samples so the reference plus every take fits the global budget.
fn plan_per(takes: usize, want: usize) -> usize {
    want.clamp(1, 32)
        .min((MAX_THUMBS / (takes + 1).max(1)).max(1))
}

// --pure-end

/// First non-audio stream: video and still sources are searchable, audio is not.
fn visual_stream(asset: &Asset) -> Option<(&String, &Stream)> {
    asset
        .streams
        .iter()
        .find(|(_, s)| !matches!(s, Stream::Audio { .. }))
}

fn take_len(stream: &Stream, fps: Rational) -> OvpResult<i64> {
    if matches!(stream, Stream::Still { .. }) {
        Ok(1)
    } else {
        stream_length(stream, fps)
    }
}

/// Render take-local `frames` at <= 160px long edge in an isolated sequence.
fn render_take(
    p: &Project,
    dir: &Path,
    sid: &str,
    renderer: &mut SceneRenderer,
    asset_id: &str,
    asset: &Asset,
    stream_id: &str,
    stream: &Stream,
    len: i64,
    frames: &[i64],
) -> OvpResult<Vec<Descriptor>> {
    let mut working = p.clone();
    let seq = working
        .sequences
        .get_mut(sid)
        .ok_or_else(|| err("unknown sequence"))?;
    seq.clips.clear();
    seq.transitions.clear();
    seq.tracks = BTreeMap::from([("viewer".into(), track("Source", TrackKind::Video))]);
    seq.track_order = vec!["viewer".into()];
    seq.extensions = None;
    let mut shot = layer(
        ClipSource::Asset {
            asset_id: asset_id.into(),
            stream_id: stream_id.into(),
        },
        &asset.name,
        "viewer",
        0,
        len,
    );
    shot.source_in = offset(stream)?.to_wire_nonneg()?;
    seq.clips.insert("view".into(), shot);
    let scale = (seq.width as f64 / LONG_EDGE)
        .max(seq.height as f64 / LONG_EDGE)
        .max(1.);
    seq.width = (seq.width as f64 / scale).round().max(1.) as i64;
    seq.height = (seq.height as f64 / scale).round().max(1.) as i64;
    let mut out = Vec::with_capacity(frames.len());
    for &at in frames {
        let (rgba, w, h, _) = renderer.render_monitor_rgba(&working, sid, at, dir)?;
        out.push(describe(&rgba, w, h));
    }
    Ok(out)
}

pub(super) fn search(p: &Project, d: &Path, sid: &str, a: &Value) -> OvpResult<Value> {
    let id = string(a, "assetId")?;
    let reference = p
        .assets
        .get(id)
        .ok_or_else(|| err("Select a source in Media"))?;
    if ovp_format::media_path::verified(d, &reference.uri, &reference.sha256).is_err() {
        return Err(err("Reference media is offline"));
    }
    let (ref_stream_id, ref_stream) =
        visual_stream(reference).ok_or_else(|| err("Reference has no picture stream"))?;
    let fps = Rational::from_wire_positive(
        p.sequences
            .get(sid)
            .ok_or_else(|| err("unknown sequence"))?
            .fps,
    )?;
    let ref_len = take_len(ref_stream, fps)?;
    if ref_len <= 0 {
        return Err(err("Source shorter than a frame"));
    }
    let at = a["frame"].as_i64().unwrap_or(0);
    let want = a["samples"].as_u64().unwrap_or(3) as usize;
    let limit = a["limit"].as_u64().unwrap_or(12) as usize;
    let limit = limit.clamp(1, 100);

    let mut ids: Vec<String> = match a.get("assetIds") {
        Some(list) if list.is_array() => list
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| !s.is_empty() && *s != id)
            .map(String::from)
            .collect(),
        _ => p
            .assets
            .keys()
            .filter(|k| k.as_str() != id)
            .cloned()
            .collect(),
    };
    ids.sort();
    ids.dedup();

    let mut warnings: Vec<Value> = vec![];
    let mut takes: Vec<(String, i64)> = vec![];
    for cid in &ids {
        if takes.len() >= MAX_THUMBS - 1 {
            warnings.push(json!(
                "Search covered 255 takes. Narrow the source list to search more."
            ));
            break;
        }
        let Some(asset) = p.assets.get(cid) else {
            warnings.push(Value::from(format!("skipped {cid}: unknown asset")));
            continue;
        };
        let Some((_, stream)) = visual_stream(asset) else {
            warnings.push(Value::from(format!("skipped {cid}: audio-only")));
            continue;
        };
        if ovp_format::media_path::resolve(d, &asset.uri, Some(&asset.sha256)).is_err() {
            warnings.push(Value::from(format!("skipped {cid}: media offline")));
            continue;
        }
        match take_len(stream, fps) {
            Ok(len) if len > 0 => takes.push((cid.clone(), len)),
            _ => warnings.push(Value::from(format!(
                "skipped {cid}: source shorter than a frame"
            ))),
        }
    }
    if takes.is_empty() {
        warnings.push(Value::from("no comparable video or still sources"));
    }

    let per = plan_per(takes.len(), want);
    if per < want.clamp(1, 32) {
        warnings.push(Value::from(format!(
            "sampled {per} frames per take to stay within {MAX_THUMBS} thumbnails"
        )));
    }

    let mut renderer = SceneRenderer::new(true)?;
    let ref_frames = sample_frames(ref_len, at, 1);
    let ref_desc = render_take(
        p,
        d,
        sid,
        &mut renderer,
        id,
        reference,
        ref_stream_id,
        ref_stream,
        ref_len,
        &ref_frames,
    )?;

    let mut ranked: Vec<(f64, String, i64)> = vec![];
    let mut scanned = 0usize;
    for (cid, len) in &takes {
        let asset = &p.assets[cid.as_str()];
        let Some((csid, cstream)) = visual_stream(asset) else {
            continue;
        };
        let frames = sample_frames(*len, if per > 1 { *len - 1 } else { *len / 2 }, per);
        let descs = match render_take(
            p,
            d,
            sid,
            &mut renderer,
            cid,
            asset,
            csid,
            cstream,
            *len,
            &frames,
        ) {
            Ok(v) => v,
            Err(_) => {
                warnings.push(Value::from(format!("skipped {cid}: render failed")));
                continue;
            }
        };
        scanned += descs.len();
        let mut best = (frames[0], 0f64);
        for (f, desc) in frames.iter().zip(&descs) {
            let s = ref_desc
                .iter()
                .map(|r| similarity(r, desc))
                .fold(0f64, f64::max);
            if s > best.1 {
                best = (*f, s);
            }
        }
        ranked.push((best.1, cid.clone(), best.0));
    }
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    ranked.truncate(limit);
    let matches: Vec<Value> = ranked
        .into_iter()
        .map(|(score, cid, frame)| json!({"assetId": cid, "frame": frame, "score": score}))
        .collect();
    Ok(json!({"matches": matches, "warnings": warnings, "scanned": scanned}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 3]) -> Vec<u8> {
        let mut out = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let [r, g, b] = f(x, y);
                out.extend_from_slice(&[r, g, b, 255]);
            }
        }
        out
    }

    #[test]
    fn identical_frames_score_one() {
        let px = rgba(16, 12, |x, y| {
            [
                ((x * 17 + y * 31) % 256) as u8,
                ((x * 5 + y * 13) % 256) as u8,
                128,
            ]
        });
        let (a, b) = (describe(&px, 16, 12), describe(&px, 16, 12));
        assert!((similarity(&a, &b) - 1.).abs() < 1e-12);
    }

    #[test]
    fn spatial_layout_beats_global_color() {
        // Same global color (half red) in different halves must not match.
        let left = rgba(16, 16, |x, _| if x < 8 { [255, 0, 0] } else { [0, 0, 0] });
        let top = rgba(16, 16, |_, y| if y < 8 { [255, 0, 0] } else { [0, 0, 0] });
        let (l, t) = (describe(&left, 16, 16), describe(&top, 16, 16));
        let cross = similarity(&l, &t);
        assert!(
            cross < 0.9,
            "layout differs despite equal global color: {cross}"
        );
        assert!((similarity(&l, &l) - 1.).abs() < 1e-12);
    }

    #[test]
    fn scores_stay_in_bounds() {
        let black = describe(&rgba(8, 8, |_, _| [0, 0, 0]), 8, 8);
        let white = describe(&rgba(8, 8, |_, _| [255, 255, 255]), 8, 8);
        let red = describe(&rgba(8, 8, |_, _| [255, 0, 0]), 8, 8);
        let blue = describe(&rgba(8, 8, |_, _| [0, 0, 255]), 8, 8);
        for s in [
            similarity(&black, &white),
            similarity(&red, &blue),
            similarity(&black, &red),
        ] {
            assert!((0. ..=1.).contains(&s), "{s}");
        }
        assert!(similarity(&black, &white) < similarity(&red, &red));
    }

    #[test]
    fn sampling_is_deterministic_and_bounded() {
        let (a, b) = (sample_frames(100, 7, 5), sample_frames(100, 7, 5));
        assert_eq!(a, b);
        assert_eq!(a.len(), 5);
        assert!(a.contains(&7));
        assert!(a.iter().all(|&f| (0..100).contains(&f)));
        assert_eq!(sample_frames(1, 99, 4), vec![0]);
        for takes in [0, 1, 10, 255] {
            assert!((takes + 1) * plan_per(takes, 8) <= MAX_THUMBS);
        }
    }
}
