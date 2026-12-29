//! Local analysis produces portable numeric curves or small linear luma maps.
//! Only an explicit compile request can launch the installed analysis environment.
use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};
const INSTALL:&str="Install OVP local vision with scripts/setup_vision.py or supply measured boxes, quads or an imported map.";

fn unpack(row: &Value) -> OvpResult<Vec<u8>> {
    let bad = || err("invalid saved analysis map");
    let data = hex::decode(row[1].as_str().ok_or_else(bad)?).map_err(|_| bad())?;
    let mut reader = png::Decoder::new(std::io::Cursor::new(data))
        .read_info()
        .map_err(|_| bad())?;
    let info = reader.info();
    if (info.width, info.height, info.color_type, info.bit_depth)
        != (192, 108, png::ColorType::Grayscale, png::BitDepth::Eight)
    {
        return Err(bad());
    }
    let mut buf = vec![0; 192 * 108];
    reader.next_frame(&mut buf).map_err(|_| bad())?;
    Ok(buf)
}
pub(crate) fn map_frame(maps: &Value, at: i64, w: u32, h: u32) -> OvpResult<Vec<u8>> {
    let rows = maps
        .as_array()
        .filter(|r| !r.is_empty())
        .ok_or_else(|| err("empty map"))?;
    let start = |r: &Value| r[0].as_i64().unwrap_or_default();
    let i = rows.partition_point(|r| start(r) <= at).saturating_sub(1);
    let mut a = unpack(&rows[i])?;
    if let Some(next) = rows.get(i + 1) {
        let first = start(&rows[i]);
        let t = ((at - first) as f32 / (start(next) - first) as f32).clamp(0., 1.);
        if t > 0. {
            for (v, u) in a.iter_mut().zip(unpack(next)?) {
                *v = (*v as f32 * (1. - t) + u as f32 * t).round() as u8
            }
        }
    }
    let mut out = Vec::with_capacity(w as usize * h as usize * 8);
    for y in 0..h {
        let t = ((y as f32 + 0.5) * 108. / h as f32 - 0.5).clamp(0., 107.);
        let (r, s) = (t as usize * 192, (t.ceil() as usize) * 192);
        for x in 0..w {
            let f = ((x as f32 + 0.5) * 192. / w as f32 - 0.5).clamp(0., 191.);
            let val = |row: usize| {
                a[row + f as usize] as f32 * (1. - f.fract())
                    + a[row + f.ceil() as usize] as f32 * f.fract()
            };
            let z = ((val(r) * (1. - t.fract()) + val(s) * t.fract()) * 257.).round() as u16;
            let [l, h] = z.to_le_bytes();
            out.extend_from_slice(&[l, h, l, h, l, h, 255, 255]);
        }
    }
    Ok(out)
}

