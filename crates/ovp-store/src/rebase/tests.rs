use super::*;
use ovp_format::{EditMode, RemoveMode};
use serde_json::json;
use tempfile::TempDir;

fn project() -> Project {
    let mut p: Project = parse_dto(include_str!(
        "../../../../OVP-Developer-Kit-v5/examples/project.json"
    ))
    .unwrap();
    let clips = &mut p.sequences.get_mut("main").unwrap().clips;
    clips.get_mut("opening").unwrap().length = 24;
    let mut end = clips["opening"].clone();
    end.start = 96;
    clips.insert("ending".into(), end);
    p
}

fn tx(name: &str, rev: i64, ops: Vec<Operation>) -> Transaction {
    Transaction {
        api_version: V5_SCHEMA_VERSION.into(),
        project_id: "film".into(),
        branch_id: "main".into(),
        base_revision: rev,
        transaction_id: name.into(),
        description: name.into(),
        operations: ops,
    }
}
fn drag(name: &str, start: i64) -> Operation {
    Operation::ClipMove {
        sequence_id: "main".into(),
        clip_id: name.into(),
        track_id: "v1".into(),
        start,
    }
}
fn rename(clip: &str, name: &str) -> Operation {
    Operation::ClipRename {
        sequence_id: "main".into(),
        clip_id: clip.into(),
        name: name.into(),
    }
}
fn grade(clip: &str) -> Operation {
    serde_json::from_value(json!({"op":"effect.put","sequenceId":"main","clipId":clip,
        "effectId":"grade","index":0,"effect":{"type":"color.exposure","version":"1.0.0",
        "enabled":true,"params":{"stops":0.5}}}))
    .unwrap()
}

#[test]
fn review_refresh_preserves_a_drag_and_keeps_the_old_approval_stale() {
    let tmp = TempDir::new().unwrap();
    let w = WorkspaceStore::open(tmp.path().join("history"), Some(&project())).unwrap();
    let edit = tx("grade", 0, vec![grade("ending")]);
    w.stage_proposal("look", "agent", "run", &edit).unwrap();
    let first = w.review_proposal("look").unwrap();
    w.direct_commit(&tx("drag", 0, vec![drag("opening", 12)]), "human")
        .unwrap();
    let decide = |r: &ReviewResult| {
        w.decide_proposal(
            "look",
            r.expected_revision,
            &r.review_digest,
            "accept",
            "Checked the edit",
            "human",
        )
    };
    assert_eq!(decide(&first).unwrap_err().code, ErrorCode::StaleReview);
    let fresh = w.review_proposal("look").unwrap();
    assert!(fresh.conflict.is_none());
    assert_ne!(fresh.review_digest, first.review_digest);
    let rc = decide(&fresh).unwrap().receipt.unwrap();
    assert_eq!(
        (rc.rebased_from, rc.previous_revision, rc.revision),
        (Some(0), 1, 2)
    );
    let p = w.snapshot(None, "main").unwrap();
    assert_eq!(p.sequences["main"].clips["opening"].start, 12);
    assert!(p.sequences["main"].clips["ending"]
        .effects
        .contains_key("grade"));
    assert_eq!(digest_serialize(&p).unwrap(), rc.result_digest);
    w.step_history(false, 2, "human").unwrap();
    let after = w.snapshot(None, "main").unwrap();
    assert_eq!(after.sequences["main"].clips["opening"].start, 12);
    assert!(after.sequences["main"].clips["ending"].effects.is_empty());
}

#[test]
fn private_cut_uses_its_own_ancestry_and_original_idempotency_key() {
    let tmp = TempDir::new().unwrap();
    let db = tmp.path().join("history");
    let w = WorkspaceStore::open(&db, Some(&project())).unwrap();
    let editor = WorkspaceStore::open(&db, None).unwrap();
    w.branch_create("draft", "main", "agent", None).unwrap();
    let mut edit = tx("look", 0, vec![grade("ending")]);
    edit.branch_id = "draft".into();
    let private = |rev, start| Transaction {
        branch_id: "draft".into(),
        ..tx("drag", rev, vec![drag("opening", start)])
    };
    editor
        .direct_commit(&tx("other", 0, vec![drag("ending", 120)]), "human")
        .unwrap();
    editor
        .branch_commit("draft", &private(0, 8), "human")
        .unwrap();
    let mut wrong = edit.clone();
    wrong.base_revision = 1;
    assert_eq!(
        w.validate_edit(&wrong, "agent").unwrap_err().code,
        ErrorCode::RevisionConflict
    );
    let preview = w.validate_edit(&edit, "agent").unwrap();
    assert_eq!(preview.rebased_from, Some(0));
    assert_eq!(preview.previous_revision, 2);
    let committed = w.branch_commit("draft", &edit, "agent").unwrap();
    assert_eq!(committed.result_digest, preview.result_digest);
    assert_eq!(committed.rebased_from, Some(0));
    assert_eq!(committed.previous_revision, 2);
    drop(w);
    let w = WorkspaceStore::open(&db, None).unwrap();
    assert_eq!(
        w.saved_edit("agent", &edit).unwrap(),
        Some(committed.clone())
    );
    assert_eq!(w.saved_edit("other", &edit).unwrap(), None);
    let original = Transaction {
        branch_id: "main".into(),
        ..edit.clone()
    };
    assert_eq!(w.saved_edit("agent", &original).unwrap(), None);
    assert_eq!(w.branch_commit("draft", &edit, "agent").unwrap(), committed);
    edit.base_revision = 2;
    assert_eq!(
        w.branch_commit("draft", &edit, "agent").unwrap_err().code,
        ErrorCode::IdReuse
    );
    assert_eq!(
        w.snapshot(None, "main").unwrap().sequences["main"].clips["ending"].start,
        120
    );
    let p = w.snapshot(None, "draft").unwrap();
    assert_eq!(p.sequences["main"].clips["ending"].start, 96);
    assert_eq!(p.sequences["main"].clips["opening"].start, 8);
}

fn blocked(p: Project, ops: Vec<Operation>, other: Operation) {
    let tmp = TempDir::new().unwrap();
    let w = WorkspaceStore::open(tmp.path().join("history"), Some(&p)).unwrap();
    let edit = tx("intent", 0, ops);
    w.validate_edit(&edit, "agent").unwrap();
    w.stage_proposal("preview", "agent", "run", &edit).unwrap();
    w.direct_commit(&tx("manual", 0, vec![other]), "human")
        .unwrap();
    assert_eq!(
        w.validate_edit(&edit, "agent").unwrap_err().code,
        ErrorCode::RevisionConflict
    );
    assert_eq!(
        w.review_proposal("preview").unwrap().conflict.as_deref(),
        Some("REVISION_CONFLICT")
    );
    assert_eq!(w.snapshot(None, "main").unwrap().revision, 1);
}

fn audio_project() -> Project {
    let mut p = project();
    let seq = p.sequences.get_mut("main").unwrap();
    for id in ["take", "voice", "other"] {
        let mut track = seq.tracks["v1"].clone();
        track.kind = ovp_format::TrackKind::Audio;
        track.mix = Some(ovp_format::TrackMix {
            gain_db: 0.,
            pan: 0.,
        });
        seq.track_order.push(id.into());
        seq.tracks.insert(id.into(), track);
        let mut clip = seq.clips["opening"].clone();
        clip.track_id = id.into();
        clip.length = 48_000;
        clip.source_in = ovp_time::WireRational::from_reduced(0, 1);
        clip.source = ClipSource::Placeholder {
            brief: "Audio".into(),
            media_kind: ovp_format::PlaceholderKind::Audio,
        };
        seq.clips.insert(id.into(), clip);
    }
    p
}

