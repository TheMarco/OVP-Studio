use super::*;
use crate::ExportPreset;
fn fixture() -> Project {
    let mut p: Project = serde_json::from_str(include_str!(
        "../../../../OVP-Developer-Kit-v5/examples/project.json"
    ))
    .unwrap();
    let s = p.sequences.get_mut(&p.main_sequence_id).unwrap();
    s.clips.clear();
    s.transitions.clear();
    s.markers.clear();
    p
}
fn apply(p: &mut Project, d: &Path, a: Value) -> Value {
    let v = request(p, d, "main", &a).unwrap();
    let t = serde_json::from_value(v["transaction"].clone()).unwrap();
    let q = ovp_domain::ProjectReducer::reduce_snapshot(p, "main", &t, "editor", false, None)
        .unwrap()
        .0;
    *p = ovp_format::parse_dto(&serde_json::to_string(&q).unwrap()).unwrap();
    ovp_domain::validate_project(p).unwrap();
    v["report"].clone()
}
#[test]
fn motion_layers_round_trip_preview_export_and_seek() {
    let mut p = fixture();
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let sid = p.main_sequence_id.clone();
    apply(
        &mut p,
        d,
        json!({"action":"layer","length":8,"effects":[{"type":"motion.background","params":{"color":"#FF0000FF","kind":"solid"}}]}),
    );
    apply(
        &mut p,
        d,
        json!({"action":"layer","length":8,"effects":[{"type":"motion.background","params":{"color":"#0000FFFF","kind":"solid"}},{"type":"motion.mask","params":{"width":0.5,"height":0.5}},{"type":"motion.blend","params":{"mode":"screen"}}]}),
    );
    let mut r = SceneRenderer::new(true).unwrap();
    let (pic, w, h, _) = r.render_monitor_rgba(&p, &sid, 0, d).unwrap();
    let mid = ((h / 2 * w + w / 2) * 4) as usize;
    assert!(
        pic[0] > 240 && pic[2] < 15 && pic[mid] > 240 && pic[mid + 2] > 240,
        "{:?} {:?}",
        &pic[..4],
        &pic[mid..mid + 4]
    );
    apply(
        &mut p,
        d,
        json!({"action":"layer","length":8,"effects":[{"type":"motion.adjustment"},{"type":"motion.shader","params":{"program":"rgb invert"}}]}),
    );
    let (q, _) = r.render_frame_rgba(&p, &sid, 0, d, true, None).unwrap();
    assert!(q[0] < 15 && q[1] > 240 && q[2] > 240);
    let id = apply(
        &mut p,
        d,
        json!({"action":"layer","length":8,"text":"Test me","size":46,"effects":[{"type":"motion.type","params":{"mode":"karaoke","words":[[0,4],[4,8]]}},{"type":"motion.trail"}]}),
    );
    let a = r.render_monitor_rgba(&p, &sid, 5, d).unwrap().0;
    assert_ne!(a, r.render_monitor_rgba(&p, &sid, 1, d).unwrap().0);
    assert_eq!(a, r.render_monitor_rgba(&p, &sid, 5, d).unwrap().0);
    apply(
        &mut p,
        d,
        json!({"action":"effect","clipId":id["clipId"],"type":"motion.pin"}),
    );
    let dst = d.join("motion.mov");
    r.export_master(&p, &sid, d, &dst, ExportPreset::LosslessPngMov, false)
        .unwrap();
    assert!(dst.metadata().unwrap().len() > 1000);
    let qc = request(&p, d, "main", &json!({"action":"qc"})).unwrap();
    assert!(qc["report"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["kind"] == "reading"));
}
#[test]
fn skill_import_keeps_exact_source_frames_across_fractional_rates_and_reverse() {
    let dir = tempfile::tempdir().unwrap();
    for (n, d) in [(24, 1), (24000, 1001), (30000, 1001), (60000, 1001)] {
        let mut project = fixture();
        let fps = Rational::new(n, d).unwrap();
        let seconds = |frame: i64| frame as f64 / fps.to_f64();
        apply(
            &mut project,
            dir.path(),
            json!({
                "action":"import","song":{"fps":fps.to_f64(),"duration":seconds(24)},
                "edl":{"main":[
                    {"src":"roll","start":0,"dur":seconds(8),"in":seconds(14)},
                    {"src":"roll","start":seconds(8),"dur":seconds(8),"in":seconds(5),"rev":true},
                    {"src":"roll","start":seconds(16),"dur":seconds(8),"in":seconds(2),"speed":1.5}
                ]}
            }),
        );
        let seq = &project.sequences["main"];
        assert_eq!(Rational::from_wire_positive(seq.fps).unwrap(), fps);
        for (i, initial, step) in [(0, 14, 2), (1, 12, -2), (2, 2, 3)] {
            let clip = &seq.clips[&format!("mv_main_{i}")];
            assert_eq!((clip.start, clip.length), (8 * i, 8));
            for at in 0..8 {
                let expected = Rational::new((2 * initial + step * at) as i128 * d, 2 * n).unwrap();
                assert_eq!(
                    ovp_domain::validate::mapped_source_time(clip, at, fps).unwrap(),
                    expected,
                    "{n}/{d}, shot {i} frame {at}"
                );
            }
        }
    }
}