fn analyze(
    p: &Project,
    dir: &Path,
    sid: &str,
    cid: &str,
    c: &Clip,
    a: &Value,
    stride: i64,
) -> OvpResult<Vec<Value>> {
    let action = string(a, "action")?;
    let mut working = p.clone();
    let seq = working.sequences.get_mut(sid).unwrap();
    let source = a["sourceClipId"].as_str();
    if let Some(id) = source {
        if !seq.clips.contains_key(id) {
            return Err(err("source clip not found"));
        }
    }
    let target_lane = seq
        .track_order
        .iter()
        .position(|t| t == &c.track_id)
        .unwrap();
    let below = &seq.track_order[..target_lane];
    for (id, clip) in &mut seq.clips {
        clip.enabled &= match source {
            Some(src) => id == src,
            None if matches!(action, "track" | "avoid") => below.contains(&clip.track_id),
            _ => id == cid,
        };
    }
    seq.transitions.clear();
    let factor = (640. / seq.width.max(seq.height) as f64).min(1.);
    seq.width = (seq.width as f64 * factor).round().max(16.) as i64;
    seq.height = (seq.height as f64 * factor).round().max(16.) as i64;
    let settings = json!({"width":seq.width,"height":seq.height,"action":action,
        "points":a.get("points").cloned().unwrap_or(json!([[0.2,0.2],[0.8,0.2],[0.8,0.8],[0.2,0.8]]))});
    let root = std::env::var_os("OVP_VISION_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| dirs::home_dir().map(|d| d.join(".ovp-studio/vision")))
        .ok_or_else(|| err(INSTALL))?;
    let exe = root.join(if cfg!(windows) {
        "Scripts/python.exe"
    } else {
        "bin/python"
    });
    if !exe.is_absolute() || !exe.is_file() {
        return Err(err(INSTALL));
    }
    if (1 + (c.length - 1) / stride) > 1800 {
        return Err(err("select a shorter shot or increase the analysis stride"));
    }
    let mut r = SceneRenderer::new(true)?;
    let mut child = Command::new(exe)
        .arg("-I")
        .arg("-c")
        .arg(include_str!("../../native/vision.py"))
        .current_dir(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|_| err(INSTALL))?;
    let mut pipe = crate::worker_input(&mut child)?;
    let mut output = BufReader::new(child.stdout.take().unwrap());
    // Renew the idle timer after each completed frame. A working analysis
    // can take hours. A stuck read, write or shutdown must still terminate.
    let (stop, watchdog) = std::sync::mpsc::channel::<Option<bool>>();
    let supervisor = std::thread::spawn(move || {
        use std::time::{Duration, Instant};
        loop {
            match watchdog.recv_timeout(Duration::from_secs(300)) {
                Ok(None) => continue,
                Ok(Some(true)) => break,
                result => {
                    let _ = child.kill();
                    let timed_out =
                        matches!(result, Err(std::sync::mpsc::RecvTimeoutError::Timeout));
                    return child.wait().map(|status| (status, timed_out));
                }
            }
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok((status, false));
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                return child.wait().map(|s| (s, true));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    let result = (|| {
        writeln!(pipe, "{settings}").map_err(|_| err(INSTALL))?;
        let mut values = vec![];
        let mut bytes = 0usize;
        for frame in (0..c.length).step_by(stride as usize) {
            let (pixels, _, _, _) = r.render_monitor_rgba(&working, sid, c.start + frame, dir)?;
            pipe.write_all(&pixels).map_err(|_| err(INSTALL))?;
            let mut line = String::new();
            bytes += std::io::Read::take(&mut output, 7_900_001)
                .read_line(&mut line)
                .map_err(|_| err(INSTALL))?;
            if bytes > 7_900_000 {
                return Err(err(
                    "analysis exceeds map budget, increase the stride or split this clip",
                ));
            }
            values.push(serde_json::from_str(&line).map_err(|_| err(INSTALL))?);
            let _ = stop.send(None);
        }
        Ok(values)
    })();
    drop(pipe);
    drop(output);
    let _ = stop.send(Some(result.is_ok()));
    let (status, timed_out) = supervisor
        .join()
        .map_err(|_| err(INSTALL))?
        .map_err(|_| err("vision process unavailable"))?;
    if timed_out {
        return Err(OvpError::new(ErrorCode::WorkerCrash,
            "Vision analysis timed out waiting for the worker. Try a shorter shot or a larger stride."));
    }
    if result.is_ok() && !status.success() {
        return Err(err(INSTALL));
    }
    result
}
fn coords<const N: usize>(v: &Value) -> OvpResult<[f64; N]> {
    let a: [f64; N] = serde_json::from_value::<Vec<f64>>(v.clone())
        .map_err(|_| err("invalid coordinates"))?
        .try_into()
        .map_err(|_| err("invalid coordinates"))?;
    if !a.iter().all(|x| (-4.0..=5.0).contains(x)) {
        return Err(err("coordinates outside frame bounds"));
    }
    Ok(a)
}
fn curve(rows: &[(i64, f64)]) -> Value {
    if rows.len() == 1 {
        json!(rows[0].1)
    } else {
        json!({"keys":rows.iter().map(|&(at,v)|key(at,v)).collect::<Vec<_>>()})
    }
}
pub(super) fn compile(
    p: &Project,
    dir: &Path,
    sid: &str,
    seq: &Sequence,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let action = string(a, "action")?;
    let cid = string(a, "clipId")?;
    let c = seq
        .clips
        .get(cid)
        .ok_or_else(|| err("select a picture layer"))?;
    if seq.tracks[&c.track_id].kind == TrackKind::Audio {
        return Err(err("choose a picture layer"));
    }
    let stride = a["stride"]
        .as_i64()
        .unwrap_or(if action == "track" { 1 } else { 3 })
        .clamp(1, 120);
    let mut id = fresh(&c.effects, "analysis");
    let mut gaps = vec![];
    let saved = matches!(action, "segment" | "depth") && a["assetId"].is_string();
    let window = action == "track" && a["window"] == true;
    if action == "track" {
        if let Some(points) = a.get("points") {
            let list = points.as_array().ok_or_else(|| err("Expected points"))?;
            if !(3..=24).contains(&list.len()) || (!window && list.len() != 4) {
                return Err(err("Use 3–24 mask points or 4 screen corners"));
            }
            for point in list {
                coords::<2>(point)?;
            }
        }
    }
    let rows = if saved {
        vec![]
    } else if let Some(v) = a
        .get(if action == "track" { "quads" } else { "boxes" })
        .filter(|_| !matches!(action, "segment" | "depth"))
    {
        v.as_array()
            .cloned()
            .ok_or_else(|| err("expected measurement array"))?
    } else {
        analyze(p, dir, sid, cid, c, a, stride)?
    };
    if rows.len() > 100000 {
        return Err(err("too many measurements"));
    }
    let measurements = || {
        rows.iter()
            .enumerate()
            .map(|(i, v)| (i as i64 * stride, v))
            .take_while(|(frame, _)| *frame < c.length)
    };
    let fx = match action {
        "segment" | "depth" => {
            let mut params = if saved {
                json!({"assetId":a["assetId"],"streamId":string(a,"streamId")?})
            } else {
                json!({"maps":measurements().map(|(at,v)|json!([at,v])).collect::<Vec<_>>()})
            };
            if action == "segment" {
                params["shape"] = json!("luma");
                motion::effect("motion.mask", params)?
            } else {
                params["mode"] = json!(a["mode"].as_str().unwrap_or("focus"));
                motion::effect("motion.depth", params)?
            }
        }
        "track" => {
            let count = if window {
                rows.iter()
                    .find_map(|v| v.as_array().map(Vec::len))
                    .unwrap_or(4)
            } else {
                4
            };
            if !(3..=24).contains(&count) {
                return Err(err("Use 3–24 mask points"));
            }
            let mut paths = vec![Vec::new(); count * 2];
            for (at, row) in measurements() {
                if row.is_null() {
                    gaps.push(at);
                    continue;
                }
                if row.as_array().map(Vec::len) != Some(count) {
                    return Err(err(format!(
                        "each measured frame needs {count} [x,y] points"
                    )));
                }
                for j in 0..count {
                    let [x, y] = coords(&row[j])?;
                    paths[2 * j].push((at, x));
                    paths[2 * j + 1].push((at, y));
                }
            }
            if paths[0].is_empty() {
                return Err(err("no tracked corners"));
            }
            let mut params = json!({});
            for (i, path) in paths.iter().enumerate() {
                params[format!("{}{}", if i % 2 == 0 { "x" } else { "y" }, i / 2)] = curve(path)
            }
            if window {
                params["count"] = json!(count);
                // The tracker owns geometry. Pass the remaining controls
                // through the same catalog validation as a static window.
                if let Some(overrides) = a.get("params") {
                    let controls = overrides
                        .as_object()
                        .ok_or_else(|| err("Expected mask parameters"))?;
                    for (key, value) in controls {
                        if key == "count"
                            || key
                                .strip_prefix(['x', 'y'])
                                .is_some_and(|n| n.parse::<usize>().is_ok())
                        {
                            continue;
                        }
                        params[key] = value.clone();
                    }
                }
                motion::effect("motion.window", params)?
            } else {
                motion::effect("motion.pin", params)?
            }
        }
        _ => {
            let scale = a["scale"].as_f64().unwrap_or(1.4).clamp(1., 8.);
            let (mut x, mut y) = (vec![], vec![]);
            let mut prev = None;
            let mut face: Option<[f64; 4]> = None;
            for (at, row) in measurements() {
                let list = row
                    .as_array()
                    .ok_or_else(|| err("expected a face box or array of boxes"))?;
                let boxes: Vec<[f64; 4]> = if list.first().is_some_and(Value::is_number) {
                    vec![coords(row)?]
                } else {
                    list.iter().map(coords).collect::<OvpResult<_>>()?
                };
                // Follow the nearest center and scale after initializing with
                // the largest detection. Size ordering can change mid-shot.
                let cost = |b: &[f64; 4]| {
                    let area = (b[2] - b[0]) * (b[3] - b[1]);
                    if let Some(last) = face {
                        let dx = b[0] + b[2] - last[0] - last[2];
                        let dy = b[1] + b[3] - last[1] - last[3];
                        dx * dx + dy * dy + (area - (last[2] - last[0]) * (last[3] - last[1])).abs()
                    } else {
                        -area
                    }
                };
                let Some(&[x0, y0, x1, y1]) =
                    boxes.iter().min_by(|a, b| cost(a).total_cmp(&cost(b)))
                else {
                    gaps.push(at);
                    continue;
                };
                face = Some([x0, y0, x1, y1]);
                if x1 <= x0 || y1 <= y0 {
                    return Err(err("invalid face bounds"));
                }
                let (mut tx, mut ty) = if action == "avoid" {
                    let best = [0.85, 0.15, 0.67, 0.33, 0.5]
                        .into_iter()
                        .find(|v| boxes.iter().all(|b| *v + 0.08 < b[1] || *v - 0.08 > b[3]))
                        .unwrap_or(0.9);
                    (0.5, best)
                } else {
                    let limit = (scale - 1.) / 2.;
                    (
                        ((0.5 - (x0 + x1) / 2.) * scale).clamp(-limit, limit),
                        ((0.5 - (y0 + y1) / 2.) * scale).clamp(-limit, limit),
                    )
                };
                if let Some((px, py)) = prev.filter(|_| action == "reframe") {
                    tx = px * 0.65 + tx * 0.35;
                    ty = py * 0.65 + ty * 0.35
                }
                prev = Some((tx, ty));
                x.push((at, tx));
                y.push((at, ty));
            }
            if x.is_empty() {
                return Err(err(
                    "No faces found. Provide boxes or adjust the crop manually.",
                ));
            }
            if action == "avoid" {
                let mut f = if let Some((name, fx)) = c
                    .effects
                    .iter()
                    .find(|(_, f)| f.effect_type == "motion.type")
                {
                    id = name.clone();
                    fx.clone()
                } else {
                    motion::effect("motion.type", json!({}))?
                };
                f.params.insert("y".into(), curve(&y));
                f
            } else {
                skill::core(
                    "core.transform",
                    json!({"scale":scale,"x":curve(&x),"y":curve(&y),"rotation":0}),
                )
            }
        }
    };
    ops.push(put(sid, cid, c, &id, fx));
    Ok(json!({"effectId":id,"measurements":rows.len(),"missingLocalFrames":gaps}))
}
