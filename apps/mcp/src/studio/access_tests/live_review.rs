use super::*;
fn two() -> (Studio, Value) {
    let s = Studio::new(AccessMode::Autonomous);
    let media = s.import("main");
    let id = media["assets"][0]["assetId"].clone();
    let mut insert = s.edit(&id, "main", 1);
    let mut other = insert["transaction"]["operations"][0].clone();
    other["clipId"] = json!("ending");
    other["clip"]["start"] = json!(48);
    insert["transaction"]["operations"]
        .as_array_mut()
        .unwrap()
        .push(other);
    assert_eq!(s.call("project_commit", insert)["revision"], 2);
    (s, id)
}
fn tx(id: &str, base: i64, op: Value) -> Value {
    json!({"transaction":{"projectId":"film","branchId":"main","apiVersion":ovp_format::V5_SCHEMA_VERSION,
            "baseRevision":base,"transactionId":id,"description":"x","operations":[op]}})
}
fn mv(clip: &str, start: i64) -> Value {
    json!({"op":"clip.move","sequenceId":"main","clipId":clip,"trackId":"v1","start":start})
}
fn fx(clip: &str) -> Value {
    json!({"op":"effect.put","sequenceId":"main","clipId":clip,"effectId":"fx","index":0,
            "effect":{"type":"color.exposure","version":"1.0.0","enabled":true,"params":{"stops":0.75}}})
}
fn import(s: &Studio, name: &str, branch: &str) -> Value {
    let src = s.source.with_file_name(name);
    let mut b = fs::read(&s.source).unwrap();
    // distinct bytes: append an empty 'free' atom
    b.extend_from_slice(&[0, 0, 0, 8, b'f', b'r', b'e', b'e']);
    fs::write(&src, b).unwrap();
    let q = s.call(
        "media_import",
        json!({"projectId":"film","branchId":branch,"files":[src]}),
    );
    if q["requestId"].is_null() {
        return q;
    }
    for _ in 0..50 {
        let r = s.call("media_import_status", json!({"requestId":q["requestId"]}));
        if r["status"] != "importing" {
            return r;
        }
    }
    q
}
fn ctl(s: &Studio, a: Value) -> Value {
    let h = s.host.session.local_reviewer();
    s.host
        .session
        .collaboration_request(&h, "main", &a)
        .unwrap()
}

fn human(s: &Studio, request: Value) -> ovp_format::Receipt {
    let session = &s.host.session;
    session
        .commit_tx(
            &session.local_reviewer(),
            &transaction::parse(&request).unwrap(),
        )
        .unwrap()
}
fn begin(s: &Studio) {
    ctl(
        s,
        json!({"command":"begin","gestureId":"g","clipIds":["shot"]}),
    );
}

#[test]
fn import_during_drag_is_an_agent_write_on_both_cuts() {
    let (s, _) = two();
    let session = &s.host.session;
    let h = session.local_reviewer();
    begin(&s);
    let a = s.call(
        "activity_update",
        json!({"projectId":"film","branchId":"main","task":"Import"}),
    );
    let r = import(&s, "two.mov", "main");
    assert_eq!(r["revision"], 3, "{r}");
    let row = session
        .history_list(&h, "main", None, 1)
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(row.actor, s.agent.actor());
    assert_eq!(row.run_id.as_deref(), a["runId"].as_str());
    assert_eq!(
        human(&s, tx("drop", 2, mv("shot", 2))).rebased_from,
        Some(2)
    );
    assert_eq!(
        s.call(
            "branch_create",
            json!({"projectId":"film","branchId":"alt","fromBranchId":"main"})
        )["branchId"],
        "alt"
    );
    session
        .collaboration_request(
            &h,
            "alt",
            &json!({"command":"begin","gestureId":"g2","clipIds":["shot"]}),
        )
        .unwrap();
    let r = import(&s, "three.mov", "alt");
    assert_eq!(r["added"], 1, "{r}");
    assert_eq!(session.preview_head(&h, "main").unwrap().assets.len(), 2);
}
#[test]
fn import_obeys_controls_and_cannot_smuggle_a_clip_edit() {
    let (s, _) = two();
    let session = &s.host.session;
    let a = s.call(
        "activity_update",
        json!({"projectId":"film","branchId":"main"}),
    );
    let grant = session
        .paired_client(&s.pairing, Some(&s.agent.binding))
        .unwrap();
    let activity = session.import_activity(&grant, "main").unwrap();
    let t = transaction::parse(&tx("bad", 2, mv("shot", 3))).unwrap();
    assert_eq!(
        session
            .commit_approved_import(&grant, &t, &activity)
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied
    );
    for command in ["pause", "cancel"] {
        ctl(
            &s,
            json!({"command":command,"actor":a["actor"],"runId":a["runId"]}),
        );
        assert_eq!(import(&s, "two.mov", "main")["code"], "PERMISSION_DENIED");
        assert_eq!(session.preview_head(&grant, "main").unwrap().revision, 2);
    }
}
#[test]
fn queued_import_does_not_outlive_its_cancelled_task() {
    let s = Studio::new(AccessMode::Supervised);
    let a = s.call(
        "activity_update",
        json!({"projectId":"film","branchId":"main","task":"Import"}),
    );
    let q = s.call(
        "media_import",
        json!({"projectId":"film","files":[s.source]}),
    );
    for command in ["cancel", "resume"] {
        ctl(
            &s,
            json!({"command":command,"actor":a["actor"],"runId":a["runId"]}),
        );
    }
    assert!(s
        .project
        .decide(q["requestId"].as_str().unwrap(), true, 0)
        .is_err());
    let status = s.call("media_import_status", json!({"requestId":q["requestId"]}));
    assert_eq!(status["status"], "failed", "{status}");
    let session = &s.host.session;
    assert!(session
        .preview_head(&session.local_reviewer(), "main")
        .unwrap()
        .assets
        .is_empty());
}
#[test]
fn dialogue_mix_can_cross_independent_picture_edits_in_either_order() {
    let (s, _) = two();
    let mut sound = s.clip.clone();
    sound["trackId"] = json!("a1");
    sound["length"] = json!(48000);
    sound["sourceIn"] = json!({"n":0,"d":1});
    sound["source"] = json!({"kind":"placeholder","mediaKind":"audio","brief":"Dialogue"});
    let mut setup = tx(
        "track",
        2,
        json!({
            "op":"track.add","sequenceId":"main","trackId":"a1","index":1,
            "track":{"name":"A1","kind":"audio","locked":false,"enabled":true,"mix":{"gainDb":0.0,"pan":0.0}}
        }),
    );
    setup["transaction"]["operations"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "op":"clip.insert","sequenceId":"main","clipId":"voice","mode":"place","clip":sound
        }));
    human(&s, setup);
    let mix = |gain: f64| json!({"op":"track.mix","sequenceId":"main","trackId":"a1","gainDb":gain,"pan":0.0});
    begin(&s);
    let start = ctl(&s, json!({"command":"status"}));
    let r = s.call("project_commit", tx("mix", 3, mix(-3.)));
    assert_eq!(r["revision"], 4, "{r}");
    let status = ctl(
        &s,
        json!({"command":"status","sinceEvent":start["eventCursor"]}),
    );
    assert_eq!(
        status["events"][2]["inputs"],
        json!([{"sequenceId":"main","trackId":"a1","aspect":"mix"}])
    );
    let trim = |id: &str, to: i64| json!({"op":"clip.trim","sequenceId":"main","clipId":id,"edge":"tail","mode":"place","to":to});
    assert_eq!(human(&s, tx("h", 3, trim("shot", 6))).rebased_from, Some(3));
    let r = s.call("project_commit", tx("mix2", 4, mix(-5.)));
    assert_eq!(r["rebasedFrom"], 4, "{r}");
    assert_eq!(
        s.call("project_commit", tx("stale", 4, mix(0.)))["code"],
        "REVISION_CONFLICT"
    );
    ctl(
        &s,
        json!({"command":"begin","gestureId":"g","clipIds":["voice"]}),
    );
    assert_eq!(
        s.call("project_commit", tx("protected", 6, mix(-2.)))["code"],
        "REVISION_CONFLICT"
    );
    human(&s, tx("trim_voice", 6, trim("voice", 36000)));
    ctl(&s, json!({"command":"end","gestureId":"g"}));
    assert_eq!(
        s.call("project_commit", tx("remeasure", 6, mix(-2.)))["code"],
        "REVISION_CONFLICT"
    );
}
#[test]
fn commits_renew_the_run_but_not_the_reservation() {
    let (s, _) = two();
    let scope = json!({"projectId":"film","branchId":"main"});
    let a = s.call(
        "edit_reserve",
        json!({"projectId":"film","branchId":"main","ttlSeconds":1,"clipIds":["ending"]}),
    );
    let r = s.call("project_commit", tx("a", 2, fx("ending")));
    assert_eq!(r["runId"], a["runId"]);
    let current = s.call("collaboration_status", scope.clone());
    let p = &current["participants"][0];
    assert!(p["expiresInMs"].as_u64().unwrap() > 240_000);
    assert!(p["reservationExpiresInMs"].as_u64().unwrap() <= 1000);
    assert_eq!(
        s.call("project_commit", tx("b", 3, fx("shot")))["runId"],
        a["runId"]
    );
    assert_eq!(s.call("activity_update", scope)["runId"], a["runId"]);
}

