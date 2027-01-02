use super::tests::client;
use super::*;

struct Studio {
    _tmp: tempfile::TempDir,
    host: Arc<ipc::DesktopHost>,
    project: Arc<ProjectAccess>,
    agent: Client,
    source: PathBuf,
    pairing: String,
    clip: Value,
}
impl Studio {
    fn new(mode: AccessMode) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Reel.ovp");
        fs::create_dir_all(&dir).unwrap();
        let mut p: Value = serde_json::from_str(include_str!(
            "../../../../OVP-Developer-Kit-v5/examples/project.json"
        ))
        .unwrap();
        let clip = p["sequences"]["main"]["clips"]["opening"].take();
        p["assets"] = json!({});
        p["sequences"]["main"]["clips"] = json!({});
        p["sequences"]["main"]["markers"] = json!({});
        fs::write(dir.join("project.json"), p.to_string()).unwrap();
        let folder = tmp.path().join("Footage");
        let source = folder.join("Camera A/take 1.mov");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../OVP-Developer-Kit-v5/examples/media/numbered.mov"),
            &source,
        )
        .unwrap();
        let db = dir.join("test.sqlite");
        let mut server = McpServer::open(&dir, &db, None).unwrap();
        Arc::get_mut(&mut server.session)
            .unwrap()
            .enable_editor()
            .unwrap();
        let host = ipc::DesktopHost::start(&dir, &db, &server.session).unwrap();
        let project = Arc::new(ProjectAccess::new(&host));
        let agent = client("unattended");
        project.request(agent.clone(), &Value::Null);
        let request = project.requests().remove(0);
        let chosen = (mode != AccessMode::Supervised).then_some(folder.as_path());
        project
            .decide_access(request["id"].as_str().unwrap(), true, 0, mode, chosen)
            .unwrap();
        let info = host.session.pairing_list().unwrap().remove(0);
        assert_eq!(info["access"]["mode"], json!(mode));
        assert_eq!(info["access"]["untilRevoked"], true);
        let pairing = info["pairingId"].as_str().unwrap().to_owned();
        Self {
            _tmp: tmp,
            host,
            project,
            agent,
            source,
            pairing,
            clip,
        }
    }
    fn call(&self, name: &str, args: Value) -> Value {
        let reply=self.project.request(self.agent.clone(),&json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":name,"arguments":args}}));
        if reply["result"]["isError"] == true && reply["result"]["structuredContent"].is_null() {
            return serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        }
        assert!(reply["result"]["structuredContent"].is_object(), "{reply}");
        reply["result"]["structuredContent"].clone()
    }
    fn import(&self, branch: &str) -> Value {
        let queued = self.call(
            "media_import",
            json!({"projectId":"film","branchId":branch,"files":[self.source]}),
        );
        assert_eq!(queued["status"], "importing", "{queued}");
        assert!(self.project.requests().is_empty());
        let result = self.call(
            "media_import_status",
            json!({"requestId":queued["requestId"]}),
        );
        assert_eq!(result["status"], "complete", "{result}");
        assert_eq!(result["added"], 1);
        result
    }
    fn edit(&self, asset: &Value, branch: &str, base: i64) -> Value {
        let mut clip = self.clip.clone();
        clip["source"]["assetId"] = asset.clone();
        clip["length"] = json!(8);
        json!({"transaction":{"apiVersion":ovp_format::V5_SCHEMA_VERSION,"projectId":"film","branchId":branch,
            "baseRevision":base,"transactionId":"reel_edit","description":"Reel",
            "operations":[{"op":"clip.insert","sequenceId":"main","clipId":"shot","mode":"place","clip":clip}]}})
    }
}
impl Drop for Studio {
    fn drop(&mut self) {
        let _ = self.host.session.unpair_id(&self.pairing);
    }
}

#[cfg(target_os = "macos")]
#[path = "agent_intake.rs"]
mod agent_intake;