#[test]
fn recovery_distinguishes_human_audio_drags_from_sync_measurements() {
    let p = audio_project();
    for (actor, require, base, description) in [
        ("human", false, 1, "Drag"),
        ("human", false, 0, "Drag"),
        ("human", true, 1, "Measured"),
        ("human", false, 1, "Studio • syncAudio"),
        ("human", false, 1, "Studio • duckMusic"),
        ("bot", false, 1, "Measured"),
    ] {
        let tmp = TempDir::new().unwrap();
        let w = WorkspaceStore::open(tmp.path().join("history"), Some(&p)).unwrap();
        let gain = serde_json::from_value(
            json!({"op":"effect.put","sequenceId":"main","clipId":"take",
            "effectId":"trim_gain","index":0,"effect":{"type":"audio.gain","version":"1.0.0",
            "enabled":true,"params":{"db":-3.0}}}),
        )
        .unwrap();
        w.stage_proposal("mix", "agent", "pass", &tx("gain", 0, vec![gain]))
            .unwrap();
        accept(&w, "mix");
        let mut ops = vec![Operation::ClipMove {
            sequence_id: "main".into(),
            clip_id: "voice".into(),
            track_id: "voice".into(),
            start: 480,
        }];
        if require {
            ops.push(Operation::ClipRequire {
                sequence_id: "main".into(),
                clip_id: "take".into(),
            });
        }
        // v0.5 saved the generated description but had no clip.require.
        if description == "Studio • duckMusic" {
            ops = vec![serde_json::from_value(
                json!({"op":"effect.put","sequenceId":"main","clipId":"voice",
                "effectId":"duck_legacy","index":0,"effect":{"type":"audio.gain","version":"1.0.0",
                "enabled":true,"params":{"db":-6.0}}}),
            )
            .unwrap()];
        }
        let mut movement = tx("offset", base, ops);
        movement.description = description.into();
        if actor == "human" {
            w.direct_commit(&movement, actor).unwrap();
        } else {
            w.stage_proposal("sync", actor, "other", &movement).unwrap();
            accept(&w, "sync");
        }
        let preview = w.review_recovery("main", 2, "audio", Some(1), None, "human");
        if description != "Drag" {
            let err = preview.unwrap_err();
            assert_eq!(err.code, ErrorCode::RevertConflict);
            assert!(err.message.contains("offset"));
        } else {
            assert!(preview.is_ok(), "{preview:?}");
            apply_recovery(&w, "main", "audio", Some(1));
            let head = w.shared_head("main").unwrap();
            let clips = &head.sequences["main"].clips;
            assert!(clips["take"].effects.is_empty());
            assert_eq!(clips["voice"].start, 480);
        }
    }
}

#[test]
fn measured_audio_edits_depend_on_the_reference_even_after_review() {
    let p = audio_project();
    let shift = |id: &str| Operation::ClipMove {
        sequence_id: "main".into(),
        clip_id: id.into(),
        track_id: id.into(),
        start: 480,
    };
    let gain = serde_json::from_value(
        json!({"op":"effect.put","sequenceId":"main","clipId":"take",
        "effectId":"duck_test","index":0,"effect":{"type":"audio.gain","version":"1.0.0",
        "enabled":true,"params":{"db":-6.0}}}),
    )
    .unwrap();
    let reference = Operation::ClipRequire {
        sequence_id: "main".into(),
        clip_id: "voice".into(),
    };
    for op in [shift("take"), gain] {
        blocked(p.clone(), vec![op.clone()], shift("voice"));
        let ops = vec![op, reference.clone()];
        blocked(p.clone(), ops.clone(), shift("voice"));
        let tmp = TempDir::new().unwrap();
        let w = WorkspaceStore::open(tmp.path().join("history"), Some(&p)).unwrap();
        w.branch_create("cut", "main", "agent", None).unwrap();
        let cut = |id, rev, ops| Transaction {
            branch_id: "cut".into(),
            ..tx(id, rev, ops)
        };
        let edit = cut("measured", 0, ops);
        w.branch_commit("cut", &cut("other", 0, vec![shift("other")]), "human")
            .unwrap();
        w.validate_edit(&edit, "agent").unwrap();
        w.branch_commit("cut", &cut("move_voice", 1, vec![shift("voice")]), "human")
            .unwrap();
        assert_eq!(
            w.branch_commit("cut", &edit, "agent").unwrap_err().code,
            ErrorCode::RevisionConflict
        );
        assert_eq!(w.shared_head("cut").unwrap().revision, 2);
        w.branch_commit("cut", &cut("picture", 2, vec![grade("ending")]), "agent")
            .unwrap();
        let mut fresh = edit;
        fresh.transaction_id = "remeasured".into();
        fresh.base_revision = 3;
        w.branch_commit("cut", &fresh, "agent").unwrap();
        let voice = w.snapshot(Some(2), "cut").unwrap();
        let before = w.snapshot(Some(1), "cut").unwrap();
        let head = w.shared_head("cut").unwrap();
        let plan = w.history_target("cut", false).unwrap();
        let blocked =
            invert_step(&w, "cut", &plan.later_agents, &voice, &before, &head).unwrap_err();
        assert_eq!(blocked.code, ErrorCode::RevertConflict);
        assert!(blocked.message.contains("remeasured"));
        // Alternate cuts have no run reversal. Remove the measured edit
        // before its input. Once the adjustment is gone its measurements
        // must not cause Undo to take out the independent grade as well.
        let mut expected = w.snapshot(Some(3), "cut").unwrap();
        for rev in [4, 5] {
            let rc = w.step_branch_history("cut", false, rev, "human").unwrap();
            expected.revision = rc.revision;
            if rev == 5 {
                expected
                    .sequences
                    .get_mut("main")
                    .unwrap()
                    .clips
                    .get_mut("voice")
                    .unwrap()
                    .start = 0;
            }
            let current = w.snapshot(None, "cut").unwrap();
            assert!(current.sequences["main"].clips["ending"]
                .effects
                .contains_key("grade"));
            assert_eq!(current, expected);
        }
    }
}

#[test]
fn collisions_locks_links_and_transition_neighbors_block_the_whole_request() {
    blocked(project(), vec![drag("opening", 48)], drag("ending", 50));
    blocked(
        project(),
        vec![grade("ending")],
        Operation::TrackLock {
            sequence_id: "main".into(),
            track_id: "v1".into(),
            locked: true,
        },
    );
    // A no-op on the old base still reads the clip it targets.
    blocked(
        project(),
        vec![grade("ending"), rename("opening", "Opening")],
        drag("opening", 20),
    );
    let mut p = project();
    for c in p.sequences.get_mut("main").unwrap().clips.values_mut() {
        c.link_group = Some("pair".into());
    }
    blocked(p, vec![grade("ending")], drag("opening", 12));
    let mut p = project();
    let seq = p.sequences.get_mut("main").unwrap();
    seq.clips.get_mut("ending").unwrap().start = 24;
    seq.transitions.insert(
        "join".into(),
        ovp_format::Transition {
            kind: ovp_format::TransitionKind::Dissolve,
            left: "opening".into(),
            right: "ending".into(),
            before: 2,
            after: 2,
        },
    );
    blocked(p, vec![grade("ending")], rename("opening", "Intro"));
}

#[test]
fn ripple_cannot_move_a_new_shot_or_a_modified_downstream_clip() {
    let ripple = Operation::ClipRemove {
        sequence_id: "main".into(),
        clip_id: "opening".into(),
        mode: RemoveMode::Ripple,
    };
    blocked(project(), vec![ripple.clone()], rename("ending", "Edited"));
    let mut extra = project().sequences["main"].clips["opening"].clone();
    extra.start = 48;
    blocked(
        project(),
        vec![ripple],
        Operation::ClipInsert {
            sequence_id: "main".into(),
            clip_id: "new".into(),
            clip: extra,
            mode: EditMode::Place,
        },
    );
}

