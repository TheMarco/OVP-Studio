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
fn skill_grid_tracks_and_dissolve_are_editable() {
    let mut p = fixture();
    let tmp = tempfile::tempdir().unwrap();
    let report = apply(
        &mut p,
        tmp.path(),
        json!({"action":"import","song":{"fps":24,"beats":[0,0.52,1.01,1.53],"duration":2},"edl":{"main":[
        {"src":"GEN_GRID","start":0,"dur":1,"zoom":[1,1.1],"grade":"mono"},
        {"src":"GEN_PLASMA","start":1,"dur":1,"x":"dissolve","xd":0.25}],
        "over":[{"src":"GEN_TUNNEL","start":0.5,"dur":1,"blend":"diff","op":0.4}]}}),
    );
    assert_eq!(report["shots"], 3);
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
        json!({"action":"import","song":{"fps":24,"duration":4,"song":"clicks.wav"},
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