#[test]
fn watch_recovers_on_return_to_original_without_leaking_status_while_paused() {
    let s = Studio::new(AccessMode::Autonomous);
    let mut watch =
        json!({"method":"studio/watch","params":{"uri":"ovp://studio/timeline/film/main"}});
    let read = |req: &Value| s.project.request(s.agent.clone(), req);
    let first = read(&watch);
    watch["params"]["instance"] = first["instance"].clone();
    s.host.set_automatic_access(false);
    assert_eq!(read(&watch), json!({"suspended":true}));
    s.host.set_automatic_access(true);
    assert_eq!(read(&watch), first);
}

#[test]
fn undo_targets_the_human_move_and_keeps_the_background_grade() {
    let (s, _) = two();
    let session = &s.host.session;
    let h = session.local_reviewer();
    human(&s, tx("move", 2, mv("shot", 3)));
    assert_eq!(
        s.call("project_commit", tx("grade", 3, fx("ending")))["revision"],
        4
    );
    assert_eq!(
        session.step_history(&h, "main", false, 3).unwrap_err().code,
        ErrorCode::RevisionConflict
    );
    session.step_history(&h, "main", false, 4).unwrap();
    let check = |start| {
        let p = session.preview_head(&h, "main").unwrap();
        let clips = &p.sequences["main"].clips;
        assert_eq!(clips["shot"].start, start);
        assert!(clips["ending"].effects.contains_key("fx"));
    };
    check(0);
    assert_eq!(
        session.step_history(&h, "main", false, 5).unwrap_err().code,
        ErrorCode::NoUndo
    );
    assert_eq!(
        s.call("project_commit", tx("move_other", 5, mv("ending", 70)))["revision"],
        6
    );
    session.step_history(&h, "main", true, 6).unwrap();
    check(3);
    let after = session.preview_head(&h, "main").unwrap();
    assert_eq!(after.sequences["main"].clips["ending"].start, 70);
    assert_eq!(
        s.call("project_commit", tx("dependent", 7, mv("shot", 8)))["revision"],
        8
    );
    assert_eq!(
        session.step_history(&h, "main", false, 8).unwrap_err().code,
        ErrorCode::RevertConflict
    );
    check(8);
}

#[test]
fn alternate_undo_recovers_agent_removal_after_the_human_move() {
    let (s, _) = two();
    assert_eq!(
        s.call(
            "branch_create",
            json!({"projectId":"film","branchId":"alt","fromBranchId":"main"})
        )["branchId"],
        "alt"
    );
    let alt = |id: &str, base, op| {
        let mut edit = tx(id, base, op);
        edit["transaction"]["branchId"] = json!("alt");
        edit
    };
    human(&s, alt("move", 2, mv("shot", 3)));
    let r = s.call(
        "project_commit",
        alt(
            "lift",
            3,
            json!({"op":"clip.remove","sequenceId":"main","clipId":"ending","mode":"lift"}),
        ),
    );
    assert_eq!(r["revision"], 4, "{r}");
    let session = &s.host.session;
    let h = session.local_reviewer();
    for (rev, redo, start, ending) in [
        (4, false, 0, false),
        (5, false, 0, true),
        (6, true, 0, false),
        (7, true, 3, false),
    ] {
        session.step_history(&h, "alt", redo, rev).unwrap();
        let p = session.preview_head(&h, "alt").unwrap();
        let clips = &p.sequences["main"].clips;
        assert_eq!(clips["shot"].start, start);
        assert_eq!(clips.contains_key("ending"), ending);
    }
    assert_eq!(session.preview_head(&h, "main").unwrap().revision, 2);
}