#[test]
fn edits_after_validation_and_undo_do_not_erase_a_conflict() {
    let tmp = TempDir::new().unwrap();
    let w = WorkspaceStore::open(tmp.path().join("history"), Some(&project())).unwrap();
    w.branch_create("draft", "main", "agent", None).unwrap();
    let on_cut = |id, rev, op| Transaction {
        branch_id: "draft".into(),
        ..tx(id, rev, vec![op])
    };
    let edit = on_cut("look", 0, grade("ending"));
    w.branch_commit("draft", &on_cut("one", 0, drag("opening", 10)), "human")
        .unwrap();
    w.validate_edit(&edit, "agent").unwrap();
    let moved = w
        .branch_commit("draft", &on_cut("two", 1, drag("ending", 110)), "human")
        .unwrap();
    assert_eq!(
        w.branch_commit("draft", &edit, "agent").unwrap_err().code,
        ErrorCode::RevisionConflict
    );
    w.step_branch_history("draft", false, moved.revision, "human")
        .unwrap();
    assert_eq!(
        w.branch_commit("draft", &edit, "agent").unwrap_err().code,
        ErrorCode::RevisionConflict
    );
    let p = w.snapshot(None, "draft").unwrap();
    assert_eq!(p.sequences["main"].clips["ending"].start, 96);
    assert!(p.sequences["main"].clips["ending"].effects.is_empty());
}

#[test]
fn transition_mask_relink_invalidates_the_proposed_mix() {
    let mut p = project();
    p.assets.insert("matte".into(), p.assets["roll"].clone());
    p.sequences
        .get_mut("main")
        .unwrap()
        .clips
        .get_mut("ending")
        .unwrap()
        .start = 24;
    let transition = serde_json::from_value(json!({"op":"transition.put","sequenceId":"main",
        "transitionId":"mix","transition":{"left":"opening","right":"ending","before":2,"after":2,
        "kind":{"mask":{"assetId":"matte","streamId":"picture","direction":"normal",
        "softness":100,"invert":false,"reverse":false}}}}))
    .unwrap();
    let relink = Operation::AssetRelink {
        asset_id: "matte".into(),
        expected_hash: p.assets["matte"].sha256.clone(),
        uri: "media/moved.mov".into(),
    };
    blocked(p, vec![transition], relink);
}

#[test]
fn source_relinks_and_edits_inside_a_nested_cut_are_dependencies() {
    let p = project();
    let relink = Operation::AssetRelink {
        asset_id: "roll".into(),
        expected_hash: p.assets["roll"].sha256.clone(),
        uri: "media/moved.mov".into(),
    };
    blocked(p, vec![grade("ending")], relink);
    let mut p = project();
    p.sequences
        .insert("nested".into(), p.sequences["main"].clone());
    p.sequences
        .get_mut("main")
        .unwrap()
        .clips
        .get_mut("ending")
        .unwrap()
        .source = ClipSource::Sequence {
        sequence_id: "nested".into(),
    };
    let move_inside = Operation::ClipMove {
        sequence_id: "nested".into(),
        clip_id: "opening".into(),
        track_id: "v1".into(),
        start: 6,
    };
    blocked(p, vec![grade("ending")], move_inside);
}

#[test]
fn long_grade_checks_all_targets_beyond_the_receipt_path_limit() {
    let mut p = project();
    let clips = &mut p.sequences.get_mut("main").unwrap().clips;
    let template = clips.remove("ending").unwrap();
    let Operation::EffectPut { effect, .. } = grade("sample") else {
        unreachable!()
    };
    let mut entries = Vec::new();
    for i in 0..150 {
        let id = format!("shot_{i:03}");
        let mut shot = template.clone();
        shot.start += i * 24;
        clips.insert(id.clone(), shot);
        entries.push(ovp_format::EffectPlacement {
            clip_id: id,
            effect_id: "grade".into(),
            effect: effect.clone(),
            index: 0,
        });
    }
    let tmp = TempDir::new().unwrap();
    let w = WorkspaceStore::open(tmp.path().join("history"), Some(&p)).unwrap();
    let edit = tx(
        "all",
        0,
        vec![Operation::EffectPutMany {
            sequence_id: "main".into(),
            entries,
        }],
    );
    w.direct_commit(&tx("drag", 0, vec![drag("opening", 12)]), "human")
        .unwrap();
    let rv = w.validate_edit(&edit, "agent").unwrap();
    assert_eq!(rv.rebased_from, Some(0));
    assert!(rv.path_count.unwrap() > rv.paths.len());
    assert!(!rv.paths.iter().any(|path| path.contains("shot_149")));
    w.direct_commit(
        &tx("manual", 1, vec![rename("shot_149", "My new name")]),
        "human",
    )
    .unwrap();
    assert_eq!(
        w.validate_edit(&edit, "agent").unwrap_err().code,
        ErrorCode::RevisionConflict
    );
}

#[test]
fn foreground_drag_crosses_only_independent_agent_writes() {
    let tmp = TempDir::new().unwrap();
    let db = tmp.path().join("journal");
    let ui = WorkspaceStore::open(&db, Some(&project())).unwrap();
    let agent = WorkspaceStore::open(&db, None).unwrap();
    let publish = |id: &str, rev, op| {
        let request = tx(id, rev, vec![op]);
        agent.stage_proposal(id, "assistant", id, &request).unwrap();
        let r = ui.review_proposal(id).unwrap();
        ui.decide_proposal(
            id,
            r.expected_revision,
            &r.review_digest,
            "accept",
            "Checked",
            "human",
        )
        .unwrap();
    };
    let gesture = tx("drag", 0, vec![drag("opening", 12)]);
    publish("grade", 0, grade("ending"));
    assert_eq!(
        ui.validate_edit(&gesture, "human").unwrap().rebased_from,
        Some(0)
    );
    let receipt = ui.direct_commit(&gesture, "human").unwrap();
    assert_eq!(receipt.rebased_from, Some(0));
    assert_eq!(ui.direct_commit(&gesture, "human").unwrap().revision, 2);
    let pending = tx("second", 2, vec![drag("opening", 16)]);
    publish("move", 2, drag("opening", 20));
    assert_eq!(
        ui.direct_commit(&pending, "human").unwrap_err().code,
        ErrorCode::RevisionConflict
    );
    let after = ui.snapshot(None, "main").unwrap();
    assert_eq!(after.sequences["main"].clips["opening"].start, 20);
    assert!(after.sequences["main"].clips["ending"]
        .effects
        .contains_key("grade"));
    assert_eq!(
        ui.direct_commit(&tx("old", 1, vec![rename("ending", "End")]), "human")
            .unwrap_err()
            .code,
        ErrorCode::RevisionConflict
    );
}

#[test]
fn reservations_follow_links_and_use_frame_boundaries_for_audio() {
    let mut p = project();
    let sequence = p.sequences.get_mut("main").unwrap();
    let mut audio = sequence.tracks["v1"].clone();
    audio.kind = ovp_format::TrackKind::Audio;
    sequence.tracks.insert("a1".into(), audio);
    let fps = ovp_time::Rational::from_wire_positive(sequence.fps).unwrap();
    let voice = sequence.clips.get_mut("ending").unwrap();
    voice.track_id = "a1".into();
    voice.start = ovp_time::frame_sample(96, fps).unwrap();
    voice.length = 48_000;
    let clip = |name: &str| EditGuards {
        clips: BTreeSet::from([name.to_string()]),
        ..Default::default()
    };
    let span = |lo, hi| EditGuards {
        ranges: vec![(lo, hi)],
        ..Default::default()
    };
    assert!(!span(24, 96).overlaps(&clip("ending"), &p).unwrap());
    assert!(span(96, 97).overlaps(&clip("ending"), &p).unwrap());
    assert!(!span(96, 97).overlaps(&clip("opening"), &p).unwrap());
    assert!(!span(96, 97).overlaps(&span(97, 98), &p).unwrap());
    for c in p.sequences.get_mut("main").unwrap().clips.values_mut() {
        c.link_group = Some("pair".into());
    }
    assert!(span(96, 97).overlaps(&clip("opening"), &p).unwrap());
    assert!(clip("opening").overlaps(&clip("ending"), &p).unwrap());
    let changed = BTreeSet::from(["/sequences/main/clips/ending/start".to_owned()]);
    assert!(clip("opening").inputs_changed(&p, &p, &changed).unwrap());
}