#[test]
fn supervised_hub_import_requires_review_and_local_paths_cannot_claim_a_hub_offer() {
    let s = Studio::new(AccessMode::Supervised);
    let grant = s
        .host
        .session
        .paired_client(&s.pairing, Some(&s.agent.binding))
        .unwrap();
    let request = json!({"id":1,"params":{"name":"media_import","arguments":{
        "projectId":"film","files":[s.source]}}});
    let reply = s
        .project
        .media_tool(
            &s.host,
            &s.agent,
            &s.pairing,
            &grant,
            &request,
            Some("fixture_offer".into()),
        )
        .unwrap();
    let queued = &reply["result"]["structuredContent"];
    assert_eq!(queued["status"], "awaitingApproval");
    assert_eq!(s.project.requests().len(), 1);
    s.project
        .decide(queued["requestId"].as_str().unwrap(), false, 0)
        .unwrap();
    assert_eq!(s.call("media_list", json!({}))["total"], 0);
    drop(s);

    let trusted = Studio::new(AccessMode::Trusted);
    let outside = trusted._tmp.path().join("inboxes/Hub Video.mp4");
    let fake = trusted.call(
        "media_import",
        json!({"projectId":"film",
        "files":[outside],"hubOffer":"fixture_offer"}),
    );
    assert_eq!(fake["code"], "INVALID_INPUT");
    let local = trusted.call(
        "media_import",
        json!({"projectId":"film","files":[outside]}),
    );
    assert_eq!(local["status"], "awaitingApproval");
    trusted
        .project
        .decide(local["requestId"].as_str().unwrap(), false, 0)
        .unwrap();
}

#[test]
fn trusted_rough_cut_import_commit_export_without_review() {
    let mut s = Studio::new(AccessMode::Trusted);
    // A new relay after reopen reuses the same local grant.
    s.project = Arc::new(ProjectAccess::new(&s.host));
    let inspect = s.call("project_inspect", json!({}));
    assert_eq!(inspect["access"]["mode"], "trusted", "{inspect}");
    let create = s.call(
        "branch_create",
        json!({"projectId":"film","branchId":"rough","fromBranchId":"main"}),
    );
    assert_eq!(create["branchId"], "rough", "{create}");
    // Watch the Trusted agent build the cut, including its import and export.
    s.host.set_original_access(false, Some("rough"));
    let imported = s.import("rough");
    let tx = s.edit(&imported["assets"][0]["assetId"], "rough", 1);
    let committed = s.call("project_commit", tx.clone());
    assert_eq!(committed["revision"], 2, "{committed}");
    assert_eq!(
        s.project
            .decisions
            .lock()
            .unwrap()
            .ready_cut
            .take()
            .as_deref(),
        Some("rough")
    );
    assert_eq!(s.call("project_commit", tx)["revision"], 2);
    assert!(s.project.decisions.lock().unwrap().ready_cut.is_none());
    s.host.set_automatic_access(true);
    assert_eq!(s.call("project_inspect", json!({}))["revision"], 0);
    assert_eq!(s.call("media_list", json!({}))["total"], 0);
    assert_eq!(
        s.call("media_list", json!({"branchId":"rough"}))["total"],
        1
    );
    let forbidden = s.call(
        "project_commit",
        s.edit(&imported["assets"][0]["assetId"], "main", 0),
    );
    assert_eq!(forbidden["code"], "PERMISSION_DENIED", "{forbidden}");
    s.host.set_original_access(false, Some("rough"));
    let mut args =
        json!({"projectId":"film","branchId":"rough","revision":2,"preset":"review-720"});
    args["path"] = json!(s.source);
    assert_eq!(
        s.call("export_start", args.clone())["code"],
        "INVALID_INPUT"
    );
    args.as_object_mut().unwrap().remove("path");
    let job = s.call("export_start", args);
    assert_eq!(job["status"], "rendering", "{job}");
    let mut result = job.clone();
    for _ in 0..10 {
        result = s.call("export_status", json!({"jobId":job["jobId"]}));
        if result["status"] != "rendering" {
            break;
        }
    }
    assert_eq!(result["status"], "complete", "{result}");
    let out = Path::new(result["outputPath"].as_str().unwrap());
    assert_eq!(
        out.parent().unwrap(),
        s.host.dir.canonicalize().unwrap().join("Exports")
    );
    assert!(out.is_file());
    assert_eq!(result["verifiedDecodedFrames"], 8, "{result}");
    s.host.set_automatic_access(true);
    assert!(s.project.requests().is_empty());
    assert!(s.source.is_file());
    let sibling = s._tmp.path().join("Footage-elsewhere/outside.mov");
    let outside = s.call(
        "media_import",
        json!({"projectId":"film","files":[s.source,sibling]}),
    );
    assert_eq!(outside["status"], "awaitingApproval", "{outside}");
    s.project
        .decide(outside["requestId"].as_str().unwrap(), false, 0)
        .unwrap();
    #[cfg(unix)]
    {
        let alias = s.source.with_file_name("link.mov");
        std::os::unix::fs::symlink(&s.source, &alias).unwrap();
        let bad = s.call("media_import", json!({"projectId":"film","files":[alias]}));
        let status = s.call("media_import_status", json!({"requestId":bad["requestId"]}));
        assert_eq!(status["status"], "failed", "{status}");
    }
}