#[test]
fn undo_crosses_an_agent_track_add_and_names_a_real_blocker() {
    let (s, _) = two();
    let session = &s.host.session;
    let h = session.local_reviewer();
    human(&s, tx("move", 2, mv("shot", 3)));
    let track = |id: &str| json!({"op":"track.add","sequenceId":"main","trackId":id,"index":1,"track":{"name":id,"kind":"audio","locked":false,"enabled":true,"mix":{"gainDb":0.0,"pan":0.0}}});
    let task = s.call(
        "activity_update",
        json!({"projectId":"film","branchId":"main","task":"Prepare dialogue"}),
    );
    let r = s.call("project_commit", tx("dialogue", 3, track("a1")));
    assert_eq!(r["revision"], 4, "{r}");
    // Revert the run before touching Undo. Undoing that reversal must
    // restore the track without trapping the earlier move behind it.
    session
        .revert_run(&h, "main", task["runId"].as_str().unwrap(), 4, true, None)
        .unwrap();
    assert!(!session.preview_head(&h, "main").unwrap().sequences["main"]
        .tracks
        .contains_key("a1"));
    for (rev, redo, start) in [(5, false, 3), (6, false, 0), (7, true, 3)] {
        session.step_history(&h, "main", redo, rev).unwrap();
        let p = session.preview_head(&h, "main").unwrap();
        let seq = &p.sequences["main"];
        assert_eq!(seq.clips["shot"].start, start);
        assert!(seq.tracks.contains_key("a1"));
        assert_eq!(seq.track_order, ["v1", "a1"]);
    }
    assert_eq!(
        s.call("project_commit", tx("color_pass", 8, fx("shot")))["revision"],
        9
    );
    assert_eq!(
        s.call("project_commit", tx("unrelated", 9, track("a2")))["revision"],
        10
    );
    let err = session.step_history(&h, "main", false, 10).unwrap_err();
    assert_eq!(err.code, ErrorCode::RevertConflict);
    for key in ["color_pass", "r9", "effect.put", s.agent.actor().as_str()] {
        assert!(err.message.contains(key), "{}", err.message);
    }
    assert_eq!(session.preview_head(&h, "main").unwrap().revision, 10);
}

#[test]
fn import_approval_survives_task_changes_without_switching_runs() {
    for release in [false, true] {
        let s = Studio::new(AccessMode::Supervised);
        let scope = json!({"projectId":"film","branchId":"main"});
        let first = release.then(|| {
            s.call("activity_update", scope.clone())["runId"]
                .as_str()
                .unwrap()
                .to_owned()
        });
        let q = s.call(
            "media_import",
            json!({"projectId":"film","files":[s.source]}),
        );
        assert_eq!(q["status"], "awaitingApproval", "{q}");
        if let Some(id) = &first {
            s.call(
                "edit_release",
                json!({"projectId":"film","branchId":"main","runId":id}),
            );
        }
        let next = s.call("activity_update", scope);
        assert!(next["runId"].is_string());
        assert_ne!(first.as_deref(), next["runId"].as_str());
        s.project
            .decide(q["requestId"].as_str().unwrap(), true, 0)
            .unwrap();
        let status = s.call("media_import_status", json!({"requestId":q["requestId"]}));
        assert_eq!(status["added"], 1, "{status}");
        let session = &s.host.session;
        let row = session
            .history_list(&session.local_reviewer(), "main", None, 1)
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(row.actor, s.agent.actor());
        assert_eq!(row.run_id, first);
    }
}