#[test]
fn guards_protect_both_sides_of_a_range_but_never_block_a_replay() {
    let dir = TempDir::new().unwrap();
    let store = WorkspaceStore::open(dir.path().join("guard.sqlite"), Some(&project())).unwrap();
    let protected = EditGuards {
        ranges: vec![(24, 48)],
        ..Default::default()
    };
    let clip = EditGuards {
        clips: BTreeSet::from(["opening".to_string()]),
        ..Default::default()
    };
    let grade_end = tx("light", 0, vec![grade("ending")]);
    let grade_start = tx("dark", 0, vec![grade("opening")]);
    store
        .validate_with_guards(&grade_end, "agent", &clip)
        .unwrap();
    store
        .validate_with_guards(&grade_start, "agent", &protected)
        .unwrap();
    assert_eq!(
        store
            .validate_with_guards(&grade_start, "agent", &clip)
            .unwrap_err()
            .code,
        ErrorCode::RevisionConflict
    );
    let mut request = tx("move", 0, vec![drag("opening", 1)]);
    assert_eq!(
        store
            .validate_with_guards(&request, "agent", &protected)
            .unwrap_err()
            .code,
        ErrorCode::RevisionConflict
    );
    store.branch_create("draft", "main", "agent", None).unwrap();
    request.branch_id = "draft".into();
    assert!(store
        .commit_with_guards(&request, "agent", None, &protected)
        .is_err());
    let first = store
        .commit_with_guards(&request, "agent", None, &EditGuards::default())
        .unwrap();
    let paused = EditGuards {
        paused: true,
        ..Default::default()
    };
    assert_eq!(
        store
            .commit_with_guards(&request, "agent", None, &paused)
            .unwrap()
            .revision,
        first.revision
    );
    let mut back = tx("back", first.revision, vec![drag("opening", 0)]);
    back.branch_id = "draft".into();
    assert_eq!(
        store
            .commit_with_guards(&back, "agent", None, &protected)
            .unwrap_err()
            .code,
        ErrorCode::RevisionConflict
    );
}

#[test]
fn selective_revert_respects_atomic_edits_and_keeps_later_human_work() {
    let mut p = project();
    let seq = p.sequences.get_mut("main").unwrap();
    let mut track = seq.tracks["v1"].clone();
    track.kind = ovp_format::TrackKind::Audio;
    track.mix = Some(ovp_format::TrackMix {
        gain_db: 0.,
        pan: 0.,
    });
    seq.track_order.push("mix".into());
    seq.tracks.insert("mix".into(), track);
    let dir = TempDir::new().unwrap();
    let w = WorkspaceStore::open(dir.path().join("run"), Some(&p)).unwrap();
    let publish = |id: &str, run: &str, rev, ops| {
        w.stage_proposal(id, "assistant", run, &tx(id, rev, ops))
            .unwrap();
        let review = w.review_proposal(id).unwrap();
        w.decide_proposal(id, rev, &review.review_digest, "accept", "Checked", "human")
            .unwrap();
    };
    let mix = || Operation::TrackMix {
        sequence_id: "main".into(),
        track_id: "mix".into(),
        gain_db: 1.,
        pan: 0.,
    };
    publish("sound", "pass", 0, vec![mix()]);
    publish("picture", "pass", 1, vec![grade("ending")]);
    w.direct_commit(&tx("human", 2, vec![drag("opening", 4)]), "human")
        .unwrap();
    let review = |rev, anchor, mode: &str, confirmation: Option<&str>| {
        w.review_recovery("main", rev, mode, Some(anchor), confirmation, "human")
    };
    let audio_plan = review(3, 1, "audio", None).unwrap();
    assert!(audio_plan["summary"]
        .as_str()
        .unwrap()
        .contains("mix/gainDb"));
    assert_eq!(
        w.review_recovery("main", 3, "audio", Some(1), None, "assistant")
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied
    );
    let audio = ("pass", RunSelection::AudioMix);
    assert_eq!(
        w.revert_selected(audio, 3, "other", false, None)
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        w.revert_selected(audio, 3, "assistant", true, None)
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied
    );
    let dry = w
        .revert_selected(audio, 3, "assistant", false, None)
        .unwrap();
    assert_eq!(w.shared_head("main").unwrap().revision, 3);
    let receipt = w.revert_selected(audio, 3, "human", true, None).unwrap();
    assert_eq!(dry.paths, receipt.paths);
    // Reopen the same record in the format written before concrete
    // revision IDs were logged. The picture part must remain eligible.
    w.conn
        .execute(
            "UPDATE commits SET ops=json_remove(ops,'$[0].revisions') WHERE rev=4",
            [],
        )
        .unwrap();
    assert_eq!(
        review(4, 1, "revision", None).unwrap_err().code,
        ErrorCode::NoUndo
    );
    assert!(review(4, 2, "run", None).unwrap()["confirmation"].is_string());
    let head = w.shared_head("main").unwrap();
    let seq = &head.sequences["main"];
    assert_eq!(seq.tracks["mix"].mix.as_ref().unwrap().gain_db, 0.);
    assert!(seq.clips["ending"].effects.contains_key("grade"));
    assert_eq!(seq.clips["opening"].start, 4);
    w.revert_selected(("pass", RunSelection::Revision(2)), 4, "human", true, None)
        .unwrap();
    assert!(
        w.shared_head("main").unwrap().sequences["main"].clips["ending"]
            .effects
            .is_empty()
    );
    assert_eq!(
        review(5, 2, "run", None).unwrap_err().code,
        ErrorCode::NoUndo
    );
    publish("together", "mixed", 5, vec![mix(), grade("ending")]);
    assert_eq!(
        review(6, 6, "audio", None).unwrap_err().code,
        ErrorCode::RevertConflict
    );
    assert_eq!(
        w.revert_selected(("mixed", RunSelection::AudioMix), 6, "human", true, None)
            .unwrap_err()
            .code,
        ErrorCode::RevertConflict
    );
    assert_eq!(w.shared_head("main").unwrap().revision, 6);
}

#[test]
fn selective_history_replays_across_reopen_and_ignores_other_cuts() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("journal");
    let store = WorkspaceStore::open(&db, Some(&project())).unwrap();
    store
        .branch_create("cut", "main", "assistant", None)
        .unwrap();
    let commit = |id: &str, base, op, actor: &str| {
        let mut edit = tx(id, base, vec![op]);
        edit.branch_id = "cut".into();
        store.branch_commit("cut", &edit, actor).unwrap();
    };
    commit("first", 0, drag("opening", 5), "human");
    commit("second", 1, drag("opening", 10), "human");
    commit("look", 2, grade("ending"), "assistant");
    store.step_branch_history("cut", false, 3, "human").unwrap();
    store
        .direct_commit(&tx("elsewhere", 0, vec![drag("ending", 100)]), "human")
        .unwrap();
    drop(store);
    for (rev, redo, start) in [(4, false, 0), (6, true, 5), (7, true, 10), (8, false, 5)] {
        let store = WorkspaceStore::open(&db, None).unwrap();
        store
            .step_branch_history("cut", redo, rev, "human")
            .unwrap();
        let cut = store.shared_head("cut").unwrap();
        assert_eq!(cut.sequences["main"].clips["opening"].start, start);
        assert!(cut.sequences["main"].clips["ending"]
            .effects
            .contains_key("grade"));
        assert_eq!(store.shared_head("main").unwrap().revision, 5);
    }
    // Portable V1 omits author names. Replaying selective steps as conventional
    // undo/redo would pop unrelated edits or leave an impossible redo stack.
    let store = WorkspaceStore::open(&db, None).unwrap();
    let mut later = tx("more", 9, vec![drag("ending", 110)]);
    later.branch_id = "cut".into();
    store.branch_commit("cut", &later, "assistant").unwrap();
    store.step_branch_history("cut", true, 10, "human").unwrap();
    let portable = store.export_history(|p| Ok(p.clone())).unwrap();
    let copy = dir.path().join("copy");
    portable
        .restore(&copy, &store.shared_head("main").unwrap(), |_| Ok(()))
        .unwrap();
    let imported = WorkspaceStore::open(&copy, None).unwrap();
    assert_eq!(
        imported.shared_head("cut").unwrap(),
        store.shared_head("cut").unwrap()
    );
    imported
        .step_branch_history("cut", false, 11, "human")
        .unwrap();
    let cut = imported.shared_head("cut").unwrap();
    assert_eq!(cut.sequences["main"].clips["opening"].start, 5);
    assert_eq!(cut.sequences["main"].clips["ending"].start, 110);
    assert!(cut.sequences["main"].clips["ending"]
        .effects
        .contains_key("grade"));
}

