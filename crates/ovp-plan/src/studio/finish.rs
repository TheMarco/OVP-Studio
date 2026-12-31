//! Finishing commands compile into standard operations, or return an export
//! report without opening an output file.
use super::*;

pub(super) fn interchange(p: &Project, sid: &str, a: &Value) -> OvpResult<Value> {
    let (_, report) = match string(a, "format")? {
        "fcpxml" => ovp_io::export_fcpxml(p, sid)?,
        "otio" => ovp_io::export_otio(p, sid)?,
        "edl" => ovp_io::export_cmx3600_edl(p, sid)?,
        "aaf" => ovp_io::export_aaf_manifest(p, sid)?,
        _ => return Err(err("Choose FCPXML, OTIO, EDL or AAF manifest")),
    };
    let mut groups = BTreeMap::new();
    for loss in &report.losses {
        *groups
            .entry(format!("{} · {}", loss.severity, loss.feature))
            .or_insert(0usize) += 1;
    }
    Ok(
        json!({"counts":groups,"clips":report.preserved_clips,"transitions":report.preserved_transitions,"markers":report.preserved_markers,"tracks":report.preserved_tracks,"issues":report.losses.len()}),
    )
}

pub(super) fn transition(
    s: &Sequence,
    sid: &str,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let left = string(a, "clipId")?;
    let c = s
        .clips
        .get(left)
        .filter(|c| s.tracks[&c.track_id].kind == TrackKind::Video)
        .ok_or_else(|| err("Select the outgoing picture clip"))?;
    let cut = c.start + c.length;
    let (right, next) = s
        .clips
        .iter()
        .find(|(_, n)| n.track_id == c.track_id && n.start == cut)
        .ok_or_else(|| err("No incoming shot at this cut. Close the gap first."))?;
    let len = a["length"]
        .as_i64()
        .filter(|n| (2..=600).contains(n))
        .ok_or_else(|| err("Choose 2–600 frames"))?;
    let kind = match string(a, "kind")? {
        "dissolve" => TransitionKind::Dissolve,
        "mask" => TransitionKind::Mask(
            serde_json::from_value(a["mask"].clone())
                .map_err(|_| err("Select a transition mask and its settings"))?,
        ),
        _ => TransitionKind::Spatial(
            serde_json::from_value(a["kind"].clone()).map_err(|_| err("Unknown transition"))?,
        ),
    };
    let (before, after) = (len / 2, len - len / 2);
    if before > c.length || after > next.length {
        return Err(err("The shots are too short. Reduce transition length."));
    }
    let id = s
        .transitions
        .iter()
        .find(|(_, t)| t.left == left && &t.right == right)
        .map(|(id, _)| id.clone())
        .unwrap_or_else(|| fresh(&s.transitions, "mix"));
    ops.push(Operation::TransitionPut {
        sequence_id: sid.into(),
        transition_id: id.clone(),
        transition: Transition {
            left: left.into(),
            right: right.clone(),
            kind,
            before,
            after,
        },
    });
    Ok(
        json!({"transitionId":id,"cut":cut,"start":cut-before,"end":cut+after,"outgoingHandle":after,"incomingHandle":before}),
    )
}