#[test]
fn event_cursor_recovers_transient_work_conflicts_and_commits_once() {
    let (s, _) = two();
    let scope = json!({"projectId":"film","branchId":"main"});
    let first = s.call("collaboration_status", scope.clone());
    let read = |start: &Value| {
        s.call("timeline_changes",json!({
        "projectId":"film","branchId":"main","sinceRevision":start["revision"],"sinceEvent":start["eventCursor"]
    }))
    };
    let kinds = |v: &Value| {
        v["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["event"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    begin(&s);
    ctl(&s, json!({"command":"end","gestureId":"g"}));
    let between = read(&first);
    assert_eq!(between["changes"], json!([]));
    assert_eq!(kinds(&between), ["edit.started", "edit.cancelled"]);
    assert_eq!(between["events"][1]["clipIds"], json!(["shot"]));
    let task = s.call(
        "activity_update",
        json!({"projectId":"film","branchId":"main","task":"Review"}),
    );
    s.call("activity_update", scope.clone()); // A heartbeat alone is silent.
    begin(&s);
    let edit = tx("color", 2, fx("shot"));
    let protected = s.call("collaboration_status", scope.clone());
    for tool in ["conflict_inspect", "edit_replan"] {
        assert_eq!(s.call(tool, edit.clone())["safe"], false);
    }
    assert_eq!(read(&protected)["events"], json!([]));
    assert_eq!(
        s.call("project_commit", edit.clone())["code"],
        "REVISION_CONFLICT"
    );
    ctl(&s, json!({"command":"end","gestureId":"g"}));
    assert_eq!(s.call("project_commit", edit.clone())["revision"], 3);
    assert_eq!(s.call("project_commit", edit)["revision"], 3);
    let changes = read(&between);
    assert_eq!(
        kinds(&changes),
        [
            "edit.started",
            "agent.activity",
            "edit.started",
            "conflict.detected",
            "edit.cancelled",
            "edit.committed",
            "timeline.changed",
            "analysis.invalidated"
        ]
    );
    assert_eq!(changes["events"][5]["runId"], task["runId"]);
    assert_eq!(changes["events"][5]["transactionId"], "color");
    assert_eq!(
        changes["events"][6]["paths"],
        changes["changes"][0]["paths"]
    );
    assert_eq!(changes["events"][7]["revision"], 3);
    assert_eq!(changes["events"][7]["scope"], "inputs");
    assert_eq!(
        changes["events"][7]["inputs"],
        json!([{"sequenceId":"main","clipId":"shot","aspect":"effects"}])
    );
    assert_eq!(read(&changes)["events"], json!([]));
    begin(&s);
    human(&s, tx("drag", 3, mv("shot", 4)));
    ctl(&s, json!({"command":"end","gestureId":"g"}));
    let saved = read(&changes);
    assert_eq!(
        kinds(&saved),
        [
            "edit.started",
            "edit.committed",
            "timeline.changed",
            "analysis.invalidated"
        ]
    );
    assert_eq!(saved["events"][1]["gestureId"], "g");
    ctl(
        &s,
        json!({"command":"cancel","actor":task["actor"],"runId":task["runId"]}),
    );
    let current = read(&saved);
    assert_eq!(kinds(&current), ["edit.cancelled", "agent.activity"]);
    assert_eq!(current["events"][1]["action"], "cancel");
    let session = &s.host.session;
    let h = session.local_reviewer();
    let local = session
        .collaboration_request(
            &h,
            "main",
            &json!({"command":"status","sinceEvent":saved["eventCursor"]}),
        )
        .unwrap();
    assert_eq!(local["events"], current["events"]);
    session.step_history(&h, "main", false, 4).unwrap();
    let undone = read(&current);
    assert_eq!(
        kinds(&undone),
        ["edit.committed", "timeline.changed", "analysis.invalidated"]
    );
    assert_eq!(undone["revision"], 5);
}

#[test]
fn cut_scoped_cursors_report_gaps_without_replaying_other_cuts() {
    let (s, _) = two();
    let session = &s.host.session;
    let h = session.local_reviewer();
    let scope = json!({"projectId":"film","branchId":"main"});
    let first = s.call("collaboration_status", scope.clone());
    s.call(
        "branch_create",
        json!({"projectId":"film","branchId":"alt","fromBranchId":"main"}),
    );
    let alt = s.call(
        "activity_update",
        json!({"projectId":"film","branchId":"alt","task":"Private cut"}),
    );
    let wrong=s.call("timeline_changes",json!({"projectId":"film","branchId":"main","sinceRevision":2,"sinceEvent":alt["eventCursor"]}));
    assert_eq!(wrong["eventsResyncRequired"], true, "{wrong}");
    assert_eq!(wrong["events"], json!([]));
    assert_eq!(wrong["eventCursor"], first["eventCursor"]);
    for i in 0..130 {
        for cmd in ["begin", "end"] {
            session
                .collaboration_request(
                    &h,
                    "main",
                    &json!({"command":cmd,"gestureId":format!("g{i}"),"clipIds":["shot"]}),
                )
                .unwrap();
        }
    }
    let gap=s.call("timeline_changes",json!({"projectId":"film","branchId":"main","sinceRevision":2,"sinceEvent":first["eventCursor"]}));
    assert_eq!(gap["resyncRequired"], true);
    assert_eq!(gap["eventsResyncRequired"], true);
    assert_eq!(gap["events"], json!([]));
    let legacy = s.call(
        "timeline_changes",
        json!({"projectId":"film","branchId":"main","sinceRevision":2}),
    );
    assert_eq!(legacy["resyncRequired"], false);
    assert_eq!(legacy["changes"], json!([]));
    assert!(legacy.get("events").is_none());
    let start = s.call("collaboration_status", scope);
    begin(&s);
    let next = s.call(
        "collaboration_status",
        json!({"projectId":"film","branchId":"main","sinceEvent":start["eventCursor"]}),
    );
    assert_eq!(next["events"][0]["event"], "edit.started");
}

#[test]
fn saved_ripple_uses_the_drag_even_when_its_clip_falls_out_of_the_receipt() {
    let (s, asset) = two();
    let base = s.edit(&asset, "main", 2)["transaction"]["operations"][0].clone();
    let mut seed = tx("seed", 2, json!({}));
    seed["transaction"]["operations"] = Value::Array(
        (0..200)
            .map(|i| {
                let mut op = base.clone();
                op["clipId"] = json!(format!("c{i:03}"));
                op["clip"]["start"] = json!(100 + i * 10);
                op
            })
            .collect(),
    );
    human(&s, seed);
    let watching = s.call(
        "edit_reserve",
        json!({"projectId":"film","branchId":"main","clipIds":["c199"]}),
    );
    assert_eq!(watching["participants"][0]["reserved"], true);
    let cursor = watching["eventCursor"].clone();
    begin(&s);
    ctl(
        &s,
        json!({"command":"begin","gestureId":"other","clipIds":["c000"]}),
    );
    let rc = human(
        &s,
        tx(
            "trim",
            3,
            json!({"op":"clip.trim","sequenceId":"main",
        "clipId":"shot","edge":"tail","mode":"ripple","delta":-1}),
        ),
    );
    assert!(rc.path_count.unwrap() > rc.paths.len());
    for g in ["g", "other"] {
        ctl(&s, json!({"command":"end","gestureId":g}));
    }
    let changes = s.call(
        "timeline_changes",
        json!({"projectId":"film","branchId":"main",
        "sinceRevision":3,"sinceEvent":cursor}),
    );
    let events = changes["events"].as_array().unwrap();
    assert_eq!(events[2]["event"], "edit.committed");
    assert_eq!(events[2]["gestureId"], "g");
    assert_eq!(events[4]["event"], "analysis.invalidated");
    assert_eq!(events[4]["scope"], "cut");
    assert_eq!(events[4]["reason"], "truncated");
    assert!(events[4]["inputs"].is_null());
    assert!(rc.paths.iter().all(|p| !p.contains("c199")));
    assert_eq!(events[5]["action"], "targetsChanged");
    assert_eq!(events[5]["runId"], watching["runId"]);
    assert_eq!(events[5]["reserved"], false);
    assert_eq!(events[6]["event"], "edit.cancelled");
    assert_eq!(events[6]["gestureId"], "other");
    assert_eq!(events.len(), 7);
}

#[test]
fn drag_matches_its_transaction_even_with_another_edit_on_the_same_clip() {
    let (s, _) = two();
    let before = ctl(&s, json!({"command":"status"}));
    ctl(
        &s,
        json!({"command":"begin","gestureId":"left","transactionId":"drop","clipIds":["shot"]}),
    );
    human(
        &s,
        tx(
            "label",
            2,
            json!({"op":"clip.rename","sequenceId":"main","clipId":"shot","name":"Intro"}),
        ),
    );
    human(&s, tx("nudge", 3, mv("shot", 2)));
    human(&s, tx("drop", 4, mv("shot", 4)));
    ctl(&s, json!({"command":"end","gestureId":"left"}));
    let status = ctl(
        &s,
        json!({"command":"status","sinceEvent":before["eventCursor"]}),
    );
    let events = status["events"].as_array().unwrap();
    let commits: Vec<_> = events
        .iter()
        .filter(|e| e["event"] == "edit.committed")
        .map(|e| (&e["transactionId"], &e["gestureId"]))
        .collect();
    assert_eq!(
        json!(commits),
        json!([["label", null], ["nudge", null], ["drop", "left"]])
    );
    assert!(!events.iter().any(|e| e["event"] == "edit.cancelled"));
    let invalidations: Vec<_> = events
        .iter()
        .filter(|e| e["event"] == "analysis.invalidated")
        .map(|e| &e["revision"])
        .collect();
    assert_eq!(json!(invalidations), json!([4, 5]));
}

#[test]
fn preview_positions_follow_the_active_task_and_revision_without_saving() {
    let (s, _) = two();
    let scope = json!({"projectId":"film","branchId":"main"});
    let update = json!({"projectId":"film","branchId":"main","task":"Shorten the opening",
        "clipIds":["shot"],"previewRevision":2,"startFrame":0,"endFrame":8,
        "preview":[{"clipId":"shot","trackId":"v1","startFrame":1,"endFrame":6}]});
    let active = s.call("activity_update", update.clone());
    assert_eq!(active["revision"], 2, "{active}");
    let who = &active["participants"][0];
    assert_eq!(who["preview"], update["preview"]);
    assert!(who.get("pairingId").is_none());
    let status = || ctl(&s, json!({"command":"status"}));
    assert_eq!(status()["participants"][0]["pairingId"], s.pairing);
    for (field, value) in [
        ("clipId", json!("ending")),
        ("trackId", json!("bad")),
        ("endFrame", json!(1)),
    ] {
        let mut invalid = update.clone();
        invalid["preview"][0][field] = value;
        assert_eq!(s.call("activity_update", invalid)["code"], "INVALID_INPUT");
    }
    let mut heartbeat = scope.clone();
    heartbeat["runId"] = active["runId"].clone();
    heartbeat["progress"] = json!(0.5);
    assert_eq!(
        s.call("activity_update", heartbeat.clone())["participants"][0]["preview"],
        update["preview"]
    );
    heartbeat["preview"] = json!([]);
    assert_eq!(
        s.call("activity_update", heartbeat)["participants"][0]["preview"],
        json!([])
    );
    s.call("activity_update", update.clone());
    let control = |cmd: &str| {
        ctl(
            &s,
            json!({"command":cmd,"actor":active["actor"],"runId":active["runId"]}),
        )
    };
    assert_eq!(control("pause")["participants"][0]["preview"], json!([]));
    assert_eq!(control("resume")["participants"][0]["preview"], json!([]));
    s.call("activity_update", update.clone());
    assert_eq!(status()["participants"][0]["previewRevision"], 2);
    human(&s, tx("moved", 2, mv("ending", 60)));
    assert_eq!(status()["participants"][0]["preview"], json!([]));
    assert_eq!(
        s.call("activity_update", update)["code"],
        "REVISION_CONFLICT"
    );
    let replay = s.call("timeline_changes",json!({"projectId":"film","branchId":"main","sinceRevision":2,"sinceEvent":active["eventCursor"]}));
    assert_eq!(replay["changes"].as_array().unwrap().len(), 1);
    assert!(!replay.to_string().contains(&s.pairing));
    s.host.session.unpair_id(&s.pairing).unwrap();
    assert_eq!(status()["participants"], json!([]));
}

#[test]
fn watching_a_draft_keeps_the_owner_live_without_reopening_original() {
    let (s, _) = two();
    for cut in ["rough", "other"] {
        let create = s.call(
            "branch_create",
            json!({"projectId":"film","branchId":cut,"fromBranchId":"main"}),
        );
        assert_eq!(create["branchId"], cut);
    }
    let scope = json!({"projectId":"film","branchId":"rough"});
    let start = s.call("activity_update", scope.clone());
    let mut watch =
        json!({"method":"studio/watch","params":{"uri":"ovp://studio/timeline/film/rough"}});
    let read = |args: &Value| s.project.request(s.agent.clone(), args);
    let first = read(&watch);
    watch["params"]["instance"] = first["instance"].clone();
    s.host.set_original_access(false, Some("rough"));
    assert_eq!(read(&watch), first);
    let mut progress = scope.clone();
    progress["runId"] = start["runId"].clone();
    progress["progress"] = json!(0.5);
    let update = s.call("activity_update", progress);
    assert_eq!(update["participants"][0]["progress"], 0.5, "{update}");
    let schema = s.call("schema_get", json!({"name":"clip.trim"}));
    assert_eq!(schema["name"], "clip.trim", "{schema}");
    assert!(schema["schema"].is_object());
    let head = s.call("project_inspect", json!({"branchId":"rough"}));
    assert_eq!(head["access"]["canCommitOriginal"], false);
    assert_eq!(head["revision"], 2);
    let mut edit = tx("draft_move", 2, mv("shot", 4));
    edit["transaction"]["branchId"] = json!("rough");
    assert_eq!(s.call("edit_replan", edit.clone())["safe"], true);
    edit["runId"] = start["runId"].clone();
    assert_eq!(s.call("project_commit", edit)["revision"], 3);
    assert_eq!(read(&watch)["status"]["revision"], 3);
    let preview = s.call(
        "run_revert_preview",
        json!({"projectId":"film","branchId":"rough",
        "expectedRevision":3,"selection":"revision","revision":3,"runId":start["runId"]}),
    );
    assert_eq!(preview["status"], "valid", "{preview}");
    assert_eq!(
        s.call(
            "run_revert_preview",
            json!({"projectId":"film","branchId":"main",
        "expectedRevision":2,"runId":start["runId"]})
        )["code"],
        "CUT_MISMATCH"
    );
    for args in [
        json!({}),
        json!({"branchId":"main"}),
        json!({"branchId":"other"}),
    ] {
        assert_eq!(s.call("project_inspect", args)["code"], "CUT_MISMATCH");
    }
    let mut bypass = tx("original", 2, mv("shot", 4));
    bypass["branchId"] = json!("rough");
    assert_eq!(s.call("project_commit", bypass)["code"], "CUT_MISMATCH");
    assert_eq!(
        s.call(
            "preview_compare",
            json!({"branchId":"rough","targetBranchId":"main"})
        )["code"],
        "CUT_MISMATCH"
    );
    let session = &s.host.session;
    let human = session.local_reviewer();
    session
        .collaboration_request(
            &human,
            "rough",
            &json!({"command":"pause","actor":start["actor"],"runId":start["runId"]}),
        )
        .unwrap();
    assert_eq!(
        s.call("activity_update", scope)["code"],
        "PERMISSION_DENIED"
    );
    s.host.set_original_access(false, Some("other"));
    assert_eq!(read(&watch), json!({"suspended":true}));
    assert_eq!(
        s.call("project_inspect", json!({"branchId":"rough"}))["code"],
        "CUT_MISMATCH"
    );
    s.host.set_automatic_access(true);
    let original = s.call("project_inspect", json!({}));
    assert_eq!(original["revision"], 2);
    assert_eq!(original["access"]["canCommitOriginal"], true);
}

#[test]
fn coordination_recovers_the_saved_trim_after_a_lost_reply() {
    let (s, _) = two();
    let task = s.call(
        "activity_update",
        json!({"projectId":"film","branchId":"main"}),
    );
    let mut trim = tx(
        "trim_once",
        2,
        json!({"op":"clip.trim","sequenceId":"main",
        "clipId":"shot","edge":"tail","mode":"place","delta":-2}),
    );
    trim["runId"] = task["runId"].clone();
    let saved = s.call("project_commit", trim.clone());
    assert_eq!(saved["revision"], 3, "{saved}");
    let check = |tool: &str, head: i64| {
        let result = s.call(tool, trim.clone());
        assert_eq!(result["action"], "alreadyCommitted", "{result}");
        assert_eq!(result["safe"], false);
        assert_eq!(result["committedRevision"], 3);
        assert_eq!(result["receipt"], saved);
        assert_eq!(result["timeline"]["revision"], head);
        assert!(result.get("transaction").is_none());
        assert!(result["next"].as_str().unwrap().contains("Do not rebuild"));
    };
    check("edit_replan", 3);
    // A result from an earlier task is still final after other edits land.
    s.call(
        "edit_release",
        json!({"projectId":"film","branchId":"main","runId":task["runId"]}),
    );
    human(&s, tx("later", 3, fx("ending")));
    for tool in ["edit_replan", "conflict_inspect"] {
        check(tool, 4);
        let mut changed = trim.clone();
        changed["transaction"]["operations"][0]["delta"] = json!(-1);
        assert_eq!(s.call(tool, changed)["code"], "ID_REUSE");
    }
    assert_eq!(s.call("project_commit", trim), saved);
    let session = &s.host.session;
    let p = session
        .preview_head(&session.local_reviewer(), "main")
        .unwrap();
    assert_eq!(p.revision, 4);
    assert_eq!(p.sequences["main"].clips["shot"].length, 6);
}

#[test]
fn coordination_ignores_clip_labels_but_not_edits_to_the_footage() {
    let (s, _) = two();
    let status = |cursor: &Value| {
        s.call(
            "collaboration_status",
            json!({
                "projectId":"film","branchId":"main","sinceEvent":cursor
            }),
        )
    };
    for (base, target) in [
        (2, json!({"clipIds":["shot"]})),
        (3, json!({"startFrame":0,"endFrame":8})),
    ] {
        let mut args = target;
        args["projectId"] = json!("film");
        args["branchId"] = json!("main");
        let task = s.call("edit_reserve", args);
        assert_eq!(task["participants"][0]["reserved"], true);
        human(
            &s,
            tx(
                &format!("rename_{base}"),
                base,
                json!({"op":"clip.rename",
            "sequenceId":"main","clipId":"shot","name":format!("Opening {base}")}),
            ),
        );
        let after = status(&task["eventCursor"]);
        let activity = &after["participants"][0];
        assert_eq!(activity["targetsChanged"], false, "{after}");
        assert_eq!(activity["reserved"], true);
        assert!(activity.get("minimumBaseRevision").is_none());
        assert_eq!(after["events"].as_array().unwrap().len(), 2);
        assert_eq!(after["events"][1]["event"], "timeline.changed");
    }
    let mut mixed = tx(
        "rename_and_move",
        4,
        json!({"op":"clip.rename",
        "sequenceId":"main","clipId":"shot","name":"New name"}),
    );
    mixed["transaction"]["operations"]
        .as_array_mut()
        .unwrap()
        .push(mv("shot", 10));
    human(&s, mixed);
    let after = ctl(&s, json!({"command":"status"}));
    assert_eq!(after["participants"][0]["targetsChanged"], true);
    assert_eq!(after["participants"][0]["reserved"], false);
}

#[test]
fn coordination_waits_for_live_work_and_replans_only_stale_inputs() {
    let (s, _) = two();
    let scope = json!({"projectId":"film","branchId":"main"});
    let task = s.call(
        "edit_reserve",
        json!({"projectId":"film","branchId":"main",
        "expectedRevision":2,"clipIds":["shot"],"previewRevision":2,
        "preview":[{"clipId":"shot","trackId":"v1","startFrame":1,"endFrame":7}]}),
    );
    assert_eq!(task["participants"][0]["reserved"], true, "{task}");
    let run = &task["runId"];
    let mut edit = tx("grade", 2, fx("shot"));
    edit["runId"] = run.clone();
    begin(&s);
    let blocked = s.call("edit_replan", edit.clone());
    assert_eq!(blocked["action"], "wait", "{blocked}");
    assert_eq!(
        blocked["blockers"],
        json!([{"kind":"gesture","actor":"human","gestureId":"g"}])
    );
    assert_eq!(blocked["participants"][0]["reserved"], false);
    assert_eq!(blocked["participants"][0]["preview"], json!([]));
    let late = json!({"projectId":"film","branchId":"main","runId":run,
        "previewRevision":2,"preview":task["participants"][0]["preview"]});
    assert_eq!(s.call("activity_update", late)["code"], "REVISION_CONFLICT");
    assert!(blocked.get("transaction").is_none());
    assert_eq!(
        blocked["timeline"]["eventCursor"],
        ctl(&s, json!({"command":"status"}))["eventCursor"]
    );
    let separate = tx("ending_grade", 2, fx("ending"));
    let ok = s.call("edit_replan", separate.clone());
    assert_eq!(ok["action"], "commit");
    assert_eq!(ok["transaction"], separate["transaction"]);
    assert_eq!(s.call("project_commit", separate)["revision"], 3);
    ctl(&s, json!({"command":"end","gestureId":"g"}));
    let ready = s.call("edit_replan", edit.clone());
    assert_eq!(ready["action"], "commit", "{ready}");
    assert_eq!(ready["transaction"]["baseRevision"], 2);
    let claim = |rev| {
        s.call(
            "edit_reserve",
            json!({"projectId":"film","branchId":"main",
        "runId":run,"expectedRevision":rev,"clipIds":["shot"]}),
        )
    };
    assert_eq!(claim(3)["participants"][0]["reserved"], true);
    human(&s, tx("move", 3, mv("shot", 10)));
    let stale = s.call("edit_replan", edit.clone());
    assert_eq!(stale["action"], "replan", "{stale}");
    assert_eq!(stale["targetsChanged"], true);
    assert_eq!(stale["participants"][0]["reserved"], false);
    assert_eq!(
        s.call("project_commit", edit.clone())["code"],
        "REVISION_CONFLICT"
    );
    assert_eq!(claim(3)["code"], "REVISION_CONFLICT");
    assert_eq!(
        s.call("activity_update", scope.clone())["participants"][0]["targetsChanged"],
        true
    );
    // The timing was measured on the moving shot, even though the write
    // itself only names the ending. A heartbeat or a re-reservation must not
    // turn that old measurement into fresh work.
    let mut measured = tx("matched_grade", 3, mv("ending", 49));
    measured["runId"] = run.clone();
    assert_eq!(s.call("edit_replan", measured.clone())["action"], "replan");
    assert_eq!(claim(4)["participants"][0]["targetsChanged"], false);
    assert_eq!(s.call("edit_replan", measured.clone())["action"], "replan");
    assert_eq!(
        s.call("project_commit", measured.clone())["code"],
        "REVISION_CONFLICT"
    );
    measured.as_object_mut().unwrap().remove("runId");
    assert_eq!(
        s.call("project_commit", measured)["code"],
        "REVISION_CONFLICT"
    );
    let mut rebuilt = tx("rebuilt", 4, mv("ending", 50));
    rebuilt["runId"] = run.clone();
    assert_eq!(s.call("edit_replan", rebuilt.clone())["action"], "commit");
    assert_eq!(s.call("project_commit", rebuilt)["revision"], 5);
    let mut finish = scope;
    finish["runId"] = run.clone();
    finish["reservationOnly"] = json!(true);
    let released = s.call("edit_release", finish.clone());
    assert_eq!(released["runId"], *run);
    assert_eq!(released["participants"][0]["reserved"], false);
    finish["reservationOnly"] = json!(false);
    assert_eq!(s.call("edit_release", finish)["participants"], json!([]));
    assert_eq!(s.call("edit_replan", edit)["action"], "taskEnded");
}

#[test]
fn coordination_tracks_range_boundaries_locks_and_controls() {
    let (s, _) = two();
    let claim = json!({"branchId":"main","projectId":"film","startFrame":8,"endFrame":16});
    let t = s.call("edit_reserve", claim);
    let status = || ctl(&s, json!({"command":"status"}))["participants"][0].clone();
    human(&s, tx("adjacent", 2, fx("shot")));
    assert_eq!(status()["reserved"], true);
    human(&s, tx("inside", 3, mv("shot", 8)));
    assert_eq!(status()["targetsChanged"], true);
    assert_eq!(status()["reserved"], false);
    let refresh =
        json!({"projectId":"film","branchId":"main","expectedRevision":4,"runId":t["runId"]});
    assert_eq!(
        s.call("edit_reserve", refresh)["participants"][0]["reserved"],
        true
    );
    human(&s, tx("outside", 4, mv("shot", 0)));
    assert_eq!(status()["targetsChanged"], true);
    let lock = json!({"op":"track.lock","sequenceId":"main","trackId":"v1","locked":true});
    human(&s, tx("lock", 5, lock));
    let edit = tx("move_on_locked", 6, mv("ending", 50));
    let result = s.call("conflict_inspect", edit.clone());
    assert_eq!(result["action"], "locked", "{result}");
    assert_eq!(result["safe"], false);
    let locked_claim =
        json!({"branchId":"main","projectId":"film","expectedRevision":6,"clipIds":["ending"]});
    assert_eq!(s.call("edit_reserve", locked_claim)["code"], "TRACK_LOCKED");
    for (cmd, action) in [("pause", "paused"), ("cancel", "cancelled")] {
        ctl(
            &s,
            json!({"command":cmd,"actor":t["actor"],"runId":t["runId"]}),
        );
        assert_eq!(s.call("edit_replan", edit.clone())["action"], action);
    }
}

#[test]
fn coordination_proposes_protected_original_edits_for_review() {
    let s = Studio::new(AccessMode::Trusted);
    let id = s.import("main")["assets"][0]["assetId"].clone();
    let edit = s.edit(&id, "main", 1);
    let plan = s.call("edit_replan", edit.clone());
    assert_eq!(plan["action"], "propose", "{plan}");
    assert_eq!(plan["safe"], true);
    assert_eq!(s.call("project_commit", edit)["code"], "PERMISSION_DENIED");
    let staged = s.call(
        "proposal_stage",
        json!({"proposalId":"check","runId":"review",
        "transaction":plan["transaction"]}),
    );
    assert_eq!(staged["status"], "pending", "{staged}");
    assert_eq!(s.call("project_inspect", json!({}))["revision"], 1);
}

#[test]
fn recovery_preview_binds_the_cut_and_preserves_human_work() {
    let (s, _) = two();
    let session = &s.host.session;
    let h = session.local_reviewer();
    let task = s.call(
        "activity_update",
        json!({"projectId":"film","branchId":"main","task":"Grade ending"}),
    );
    human(&s, tx("move", 2, mv("shot", 5)));
    let grade = s.call("project_commit", tx("grade", 3, fx("ending")));
    assert_eq!(grade["runId"], task["runId"]);
    let request = |selection: &str, expected, confirmation: Value| {
        json!({
        "command":"recovery","projectId":"film","expectedRevision":expected,
        "selection":selection,"revision":4,"apply":!confirmation.is_null(),"confirmation":confirmation})
    };
    let compare = ctl(&s, request("compare", 4, Value::Null));
    assert_eq!(compare["title"], "Compare r2 → r4");
    assert!(compare["summary"].as_str().unwrap().contains("shot/start"));
    assert!(compare["confirmation"].is_null());
    let preview = ctl(&s, request("latest", 4, Value::Null));
    assert!(preview["summary"]
        .as_str()
        .unwrap()
        .contains("ending/effects"));
    let token = preview["confirmation"].clone();
    assert_eq!(
        session
            .collaboration_request(&h, "main", &request("checkpoint", 4, token.clone()))
            .unwrap_err()
            .code,
        ErrorCode::StaleReview
    );
    human(&s, tx("adjust", 4, mv("shot", 9)));
    assert_eq!(
        session
            .collaboration_request(&h, "main", &request("latest", 4, token))
            .unwrap_err()
            .code,
        ErrorCode::StaleReview
    );
    let apply = |mode: &str, rev| {
        let preview = ctl(&s, request(mode, rev, Value::Null));
        ctl(&s, request(mode, rev, preview["confirmation"].clone()))
    };
    assert_eq!(apply("run", 5)["revision"], 6);
    let check = |start, effects| {
        let p = session.preview_head(&h, "main").unwrap();
        let clips = &p.sequences["main"].clips;
        assert_eq!(clips["shot"].start, start);
        assert_eq!(clips["ending"].effects.len(), effects);
    };
    check(9, 0);
    assert_eq!(
        session
            .collaboration_request(&h, "main", &request("revision", 6, Value::Null))
            .unwrap_err()
            .code,
        ErrorCode::NoUndo
    );
    session.step_history(&h, "main", false, 6).unwrap();
    check(9, 1);
    assert!(ctl(&s, request("revision", 7, Value::Null))["confirmation"].is_string());
    session.step_history(&h, "main", true, 7).unwrap();
    check(9, 0);
    assert_eq!(apply("checkpoint", 8)["revision"], 9);
    check(0, 0);
    session.step_history(&h, "main", false, 9).unwrap();
    check(9, 0);
}

#[test]
fn recovery_identifies_the_dependent_human_edit_and_isolates_alternates() {
    let (s, _) = two();
    let session = &s.host.session;
    let h = session.local_reviewer();
    s.call(
        "branch_create",
        json!({"projectId":"film","branchId":"alt","fromBranchId":"main"}),
    );
    let mut edit = tx("agent", 2, mv("shot", 3));
    edit["transaction"]["branchId"] = json!("alt");
    assert_eq!(s.call("project_commit", edit)["revision"], 3);
    let req = json!({"command":"recovery","expectedRevision":3,"selection":"latest"});
    let preview = session.collaboration_request(&h, "alt", &req).unwrap();
    let mut apply = req.clone();
    apply["apply"] = json!(true);
    apply["confirmation"] = preview["confirmation"].clone();
    assert_eq!(
        session.collaboration_request(&h, "alt", &apply).unwrap()["revision"],
        4
    );
    assert_eq!(session.preview_head(&h, "main").unwrap().revision, 2);
    assert_eq!(
        session.preview_head(&h, "alt").unwrap().sequences["main"].clips["shot"].start,
        0
    );
    assert_eq!(
        s.call("project_commit", tx("move", 2, mv("shot", 3)))["revision"],
        5
    );
    human(&s, tx("colour", 5, fx("shot")));
    let mut req = req;
    req["expectedRevision"] = json!(6);
    let error = session.collaboration_request(&h, "main", &req).unwrap_err();
    assert_eq!(error.code, ErrorCode::RevertConflict);
    assert!(
        error.message.contains("Your edit")
            && error.message.contains("colour")
            && error.message.contains("r6"),
        "{error:?}"
    );
    assert_eq!(session.preview_head(&h, "main").unwrap().revision, 6);
}

#[test]
fn recovery_agent_preview_agrees_with_editor_after_partial_reversal() {
    let (s, _) = two();
    let scope = json!({"projectId":"film","branchId":"main"});
    let task = s.call("activity_update", scope);
    let run = &task["runId"];
    assert_eq!(
        s.call("project_commit", tx("left", 2, fx("shot")))["revision"],
        3
    );
    assert_eq!(
        s.call("project_commit", tx("right", 3, fx("ending")))["revision"],
        4
    );
    let mut undo =
        json!({"command":"recovery","expectedRevision":4,"selection":"revision","revision":4});
    let plan = ctl(&s, undo.clone());
    undo["confirmation"] = plan["confirmation"].clone();
    undo["apply"] = json!(true);
    assert_eq!(ctl(&s, undo)["revision"], 5);
    let preview = |expected| {
        s.call(
            "run_revert_preview",
            json!({
                "projectId":"film","branchId":"main","expectedRevision":expected,"runId":run
            }),
        )
    };
    let partial = preview(5);
    assert_eq!(partial["status"], "valid", "{partial}");
    assert!(partial["paths"]
        .as_array()
        .unwrap()
        .iter()
        .all(|p| p.as_str().unwrap().contains("/shot/")));
    assert!(partial.get("confirmation").is_none());
    let mut remaining =
        json!({"command":"recovery","expectedRevision":5,"selection":"run","revision":3});
    remaining["confirmation"] = ctl(&s, remaining.clone())["confirmation"].clone();
    remaining["apply"] = json!(true);
    let receipt = ctl(&s, remaining);
    assert_eq!(partial["paths"], receipt["paths"]);
    assert_eq!(partial["resultDigest"], receipt["resultDigest"]);
    assert_eq!(preview(6)["code"], "NO_UNDO");
}