fn apply_recovery(w: &WorkspaceStore, branch: &str, mode: &str, anchor: Option<i64>) -> Value {
    let rev = w.shared_head(branch).unwrap().revision;
    let plan = w
        .review_recovery(branch, rev, mode, anchor, None, "human")
        .unwrap();
    w.review_recovery(
        branch,
        rev,
        mode,
        anchor,
        Some(plan["confirmation"].as_str().unwrap()),
        "human",
    )
    .unwrap()
}

fn accept(w: &WorkspaceStore, id: &str) {
    let review = w.review_proposal(id).unwrap();
    w.decide_proposal(
        id,
        review.expected_revision,
        &review.review_digest,
        "accept",
        "Checked",
        "human",
    )
    .unwrap();
}

#[test]
fn recovery_on_draft_still_allows_a_squash_merge() {
    let tmp = TempDir::new().unwrap();
    let w = WorkspaceStore::open(tmp.path().join("history"), Some(&project())).unwrap();
    w.branch_create("alt", "main", "agent", None).unwrap();
    for (rev, op) in [(0, drag("opening", 6)), (1, grade("ending"))] {
        let mut edit = tx(&format!("step_{rev}"), rev, vec![op]);
        edit.branch_id = "alt".into();
        w.branch_commit("alt", &edit, "agent").unwrap();
    }
    apply_recovery(&w, "alt", "latest", None);
    w.branch_stage_merge(
        "alt",
        "main",
        BranchMergeMode::Squash,
        "proposal",
        "human",
        "pass",
    )
    .unwrap();
    accept(&w, "proposal");
    let p = w.shared_head("main").unwrap();
    let clips = &p.sequences["main"].clips;
    assert_eq!(clips["opening"].start, 6);
    assert!(clips["ending"].effects.is_empty());
}

#[test]
fn recovery_allows_selective_revert_of_human_approved_merge() {
    let tmp = TempDir::new().unwrap();
    let w = WorkspaceStore::open(tmp.path().join("history"), Some(&project())).unwrap();
    w.branch_create("alt", "main", "human", None).unwrap();
    let mut edit = tx("other", 0, vec![grade("ending")]);
    edit.branch_id = "alt".into();
    w.branch_commit("alt", &edit, "human").unwrap();
    w.branch_stage_merge(
        "alt",
        "main",
        BranchMergeMode::Squash,
        "approved",
        "human",
        "merge",
    )
    .unwrap();
    accept(&w, "approved");
    assert_eq!(
        w.review_recovery("main", 2, "latest", None, None, "human")
            .unwrap_err()
            .code,
        ErrorCode::NoUndo
    );
    apply_recovery(&w, "main", "run", Some(2));
    assert!(
        w.shared_head("main").unwrap().sequences["main"].clips["ending"]
            .effects
            .is_empty()
    );
}

#[test]
fn recovery_considers_external_import_writes_and_names_conflicts() {
    for conflict in [false, true] {
        let tmp = TempDir::new().unwrap();
        let w = WorkspaceStore::open(tmp.path().join("history"), Some(&project())).unwrap();
        w.stage_proposal(
            "grade",
            "agent",
            "pass",
            &tx("fx", 0, vec![grade("ending")]),
        )
        .unwrap();
        accept(&w, "grade");
        let path = tmp.path().join("project.json");
        w.materialize_portable_snapshot(&path).unwrap();
        let mut external = w.snapshot(None, "main").unwrap();
        external.name = "External title".into();
        if conflict {
            external
                .sequences
                .get_mut("main")
                .unwrap()
                .clips
                .get_mut("ending")
                .unwrap()
                .start = 101;
        }
        fs::write(&path, canonical_serialize(&external).unwrap()).unwrap();
        let review = w.external_review(&path).unwrap();
        w.resolve_external(&path, review["digest"].as_str().unwrap(), 1, "import")
            .unwrap();
        if conflict {
            let error = w
                .review_recovery("main", 2, "latest", None, None, "human")
                .unwrap_err();
            assert_eq!(error.code, ErrorCode::RevertConflict);
            assert!(
                error.message.contains("external_2") && error.message.contains("r2"),
                "{error:?}"
            );
        } else {
            apply_recovery(&w, "main", "latest", None);
            let p = w.shared_head("main").unwrap();
            assert_eq!(p.name, "External title");
            assert!(p.sequences["main"].clips["ending"].effects.is_empty());
        }
    }
}

#[test]
fn recovery_recognises_legacy_whole_run_and_revision_reversals() {
    for choice in [RunSelection::Revision(2), RunSelection::All] {
        let tmp = TempDir::new().unwrap();
        let w = WorkspaceStore::open(tmp.path().join("history"), Some(&project())).unwrap();
        let last_run = if choice == RunSelection::All {
            "second"
        } else {
            "first"
        };
        for (rev, id, run, op) in [
            (0, "move", "first", drag("opening", 5)),
            (1, "grade", last_run, grade("ending")),
        ] {
            w.stage_proposal(id, "agent", run, &tx(id, rev, vec![op]))
                .unwrap();
            accept(&w, id);
        }
        w.revert_selected((last_run, choice), 2, "human", true, None)
            .unwrap();
        // Previous builds recorded the run/selection but no concrete revisions.
        w.conn
            .execute(
                "UPDATE commits SET ops=json_remove(ops,'$[0].revisions') WHERE rev=3",
                [],
            )
            .unwrap();
        assert_eq!(
            w.review_recovery("main", 3, "revision", Some(2), None, "human")
                .unwrap_err()
                .code,
            ErrorCode::NoUndo
        );
        apply_recovery(&w, "main", "latest", None);
        assert_eq!(
            w.shared_head("main").unwrap().sequences["main"].clips["opening"].start,
            0
        );
    }
}

