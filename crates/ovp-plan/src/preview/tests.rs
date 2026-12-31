use super::*;
use std::time::{Duration, Instant};

fn fixture() -> (Project, PathBuf) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4/fixture");
    let mut p: Project =
        ovp_format::parse_dto(&fs::read_to_string(dir.join("project.json")).unwrap()).unwrap();
    let seq = p.sequences.get_mut("main").unwrap();
    let first = seq.clips.get_mut("opening").unwrap();
    first.length = 3;
    let mut last = first.clone();
    last.start = 3;
    last.length = 141;
    seq.clips.insert("second".into(), last);
    (p, dir)
}

#[test]
fn preview_range_matches_monitor_reuses_only_current_pictures() {
    let (mut p, src) = fixture();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("media")).unwrap();
    let media = dir.join("media/numbered.mov");
    fs::copy(src.join("media/numbered.mov"), &media).unwrap();
    let cache = PreviewCache::default();
    let request = |p: &Project, cmd: &str| {
        cache
            .request(
                Arc::new(p.clone()),
                dir,
                "main",
                &json!({"command":cmd,"start":0,"end":6}),
                None,
            )
            .unwrap()["report"]
            .clone()
    };
    let warm = |p: &Project| {
        assert_eq!(request(p, "render")["state"], "rendering");
        let start = Instant::now();
        loop {
            let status = request(p, "status");
            if status["state"] != "rendering" {
                assert_eq!(status["state"], "ready", "{status}");
                assert_eq!(status["ready"], 6);
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    warm(&p);
    let read = |p: &Project, f| cache.lookup(p, dir, "main", "main", f);
    let expected = SceneRenderer::new(true)
        .unwrap()
        .render_monitor_rgba(&p, "main", 1, dir)
        .unwrap()
        .0;
    assert_eq!(read(&p, 1).unwrap().rgba, expected);
    assert!(read(&p, 6).is_none());
    assert!(cache.lookup(&p, dir, "alternate", "main", 1).is_none());
    p.revision += 1;
    p.name = "renamed".into();
    p.sequences
        .get_mut("main")
        .unwrap()
        .clips
        .get_mut("second")
        .unwrap()
        .enabled = false;
    assert!(read(&p, 1).is_some());
    assert!(read(&p, 4).is_none());
    assert_eq!(request(&p, "status")["ready"], 3);
    warm(&p);
    assert!(read(&p, 4)
        .unwrap()
        .rgba
        .chunks_exact(4)
        .all(|pixel| pixel[..3] == [0, 0, 0]));
    let mut recolored = p.clone();
    recolored.color = ColorConfig::Sdr {
        working: "linear-rec709".into(),
        view: SdrView::Srgb,
    };
    assert!(read(&recolored, 1).is_none());
    fs::write(media, b"changed").unwrap();
    assert!(read(&p, 1).is_none());
    assert!(read(&p, 4).is_some());
    assert_eq!(request(&p, "clear")["state"], "idle");
    assert!(read(&p, 4).is_none());
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}

#[test]
fn preview_range_tracks_auxiliary_and_audio_reactive_shader_inputs() {
    let (mut p, dir) = fixture();
    let fingerprint = |p: &Project| key(p, &dir, "main", 1).unwrap().digest;
    let package =
        shaders::import(&dir.join("../../OVP-Shader-SDK/examples/BeatRings.ovpshader")).unwrap();
    let hash = shaders::validate(&package).unwrap();
    let seq = p.sequences.get_mut("main").unwrap();
    let c = seq.clips.get_mut("opening").unwrap();
    c.effects.insert(
        "beat".into(),
        ovp_format::Effect {
            effect_type: ovp_domain::shader::KIND.into(),
            version: "1.0.0".into(),
            enabled: true,
            params: BTreeMap::from([("ovpAux".into(), json!("second"))]),
            package_hash: Some(hash),
        },
    );
    c.effect_order.push("beat".into());
    let before = fingerprint(&p);
    let seq = p.sequences.get_mut("main").unwrap();
    seq.clips.get_mut("second").unwrap().source_in = ovp_time::WireRational::from_reduced(0, 1);
    let after = fingerprint(&p);
    assert_ne!(before, after);
    let seq = p.sequences.get_mut("main").unwrap();
    let mut audio = seq.tracks["v1"].clone();
    audio.kind = TrackKind::Audio;
    seq.tracks.insert("a".into(), audio);
    seq.track_order.push("a".into());
    let mut take = seq.clips["second"].clone();
    take.track_id = "a".into();
    take.length = 48_000;
    seq.clips.insert("music".into(), take);
    let with_audio = fingerprint(&p);
    p.sequences
        .get_mut("main")
        .unwrap()
        .clips
        .get_mut("music")
        .unwrap()
        .enabled = false;
    assert_ne!(fingerprint(&p), with_audio);
}

fn nested_fixture() -> (Project, PathBuf) {
    let (mut p, dir) = fixture();
    let child = p.sequences["main"].clone();
    p.sequences.insert("child".into(), child);
    let seq = p.sequences.get_mut("main").unwrap();
    seq.clips.remove("second");
    let group = seq.clips.get_mut("opening").unwrap();
    group.source = ClipSource::Sequence {
        sequence_id: "child".into(),
    };
    group.source_in = ovp_time::WireRational::from_reduced(0, 1);
    group.length = 144;
    (p, dir)
}

#[test]
fn preview_range_tracks_linked_trail_step_and_count_inside_groups() {
    use ovp_domain::motion::effect;
    for (param, high) in [("step", 4), ("count", 4)] {
        let (mut p, dir) = nested_fixture();
        let seq = p.sequences.get_mut("main").unwrap();
        let group = seq.clips.get_mut("opening").unwrap();
        group.effects.insert(
            "echo".into(),
            effect("motion.trail", json!({"step":1,"count":1})).unwrap(),
        );
        group.effects.insert(
            "react".into(),
            effect(
                "motion.link",
                json!({
                    "target":"echo","param":param,"low":1,"high":high,"envelope":1
                }),
            )
            .unwrap(),
        );
        group.effect_order = vec!["echo".into(), "react".into()];
        // The first child ends at frame 3. A four-frame tap reaches it
        // from frame 6, but neither the default tap nor frame 7 does.
        let before = key(&p, &dir, "main", 6).unwrap();
        let later = key(&p, &dir, "main", 7).unwrap();
        let child = p.sequences.get_mut("child").unwrap();
        child.clips.get_mut("opening").unwrap().enabled = false;
        assert!(!before.matches(&p, &dir, "main", 6), "{param}");
        assert!(later.matches(&p, &dir, "main", 7), "{param}");
    }
}

#[test]
fn preview_range_rechecks_nested_edits_and_transition_handles() {
    let (mut p, dir) = nested_fixture();
    let fingerprint = |p: &Project, frame| key(p, &dir, "main", frame).unwrap().digest;
    let old = fingerprint(&p, 2);
    let child = p.sequences.get_mut("child").unwrap();
    child.transitions.insert(
        "fade".into(),
        ovp_format::Transition {
            kind: TransitionKind::Dissolve,
            left: "opening".into(),
            right: "second".into(),
            before: 1,
            after: 1,
        },
    );
    let early = fingerprint(&p, 1);
    let transition = fingerprint(&p, 2);
    assert_ne!(transition, old);
    let child = p.sequences.get_mut("child").unwrap();
    child.clips.get_mut("second").unwrap().source_in = ovp_time::WireRational::from_reduced(2, 1);
    assert_ne!(fingerprint(&p, 2), transition);
    assert_eq!(fingerprint(&p, 1), early);
}

#[test]
fn preview_range_editor_can_free_shared_budget_from_an_empty_cut() {
    let (mut p, dir) = fixture();
    let seq = p.sequences.get_mut("main").unwrap();
    seq.width = 1920;
    seq.height = 1080;
    seq.clips.get_mut("second").unwrap().length = 400;
    let cache = PreviewCache::default();
    let req = |branch, command: &str, end, owner| {
        cache
            .request(
                Arc::new(p.clone()),
                &dir,
                branch,
                &json!({
                    "command":command,"start":0,"end":end
                }),
                owner,
            )
            .map(|v| v["report"].clone())
    };
    // Cancelling retains the reservation without writing a gigabyte.
    req("other", "render", 291, None).unwrap();
    req("other", "cancel", 0, None).unwrap();
    let idle = req("main", "status", 0, None).unwrap();
    assert_eq!(idle["state"], "idle");
    assert_eq!(idle["otherRanges"], 1);
    assert_eq!(idle["otherBytes"], 291 * 1280 * 720 * 4);
    assert_eq!(req("main", "clear", 0, None).unwrap()["otherRanges"], 1);
    let agent = Some("guest");
    assert!(req("main", "status", 0, agent)
        .unwrap()
        .get("otherBytes")
        .is_none());
    assert!(req("main", "clearProject", 0, agent).is_err());
    assert!(req("main", "render", 1, None)
        .unwrap_err()
        .message
        .contains("full"));
    assert_eq!(
        req("main", "clearProject", 0, None).unwrap()["otherRanges"],
        0
    );
    assert_eq!(
        req("main", "render", 1, None).unwrap()["state"],
        "rendering"
    );
    req("main", "clear", 0, None).unwrap();
}

#[test]
fn preview_range_limits_and_cancel_are_scoped() {
    let (p, dir) = fixture();
    let cache = PreviewCache::default();
    let mut big = p.clone();
    let seq = big.sequences.get_mut("main").unwrap();
    seq.width = 1920;
    seq.height = 1080;
    seq.clips.get_mut("second").unwrap().length = 400;
    let too_large = cache.request(
        Arc::new(big),
        &dir,
        "main",
        &json!({"command":"render","start":0,"end":292}),
        None,
    );
    assert!(too_large.unwrap_err().message.contains("291"));
    let req = |command: &str, end, owner| {
        cache.request(
            Arc::new(p.clone()),
            &dir,
            "main",
            &json!({"command":command,"start":0,"end":end}),
            owner,
        )
    };
    assert!(req("render", 0, None).is_err());
    assert!(req("render", 145, None).is_err());
    req("render", 144, Some("first")).unwrap();
    assert_eq!(
        req("clear", 0, Some("other")).unwrap()["report"]["state"],
        "idle"
    );
    let state = req("cancel", 0, Some("first")).unwrap();
    assert_eq!(state["report"]["state"], "cancelled");
    assert_eq!(req("clear", 0, None).unwrap()["report"]["bytes"], 0);
    assert_eq!(cache.0.lock().unwrap().ranges.len(), 0);
}