#[test]
fn skill_import_keeps_sync_after_subtracting_large_timestamps() {
    let mut p = fixture();
    let tmp = tempfile::tempdir().unwrap();
    let a = 2426.0 / 24.0;
    let b = 2735.0 / 24.0;
    apply(
        &mut p,
        tmp.path(),
        json!({"action":"import","song":{"fps":24},"edl":{"main":[
            {"src":"roll","start":a,"in":a - 100.75,"dur":0.25},
            {"src":"roll","start":b,"in":b - 113.0,"dur":0.25},
            {"src":"roll","start":114.5,"in":0.333333,"dur":0.25}
        ]}}),
    );
    let clips = &p.sequences["main"].clips;
    for (i, n, d) in [(0, 1, 3), (1, 23, 24), (2, 333333, 1000000)] {
        let source_in = clips[&format!("mv_main_{i}")].source_in;
        assert_eq!(
            Rational::from_wire_nonneg(source_in).unwrap(),
            Rational::new(n, d).unwrap()
        );
    }
}

#[test]
fn skill_grid_excludes_count_in_and_preserves_the_bar_phase() {
    let tmp = tempfile::tempdir().unwrap();
    for timing in [
        json!({"bpm":120, "t0":-1.5}),
        json!({"beats":[-1.5,-1.0,-0.5,0,0.5,0.5001,1.0,1.5,2.0]}),
    ] {
        let mut p = fixture();
        let report = apply(
            &mut p,
            tmp.path(),
            json!({"action":"import","song":timing,
            "edl":{"main":[{"src":"BLACK","dur":2}]}}),
        );
        let markers = &p.sequences["main"].markers;
        assert_eq!(markers.len(), 4);
        assert_eq!(report["beatMarkers"], 4);
        assert_eq!(markers["music_beat_3"].frame, 0);
        assert_eq!(markers["music_beat_4"].frame, 12);
        assert_eq!(markers["music_beat_4"].label, "Bar 2");
    }
}

#[test]
fn skill_long_set_keeps_cuts_and_sections_and_spaces_bars_through_the_end() {
    let mut p = fixture();
    let tmp = tempfile::tempdir().unwrap();
    let report = apply(
        &mut p,
        tmp.path(),
        json!({"action":"import",
        "song":{"bpm":135,"duration":1800,"sections":[{"name":"Finale","start":1780}]},
        "edl":{"main":[{"src":"GEN_GRID","dur":1790},{"src":"BLACK","start":1790,"dur":10}]}}),
    );
    let seq = &p.sequences["main"];
    assert_eq!(report["beats"], 4050);
    assert_eq!(report["beatMarkers"], 507);
    assert!(!report["warnings"].as_array().unwrap().is_empty());
    assert_eq!(seq.clips.len(), 2);
    assert_eq!(seq.markers.len(), 508);
    assert_eq!(seq.markers["mv_section_0"].frame, 1780 * 24);
    assert_eq!(seq.markers["music_beat_4048"].frame, 43179);
}