#[test]
fn autonomous_commits_are_visible_attributed_undoable_and_revocable() {
    let s = Studio::new(AccessMode::Autonomous);
    let imported = s.import("main");
    let edit = s.edit(&imported["assets"][0]["assetId"], "main", 1);
    let rc = s.call("project_commit", edit.clone());
    assert_eq!(rc["revision"], 2, "{rc}");
    assert_eq!(rc["actor"], s.agent.actor());
    let user = s.host.session.local_reviewer();
    let snapshot = || s.host.session.snapshot(&user, None, "main").unwrap();
    assert!(snapshot().sequences["main"].clips.contains_key("shot"));
    assert!(s
        .host
        .session
        .list_proposals(&user, "main")
        .unwrap()
        .is_empty());
    assert!(s.project.requests().is_empty());
    s.host
        .session
        .step_history(&user, "main", false, 2)
        .unwrap();
    assert!(snapshot().sequences["main"].clips.is_empty());
    let old = s
        .host
        .session
        .paired_client(&s.pairing, Some(&s.agent.binding))
        .unwrap();
    s.host.session.unpair_id(&s.pairing).unwrap();
    let tx = transaction::parse(&edit).unwrap();
    assert!(s.host.session.commit_tx(&old, &tx).is_err());
    s.project.request(s.agent.clone(), &Value::Null);
    assert_eq!(s.project.requests().len(), 1);
}

#[test]
fn supervised_export_requires_a_local_decision() {
    let s = Studio::new(AccessMode::Supervised);
    let args = json!({"projectId":"film","branchId":"main","revision":0});
    let job = s.call("export_start", args.clone());
    assert_eq!(job["status"], "awaitingApproval", "{job}");
    assert_eq!(s.call("export_start", args), job);
    assert_eq!(s.project.requests()[0]["exportCut"], "main");
    s.project
        .decide(job["jobId"].as_str().unwrap(), false, 0)
        .unwrap();
    let status = s.call("export_status", json!({"jobId":job["jobId"]}));
    assert_eq!(status["status"], "denied");
    assert!(!s.host.dir.join("Exports").exists());
}

#[test]
fn previewing_a_pending_reel_does_not_approve_it_or_change_original() {
    let s = Studio::new(AccessMode::Trusted);
    let media = s.import("main");
    let mut args = s.edit(&media["assets"][0]["assetId"], "main", 1);
    args["proposalId"] = json!("reel");
    args["runId"] = json!("edit_run");
    let pending = s.call("proposal_stage", args);
    assert_eq!(pending["status"], "pending", "{pending}");
    let session = &s.host.session;
    let human = session.local_reviewer();
    let review = session.review_proposal(&human, "reel").unwrap();
    let preview = || session.preview_proposal_cut(&human, "reel", 1, &review.review_digest);
    assert!(session
        .preview_proposal_cut(&human, "reel", 1, "wrong")
        .is_err());
    let cut = preview().unwrap();
    assert_eq!(preview().unwrap(), cut);
    let copy = session.snapshot(&human, None, &cut).unwrap();
    assert_eq!(copy.sequences["main"].clips["shot"].length, 8);
    assert!(
        session.snapshot(&human, None, "main").unwrap().sequences["main"]
            .clips
            .is_empty()
    );
    assert_eq!(
        session
            .review_proposal(&human, "reel")
            .unwrap()
            .review_digest,
        review.review_digest
    );
    session
        .decide_proposal(
            &human,
            "reel",
            1,
            &review.review_digest,
            "accept",
            "Watched preview",
        )
        .unwrap();
    assert!(preview().is_err());
    assert!(
        session.snapshot(&human, None, "main").unwrap().sequences["main"]
            .clips
            .contains_key("shot")
    );
}

