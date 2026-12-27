use ovp_domain::validate::{mapped_source_time, validate_snapshot};
use ovp_format::*;
use ovp_time::{Rational, WireRational};

fn project() -> Project {
    let original: Project = parse_dto(include_str!(
        "../../../OVP-Developer-Kit-v4/fixture/project.json"
    ))
    .unwrap();
    validate_snapshot(&original).unwrap();
    let current = migrate::migrate_v4_to_v5(&original).unwrap();
    assert_eq!(original.schema_version, SCHEMA_VERSION);
    validate_snapshot(&current).unwrap();
    let reopened: Project = parse_dto(&to_pretty_json(&current).unwrap()).unwrap();
    assert_eq!(reopened, current);
    reopened
}
#[test]
fn migration_reverse_freeze_and_bounds() {
    let mut p = project();
    let seq = p.sequences.get_mut("main").unwrap();
    let fps = Rational::from_wire(seq.fps).unwrap();
    let c = seq.clips.values_mut().next().unwrap();
    c.source_in = WireRational::from_reduced(0, 1);
    c.speed = WireRational::from_reduced(0, 1);
    assert_eq!(mapped_source_time(c, 143, fps).unwrap(), Rational::ZERO);
    validate_snapshot(&p).unwrap();
    let c = p
        .sequences
        .get_mut("main")
        .unwrap()
        .clips
        .values_mut()
        .next()
        .unwrap();
    c.speed = WireRational::from_reduced(-1, 1);
    c.source_in = Rational::new(c.length as i128 - 1, 1)
        .unwrap()
        .checked_div(fps)
        .unwrap()
        .to_wire_nonneg()
        .unwrap();
    assert_eq!(
        mapped_source_time(c, c.length - 1, fps).unwrap(),
        Rational::ZERO
    );
    validate_snapshot(&p).unwrap();
    p.schema_version = SCHEMA_VERSION.into();
    assert!(validate_snapshot(&p).is_err());
    p.schema_version = V5_SCHEMA_VERSION.into();
    p.sequences
        .get_mut("main")
        .unwrap()
        .clips
        .values_mut()
        .next()
        .unwrap()
        .source_in = WireRational::from_reduced(0, 1);
    assert!(validate_snapshot(&p).is_err());
}
#[test]
fn mixed_rate_child_and_portable_envelope() {
    let mut p = project();
    let mut child = p.sequences["main"].clone();
    child.fps = WireRational::from_reduced(30, 1);
    let c = p
        .sequences
        .get_mut("main")
        .unwrap()
        .clips
        .values_mut()
        .next()
        .unwrap();
    c.source = ClipSource::Sequence {
        sequence_id: "child".into(),
    };
    c.source_in = WireRational::from_reduced(0, 1);
    c.length = 48;
    p.sequences.insert("child".into(), child);
    validate_snapshot(&p).unwrap();
    p.schema_version = SCHEMA_VERSION.into();
    assert!(validate_snapshot(&p).is_err());
    let curve: TransitionKind =
        parse_dto(r#"{"envelope":{"id":"late","version":1,"weights":[0,1000,10000]}}"#).unwrap();
    assert_eq!(curve.video_weight(0.5), Some(0.1));
    assert_eq!(curve.video_weight(0.75), Some(0.55));
}

fn submit(p: &Project, op: serde_json::Value) -> OvpResult<Project> {
    let mut tx: Transaction = parse_dto(include_str!(
        "../../../OVP-Developer-Kit-v5/examples/trim.json"
    ))?;
    tx.base_revision = p.revision;
    tx.operations = vec![serde_json::from_value(op).unwrap()];
    ovp_domain::ProjectReducer::reduce_snapshot(p, "main", &tx, "human", false, None).map(|r| r.0)
}

#[test]
fn reverse_mirrors_every_ramp_sample_including_holds() {
    use serde_json::json;
    let p = submit(&project(), json!({
        "op":"effect.put", "sequenceId":"main", "clipId":"opening", "effectId":"ramp", "index":0,
        "effect":{"type":"core.timewarp", "version":"1.0.0", "enabled":true,
          "packageHash":ovp_domain::validate::studio_package("core.timewarp").unwrap(),
          "params":{"rate":{"keys":[
             {"at":-16,"value":1,"toNext":"linear"},
             {"at":48,"value":0.5,"toNext":"hold"},
             {"at":97,"value":0.75,"toNext":"linear"},
             {"at":161,"value":1,"toNext":"hold"}
          ]}}}
    })).unwrap();
    let fps = Rational::from_wire(p.sequences["main"].fps).unwrap();
    let sample = |project: &Project, frame| {
        mapped_source_time(&project.sequences["main"].clips["opening"], frame, fps).unwrap()
    };
    let flip = |project: &Project, n: i64| {
        submit(
            project,
            json!({
                "op":"clip.playback","sequenceId":"main","clipId":"opening",
                "speed":{"n":n,"d":1},"sourceIn":sample(project,143).to_wire_nonneg().unwrap()
            }),
        )
        .unwrap()
    };
    let mut disabled = p.clone();
    disabled
        .sequences
        .get_mut("main")
        .unwrap()
        .clips
        .get_mut("opening")
        .unwrap()
        .effects
        .get_mut("ramp")
        .unwrap()
        .enabled = false;
    validate_snapshot(&disabled).unwrap();
    disabled.required_features.clear();
    assert_eq!(
        validate_snapshot(&disabled).unwrap_err().path.as_deref(),
        Some("/requiredFeatures")
    );
    let reversed = flip(&p, -1);
    let restored = flip(&reversed, 1);
    for f in -3..147 {
        assert_eq!(sample(&reversed, f), sample(&p, 143 - f), "frame {f}");
        assert_eq!(sample(&restored, f), sample(&p, f), "frame {f}");
    }
}

#[test]
fn routed_track_removal_and_audio_direction_errors() {
    use serde_json::json;
    let mut p = project();
    let s = p.sequences.get_mut("main").unwrap();
    for id in ["a1", "a2"] {
        let mut tr = s.tracks["v1"].clone();
        tr.kind = TrackKind::Audio;
        tr.mix = Some(TrackMix {
            gain_db: 0.0,
            pan: 0.0,
        });
        s.tracks.insert(id.into(), tr);
        s.track_order.push(id.into());
    }
    let mut p = submit(
        &p,
        json!({"op":"sequence.routing","sequenceId":"main",
        "routing":{"buses":{"mix":{}},"tracks":{"a1":{"output":"mix"},"a2":{"output":"mix"}}}}),
    )
    .unwrap();
    let clean = submit(
        &p,
        json!({"op":"track.remove","sequenceId":"main","trackId":"a1"}),
    )
    .unwrap();
    let graph = &clean.sequences["main"].extensions.as_ref().unwrap()["ovp.routing"];
    assert_eq!(graph["tracks"], json!({"a2":{"output":"mix"}}));
    assert_eq!(graph["buses"], json!({"mix":{}}));
    let s = p.sequences.get_mut("main").unwrap();
    s.clips.get_mut("opening").unwrap().track_id = "a1".into();
    for n in [0, -1] {
        let e = submit(
            &p,
            json!({"op":"clip.playback","sequenceId":"main","clipId":"opening",
            "speed":{"n":n,"d":1},"sourceIn":{"n":1,"d":1}}),
        )
        .unwrap_err();
        assert_eq!(e.operation_index, Some(0));
        assert_eq!(
            e.path.as_deref(),
            Some("/sequences/main/clips/opening/speed")
        );
        assert_eq!(e.code, ErrorCode::NumberRange);
    }
}

#[test]
fn invalid_operation_explains_constraint_and_pointer() {
    let mut value: serde_json::Value = serde_json::from_str(include_str!(
        "../../../OVP-Developer-Kit-v5/examples/reverse.json"
    ))
    .unwrap();
    value["operations"][0]["speed"]["d"] = 0.into();
    let error = ovp_domain::reducer::validate_transaction_value(&value).unwrap_err();
    assert_eq!(error.operation_index, Some(0));
    assert_eq!(error.path.as_deref(), Some("/operations/0/speed/d"));
    assert!(error.message.contains("minimum"), "{}", error.message);

    let ramp: serde_json::Value = serde_json::from_str(include_str!(
        "../../../OVP-Developer-Kit-v5/examples/timewarp.json"
    ))
    .unwrap();
    for (suffix, bad, keyword) in [
        (
            "/params/rate/keys/1/value",
            serde_json::json!(16.1),
            "maximum",
        ),
        ("/params/rate", serde_json::json!(0), "minimum"),
        ("/packageHash", serde_json::json!("a".repeat(64)), "const"),
    ] {
        let mut invalid = ramp.clone();
        let pointer = format!("/operations/0/effect{suffix}");
        *invalid.pointer_mut(&pointer).unwrap() = bad;
        let error = ovp_domain::reducer::validate_transaction_value(&invalid).unwrap_err();
        assert_eq!(error.path.as_deref(), Some(pointer.as_str()));
        assert!(error.message.contains(keyword), "{}", error.message);
    }
}