#[test]
fn skill_grid_tracks_and_dissolve_are_editable() {
    let mut p = fixture();
    let tmp = tempfile::tempdir().unwrap();
    let report = apply(
        &mut p,
        tmp.path(),
        json!({"action":"import","song":{"fps":24,"beats":[0,0.52,1.01,1.53],"duration":2,
        "shocks":[0.52],"drops":[]},"edl":{"main":[
        {"src":"GEN_GRID","start":0,"dur":1,"zoom":[1,1.1],"grade":"mono"},
        {"src":"GEN_PLASMA","start":1,"dur":1,"x":"dissolve","xd":0.25}],
        "over":[{"src":"GEN_TUNNEL","start":0.5,"dur":1,"blend":"diff","op":0.4}]}}),
    );
    assert_eq!(report["shots"], 3);
    assert_eq!(report["warnings"].as_array().unwrap().len(), 1);
    assert!(report["warnings"][0].as_str().unwrap().contains("shocks"));
    let seq = &p.sequences[&p.main_sequence_id];
    assert_eq!(seq.fps.n, 24);
    assert_eq!(seq.markers["music_beat_3"].frame, 37);
    assert_eq!(seq.transitions["mv_dissolve_1"].after, 6);
    let mut r = SceneRenderer::new(true).unwrap();
    let a = r
        .render_monitor_rgba(&p, &p.main_sequence_id, 25, tmp.path())
        .unwrap()
        .0;
    assert!(a.chunks_exact(4).any(|v| v[0] > 2));
}

#[test]
fn tracked_corners_and_face_avoidance_save_curves() {
    let mut p = fixture();
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let id = apply(
        &mut p,
        d,
        json!({"action":"layer","text":"Title","length":12}),
    )["clipId"]
        .clone();
    apply(
        &mut p,
        d,
        json!({"action":"avoid","clipId":id,"boxes":[[[0.4,0.6,0.6,0.95]],[[0.2,0.2,0.6,0.5]]]}),
    );
    let c = &p.sequences[&p.main_sequence_id].clips[id.as_str().unwrap()];
    assert_eq!(c.effects["fx_1"].params["y"]["keys"][0]["value"], 0.15);
    apply(
        &mut p,
        d,
        json!({"action":"reframe","clipId":id,"boxes":[[0.2,0.2,0.5,0.5],[0.3,0.3,0.6,0.6]]}),
    );
    apply(
        &mut p,
        d,
        json!({"action":"track","clipId":id,"quads":[[[0,0],[1,0],[1,1],[0,1]],[[0.1,0.1],[0.9,0],[1,1],[0,0.9]]]}),
    );
    let mut r = SceneRenderer::new(true).unwrap();
    assert_ne!(
        r.render_monitor_rgba(&p, &p.main_sequence_id, 0, d)
            .unwrap()
            .0,
        r.render_monitor_rgba(&p, &p.main_sequence_id, 1, d)
            .unwrap()
            .0
    );
}
#[test]
fn installed_vision_models_generate_portable_maps() {
    if std::env::var_os("OVP_VISION_HOME").is_none() {
        return;
    }
    let mut p = fixture();
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let base=apply(&mut p,d,json!({"action":"layer","length":4,"effects":[{"type":"motion.background","params":{"kind":"grid","scale":12}}]}))["clipId"].clone();
    let source = p.clone();
    for action in ["segment", "depth", "track"] {
        p = source.clone();
        let id = apply(
            &mut p,
            d,
            json!({"action":"layer","text":"Test","length":4}),
        )["clipId"]
            .clone();
        let dest = if action == "track" { &id } else { &base };
        let result = apply(
            &mut p,
            d,
            json!({"action":action,"clipId":dest,"sourceClipId":base,"stride":2}),
        );
        assert_eq!(result["measurements"], 2);
        let mut r = SceneRenderer::new(true).unwrap();
        r.render_monitor_rgba(&p, &p.main_sequence_id, 1, d)
            .unwrap();
    }
}