#[test]
fn recovery_preserves_surviving_sync_inputs_across_squash() {
    for (legacy, change, remove_sync) in [
        (false, "undo", false),
        (true, "undo", false),
        (false, "after_stage", false),
        (false, "before_stage", false),
        (false, "before_stage", true),
    ] {
        let tmp = TempDir::new().unwrap();
        let w = WorkspaceStore::open(tmp.path().join("history"), Some(&audio_project())).unwrap();
        let shift = |id: &str, start| Operation::ClipMove {
            sequence_id: "main".into(),
            clip_id: id.into(),
            track_id: id.into(),
            start,
        };
        w.stage_proposal(
            "reference",
            "editor_bot",
            "audio",
            &tx("take_move", 0, vec![shift("take", 120)]),
        )
        .unwrap();
        accept(&w, "reference");
        w.branch_create("alt", "main", "assistant", None).unwrap();
        let mut sync = tx("sync", 1, vec![shift("voice", 480)]);
        sync.description = "Studio • syncAudio".into();
        if !legacy {
            sync.operations.push(Operation::ClipRequire {
                sequence_id: "main".into(),
                clip_id: "take".into(),
            });
        }
        sync.branch_id = "alt".into();
        w.branch_commit("alt", &sync, "human").unwrap();
        let mut picture = tx("look", 2, vec![grade("ending")]);
        picture.branch_id = "alt".into();
        w.branch_commit("alt", &picture, "assistant").unwrap();
        if remove_sync {
            w.step_branch_history("alt", false, 3, "human").unwrap();
            assert_eq!(
                w.shared_head("alt").unwrap().sequences["main"].clips["voice"].start,
                0
            );
        } else {
            apply_recovery(&w, "alt", "latest", None);
        }
        let change_ref = || {
            w.direct_commit(&tx("realign", 1, vec![shift("take", 240)]), "human")
                .unwrap()
        };
        if change == "before_stage" {
            change_ref();
        }
        let stage = w.branch_stage_merge(
            "alt",
            "main",
            BranchMergeMode::Squash,
            "squash",
            "human",
            "mix",
        );
        if change == "before_stage" && !remove_sync {
            assert_eq!(stage.unwrap_err().code, ErrorCode::RevisionConflict);
            continue;
        }
        stage.unwrap();
        if change == "after_stage" {
            change_ref();
            assert_eq!(
                w.review_proposal("squash").unwrap().conflict.as_deref(),
                Some("REVISION_CONFLICT")
            );
            continue;
        }
        accept(&w, "squash");
        let p = w.shared_head("main").unwrap();
        if remove_sync {
            assert!(p.sequences["main"].clips["ending"]
                .effects
                .contains_key("grade"));
            assert_eq!(p.sequences["main"].clips["take"].start, 240);
            continue;
        }
        assert_eq!(p.sequences["main"].clips["voice"].start, 480);
        let error = w
            .review_recovery("main", p.revision, "revision", Some(1), None, "human")
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::RevertConflict);
        assert!(error.message.contains("r5"), "{error:?}");
    }
}

#[test]
fn recovery_checks_measured_mix_inputs_before_staging() {
    for unrelated in [true, false] {
        let tmp = TempDir::new().unwrap();
        let w = WorkspaceStore::open(tmp.path().join("history"), Some(&audio_project())).unwrap();
        w.branch_create("alt", "main", "agent", None).unwrap();
        let mut mix = tx(
            "level",
            0,
            vec![Operation::TrackMix {
                sequence_id: "main".into(),
                track_id: "take".into(),
                gain_db: -3.,
                pan: 0.,
            }],
        );
        mix.branch_id = "alt".into();
        w.branch_commit("alt", &mix, "agent").unwrap();
        let id = if unrelated { "other" } else { "take" };
        let change = Operation::ClipMove {
            sequence_id: "main".into(),
            clip_id: id.into(),
            track_id: id.into(),
            start: 480,
        };
        w.direct_commit(&tx("move", 0, vec![change]), "human")
            .unwrap();
        let result = w.branch_stage_merge(
            "alt",
            "main",
            BranchMergeMode::Squash,
            "merge",
            "human",
            "sound",
        );
        if unrelated {
            result.unwrap();
        } else {
            assert_eq!(result.unwrap_err().code, ErrorCode::RevisionConflict);
        }
    }
}

#[test]
fn recovery_keeps_implicit_references_when_joining_old_and_new_sync_edits() {
    let tmp = TempDir::new().unwrap();
    let w = WorkspaceStore::open(tmp.path().join("history"), Some(&audio_project())).unwrap();
    w.branch_create("alt", "main", "human", None).unwrap();
    let shift = |id: &str| Operation::ClipMove {
        sequence_id: "main".into(),
        clip_id: id.into(),
        track_id: id.into(),
        start: 480,
    };
    for (i, id) in ["voice", "other"].iter().enumerate() {
        let mut sync = tx(&format!("sync_{i}"), i as i64, vec![shift(id)]);
        sync.description = "Studio • syncAudio".into();
        sync.branch_id = "alt".into();
        if i > 0 {
            sync.operations.push(Operation::ClipRequire {
                sequence_id: "main".into(),
                clip_id: "voice".into(),
            });
        }
        w.branch_commit("alt", &sync, "human").unwrap();
    }
    w.branch_stage_merge(
        "alt",
        "main",
        BranchMergeMode::Squash,
        "merge",
        "human",
        "sync",
    )
    .unwrap();
    w.direct_commit(&tx("move", 0, vec![shift("take")]), "human")
        .unwrap();
    assert_eq!(
        w.review_proposal("merge").unwrap().conflict.as_deref(),
        Some("REVISION_CONFLICT")
    );
}

#[test]
fn recovery_merge_redo_pick_rechecks_the_original_measurement() {
    for before_stage in [true, false] {
        let tmp = TempDir::new().unwrap();
        let w = WorkspaceStore::open(tmp.path().join("history"), Some(&audio_project())).unwrap();
        w.branch_create("alt", "main", "agent", None).unwrap();
        let shift = |id: &str, start| Operation::ClipMove {
            sequence_id: "main".into(),
            clip_id: id.into(),
            track_id: id.into(),
            start,
        };
        let mut sync = tx(
            "sync",
            0,
            vec![
                shift("voice", 480),
                Operation::ClipRequire {
                    sequence_id: "main".into(),
                    clip_id: "take".into(),
                },
            ],
        );
        sync.branch_id = "alt".into();
        w.branch_commit("alt", &sync, "agent").unwrap();
        w.step_branch_history("alt", false, 1, "human").unwrap();
        w.step_branch_history("alt", true, 2, "human").unwrap();
        let change = || {
            w.direct_commit(&tx("move", 0, vec![shift("take", 240)]), "human")
                .unwrap()
        };
        if before_stage {
            change();
        }
        let result = w.branch_stage_merge(
            "alt",
            "main",
            BranchMergeMode::CherryPick(vec![3]),
            "merge",
            "human",
            "sync",
        );
        if before_stage {
            assert_eq!(result.unwrap_err().code, ErrorCode::RevisionConflict);
        } else {
            result.unwrap();
            change();
            assert_eq!(
                w.review_proposal("merge").unwrap().conflict.as_deref(),
                Some("REVISION_CONFLICT")
            );
        }
    }
}

#[test]
fn recovery_merge_compacts_a_replay_that_grows_past_the_operation_limit() {
    let tmp = TempDir::new().unwrap();
    let w = WorkspaceStore::open(tmp.path().join("history"), Some(&audio_project())).unwrap();
    w.branch_create("alt", "main", "agent", None).unwrap();
    let mut ops: Vec<_> = (0..ovp_domain::reducer::MAX_OPERATIONS - 4)
        .map(|i| rename("opening", &format!("name_{i}")))
        .collect();
    ops.push(Operation::ClipMove {
        sequence_id: "main".into(),
        clip_id: "voice".into(),
        track_id: "voice".into(),
        start: 480,
    });
    let mut draft = tx("big", 0, ops);
    draft.branch_id = "alt".into();
    w.branch_commit("alt", &draft, "agent").unwrap();
    // An explicit read in a different commit disables inference in a
    // combined replay. Compaction must retain both kinds of dependency.
    let mut extra = tx(
        "grade",
        1,
        vec![
            grade("ending"),
            Operation::ClipRequire {
                sequence_id: "main".into(),
                clip_id: "opening".into(),
            },
        ],
    );
    extra.branch_id = "alt".into();
    w.branch_commit("alt", &extra, "agent").unwrap();
    let stage = w
        .branch_stage_merge(
            "alt",
            "main",
            BranchMergeMode::Squash,
            "merge",
            "human",
            "sync",
        )
        .unwrap();
    assert!(stage.operation_count < 20);
    w.direct_commit(
        &tx(
            "reference",
            0,
            vec![Operation::ClipMove {
                sequence_id: "main".into(),
                clip_id: "take".into(),
                track_id: "take".into(),
                start: 240,
            }],
        ),
        "human",
    )
    .unwrap();
    assert_eq!(
        w.review_proposal("merge").unwrap().conflict.as_deref(),
        Some("REVISION_CONFLICT")
    );
}

fn measured_voice() -> Vec<Operation> {
    vec![
        Operation::ClipMove {
            sequence_id: "main".into(),
            clip_id: "voice".into(),
            track_id: "voice".into(),
            start: 480,
        },
        Operation::ClipRequire {
            sequence_id: "main".into(),
            clip_id: "take".into(),
        },
    ]
}