pub(super) fn portrait(
    p: &Project,
    dir: &Path,
    sid: &str,
    branch: &str,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    if branch == "main" {
        return Err(err(
            "Create an alternate in Cuts first. Original is protected.",
        ));
    }
    let seq = &p.sequences[sid];
    let changed = (seq.width, seq.height) != (1080, 1920);
    if changed {
        ops.push(Operation::SequenceConform {
            sequence_id: sid.into(),
            fps: seq.fps,
            width: 1080,
            height: 1920,
        });
    }
    let first_effect = ops.len();
    let mut warnings = Vec::new();
    let mut centered = 0;
    let mut tracked = 0;
    let mut kept = 0;
    // Only the analysis canvas changes from one shot to the next.
    // Copying every clip on every pass makes long timelines quadratic.
    let mut analysis_project = None;
    for (id, c) in &seq.clips {
        if seq.tracks[&c.track_id].kind == TrackKind::Audio || !c.enabled {
            continue;
        }
        if c.effects
            .values()
            .any(|fx| matches!(fx.effect_type.as_str(), "core.transform" | "core.crop"))
        {
            kept += 1;
            if changed {
                warnings.push(format!("{} · check existing framing", c.name))
            }
            continue;
        }
        let (w, h) = match &c.source {
            ClipSource::Asset {
                asset_id,
                stream_id,
            } => match p.assets[asset_id].streams[stream_id] {
                Stream::Video { width, height, .. } | Stream::Still { width, height, .. } => {
                    (width, height)
                }
                _ => continue,
            },
            ClipSource::Sequence { sequence_id } => {
                let s = &p.sequences[sequence_id];
                (s.width, s.height)
            }
            _ => {
                warnings.push(format!("{} · check title and safe margins", c.name));
                continue;
            }
        };
        let ratio = (w as f64 / h as f64) * 16. / 9.;
        let scale = ratio.max(1. / ratio);
        if scale > 8. {
            warnings.push(format!(
                "{} · extreme aspect ratio, adjust manually",
                c.name
            ));
            continue;
        }
        if a["follow"] == true && ratio > 1. {
            // Analyze each shot at its own aspect ratio to avoid measuring
            // the letterbox. Horizontal motion stays bounded by the crop.
            let analysis = analysis_project.get_or_insert_with(|| p.clone());
            let s = analysis.sequences.get_mut(sid).unwrap();
            s.width = w;
            s.height = h;
            let mut follow = json!({"action":"reframe","clipId":id,"stride":6,"scale":scale});
            if let Some(boxes) = a["detections"].get(id) {
                follow["boxes"] = boxes.clone()
            }
            let mut edits = Vec::new();
            if let Ok(r) = vision::compile(
                analysis,
                dir,
                sid,
                &analysis.sequences[sid],
                &follow,
                &mut edits,
            ) {
                if let Some(Operation::EffectPut { effect, .. }) = edits.first_mut() {
                    effect.params.insert("y".into(), json!(0.));
                    if r["missingLocalFrames"]
                        .as_array()
                        .is_some_and(|g| !g.is_empty())
                    {
                        warnings.push(format!("{} · partial subject track", c.name));
                    }
                    ops.extend(edits);
                    tracked += 1;
                    continue;
                }
            }
            warnings.push(format!("{} · no reliable face track, centered", c.name));
        }
        let fx = skill::core(
            "core.transform",
            json!({"scale":scale,"x":0.,"y":0.,"rotation":0.}),
        );
        ops.push(put(sid, id, c, &fresh(&c.effects, "portrait"), fx));
        centered += 1;
    }
    if p.schema_version == V5_SCHEMA_VERSION && ops.len() > 1000 {
        // Keep the conform first. Preserve each shot's individual framing,
        // tracked curves and effect order, including across batch boundaries.
        let mut placements = ops.split_off(first_effect).into_iter();
        while !placements.as_slice().is_empty() {
            let entries = placements
                .by_ref()
                .take(500)
                .map(|op| match op {
                    Operation::EffectPut {
                        clip_id,
                        effect_id,
                        effect,
                        index,
                        ..
                    } => Ok(EffectPlacement {
                        clip_id,
                        effect_id,
                        effect,
                        index,
                    }),
                    _ => Err(err("Unexpected operation while framing shots")),
                })
                .collect::<OvpResult<Vec<_>>>()?;
            ops.push(Operation::EffectPutMany {
                sequence_id: sid.into(),
                entries,
            });
        }
    }
    Ok(json!({"centered":centered,"tracked":tracked,"kept":kept,"warnings":warnings}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Project {
        serde_json::from_str(include_str!(
            "../../../../OVP-Developer-Kit-v5/examples/project.json"
        ))
        .unwrap()
    }
    #[test]
    fn long_portrait_keeps_every_shot_and_undoes_as_one_edit() {
        let mut p = sample();
        let s = p.sequences.get_mut("main").unwrap();
        let mut shot = s.clips["opening"].clone();
        for i in 1..1250 {
            shot.start = i * shot.length;
            s.clips.insert(format!("shot_{i}"), shot.clone());
        }
        // Mix centered shots with moving subjects on both sides of a
        // batch boundary. Supplied measurements avoid running a detector.
        let mut detections = json!({});
        for (i, id) in s.clips.keys().enumerate() {
            detections[id] = if matches!(i, 499 | 500 | 1249) {
                json!([[0.1, 0.2, 0.2, 0.4], [0.3, 0.2, 0.4, 0.4]])
            } else {
                json!([])
            };
        }
        let r = request(
            &p,
            Path::new("."),
            "vertical",
            &json!({"action":"portrait","follow":true,"detections":detections}),
        )
        .unwrap();
        assert_eq!(r["report"]["centered"], 1247);
        assert_eq!(r["report"]["tracked"], 3);
        ovp_domain::reducer::validate_transaction_value(&r["transaction"]).unwrap();
        let tx: Transaction = serde_json::from_value(r["transaction"].clone()).unwrap();
        let mut reducer = ovp_domain::ProjectReducer::new(p.clone(), "vertical").unwrap();
        let mut invalid = tx.clone();
        let Some(Operation::EffectPutMany { entries, .. }) = invalid.operations.last_mut() else {
            panic!("expected a batched portrait edit");
        };
        entries.last_mut().unwrap().index = 1;
        assert_eq!(
            reducer
                .submit(&invalid, "human", false, None)
                .unwrap_err()
                .code,
            ErrorCode::InvalidOrder
        );
        assert_eq!(
            reducer.project, p,
            "a bad final entry must roll back the entire conform"
        );
        reducer.submit(&tx, "human", false, None).unwrap();
        let result = &reducer.project.sequences["main"];
        assert_eq!((result.width, result.height), (1080, 1920));
        assert_eq!(result.clips.len(), 1250);
        for (i, c) in result.clips.values().enumerate() {
            assert_eq!(c.effect_order.len(), 1);
            let fx = &c.effects[&c.effect_order[0]];
            assert_eq!(fx.effect_type, "core.transform");
            if matches!(i, 499 | 500 | 1249) {
                assert_eq!(fx.params["x"]["keys"].as_array().unwrap().len(), 2);
            } else {
                assert_eq!(fx.params["x"], 0.0);
            }
        }
        reducer.restore(reducer.project.revision).unwrap();
        assert_eq!(reducer.project.sequences, p.sequences);
    }

    #[test]
    fn portrait_is_alternate_only_and_preserves_existing_adjustments() {
        let mut p = sample();
        let a = json!({"action":"portrait","follow":true,"detections":{"opening":[[0.15,0.3,0.3,0.5],[0.4,0.3,0.6,0.5]]}});
        assert!(request(&p, Path::new("."), "main", &a).is_err());
        let r = request(&p, Path::new("."), "vertical", &a).unwrap();
        assert_eq!(r["report"]["tracked"], 1);
        let tx = serde_json::from_value(r["transaction"].clone()).unwrap();
        p = ovp_domain::ProjectReducer::reduce_snapshot(&p, "vertical", &tx, "human", false, None)
            .unwrap()
            .0;
        assert_eq!(p.sequences["main"].width, 1080);
        assert_eq!(p.sequences["main"].clips["opening"].length, 144);
        let again = request(&p, Path::new("."), "vertical", &a).unwrap();
        assert_eq!(again["report"]["kept"], 1);
        assert!(again.get("transaction").is_none());
    }
    #[test]
    fn mask_fills_every_edge_and_transparent_pixels_dissolve() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("media")).unwrap();
        let mut p = sample();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../OVP-Developer-Kit-v4/fixture/media/numbered.mov");
        std::fs::copy(fixture, root.join(&p.assets["roll"].uri)).unwrap();
        let mut still = |name: &str, w: u32, h: u32, pixel: [u8; 4]| {
            let mut asset = p.assets["roll"].clone();
            asset.uri = format!("media/{name}.png");
            let path = root.join(&asset.uri);
            crate::write_png_rgba(&path, w, h, &pixel.repeat((w * h) as usize)).unwrap();
            asset.sha256 = ovp_media::sha256_file(&path).unwrap();
            asset.streams = BTreeMap::from([(
                "picture".into(),
                Stream::Still {
                    width: w.into(),
                    height: h.into(),
                    color: "srgb/rgb/full".into(),
                },
            )]);
            p.assets.insert(name.into(), asset);
        };
        still("square", 64, 64, [128, 128, 128, 255]);
        still("clear", 64, 64, [0, 0, 0, 0]);
        for (name, shade) in [("black", 0), ("white", 255)] {
            for (w, h) in [(320, 180), (180, 320)] {
                still(&format!("{name}{w}"), w, h, [shade, shade, shade, 255]);
            }
        }
        let mut renderer = SceneRenderer::new(true).unwrap();
        let mut render = |id: &str, w: i64, h: i64, softness: u8, invert: bool| {
            let s = p.sequences.get_mut("main").unwrap();
            (s.width, s.height) = (w, h);
            for (cid, name, start) in [("opening", "black", 0), ("second", "white", 40)] {
                s.clips.insert(
                    cid.into(),
                    layer(
                        ClipSource::Asset {
                            asset_id: format!("{name}{w}"),
                            stream_id: "picture".into(),
                        },
                        name,
                        "v1",
                        start,
                        40,
                    ),
                );
            }
            s.transitions.insert(
                "join".into(),
                Transition {
                    left: "opening".into(),
                    right: "second".into(),
                    before: 6,
                    after: 6,
                    kind: TransitionKind::Mask(TransitionMask {
                        asset_id: id.into(),
                        stream_id: "picture".into(),
                        softness,
                        direction: MaskDirection::Normal,
                        invert,
                        reverse: false,
                    }),
                },
            );
            renderer
                .render_frame_rgba(&p, "main", 34, root, true, None)
                .unwrap()
                .0
        };
        for softness in [0, 10] {
            let pixels = render("square", 320, 180, softness, false);
            assert!(
                pixels.chunks_exact(4).all(|px| px[0] == 0),
                "square matte left bars at {softness}%"
            );
        }
        let clear = render("clear", 320, 180, 0, false);
        assert!(
            clear.chunks_exact(4).all(|px| px[0] > 0 && px[0] < 128),
            "clear mask must dissolve"
        );
        // A binary movie matte and its inverse must choose opposite shots
        // everywhere, including the first and last rows of a portrait frame.
        let a = render("roll", 180, 320, 0, false);
        let b = render("roll", 180, 320, 0, true);
        assert!(a
            .chunks_exact(4)
            .zip(b.chunks_exact(4))
            .all(|(a, b)| a[0].abs_diff(b[0]) > 250));
    }

    #[test]
    fn mask_transition_uses_library_media_in_preview_and_export_checks() {
        use crate::{preflight_export, write_png_rgba};
        let mut p = sample();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("media")).unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../OVP-Developer-Kit-v4/fixture/media/numbered.mov");
        std::fs::copy(fixture, root.join(&p.assets["roll"].uri)).unwrap();
        let mut still = p.assets["roll"].clone();
        still.name = "Split".into();
        still.uri = "media/split.png".into();
        let image = root.join(&still.uri);
        let pixels: Vec<u8> = (0..320 * 180)
            .flat_map(|i| {
                let v = if i % 320 < 160 { 0 } else { 255 };
                [v, v, v, 255]
            })
            .collect();
        write_png_rgba(&image, 320, 180, &pixels).unwrap();
        still.sha256 = ovp_media::sha256_file(&image).unwrap();
        still.streams = BTreeMap::from([(
            "picture".into(),
            Stream::Still {
                width: 320,
                height: 180,
                color: "srgb/rgb/full".into(),
            },
        )]);
        p.assets.insert("split".into(), still);
        let s = p.sequences.get_mut("main").unwrap();
        s.clips.get_mut("opening").unwrap().length = 40;
        let mut b = s.clips["opening"].clone();
        b.start = 40;
        b.source_in = WireRational::from_reduced(5, 1);
        s.clips.insert("second".into(), b);
        let mut a = json!({"action":"transition","clipId":"opening","kind":"mask","length":12,
            "mask":{"assetId":"split","streamId":"picture","direction":"normal","invert":false,"reverse":false,"softness":0}});
        let compile = |a: &Value| {
            let result = request(&p, root, "main", a).unwrap();
            let tx = serde_json::from_value(result["transaction"].clone()).unwrap();
            ovp_domain::ProjectReducer::reduce_snapshot(&p, "main", &tx, "human", false, None)
                .unwrap()
                .0
        };
        let edited = compile(&a);
        preflight_export(&edited, "main", root).unwrap();
        let (_, report) = ovp_io::export_otio(&edited, "main").unwrap();
        assert!(report.losses.iter().any(|l| l.feature == "transition.mask"));
        assert_eq!(report.preserved_transitions, 0);
        let mut renderer = SceneRenderer::new(true).unwrap();
        let mut render = |project: &Project| {
            renderer
                .render_frame_rgba(project, "main", 39, root, true, None)
                .unwrap()
                .0
        };
        let original = render(&p);
        let split = render(&edited);
        a["mask"]["invert"] = json!(true);
        let inverse = render(&compile(&a));
        assert!(split != inverse && original != split);
        a["mask"]["assetId"] = json!("roll");
        a["mask"]["softness"] = json!(100);
        let movie = render(&compile(&a));
        a["mask"]["reverse"] = json!(true);
        assert!(movie != render(&compile(&a)));
        a["mask"]["assetId"] = json!("split");
        assert!(request(&p, root, "main", &a).is_err());
        a["mask"]["reverse"] = json!(false);
        a["mask"]["assetId"] = json!("missing");
        assert!(request(&p, root, "main", &a).is_err());
        std::fs::write(image, [0]).unwrap();
        assert_eq!(
            preflight_export(&edited, "main", root).unwrap_err().code,
            ErrorCode::HashMismatch
        );
    }

    #[test]
    fn spatial_transitions_roundtrip_and_report_loss() {
        let mut p = sample();
        let seq = p.sequences.get_mut("main").unwrap();
        let c = seq.clips.get_mut("opening").unwrap();
        c.length = 40;
        let mut b = c.clone();
        b.start = 40;
        b.source_in = WireRational::from_reduced(2, 1);
        seq.clips.insert("second".into(), b);
        let a = json!({"action":"transition","kind":"wipe","length":12,"clipId":"opening"});
        let r = request(&p, Path::new("."), "main", &a).unwrap();
        let tx = serde_json::from_value(r["transaction"].clone()).unwrap();
        p = ovp_domain::ProjectReducer::reduce_snapshot(&p, "main", &tx, "human", false, None)
            .unwrap()
            .0;
        for kind in [
            SpatialTransition::Dip,
            SpatialTransition::Wipe,
            SpatialTransition::Push,
            SpatialTransition::Zoom,
        ] {
            let mut variant = p.clone();
            let (id, tr) = variant
                .sequences
                .get_mut("main")
                .unwrap()
                .transitions
                .iter_mut()
                .next()
                .unwrap();
            tr.kind = TransitionKind::Spatial(kind);
            let path = format!("/sequences/main/transitions/{id}");
            let (xml, report) = ovp_io::export_fcpxml(&variant, "main").unwrap();
            assert!(xml.contains("<transition "));
            assert_eq!(report.preserved_transitions, 0);
            let loss = report.losses.iter().find(|loss| loss.path == path).unwrap();
            assert_eq!(loss.feature, "transition.spatial");
            assert!(loss
                .detail
                .to_lowercase()
                .contains(&format!("{kind:?}").to_lowercase()));
            let preview = interchange(&variant, "main", &json!({"format":"fcpxml"})).unwrap();
            assert_eq!(preview["transitions"], 0);
            assert_eq!(preview["counts"]["warning · transition.spatial"], 1);
        }
        // A connected cut has no transition element at all. A dissolve on
        // the primary storyline still counts as a preserved transition.
        let mut connected = p.clone();
        let s = connected.sequences.get_mut("main").unwrap();
        s.tracks
            .insert("spine".into(), s.tracks[&s.track_order[0]].clone());
        s.track_order.insert(0, "spine".into());
        let (xml, report) = ovp_io::export_fcpxml(&connected, "main").unwrap();
        assert!(!xml.contains("<transition "));
        assert_eq!(report.preserved_transitions, 0);
        assert!(report
            .losses
            .iter()
            .any(|loss| loss.severity == "dropped" && loss.feature == "transition.spatial"));
        let mut dissolve = p.clone();
        dissolve
            .sequences
            .get_mut("main")
            .unwrap()
            .transitions
            .values_mut()
            .next()
            .unwrap()
            .kind = TransitionKind::Dissolve;
        let (_, report) = ovp_io::export_fcpxml(&dissolve, "main").unwrap();
        assert_eq!(report.preserved_transitions, 1);
        assert!(!report
            .losses
            .iter()
            .any(|loss| loss.feature.starts_with("transition.")));
        let r = interchange(&p, "main", &json!({"format":"otio"})).unwrap();
        assert_eq!(r["counts"]["warning · transition.spatial"], 1);
        let (otio, _) = ovp_io::export_otio(&p, "main").unwrap();
        assert!(otio.contains("OVP_Spatial"));
        let (restored, _) = ovp_io::import_otio(&otio, None).unwrap();
        let transition = restored.sequences[&restored.main_sequence_id]
            .transitions
            .values()
            .next()
            .unwrap();
        assert_eq!(
            transition.kind,
            TransitionKind::Spatial(SpatialTransition::Wipe)
        );
        assert_eq!((transition.before, transition.after), (6, 6));
    }
}