#[test]
fn trusted_shader_submit_installs_only_validated_shaders() {
    let s = Studio::new(AccessMode::Trusted);
    let catalog = s.call("shader_list", json!({"projectId":"film","branchId":"main"}));
    let builtin = catalog["report"]["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["builtin"] == true)
        .unwrap();
    let mut args = json!({"projectId":"film","branchId":"main","package":{"manifest":builtin["manifest"],"source":builtin["source"]}});
    let result = s.call("shader_submit", args.clone());
    assert_eq!(result["report"]["installed"], true, "{result}");
    args["package"]["source"] = json!("invalid source");
    let bad = s.call("shader_submit", args);
    assert!(bad["code"].is_string(), "{bad}");
}

#[test]
fn autonomous_grade_survives_unrelated_drags_but_not_a_move_of_its_target() {
    let s = Studio::new(AccessMode::Autonomous);
    let media = s.import("main");
    let mut assembly = s.edit(&media["assets"][0]["assetId"], "main", 1);
    let mut second = assembly["transaction"]["operations"][0].clone();
    second["clipId"] = json!("ending");
    second["clip"]["start"] = json!(32);
    assembly["transaction"]["operations"]
        .as_array_mut()
        .unwrap()
        .push(second);
    assert_eq!(s.call("project_commit", assembly)["revision"], 2);

    let session = &s.host.session;
    let editor = session.local_reviewer();
    let drag = |clip: &str, start: i64, base: i64| {
        let tx = transaction::parse(&json!({"transaction":{
            "projectId":"film","branchId":"main","apiVersion":ovp_format::V5_SCHEMA_VERSION,
            "baseRevision":base,"transactionId":format!("drag_{base}"),"description":"Move",
            "operations":[{"op":"clip.move","sequenceId":"main","clipId":clip,"trackId":"v1","start":start}]
        }})).unwrap();
        session.commit_tx(&editor, &tx).unwrap();
    };
    let grade = |id: &str, base: i64| {
        json!({"transaction":{
            "projectId":"film","branchId":"main","apiVersion":ovp_format::V5_SCHEMA_VERSION,
            "baseRevision":base,"transactionId":id,"description":"Grade the ending",
            "operations":[{"op":"effect.put","sequenceId":"main","clipId":"ending","effectId":id,"index":0,
                "effect":{"type":"color.exposure","version":"1.0.0","enabled":true,"params":{"stops":0.75}}}]
        }})
    };
    let first = grade("exposure", 2);
    drag("shot", 4, 2);
    let validation = s.call("project_validate", first.clone());
    assert_eq!(validation["rebasedFrom"], 2, "{validation}");
    assert_eq!(validation["previousRevision"], 3);
    drag("shot", 12, 3);
    let receipt = s.call("project_commit", first.clone());
    assert_eq!(receipt["rebasedFrom"], 2, "{receipt}");
    assert_eq!(receipt["previousRevision"], 4);
    assert_eq!(receipt["revision"], 5);
    assert_eq!(s.call("project_commit", first), receipt);

    let second = grade("another", 5);
    drag("shot", 14, 5);
    assert_eq!(s.call("project_validate", second.clone())["rebasedFrom"], 5);
    drag("ending", 40, 6);
    assert_eq!(
        s.call("project_commit", second)["code"],
        "REVISION_CONFLICT"
    );
    let project = session.snapshot(&editor, None, "main").unwrap();
    let clips = &project.sequences["main"].clips;
    assert_eq!(project.revision, 7);
    assert_eq!((clips["shot"].start, clips["ending"].start), (14, 40));
    assert!(clips["ending"].effects.contains_key("exposure"));
    assert!(!clips["ending"].effects.contains_key("another"));
    assert!(s.project.requests().is_empty());
}

#[test]
fn collaboration_preserves_the_drag_and_recovers_a_live_run() {
    let s = Studio::new(AccessMode::Autonomous);
    let media = s.import("main");
    let tx = s.edit(&media["assets"][0]["assetId"], "main", 1);
    assert_eq!(s.call("project_commit", tx)["revision"], 2);
    let host = &s.host.session;
    let human = host.local_reviewer();
    let control = |args: Value| host.collaboration_request(&human, "main", &args).unwrap();
    let scope = json!({"projectId":"film","branchId":"main"});
    let activity = s.call(
        "edit_reserve",
        json!({"projectId":"film","branchId":"main","task":"Grade","clipIds":["shot"]}),
    );
    assert_eq!(activity["participants"][0]["reserved"], true, "{activity}");
    let actor = &activity["actor"];
    let run = &activity["runId"];
    assert_eq!(activity["participants"][0]["checkpointRevision"], 2);
    let tx = json!({"transaction":{
        "projectId":"film","branchId":"main","apiVersion":ovp_format::V5_SCHEMA_VERSION,
        "baseRevision":2,"transactionId":"grade","description":"Grade",
        "operations":[{"op":"effect.put","sequenceId":"main","clipId":"shot","effectId":"fx","index":0,
            "effect":{"type":"color.exposure","version":"1.0.0","enabled":true,"params":{"stops":0.75}}}]
    }});
    let preview = s.call("edit_replan", tx.clone());
    assert_eq!(preview["transaction"], tx["transaction"], "{preview}");
    control(json!({"command":"begin","gestureId":"mouse","clipIds":["shot"]}));
    control(json!({"command":"end","gestureId":"older"}));
    assert_eq!(s.call("conflict_inspect", tx.clone())["safe"], false);
    assert_eq!(
        s.call("project_commit", tx.clone())["code"],
        "REVISION_CONFLICT"
    );
    control(json!({"command":"end","gestureId":"mouse"}));
    control(json!({"command":"pause","actor":actor,"runId":run}));
    assert_eq!(
        s.call("available_actions", scope.clone())["report"]["canCommitHere"],
        false
    );
    assert_eq!(
        s.call("project_inspect", json!({}))["access"]["canCommitOriginal"],
        false
    );
    assert_eq!(
        s.call("activity_update", scope.clone())["code"],
        "PERMISSION_DENIED"
    );
    assert_eq!(
        s.call("project_commit", tx.clone())["code"],
        "PERMISSION_DENIED"
    );
    control(json!({"command":"resume","actor":actor,"runId":run}));
    let mut tx = tx;
    tx["runId"] = json!("expired");
    assert_eq!(
        s.call("project_commit", tx.clone())["code"],
        "REVISION_CONFLICT"
    );
    tx["runId"] = run.clone();
    let rc = s.call("project_commit", tx.clone());
    assert_eq!(&rc["runId"], run, "{rc}");
    let changes = |n: i64| {
        s.call(
            "timeline_changes",
            json!({"projectId":"film","branchId":"main","sinceRevision":n}),
        )
    };
    assert_eq!(changes(2)["changes"][0]["revision"], 3);
    assert_eq!(changes(3)["changes"], json!([]));
    assert_eq!(changes(99)["resyncRequired"], true);
    let dry = s.call(
        "run_revert_preview",
        json!({"projectId":"film","branchId":"main","expectedRevision":3,"runId":run}),
    );
    assert_eq!(dry["status"], "valid", "{dry}");
    assert_eq!(s.call("collaboration_status", scope.clone())["revision"], 3);
    let released = s.call(
        "edit_release",
        json!({"projectId":"film","branchId":"main","runId":run}),
    );
    assert_eq!(released["participants"], json!([]));
    assert_eq!(s.call("project_commit", tx)["runId"], *run);
    assert_eq!(
        host.revert_run(&human, "main", run.as_str().unwrap(), 3, true, None)
            .unwrap()
            .revision,
        4
    );
}

#[test]
fn collaboration_rejects_impersonation_and_clears_revoked_activity() {
    let s = Studio::new(AccessMode::Autonomous);
    let scope = json!({"projectId":"film","branchId":"main"});
    assert!(s.call(
        "activity_update",
        json!({"projectId":"film","branchId":"main","command":"end","actor":"human"})
    )["code"]
        .is_string());
    assert!(s.call(
        "timeline_changes",
        json!({"projectId":"another","branchId":"main","sinceRevision":0})
    )["code"]
        .is_string());
    let live = s.call("activity_update", scope.clone());
    let session = &s.host.session;
    let human = session.local_reviewer();
    let status = |args: Value| {
        session
            .collaboration_request(&human, "main", &args)
            .unwrap()
    };
    status(json!({"command":"cancel","actor":live["actor"],"runId":live["runId"]}));
    assert_eq!(
        s.call("activity_update", scope.clone())["code"],
        "PERMISSION_DENIED"
    );
    let watch = json!({"method":"studio/watch","params":{"uri":"ovp://studio/timeline/film/main"}});
    let snapshot = s.project.request(s.agent.clone(), &watch);
    assert_eq!(snapshot["status"]["participants"][0]["cancelled"], true);
    assert!(s.project.request(client("not-approved"), &watch).is_null());
    assert!(s.project.requests().is_empty());
    let mut other = watch.clone();
    other["params"]["instance"] = json!("another-open-tab");
    assert!(s.project.request(s.agent.clone(), &other).is_null());
    session.unpair_id(&s.pairing).unwrap();
    assert_eq!(
        status(json!({"command":"status"}))["participants"],
        json!([])
    );
    assert!(s.project.request(s.agent.clone(), &watch).is_null());
}

#[test]
fn collaboration_two_agents_and_a_human_share_one_editor() {
    let s = Studio::new(AccessMode::Autonomous);
    let media = s.import("main");
    let mut insert = s.edit(&media["assets"][0]["assetId"], "main", 1);
    let mut other = insert["transaction"]["operations"][0].clone();
    other["clipId"] = json!("ending");
    other["clip"]["start"] = json!(48);
    insert["transaction"]["operations"]
        .as_array_mut()
        .unwrap()
        .push(other);
    assert_eq!(s.call("project_commit", insert)["revision"], 2);
    let session = &s.host.session;
    let human = session.local_reviewer();
    let peer = client("second");
    s.project.request(peer.clone(), &Value::Null);
    let item = s.project.requests().remove(0);
    s.project
        .decide_access(
            item["id"].as_str().unwrap(),
            true,
            0,
            AccessMode::Autonomous,
            s.source.parent(),
        )
        .unwrap();
    let peer_id = s.project.decisions.lock().unwrap().approved[&peer.binding].clone();
    // Two launchers may report the same display name. Only the binding that
    // actually sent a paired tool request gets the latest-request indicator.
    assert_eq!(s.agent.name, peer.name);
    let last_pairing = || {
        s.project
            .decisions
            .lock()
            .unwrap()
            .last_request_pairing
            .clone()
    };
    assert_eq!(last_pairing().as_deref(), Some(s.pairing.as_str()));
    let inspect =
        json!({"id":47,"method":"tools/call","params":{"name":"project_inspect","arguments":{}}});
    let reply = s.project.request(peer.clone(), &inspect);
    assert_eq!(reply["result"]["isError"], false);
    assert_eq!(last_pairing().as_deref(), Some(peer_id.as_str()));
    let agent = session
        .paired_client(&peer_id, Some(&peer.binding))
        .unwrap();
    let reserve = s.call(
        "edit_reserve",
        json!({"projectId":"film","branchId":"main","startFrame":0,"endFrame":8,"task":"Opening"}),
    );
    assert_eq!(reserve["participants"][0]["reserved"], true);
    assert_eq!(last_pairing().as_deref(), Some(s.pairing.as_str()));
    let claim = json!({"command":"reserve","clipIds":["shot"]});
    assert_eq!(
        session
            .collaboration_request(&agent, "main", &claim)
            .unwrap_err()
            .code,
        ErrorCode::RevisionConflict
    );
    let edit = |id: &str, clip: &str, base: i64, start: i64| {
        transaction::parse(&json!({"transaction":{
        "projectId":"film","branchId":"main","apiVersion":ovp_format::V5_SCHEMA_VERSION,
        "baseRevision":base,"transactionId":format!("{id}_{base}"),"description":"Move",
        "operations":[{"op":"clip.move","sequenceId":"main","clipId":clip,"trackId":"v1","start":start}]
    }})).unwrap()
    };
    assert_eq!(
        session
            .commit_tx(&agent, &edit("early", "shot", 2, 1))
            .unwrap_err()
            .code,
        ErrorCode::RevisionConflict
    );
    let task = session
        .collaboration_request(
            &agent,
            "main",
            &json!({"command":"reserve","clipIds":["ending"]}),
        )
        .unwrap();
    assert_eq!(task["participants"].as_array().unwrap().len(), 2);
    let run = task["runId"].as_str().unwrap();
    // An unrelated drag and our own reservation must not appear as blockers.
    let gesture = |command| {
        session
            .collaboration_request(
                &human,
                "main",
                &json!({"command":command,"gestureId":"g","clipIds":["shot"]}),
            )
            .unwrap()
    };
    gesture("begin");
    let plan = s.call(
        "conflict_inspect",
        json!({"transaction":edit("inspect","ending",2,49)}),
    );
    assert_eq!(plan["action"], "wait", "{plan}");
    assert_eq!(plan["blockers"].as_array().unwrap().len(), 1);
    assert_eq!(plan["blockers"][0]["kind"], "reservation");
    assert_eq!(plan["blockers"][0]["runId"], run);
    assert!(plan["blockers"][0].get("pairingId").is_none());
    gesture("end");
    // Both requests in each round were measured at the same revision. Either
    // can win the writer lock. Only the second may need a safe rebase.
    for i in 0..16 {
        let base = 2 + 2 * i;
        let left = edit("human", "shot", base, 1 - i % 2);
        let right = edit("peer", "ending", base, 49 - i % 2);
        let gate = std::sync::Barrier::new(2);
        let (a, b) = std::thread::scope(|threads| {
            let foreground = threads.spawn(|| {
                gate.wait();
                session.commit_tx(&human, &left).unwrap()
            });
            gate.wait();
            let b = session.commit_in_run(&agent, &right, run).unwrap();
            (foreground.join().unwrap(), b)
        });
        assert_ne!(a.revision, b.revision);
        assert_eq!(a.rebased_from.or(b.rebased_from), Some(base));
        assert_eq!(b.run_id.as_deref(), Some(run));
        let after = session.preview_head(&human, "main").unwrap();
        assert_eq!(after.revision, base + 2);
        let clips = &after.sequences["main"].clips;
        assert_eq!(clips["shot"].start, 1 - i % 2);
        assert_eq!(clips["ending"].start, 49 - i % 2);
    }
    session
        .collaboration_request(&agent, "main", &json!({"command":"release","runId":run}))
        .unwrap();
    assert_eq!(
        session
            .commit_in_run(&agent, &edit("late", "ending", 34, 54), run)
            .unwrap_err()
            .code,
        ErrorCode::RevisionConflict
    );
    assert_eq!(
        s.call(
            "run_revert_preview",
            json!({"projectId":"film","branchId":"main","runId":run,"expectedRevision":34})
        )["code"],
        "PERMISSION_DENIED"
    );
    // Watching a draft is not an invitation to other paired agents.
    let created = s.call(
        "branch_create",
        json!({"projectId":"film","branchId":"draft","fromBranchId":"main"}),
    );
    assert_eq!(created["branchId"], "draft");
    s.host.set_original_access(false, Some("draft"));
    let denied = s.project.request(
        peer.clone(),
        &json!({"jsonrpc":"2.0","id":8,"method":"tools/call",
        "params":{"name":"project_inspect","arguments":{"branchId":"draft"}}}),
    );
    assert_eq!(
        denied["result"]["structuredContent"]["code"],
        "CUT_MISMATCH"
    );
    session.unpair_id(&peer_id).unwrap();
}
mod live_review;
mod simulation;