#[test]
fn beat_link_keeps_the_first_and_last_samples_on_their_picture_frame() {
    for n in [30000, 60000] {
        let fps = Rational::new(n, 1001).unwrap();
        let clip = layer(ClipSource::Generator, "Pulse", "v1", 1, 10);
        let first = frame_sample(clip.start, fps).unwrap();
        let next = frame_sample(clip.start + 1, fps).unwrap();
        for (pulse, expected) in [(next - 1, 0), (next, 1)] {
            let mut samples = vec![0.; 8000];
            samples[(pulse - first) as usize] = 1.;
            let mut analyzer = MusicAnalyzer::new();
            analyzer.push(&samples, &samples);
            let report = analyzer.finish();
            assert_eq!(report.beats, vec![(pulse - first) as u64]);
            let curve = envelope(&report, "beat", 0, &clip, fps).unwrap();
            let keys = curve["keys"].as_array().unwrap();
            assert_eq!(keys.iter().position(|k| k["value"] == 1.0), Some(expected));
        }
    }
}

#[test]
fn import_soundtrack_analyze_and_link_to_a_visible_effect() {
    let mut p = fixture();
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let path = d.join("clicks.wav");
    let mut wav = vec![];
    let n = 4 * 48000u32;
    wav.extend(b"RIFF");
    wav.extend((36 + n * 2).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(48000u32.to_le_bytes());
    wav.extend(96000u32.to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend((n * 2).to_le_bytes());
    for j in 0..n {
        wav.extend(if (j % 24000) < 120 { 18000i16 } else { 0 }.to_le_bytes())
    }
    std::fs::write(&path, wav).unwrap();
    let file = ovp_media::probe_media_asset(&path, "clicks.wav", None).unwrap();
    p.assets.insert("audio".into(), file.asset);
    apply(
        &mut p,
        d,
        json!({"action":"import","song":{"fps":24,"duration":4,"song":"clicks.wav",
        "beats":[0.0,3.5],"sections":[{"name":"Cut","start":1.25}]},
        "edl":{"main":[{"src":"BLACK","start":0,"dur":4,"in":0}]}}),
    );
    let r = request(&p, d, "main", &json!({"action":"music","featureCount":2})).unwrap();
    assert_eq!(
        r["report"]["features"][0]["bands"]
            .as_array()
            .unwrap()
            .len(),
        48
    );
    assert!((r["report"]["bpm"].as_f64().unwrap() - 120.).abs() < 1.);
    // Reanalyzing a range can find more beats than the original grid. An
    // explicit offset may also restart numbering inside an existing song.
    let before = p.sequences["main"].markers.clone();
    for offset in [json!(null), json!(0)] {
        let edit = json!({"action":"markers","start":24,"end":72,"offset":offset});
        apply(&mut p, d, edit.clone());
        let after = p.sequences["main"].markers.clone();
        for (id, old) in &before {
            assert_eq!(&after[id], old, "{id}");
        }
        assert!(after.len() > before.len());
        for (id, placed) in &after {
            assert!(before.contains_key(id) || (24..72).contains(&placed.frame));
        }
        apply(&mut p, d, edit);
        assert_eq!(after, p.sequences["main"].markers);
    }
    apply(&mut p, d, json!({"action":"markers"}));
    let f = apply(
        &mut p,
        d,
        json!({"action":"effect","clipId":"mv_main_0","type":"motion.finish"}),
    );
    apply(
        &mut p,
        d,
        json!({"action":"link","clipId":"mv_main_0","target":f["effectId"],"param":"flash","source":"beat","high":1}),
    );
    let mut r = SceneRenderer::new(true).unwrap();
    let frame = |r: &mut SceneRenderer, at| {
        r.render_monitor_rgba(&p, &p.main_sequence_id, at, d)
            .unwrap()
            .0[0]
    };
    assert!(frame(&mut r, 12) > 230 && frame(&mut r, 20) < 10);
    // At 24 fps the click at 0.5s lands exactly on frame 12. Use the actual
    // mixed track, then seek back so a stale envelope cannot pass the test.
    let meter = |f| {
        let v = request(
            &p,
            d,
            "main",
            &json!({"action":"shader_preview","frame":f,"clipId":"mv_main_0",
          "package":{"manifest":{"name":"Meter","version":"1.0.0","type":"effect"},
          "source":"vec4 effect(vec2 uv){return vec4(audio.rms * 8.0,0.0,0.0,1.0);}"}}),
        )
        .unwrap();
        preview_rgba(&v)[0]
    };
    assert!(meter(12) > 100 && meter(20) == 0 && meter(36) > 100 && meter(12) > 100);
}

fn preview_rgba(v: &Value) -> Vec<u8> {
    use base64::Engine;
    let image = base64::engine::general_purpose::STANDARD
        .decode(v["report"]["png"].as_str().unwrap())
        .unwrap();
    let mut png = png::Decoder::new(std::io::Cursor::new(image))
        .read_info()
        .unwrap();
    let mut buf = vec![0; 320 * 180 * 4];
    png.next_frame(&mut buf).unwrap();
    buf
}

#[test]
fn adjustment_shader_reads_lower_tracks_at_each_history_frame() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    crate::plugins::TEST_ROOT.with(|r| *r.borrow_mut() = Some(d.join("plugins")));
    let mut p = fixture();
    let seq = p.sequences.get_mut("main").unwrap();
    seq.width = 640;
    seq.height = 360;
    let solid = |start, length, color| {
        json!({
            "action":"layer", "start":start, "length":length,
            "effects":[{"type":"motion.background","params":{"kind":"solid","color":color}}]
        })
    };
    apply(&mut p, d, solid(0, 3, "#FF0000FF"));
    apply(&mut p, d, solid(3, 3, "#00FF00FF"));
    let grade = apply(
        &mut p,
        d,
        json!({
            "action":"layer", "length":6, "effects":[{"type":"motion.adjustment"}]
        }),
    );
    let package = json!({
        "manifest":{"name":"Previous frame","version":"1.0.0","type":"effect","history":1},
        "source":"vec4 effect(vec2 uv) { return previous(uv); }"
    });
    let installed = request(
        &p,
        d,
        "main",
        &json!({
            "action":"shader_install","package":package
        }),
    )
    .unwrap();
    let cid = &grade["clipId"];
    let hash = &installed["report"]["hash"];
    let effect = apply(
        &mut p,
        d,
        json!({
            "action":"shader_apply","hash":hash,"clipId":cid
        }),
    );
    let mut renderer = SceneRenderer::new(false).unwrap();
    let red = [255, 0, 0, 255];
    let green = [0, 255, 0, 255];
    for (frame, expected) in [(4, green), (3, red), (0, red), (4, green)] {
        let output = renderer
            .render_frame_rgba(&p, "main", frame, d, true, None)
            .unwrap()
            .0;
        assert_eq!(&output[..4], expected, "frame {frame}");
    }
    // A layer above the adjustment must not leak into its input. At the cut
    // the original is already green, while the one-frame delay still shows red.
    apply(&mut p, d, solid(0, 6, "#0000FFFF"));
    for (before, expected) in [(true, green), (false, red)] {
        let response = request(
            &p,
            d,
            "main",
            &json!({
                "action":"shader_preview","clipId":cid,"hash":hash,"effectId":effect["effectId"],
                "frame":3,"before":before
            }),
        )
        .unwrap();
        assert_eq!(&preview_rgba(&response)[..4], expected);
    }
}

#[test]
fn shader_text_edits_keep_duplicate_keys_visible_to_the_strict_parser() {
    let p = fixture();
    let dir = tempfile::tempdir().unwrap();
    let call = |a| request(&p, dir.path(), "main", &a);
    let manifest = r#"{"name":"Draft","type":"effect","version":"1.0.0"}"#;
    let source = "vec4 effect(vec2 uv){return source(uv);}";
    let duplicate = r#"{"name":"First","na\u006de":"Second","type":"effect","version":"1.0.0"}"#;
    for action in ["shader_validate", "shader_preview"] {
        let err =
            call(json!({"action":action, "manifestText":duplicate, "source":source})).unwrap_err();
        assert_eq!(err.code, ErrorCode::DuplicateKey);
    }
    let text = |m| format!(r#"{{"manifest":{m},"source":"{source}"}}"#);
    let err = call(json!({"action":"shader_import", "text":text(duplicate)})).unwrap_err();
    assert_eq!(err.code, ErrorCode::DuplicateKey);
    let pasted = call(json!({"action":"shader_import", "text":text(manifest)})).unwrap();
    let draft = call(json!({"action":"shader_validate", "manifestText":manifest, "source":source}))
        .unwrap();
    assert_eq!(pasted["report"]["hash"], draft["report"]["hash"]);
    assert_eq!(pasted["report"]["package"]["manifest"]["name"], "Draft");
}

#[test]
fn shader_preview_fits_portrait_canvas_before_running_the_effect() {
    let mut project = fixture();
    let dir = tempfile::tempdir().unwrap();
    let seq = project.sequences.get_mut("main").unwrap();
    seq.width = 1080;
    seq.height = 1920;
    apply(
        &mut project,
        dir.path(),
        json!({"action":"layer","length":8,
        "effects":[{"type":"motion.background","params":{"color":"#FF0000FF","kind":"solid"}}]}),
    );
    let cid = project.sequences["main"].clips.keys().next().unwrap();
    for before in [true, false] {
        let report = request(&project, dir.path(), "main", &json!({
            "action":"shader_preview", "clipId":cid, "before":before,
            "package":{"manifest":{"name":"Aspect","type":"effect","version":"1.0.0"},
                "source":"vec4 effect(vec2 uv){return vec4(0.0,resolution.x/resolution.y,0.0,1.0);}"}
        })).unwrap();
        let rgba = preview_rgba(&report);
        // The 101x180 portrait preview is centered in the fixed 320x180 PNG.
        for row in rgba.chunks_exact(320 * 4) {
            assert!(row[..109 * 4].iter().all(|v| *v == 0));
            assert!(row[210 * 4..].iter().all(|v| *v == 0));
            let middle = &row[160 * 4..161 * 4];
            if before {
                assert_eq!(middle, [255, 0, 0, 255]);
            } else {
                assert!((142..=144).contains(&middle[1]));
                assert_eq!(middle[3], 255);
            }
        }
    }
}

#[test]
fn title_retiming_and_split_preserve_word_indices() {
    let mut p = fixture();
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let cid = apply(
        &mut p,
        d,
        json!({"action":"layer","text":"A B","length":24}),
    )["clipId"]
        .as_str()
        .unwrap()
        .to_string();
    apply(
        &mut p,
        d,
        json!({"action":"title","clipId":cid,"text":"One two three","size":32}),
    );
    let id = p.main_sequence_id.clone();
    for (i, frame) in [0, 5, 16].into_iter().enumerate() {
        p.sequences.get_mut(&id).unwrap().markers.insert(
            format!("music_beat_{i}"),
            Marker {
                label: format!("Beat {i}"),
                kind: MarkerKind::Note,
                frame,
                length: 0,
            },
        );
    }
    let r = apply(&mut p, d, json!({"action":"karaoke","clipId":cid}));
    assert_eq!(r["onGrid"], true);
    let tx = Transaction {
        api_version: p.schema_version.clone(),
        project_id: p.project_id.clone(),
        branch_id: "main".into(),
        base_revision: p.revision,
        transaction_id: "split_lyric".into(),
        description: "Split lyric".into(),
        operations: vec![Operation::ClipSplit {
            sequence_id: id.clone(),
            clip_id: cid,
            at: 8,
            right_id: "tail".into(),
        }],
    };
    let q = ovp_domain::ProjectReducer::reduce_snapshot(&p, "main", &tx, "editor", false, None)
        .unwrap()
        .0;
    assert_eq!(
        q.sequences[&id].clips["tail"].effects["fx_1"].params["words"],
        json!([[-8, -3], [-3, 8], [8, 16]])
    );
    assert_eq!(
        crate::motion::title(&q.sequences[&id].clips["tail"], 0)
            .unwrap()
            .word,
        Some(1)
    );
}

#[test]
fn shader_export_only_bypasses_explicitly_disabled_offline_effects() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = fixture();
    apply(
        &mut project,
        dir.path(),
        json!({
            "action":"layer","length":8,"effects":[{"type":"motion.background"}]
        }),
    );
    let original = project.clone();
    let clip = project
        .sequences
        .get_mut("main")
        .unwrap()
        .clips
        .values_mut()
        .next()
        .unwrap();
    clip.effect_order.push("offline".into());
    clip.effects.insert(
        "offline".into(),
        Effect {
            effect_type: ovp_domain::shader::KIND.into(),
            version: "1.0.0".into(),
            enabled: false,
            package_hash: Some("d".repeat(64)),
            params: BTreeMap::new(),
        },
    );
    let preflight = |p: &Project| crate::preflight_export(p, "main", dir.path());
    ovp_domain::validate::validate_snapshot(&project).unwrap();
    assert_eq!(
        ovp_domain::validate::validate_change(&project, &original)
            .unwrap_err()
            .code,
        ErrorCode::EffectUnavailable,
        "cannot introduce a new unapproved package"
    );
    preflight(&project).unwrap();

    fn offline(p: &mut Project) -> &mut Effect {
        let clip = p
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .values_mut()
            .next()
            .unwrap();
        clip.effects.get_mut("offline").unwrap()
    }
    let mut active = project.clone();
    offline(&mut active).enabled = true;
    assert_eq!(
        preflight(&active).unwrap_err().code,
        ErrorCode::EffectUnavailable
    );
    let mut bad = project.clone();
    offline(&mut bad).package_hash = None;
    assert_eq!(preflight(&bad).unwrap_err().code, ErrorCode::SchemaInvalid);
    offline(&mut project)
        .params
        .insert("ovpMix".into(), json!(2));
    assert_eq!(
        preflight(&project).unwrap_err().code,
        ErrorCode::SchemaInvalid
    );
}

#[test]
fn shader_approval_keyframes_seek_export_and_remove() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    crate::plugins::TEST_ROOT.with(|r| *r.borrow_mut() = Some(d.join("plugins")));
    let mut project = fixture();
    let sid = project.main_sequence_id.clone();
    let seq = project.sequences.get_mut(&sid).unwrap();
    seq.width = 320;
    seq.height = 180;
    let package = json!({"manifest":{"name":"Chromatic","version":"1.0.0","type":"generator","controls":{
        "amp":{"type":"slider","min":0,"max":1,"default":0.5},
        "channel":{"type":"choice","values":["red","blue"],"default":"red"},
        "onVal":{"type":"toggle","default":true}
    }},"source":"vec4 effect(vec2 uv){ return vec4(amp * onVal, uv.y, channel, 1.0); }"});
    let action = |p: &Project, v: Value| request(p, d, "main", &v);
    let r = action(
        &project,
        json!({"action":"shader_submit","package":package}),
    )
    .unwrap();
    let hash = &r["report"]["hash"];
    let add = json!({"action":"shader_apply","hash":hash,"start":0,"length":6,"params":{"amp":{"keys":[{"at":0,"value":0,"toNext":"linear"},{"at":5,"value":1,"toNext":"linear"}]}}});
    assert!(action(&project, add.clone()).is_err());
    action(&project, json!({"action":"shader_reject","hash":hash})).unwrap();
    assert!(crate::shaders::list().unwrap()["pending"]
        .as_array()
        .unwrap()
        .is_empty());
    action(
        &project,
        json!({"action":"shader_submit","package":package}),
    )
    .unwrap();
    action(
        &project,
        json!({"action":"shader_install","package":package}),
    )
    .unwrap();
    assert!(crate::shaders::list().unwrap()["pending"]
        .as_array()
        .unwrap()
        .is_empty());
    let ids = apply(&mut project, d, add);
    let (cid, eid) = (&ids["clipId"], &ids["effectId"]);
    let update = json!({"action":"shader_apply","hash":hash,"clipId":cid,"effectId":eid,"params":{"channel":"blue"}});
    apply(&mut project, d, update);
    let mut renderer = SceneRenderer::new(false).unwrap();
    let mut draw = |f| {
        renderer
            .render_frame_rgba(&project, &sid, f, d, true, None)
            .unwrap()
            .0
    };
    let end = draw(5);
    let first = draw(0);
    let middle = draw(2);
    assert!(first[0] < 5 && end[0] > 245 && middle[0] > 50 && middle[0] < 220);
    assert!(
        first[2] > 245 && first[1] < 12 && first[first.len() - 3] > 245,
        "top {:?} bottom {:?}",
        &first[..4],
        &first[first.len() - 4..]
    );
    assert!(end == draw(5));
    let preview = action(
        &project,
        json!({"action":"shader_preview","frame":2,"package":package,"clipId":cid,"effectId":eid}),
    )
    .unwrap();
    assert!(preview["report"]["png"]
        .as_str()
        .unwrap()
        .starts_with("iVBOR"));
    let by_hash = action(
        &project,
        json!({"action":"shader_preview","frame":2,"hash":hash,"clipId":cid,"effectId":eid}),
    )
    .unwrap();
    assert_eq!(by_hash["report"]["png"], preview["report"]["png"]);
    assert!(action(
        &project,
        json!({"action":"shader_preview","frame":2,"hash":hash,"package":package})
    )
    .is_err());
    let dest = d.join("shader.mov");
    renderer
        .export_master(
            &project,
            &sid,
            d,
            &dest,
            ExportPreset::LosslessPngMov,
            false,
        )
        .unwrap();
    let mut decoded = ovp_media::VideoDecoder::open(&dest, 0, false).unwrap();
    let (rgba, _) = decoded.decode_rgba_at_pts(decoded.start_pts()).unwrap();
    assert!(rgba[0] < 5 && rgba[2] > 245);
    let path = d
        .join("plugins/shaders")
        .join(format!("{}.ovpshader", hash.as_str().unwrap()));
    let bytes = std::fs::read(&path).unwrap();
    let mut changed = package.clone();
    changed["manifest"]["name"] = json!("Different");
    std::fs::write(&path, changed.to_string()).unwrap();
    assert!(
        crate::preflight_export(&project, &sid, d).is_err(),
        "cached shader must not mask a changed file"
    );
    let damaged = std::fs::read(&path).unwrap();
    let submit = action(
        &project,
        json!({"action":"shader_submit","package":package}),
    )
    .unwrap();
    assert_eq!(submit["report"]["installed"], false);
    assert_eq!(std::fs::read(&path).unwrap(), damaged);
    let repair = action(
        &project,
        json!({"action":"shader_install","package":package}),
    )
    .unwrap();
    let backup = path.with_file_name(repair["report"]["backupName"].as_str().unwrap());
    assert_eq!(std::fs::read(backup).unwrap(), damaged);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    crate::preflight_export(&project, &sid, d).unwrap();
    std::fs::remove_file(&path).unwrap();
    let (_, warnings) = renderer
        .render_frame_rgba(&project, &sid, 1, d, true, None)
        .unwrap();
    assert!(warnings.iter().any(|s| s.contains("unavailable")));
    assert!(crate::preflight_export(&project, &sid, d).is_err());
    std::fs::write(&path, bytes).unwrap();
    crate::preflight_export(&project, &sid, d).unwrap();
    apply(
        &mut project,
        d,
        json!({"action":"shader_remove","clipId":cid,"effectId":eid}),
    );
    assert!(project.sequences[&sid].clips[cid.as_str().unwrap()]
        .effects
        .is_empty());
    crate::plugins::TEST_ROOT.with(|r| *r.borrow_mut() = None);
}