#[test]
fn recovery_input_checks_follow_each_contiguous_cherry_pick() {
    for stale in [true, false] {
        let tmp = TempDir::new().unwrap();
        let w = WorkspaceStore::open(tmp.path().join("history"), Some(&audio_project())).unwrap();
        w.branch_create("alt", "main", "agent", None).unwrap();
        let movement = |start| Operation::ClipMove {
            sequence_id: "main".into(),
            clip_id: "take".into(),
            track_id: "take".into(),
            start,
        };
        let mut cuts = vec![
            measured_voice(),
            vec![movement(if stale { 0 } else { 120 })],
            vec![grade("ending")],
        ];
        if stale {
            cuts.insert(0, vec![movement(120)]);
        }
        for (i, ops) in cuts.into_iter().enumerate() {
            let mut pick = tx(&format!("change_{i}"), i as i64, ops);
            pick.branch_id = "alt".into();
            w.branch_commit("alt", &pick, "human").unwrap();
        }
        let picks = if stale { vec![2, 4] } else { vec![1, 3] };
        let stage = w.branch_stage_merge(
            "alt",
            "main",
            BranchMergeMode::CherryPick(picks),
            "pick",
            "human",
            "sync",
        );
        if stale {
            assert_eq!(stage.unwrap_err().code, ErrorCode::RevisionConflict);
        } else {
            stage.unwrap();
            accept(&w, "pick");
            let main = w.shared_head("main").unwrap();
            assert_eq!(main.sequences["main"].clips["voice"].start, 480);
            assert_eq!(main.sequences["main"].clips["take"].start, 0);
        }
    }
}

#[test]
fn recovery_input_checks_cover_redo_and_undoing_a_reversal() {
    for (redo, subject) in [
        (true, "take"),
        (false, "take"),
        (true, "other"),
        (false, "other"),
    ] {
        let tmp = TempDir::new().unwrap();
        let w = WorkspaceStore::open(tmp.path().join("history"), Some(&audio_project())).unwrap();
        w.register_pairing(
            "agent_id",
            &json!({"actor":"agent","desktopClient":"client",
            "access":{"mode":"autonomous"},"revoked":false,"expiresAt":"2099-01-01T00:00:00Z"}),
            None,
        )
        .unwrap();
        let agent = |edit| w.commit_desktop_edit(&edit, "agent", "agent_id").unwrap();
        let sync = tx("sync", 0, measured_voice());
        if redo {
            w.direct_commit(&sync, "human").unwrap();
            w.step_history(false, 1, "human").unwrap();
        } else {
            agent(sync);
            apply_recovery(&w, "main", "latest", None);
        }
        let trim: Operation = serde_json::from_value(json!({"op":"clip.trim","sequenceId":"main",
            "clipId":subject,"edge":"tail","mode":"place","to":43000}))
        .unwrap();
        agent(tx("new_trim", 2, vec![trim]));
        let result = w.step_history(redo, 3, "human");
        if subject == "take" {
            let err = result.unwrap_err();
            assert_eq!(err.code, ErrorCode::RevertConflict);
            assert!(err.message.contains("new_trim"), "{err:?}");
            assert_eq!(w.shared_head("main").unwrap().revision, 3);
        } else {
            result.unwrap();
            let head = w.shared_head("main").unwrap();
            assert_eq!(head.sequences["main"].clips["other"].length, 43000);
            assert_eq!(head.sequences["main"].clips["voice"].start, 480);
        }
    }
}

#[test]
fn recovery_merge_keeps_a_small_move_in_a_thousand_clip_audio_cut() {
    let mut project = audio_project();
    let seq = project.sequences.get_mut("main").unwrap();
    for n in 1..=997 {
        let mut take = seq.clips["take"].clone();
        take.start = n * 48_000;
        seq.clips.insert(format!("take_{n}"), take);
    }
    let tmp = TempDir::new().unwrap();
    let w = WorkspaceStore::open(tmp.path().join("history"), Some(&project)).unwrap();
    w.branch_create("alt", "main", "agent", None).unwrap();
    let mut sync = tx("sync", 0, vec![measured_voice().remove(0)]);
    sync.branch_id = "alt".into();
    w.branch_commit("alt", &sync, "agent").unwrap();
    let merged = w
        .branch_stage_merge(
            "alt",
            "main",
            BranchMergeMode::Squash,
            "merge",
            "human",
            "sync",
        )
        .unwrap();
    assert_eq!(merged.operation_count, 1);
    let trim: Operation = serde_json::from_value(json!({"op":"clip.trim","sequenceId":"main",
        "clipId":"take_997","edge":"tail","mode":"place","to":998*48_000-1}))
    .unwrap();
    w.direct_commit(&tx("trim", 0, vec![trim]), "human")
        .unwrap();
    assert_eq!(
        w.review_proposal("merge").unwrap().conflict.as_deref(),
        Some("REVISION_CONFLICT")
    );
}

#[test]
fn recovery_infers_audio_reads_when_the_source_predates_the_moved_clip() {
    for path in ["direct", "squash", "reverse"] {
        let mut project = audio_project();
        let voice = project
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .remove("voice")
            .unwrap();
        let insert = Operation::ClipInsert {
            sequence_id: "main".into(),
            clip_id: "voice".into(),
            clip: voice,
            mode: EditMode::Place,
        };
        let tmp = TempDir::new().unwrap();
        let w = WorkspaceStore::open(tmp.path().join("history"), Some(&project)).unwrap();
        let mut sync = tx("sync", 2, vec![measured_voice().remove(0)]);
        let stage = |id, run, edit| {
            w.stage_proposal(id, "agent", run, &edit).unwrap();
            accept(&w, id);
        };
        if path == "reverse" {
            stage("insert", "task", tx("add", 0, vec![insert]));
            sync.base_revision = 1;
            stage("sync", "task", sync);
            apply_recovery(&w, "main", "run", Some(2));
            assert!(!w.shared_head("main").unwrap().sequences["main"]
                .clips
                .contains_key("voice"));
            w.register_pairing(
                "agent_id",
                &json!({"actor":"agent","desktopClient":"client",
                "access":{"mode":"autonomous"},"revoked":false,"expiresAt":"2099-01-01T00:00:00Z"}),
                None,
            )
            .unwrap();
            let trim = serde_json::from_value(
                json!({"op":"clip.trim","sequenceId":"main","clipId":"take",
                "edge":"tail","mode":"place","to":42000}),
            )
            .unwrap();
            w.commit_desktop_edit(&tx("trim", 3, vec![trim]), "agent", "agent_id")
                .unwrap();
            assert_eq!(
                w.step_history(false, 4, "human").unwrap_err().code,
                ErrorCode::RevertConflict
            );
            continue;
        }
        let gain = serde_json::from_value(json!({"op":"effect.put","sequenceId":"main","clipId":"take",
            "effectId":"gain","index":0,"effect":{"type":"audio.gain","version":"1.0.0","enabled":true,
            "params":{"db":-3.0}}})).unwrap();
        stage("gain", "level", tx("level", 0, vec![gain]));
        w.direct_commit(&tx("add", 1, vec![insert]), "human")
            .unwrap();
        if path == "squash" {
            w.branch_create("alt", "main", "agent", None).unwrap();
            sync.branch_id = "alt".into();
            w.branch_commit("alt", &sync, "agent").unwrap();
            w.branch_stage_merge(
                "alt",
                "main",
                BranchMergeMode::Squash,
                "merge",
                "human",
                "align",
            )
            .unwrap();
            accept(&w, "merge");
        } else {
            stage("sync", "align", sync);
        }
        let rev = w.shared_head("main").unwrap().revision;
        let preview = w.review_recovery("main", rev, "revision", Some(1), None, "human");
        assert_eq!(
            preview.unwrap_err().code,
            ErrorCode::RevertConflict,
            "{path}"
        );
    }
}

