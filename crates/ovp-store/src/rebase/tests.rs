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

#[test]
fn measured_audio_edits_depend_on_the_reference_even_after_review() {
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