#[test]
fn disconnect_on_another_connection_blocks_an_already_prepared_write() {
    let tmp = TempDir::new().unwrap();
    let db = tmp.path().join("shared");
    let mut worker = WorkspaceStore::open(&db, Some(&project())).unwrap();
    let editor = WorkspaceStore::open(&db, None).unwrap();
    worker.set_pairing("paired", true).unwrap();
    let start = Utc::now();
    let result = worker.paired_write(
        "paired".into(),
        start + chrono::Duration::minutes(1),
        |store| {
            store.require_pairing("paired")?;
            assert!(editor.revoke_pairing("paired")?);
            store.branch_create("late", "main", "agent", None)
        },
    );
    assert_eq!(result.unwrap_err().code, ErrorCode::PermissionDenied);
    assert!(editor
        .branches()
        .unwrap()
        .iter()
        .all(|b| b.branch_id != "late"));
    editor.set_pairing("new", true).unwrap();
    let expired = worker.paired_write("new".into(), start, |store| {
        store.branch_create("expired", "main", "agent", None)
    });
    assert_eq!(expired.unwrap_err().code, ErrorCode::PermissionDenied);
    worker
        .paired_write(
            "new".into(),
            start + chrono::Duration::minutes(1),
            |store| store.branch_create("active", "main", "agent", None),
        )
        .unwrap();
    for branch in ["main", "active"] {
        // Both Original and a pre-existing draft must reject a prepared save
        // if the editor disconnects the agent after the first permission check.
        let mut edit = tx("queued", 0, vec![drag("ending", 120)]);
        edit.branch_id = branch.into();
        let before = worker.snapshot(None, branch).unwrap();
        editor.set_pairing("late_save", true).unwrap();
        let denied = worker.paired_write(
            "late_save".into(),
            start + chrono::Duration::minutes(1),
            |store| {
                store.require_pairing("late_save")?;
                assert!(editor.revoke_pairing("late_save")?);
                store.commit_with_guards(&edit, "agent", Some("late_save"), &EditGuards::default())
            },
        );
        assert_eq!(denied.unwrap_err().code, ErrorCode::PermissionDenied);
        assert_eq!(editor.snapshot(None, branch).unwrap(), before);
    }
    // Neither a failed nor a successful request may bind the next writer.
    editor.revoke_pairing("new").unwrap();
    worker
        .direct_commit(&tx("drag", 0, vec![drag("opening", 6)]), "human")
        .unwrap();
}

#[test]
fn collaboration_crash_during_a_rebased_batch_or_selective_recovery() {
    // The agent planned two changes at r0. A human saved a drag at r1
    // before the reply. Replaying a lost reply must never write r3.
    let save = |store: &mut WorkspaceStore| {
        let request = tx(
            "balance",
            0,
            vec![
                Operation::TrackMix {
                    sequence_id: "main".into(),
                    track_id: "take".into(),
                    gain_db: -3.,
                    pan: 0.,
                },
                drag("ending", 120),
            ],
        );
        let guards = EditGuards {
            run_id: Some("live_task".into()),
            checkpoint_revision: Some(0),
            ..Default::default()
        };
        store
            .paired_write(
                "agent_id".into(),
                Utc::now() + chrono::Duration::minutes(1),
                |s| s.commit_with_guards(&request, "agent", Some("agent_id"), &guards),
            )
            .unwrap()
    };
    let recover = |store: &WorkspaceStore, token: &str| {
        store.review_recovery("main", 2, "run", Some(2), Some(token), "human")
    };
    if let Some(path) = std::env::var_os("OVP_COLLAB_TEST_DIR") {
        let dir = std::path::PathBuf::from(path);
        let mut w = WorkspaceStore::open(dir.join("journal"), None).unwrap();
        let token = std::env::var("OVP_COLLAB_TEST_TOKEN").unwrap();
        if token.is_empty() {
            save(&mut w);
        } else {
            recover(&w, &token).unwrap();
        }
        w.materialize_portable_snapshot(dir.join("project.json"))
            .unwrap();
        panic!("Crash point was not reached");
    }

    for recovery in [false, true] {
        for point in [
            "before_commit",
            "after_commit",
            "before_flush",
            "after_flush",
            "after_rename",
        ] {
            let tmp = TempDir::new().unwrap();
            let db = tmp.path().join("journal");
            let portable = tmp.path().join("project.json");
            let mut w = WorkspaceStore::open(&db, Some(&audio_project())).unwrap();
            w.register_pairing(
                "agent_id",
                &json!({"actor":"agent","desktopClient":"client",
                "access":{"mode":"autonomous"},"revoked":false,"expiresAt":"2099-01-01T00:00:00Z"}),
                None,
            )
            .unwrap();
            w.direct_commit(&tx("drag", 0, vec![drag("opening", 6)]), "human")
                .unwrap();
            let human = w.snapshot(None, "main").unwrap();
            let expected = |revision| {
                let mut p = human.clone();
                p.revision = revision;
                if revision == 2 {
                    let seq = p.sequences.get_mut("main").unwrap();
                    seq.clips.get_mut("ending").unwrap().start = 120;
                    seq.tracks
                        .get_mut("take")
                        .unwrap()
                        .mix
                        .as_mut()
                        .unwrap()
                        .gain_db = -3.;
                }
                p
            };
            let token = if recovery {
                save(&mut w);
                w.review_recovery("main", 2, "run", Some(2), None, "human")
                    .unwrap()["confirmation"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            } else {
                String::new()
            };
            let previous = if recovery { 2 } else { 1 };
            w.materialize_portable_snapshot(&portable).unwrap();
            drop(w);
            let status=std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact","rebase::tests::collaboration_crash_during_a_rebased_batch_or_selective_recovery"])
                .env("OVP_COLLAB_TEST_DIR",tmp.path()).env("OVP_COLLAB_TEST_TOKEN",&token)
                .env("OVP_STORE_TEST_CRASH",point).status().unwrap();
            assert_eq!(status.code(), Some(75), "{point} recovery={recovery}");
            let mut w = WorkspaceStore::open(&db, None).unwrap();
            let durable = previous + i64::from(point != "before_commit");
            assert_eq!(
                w.snapshot(None, "main").unwrap(),
                expected(durable),
                "{point}"
            );
            let saved =
                || parse_dto::<Project>(&std::fs::read_to_string(&portable).unwrap()).unwrap();
            assert_eq!(
                saved(),
                expected(if point == "after_rename" {
                    durable
                } else {
                    previous
                }),
                "{point}"
            );
            if recovery {
                if durable == 2 {
                    recover(&w, &token).unwrap();
                }
                assert_eq!(
                    recover(&w, &token).unwrap_err().code,
                    ErrorCode::StaleReview
                );
            } else {
                let receipt = save(&mut w);
                assert_eq!(save(&mut w), receipt);
                assert_eq!(receipt.rebased_from, Some(0));
                assert_eq!(receipt.run_id.as_deref(), Some("live_task"));
                let checkpoint = w
                    .review_recovery("main", 2, "checkpoint", Some(2), None, "human")
                    .unwrap();
                assert_eq!(checkpoint["title"], "Restore r0");
            }
            let mut final_project = expected(previous + 1);
            assert_eq!(w.snapshot(None, "main").unwrap(), final_project);
            if point == "after_rename" {
                // Reopen and edit immediately. Rewriting the file first would
                // hide a journal stamp lost between rename and SQLite COMMIT.
                w.ensure_portable_current(&portable).unwrap();
                w.direct_commit(
                    &tx(
                        "next",
                        final_project.revision,
                        vec![rename("ending", "Final shot")],
                    ),
                    "human",
                )
                .unwrap();
                final_project.revision += 1;
                final_project
                    .sequences
                    .get_mut("main")
                    .unwrap()
                    .clips
                    .get_mut("ending")
                    .unwrap()
                    .name = "Final shot".into();
                w.ensure_portable_current(&portable).unwrap();
            }
            w.materialize_portable_snapshot(&portable).unwrap();
            assert_eq!(saved(), final_project);
        }
    }
}
