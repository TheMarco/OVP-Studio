//! Deterministic intentions, nondeterministic writer order. The oracle only
//! mutates the three requested fields, never calls the reducer or rebase code.
use super::*;
use ovp_format::{digest_serialize, Receipt};
use ovp_session::SessionEvent;
use std::sync::Barrier;

fn edit(id: &str, base: i64, ops: Vec<Value>) -> Transaction {
    transaction::parse(
        &json!({"transaction":{"apiVersion":ovp_format::V5_SCHEMA_VERSION,
        "projectId":"film","branchId":"main","baseRevision":base,
        "transactionId":id,"description":"Shared timeline test","operations":ops}}),
    )
    .unwrap()
}

fn fixture(count: usize) -> Studio {
    let s = Studio::new(AccessMode::Autonomous);
    let id = s.import("main")["assets"][0]["assetId"].clone();
    let mut voice = s.clip.clone();
    voice["source"] = json!({"kind":"placeholder","mediaKind":"audio","brief":"Dialogue"});
    voice["trackId"] = json!("a1");
    voice["length"] = json!(48000);
    voice["sourceIn"] = json!({"n":0,"d":1});
    let mut ops = vec![
        json!({"op":"track.add","sequenceId":"main","trackId":"a1","index":1,
               "track":{"name":"Dialogue","kind":"audio","locked":false,"enabled":true,
               "mix":{"gainDb":0.0,"pan":0.0}}}),
        json!({"op":"clip.insert","sequenceId":"main","clipId":"voice","mode":"place","clip":voice}),
    ];
    let place = s.edit(&id, "main", 1)["transaction"]["operations"][0].clone();
    let session = &s.host.session;
    let mut base = 1;
    for i in 0..count {
        let mut one = place.clone();
        one["clipId"] = json!(format!("c{i}"));
        one["clip"]["start"] = json!(i * 64);
        ops.push(one);
        if ops.len() >= 500 || i + 1 == count {
            let setup = edit(&format!("setup_{base}"), base, std::mem::take(&mut ops));
            base = session
                .commit_tx(&session.local_reviewer(), &setup)
                .unwrap()
                .revision;
        }
    }
    s
}

struct Peer<'a> {
    host: &'a SessionHost,
    id: String,
    grant: Grant,
}
impl Drop for Peer<'_> {
    fn drop(&mut self) {
        let _ = self.host.unpair_id(&self.id);
    }
}
fn peer(s: &Studio) -> Peer<'_> {
    let host = &*s.host.session;
    let second = client("second");
    s.project.request(second.clone(), &Value::Null);
    let request = s.project.requests().remove(0);
    s.project
        .decide_access(
            request["id"].as_str().unwrap(),
            true,
            0,
            AccessMode::Autonomous,
            s.source.parent(),
        )
        .unwrap();
    let id = s.project.decisions.lock().unwrap().approved[&second.binding].clone();
    let grant = host.paired_client(&id, Some(&second.binding)).unwrap();
    Peer { host, id, grant }
}

fn control(session: &SessionHost, grant: &Grant, args: Value) -> Value {
    session.collaboration_request(grant, "main", &args).unwrap()
}

#[derive(Clone, Debug)]
enum Change {
    Tail(String, i64),
    Position(String, i64),
    Mix(f64),
}
impl Change {
    fn op(&self) -> Value {
        match self {
            Self::Tail(id, to) => json!({"op":"clip.trim","sequenceId":"main","clipId":id,
                    "edge":"tail","mode":"place","to":to}),
            Self::Position(id, start) => json!({"op":"clip.move","sequenceId":"main",
                    "clipId":id,"trackId":"v1","start":start}),
            Self::Mix(gain) => {
                json!({"op":"track.mix","sequenceId":"main","trackId":"a1","gainDb":gain,"pan":0.0})
            }
        }
    }
    fn apply(&self, p: &mut Project, revision: i64) {
        let seq = p.sequences.get_mut("main").unwrap();
        match self {
            Self::Tail(id, to) => {
                let clip = seq.clips.get_mut(id).unwrap();
                clip.length = to - clip.start;
            }
            Self::Position(id, to) => seq.clips.get_mut(id).unwrap().start = *to,
            Self::Mix(gain) => {
                seq.tracks
                    .get_mut("a1")
                    .unwrap()
                    .mix
                    .as_mut()
                    .unwrap()
                    .gain_db = *gain
            }
        }
        p.revision = revision;
    }
}

fn verify(p: &Project, rc: &Receipt, seed: u64, round: usize) {
    assert_eq!(
        rc.previous_revision,
        p.revision - 1,
        "seed {seed}, round {round}"
    );
    assert_eq!(rc.revision, p.revision, "seed {seed}, round {round}");
    assert_eq!(
        rc.result_digest,
        digest_serialize(p).unwrap(),
        "seed {seed}, round {round}, tx {}",
        rc.transaction_id
    );
}

// Both requests validate against the same head. Each has an independent
// first operation followed by a different move of c0. Only the winner's
// complete batch may appear. Also race two copies of one lost-reply retry.
fn race_batches(
    session: &SessionHost,
    agents: [&Grant; 2],
    model: &mut Project,
    round: usize,
    duplicate: bool,
) -> Receipt {
    let seq = &model.sequences["main"];
    let previous = seq.clips["c0"].start;
    let choices = [24, 26, 28]
        .into_iter()
        .filter(|n| *n != previous)
        .collect::<Vec<_>>();
    let gain = if seq.tracks["a1"].mix.as_ref().unwrap().gain_db == -7.5 {
        -6.5
    } else {
        -7.5
    };
    let position = if seq.clips["c1"].start == 88 { 89 } else { 88 };
    let actions = [
        [Change::Mix(gain), Change::Position("c0".into(), choices[0])],
        [
            Change::Position("c1".into(), position),
            Change::Position("c0".into(), choices[1]),
        ],
    ];
    let batches = [0, 1].map(|i| {
        let tx = edit(
            &format!("race_{round}_{i}"),
            model.revision,
            actions[i].iter().map(Change::op).collect(),
        );
        session.validate_tx(agents[i], &tx).unwrap();
        tx
    });
    let gate = Barrier::new(2);
    let save = |index: usize| {
        gate.wait();
        session.commit_tx(agents[index], &batches[index])
    };
    let [left, right] = std::thread::scope(|scope| {
        let a = scope.spawn(|| save(0));
        let b = scope.spawn(|| save(usize::from(!duplicate)));
        [a.join().unwrap(), b.join().unwrap()]
    });
    let (winner, receipt) = match (left, right) {
        (Ok(x), Ok(y)) if duplicate => {
            assert_eq!(x, y);
            (0, x)
        }
        (Ok(x), Err(e)) | (Err(e), Ok(x)) if !duplicate => {
            assert_eq!(e.code, ErrorCode::RevisionConflict);
            (
                usize::from(x.transaction_id == batches[1].transaction_id),
                x,
            )
        }
        outcome => panic!("unexpected competing commits at round {round}: {outcome:?}"),
    };
    assert_eq!(receipt.actor, agents[winner].actor);
    assert_eq!(receipt.transaction_id, batches[winner].transaction_id);
    let next = model.revision + 1;
    for change in &actions[winner] {
        change.apply(model, next);
    }
    receipt
}

fn run(seed: u64, rounds: usize, count: usize, play: bool) {
    assert!(count >= 3 && rounds > 0);
    let mut rng = seed;
    let mut pick = |n: usize| {
        rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((rng >> 32) as usize) % n
    };
    let start = Instant::now();
    let mut s = fixture(count);
    // Keep the test package past the editor's lifetime to really reopen it.
    let package = std::mem::replace(&mut s._tmp, tempfile::tempdir().unwrap());
    let session = &*s.host.session;
    let human = session.local_reviewer();
    let first = session
        .paired_client(&s.pairing, Some(&s.agent.binding))
        .unwrap();
    let second = peer(&s);
    let editors = [&human, &first, &second.grant];
    let mut model = (*session.preview_head(&human, "main").unwrap()).clone();
    let initial = model.revision;
    let status = |args| control(session, &human, args);
    let runs: Vec<_> = editors[1..]
        .iter()
        .map(|agent| {
            control(
                session,
                agent,
                json!({"command":"update","task":"Parallel cut"}),
            )["runId"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    let emitted = Arc::new(Mutex::new(vec![]));
    let listener = emitted.clone();
    session.subscribe(Arc::new(move |e| {
        if let SessionEvent::ProjectChanged { revision, .. } = e {
            listener.lock().unwrap().push(*revision);
        }
    }));
    let mut viewer = play.then(|| SceneRenderer::new(true).unwrap());
    let mut frames = 0;
    let mut draw = |p: &Arc<Project>, offset: i64| -> Option<String> {
        let viewer = viewer.as_mut()?;
        viewer.prepare_timeline(p);
        let frame = p.sequences["main"].clips["c0"].start + offset;
        let (rgba, warnings) = viewer
            .render_frame_rgba(p, "main", frame, &s.host.dir, true, None)
            .unwrap();
        // The numbered sample has no colour tags. Missing-media and
        // decoding warnings must still fail this playback check.
        assert!(
            warnings.iter().all(|warning| warning
                == "take 1.mov has incomplete color tags. Using its assumed SDR profile."),
            "{warnings:?}"
        );
        assert!(rgba.chunks_exact(4).any(|pixel| pixel[0..3] != [0, 0, 0]));
        frames += 1;
        Some(ovp_format::sha256_hex(&rgba))
    };
    // Preserve the exact pixels at four offsets before the first edit.
    // Distinct hashes catch a decoder stuck on one frame of the test movie.
    let reference = session.preview_head(&human, "main").unwrap();
    let baseline = [0, 1, 2, 3].map(|i| draw(&reference, i));
    if play {
        assert_eq!(
            baseline
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            4
        );
    }
    let mut reordered = 0;
    let mut blocked = 0;
    let mut retries = 0;
    let mut undos = 0;
    let mut collisions = 0;
    let mut duplicates = 0;
    for round in 0..rounds {
        let before = session.preview_head(&human, "main").unwrap();
        let base = before.revision;
        assert_eq!(base, model.revision);
        let seq = &model.sequences["main"];
        let h = pick(count);
        let b = if round % 7 == 0 && h != 0 {
            0
        } else {
            (h + 1 + pick(count - 1)) % count
        };
        let id = format!("c{h}");
        let other = format!("c{b}");
        let start = seq.clips[&id].start;
        let length = seq.clips[&id].length;
        let mut len = 5 + pick(16) as i64;
        if len == length {
            len += 1;
        }
        let mut offset = (b * 64 + pick(16)) as i64;
        if offset == seq.clips[&other].start {
            offset += 1;
        }
        let mut gain = pick(18) as f64 - 14.;
        if gain == seq.tracks["a1"].mix.as_ref().unwrap().gain_db {
            gain += 0.5;
        }
        let actions = [
            Change::Tail(id.clone(), start + len),
            Change::Mix(gain),
            Change::Position(other, offset),
        ];
        let txs: Vec<_> = actions
            .iter()
            .enumerate()
            .map(|(n, c)| edit(&format!("t{round}_{n}"), base, vec![c.op()]))
            .collect();
        let cursor = status(json!({"command":"status"}))["eventCursor"].clone();
        let gesture = &txs[0].transaction_id;
        status(
            json!({"command":"begin","gestureId":gesture,"transactionId":gesture,"clipIds":[id]}),
        );
        // This valid atomic batch starts with an independent edit and ends
        // on the human's clip. Neither operation may escape.
        let unsafe_tx = edit(
            &format!("blocked_{round}"),
            base,
            vec![actions[1].op(), actions[0].op()],
        );
        assert_eq!(
            session
                .commit_in_run(&first, &unsafe_tx, &runs[0])
                .unwrap_err()
                .code,
            ErrorCode::RevisionConflict
        );
        blocked += 1;
        if round % 13 == 0 {
            let agent = &second.grant;
            status(json!({"command":"pause","actor":agent.actor,"runId":runs[1]}));
            assert_eq!(
                session
                    .commit_in_run(agent, &txs[2], &runs[1])
                    .unwrap_err()
                    .code,
                ErrorCode::PermissionDenied
            );
            blocked += 1;
            status(json!({"command":"resume","actor":agent.actor,"runId":runs[1]}));
        }
        assert!(session.preview_head(&human, "main").unwrap().as_ref() == &model);
        let save = |n: usize| {
            let result = if n == 0 {
                session.commit_tx(&human, &txs[0])
            } else {
                session.commit_in_run(editors[n], &txs[n], &runs[n - 1])
            };
            let rc =
                result.unwrap_or_else(|e| panic!("seed {seed} round {round} writer {n}: {e:?}"));
            assert_eq!(rc.actor, editors[n].actor);
            assert_eq!(rc.run_id.as_ref(), n.checked_sub(1).map(|i| &runs[i]));
            (n, rc)
        };
        // Force both orders as well as letting three concurrent saves race.
        let gate = Barrier::new(4);
        let mut saved = match round % 6 {
            0 => [save(0), save(1), save(2)],
            1 => [save(1), save(2), save(0)],
            _ => std::thread::scope(|scope| {
                let writers = [0, 1, 2].map(|n| {
                    scope.spawn({
                        let gate = &gate;
                        let save = &save;
                        move || {
                            gate.wait();
                            save(n)
                        }
                    })
                });
                gate.wait();
                let frame = session.preview_head(&human, "main").unwrap();
                if round % 9 == 2 {
                    let i = (round / 9) % baseline.len();
                    assert_eq!(
                        draw(&frame, i as i64),
                        baseline[i],
                        "viewer at r{}",
                        frame.revision
                    );
                }
                let results = writers.map(|w| w.join().unwrap());
                let digest = digest_serialize(&*frame).unwrap();
                if frame.revision == base {
                    assert_eq!(digest, digest_serialize(&*before).unwrap());
                } else {
                    assert_eq!(
                        digest,
                        results
                            .iter()
                            .find(|(_, rc)| rc.revision == frame.revision)
                            .unwrap()
                            .1
                            .result_digest
                    );
                }
                results
            }),
        };
        status(json!({"command":"end","gestureId":gesture}));
        saved.sort_by_key(|(_, rc)| rc.revision);
        for (i, (n, rc)) in saved.iter().enumerate() {
            assert_eq!(rc.rebased_from, (i != 0).then_some(base));
            if *n == 0 && i > 0 {
                reordered += 1;
            }
            actions[*n].apply(&mut model, base + i as i64 + 1);
            verify(&model, rc, seed, round);
        }
        if round % 5 == 0 {
            let n = 1 + pick(2);
            let replay = save(n).1;
            assert_eq!(replay, saved.iter().find(|(i, _)| *i == n).unwrap().1);
            retries += 1;
        }
        let event_status = status(json!({"command":"status","sinceEvent":cursor}));
        let events = event_status["events"].as_array().unwrap();
        let commits: Vec<_> = events
            .iter()
            .filter(|e| e["event"] == "edit.committed")
            .collect();
        assert_eq!(commits.len(), 3);
        for (event, (n, rc)) in commits.iter().zip(&saved) {
            assert_eq!(event["transactionId"], rc.transaction_id);
            assert_eq!(event["revision"], rc.revision);
            if *n == 0 {
                assert_eq!(event["gestureId"], *gesture);
            }
        }
        assert!(!events.iter().any(|e| e["event"] == "edit.cancelled"));
        if round % 11 == 0 {
            let undo = session
                .step_history(&human, "main", false, model.revision)
                .unwrap();
            Change::Tail(id, start + length).apply(&mut model, base + 4);
            verify(&model, &undo, seed, round);
            let redo = session
                .step_history(&human, "main", true, model.revision)
                .unwrap();
            actions[0].apply(&mut model, base + 5);
            verify(&model, &redo, seed, round);
            undos += 1;
        }
        if round % 4 == 0 {
            let duplicate = round % 12 == 0;
            let winner = race_batches(
                session,
                [&first, &second.grant],
                &mut model,
                round,
                duplicate,
            );
            verify(&model, &winner, seed, round);
            let after =
                status(json!({"command":"status","sinceEvent":event_status["eventCursor"]}));
            let commits = after["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["event"] == "edit.committed" && e["revision"] == winner.revision)
                .collect::<Vec<_>>();
            assert_eq!(commits.len(), 1);
            assert_eq!(commits[0]["transactionId"], winner.transaction_id);
            if duplicate {
                duplicates += 1;
            } else {
                collisions += 1;
            }
        }
        assert_eq!(
            before.sequences["main"].clips[&format!("c{h}")].length,
            length
        );
        assert!(
            session.preview_head(&human, "main").unwrap().as_ref() == &model,
            "seed {seed}, round {round}"
        );
        assert_eq!(
            emitted.lock().unwrap().len(),
            (model.revision - initial) as usize,
            "duplicate or missing desktop event at round {round}"
        );
    }
    let mut actual = emitted.lock().unwrap().clone();
    actual.sort_unstable();
    assert_eq!(actual, ((initial + 1)..=model.revision).collect::<Vec<_>>());
    session.flush_pending().unwrap();
    let path = session.project_file().unwrap().to_owned();
    let db = s.host.dir.join("test.sqlite");
    drop(second);
    drop(s);
    let disk: Project = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert!(disk == model, "portable project differs from final edit");
    let reopened = SessionHost::open(&db, None, Some(path)).unwrap();
    let h = reopened.local_reviewer();
    assert!(
        reopened.preview_head(&h, "main").unwrap().as_ref() == &model,
        "journal differs from final edit"
    );
    assert_eq!(
        control(&reopened, &h, json!({"command":"status"}))["participants"],
        json!([])
    );
    eprintln!("seed={seed} rounds={rounds} clips={count} saves={} rebased_human={reordered} blocked={blocked} collisions={collisions} duplicate_races={duplicates} replays={retries} undo_redo_pairs={undos} rendered_checks={frames} elapsed={:?}", model.revision-initial,start.elapsed());
    drop(reopened);
    drop(package);
}

#[test]
fn collaboration_simulates_shared_timeline() {
    run(6203, 12, 8, false);
}

#[test]
#[ignore = "long running shared timeline and playback test"]
fn collaboration_soak() {
    let param = |key: &str, default: usize| {
        std::env::var(key)
            .map(|s| s.parse().unwrap())
            .unwrap_or(default)
    };
    run(
        param("OVP_SIM_SEED", 6203) as u64,
        param("OVP_SIM_ROUNDS", 1000),
        param("OVP_SIM_CLIPS", 24),
        cfg!(target_os = "macos"),
    );
}

// Hold the grant exactly as a request accepted by the relay may do while
// preparing a large edit. The editor disconnects it before the writer runs.
#[test]
fn collaboration_disconnect_cuts_off_pending_writes() {
    let s = fixture(4);
    let session = &s.host.session;
    let a = session
        .paired_client(&s.pairing, Some(&s.agent.binding))
        .unwrap();
    let h = session.local_reviewer();
    let rev = session.preview_head(&h, "main").unwrap().revision;
    session.branch_create(&a, "draft", "main", None).unwrap();
    let original = edit("pending", rev, vec![Change::Position("c1".into(), 70).op()]);
    let mut draft = original.clone();
    draft.branch_id = "draft".into();
    let import = session.import_activity(&a, "draft").unwrap();
    session.validate_tx(&a, &draft).unwrap();
    session.unpair_id(&s.pairing).unwrap();
    fn denied<T>(result: Result<T, ovp_format::OvpError>) {
        assert_eq!(
            result.err().map(|e| e.code),
            Some(ErrorCode::PermissionDenied)
        );
    }
    denied(session.commit_tx(&a, &original));
    denied(session.commit_tx(&a, &draft));
    denied(session.stage_proposal(&a, "stale", "proposal", &original));
    denied(session.branch_create(&a, "late", "main", None));
    denied(session.check_import(&a, &import));
    denied(session.schema_version(&a));
    denied(session.preview_head(&a, "main"));
    denied(session.preview_head(&a, "draft"));
    denied(session.validate_tx(&a, &draft));
    denied(session.put_note(&a, "note", "stale", rev));
    denied(session.claim_range(&a, "main", rev, 0, 10, 60));
    denied(session.collaboration_request(&a, "draft", &json!({"command":"status"})));
    assert_eq!(session.preview_head(&h, "main").unwrap().revision, rev);
    assert_eq!(session.preview_head(&h, "draft").unwrap().revision, rev);
}

// The desktop bridge can receive a request, then the human switches cuts
// before that request takes its turn in the session writer.
#[test]
fn collaboration_cut_switch_rechecks_requests_already_in_dispatch() {
    let s = fixture(4);
    let session = &s.host.session;
    let grant = session
        .paired_client(&s.pairing, Some(&s.agent.binding))
        .unwrap();
    let human = session.local_reviewer();
    let base = session.preview_head(&human, "main").unwrap().revision;
    let tx = edit("queued", base, vec![Change::Position("c1".into(), 70).op()]);
    for branch in ["draft", "other"] {
        session.branch_create(&grant, branch, "main", None).unwrap();
    }
    let activity = session.import_activity(&grant, "main").unwrap();
    session.validate_tx(&grant, &tx).unwrap();
    s.host.set_original_access(false, Some("draft"));
    for branch in ["main", "other", "draft"] {
        let mut draft = tx.clone();
        draft.branch_id = branch.into();
        let line = json!({"jsonrpc":"2.0","id":42,"method":"tools/call","params":{
            "name":"project_commit","arguments":{"transaction":draft}
        }})
        .to_string();
        let response = s.host.dispatch(&s.pairing, &grant, &line).unwrap().unwrap();
        let allowed = branch == "draft";
        assert_eq!(
            response["result"]["isError"], !allowed,
            "{branch} {response}"
        );
        assert_eq!(
            session.preview_head(&human, branch).unwrap().revision,
            base + i64::from(allowed)
        );
    }
    assert_eq!(
        session.check_import(&grant, &activity).unwrap_err().code,
        ErrorCode::PermissionDenied
    );
    // Older editors pause Original without providing a viewed draft ID.
    // Publishing a cut and its initial edit must still check the source.
    s.host.set_automatic_access(false);
    let mut copy = tx.clone();
    copy.branch_id = "derived".into();
    assert_eq!(
        session
            .branch_create_with_commit(&grant, "main", &copy)
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied
    );
    assert!(!session
        .inspect(&human, "main")
        .unwrap()
        .branches
        .contains(&copy.branch_id));
    s.host.set_original_access(true, None);
    session.commit_tx(&grant, &tx).unwrap();
}

// Follow a Trusted agent on its own draft. Race both the human edit and
// the later decision to switch away, including the real MCP request path.
#[test]
fn collaboration_watched_draft_keeps_both_edits_and_stops_on_switch() {
    let s = Studio::new(AccessMode::Trusted);
    let session = &s.host.session;
    let h = session.local_reviewer();
    let head = |cut| session.preview_head(&h, cut).unwrap();
    let original = head("main");
    for cut in ["rough", "other"] {
        let created = s.call(
            "branch_create",
            json!({"projectId":"film","branchId":cut,"fromBranchId":"main"}),
        );
        assert_eq!(created["branchId"], cut);
    }
    let watch = |cut| s.host.set_original_access(false, Some(cut));
    watch("rough");
    let asset = s.import("rough")["assets"][0]["assetId"].clone();
    let mut setup = s.edit(&asset, "rough", 1);
    let ops = setup["transaction"]["operations"].as_array_mut().unwrap();
    let mut ending = ops[0].clone();
    ending["clipId"] = json!("ending");
    ending["clip"]["start"] = json!(64);
    ops.push(ending);
    assert_eq!(s.call("project_commit", setup)["revision"], 2);
    let scope = json!({"projectId":"film","branchId":"rough"});
    let run = s.call("activity_update", scope)["runId"].clone();
    assert!(run.is_string());
    let mut expected = (*head("rough")).clone();
    let draft = |id: &str, rev: i64, action: &Change| {
        let mut tx = edit(id, rev, vec![action.op()]);
        tx.branch_id = "rough".into();
        tx
    };
    let submit = |tx: &Transaction| s.call("project_commit", json!({"transaction":tx,"runId":run}));
    for round in 0..12 {
        let base = expected.revision;
        let trim = Change::Tail("shot".into(), 5 + round % 2);
        let change = Change::Position("ending".into(), 68 + round % 2);
        let drag = draft(&format!("trim_{round}"), base, &trim);
        let move_tx = draft(&format!("move_{round}"), base, &change);
        let id = &drag.transaction_id;
        session
            .collaboration_request(
                &h,
                "rough",
                &json!({"command":"begin","clipIds":["shot"],"gestureId":id,"transactionId":id}),
            )
            .unwrap();
        let gate = Barrier::new(2);
        let (human, owner) = std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                gate.wait();
                submit(&move_tx)
            });
            gate.wait();
            let human = session.commit_tx(&h, &drag).unwrap();
            (human, worker.join().unwrap())
        });
        session
            .collaboration_request(&h, "rough", &json!({"command":"end","gestureId":id}))
            .unwrap();
        let mut saved = [
            human.revision,
            owner["revision"]
                .as_i64()
                .unwrap_or_else(|| panic!("{owner}")),
        ];
        saved.sort_unstable();
        assert_eq!(saved, [base + 1, base + 2]);
        assert_eq!(owner["runId"], run);
        trim.apply(&mut expected, base + 1);
        change.apply(&mut expected, base + 2);
        assert_eq!(*head("rough"), expected);

        // Either the save is already visible when the switch returns, or
        // access is denied. No new save may appear after the switch.
        let late = Change::Position("ending".into(), 76);
        let queued = draft(&format!("late_{round}"), base + 2, &late);
        let gate = Barrier::new(2);
        let (at_switch, reply) = std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                gate.wait();
                submit(&queued)
            });
            gate.wait();
            watch("other");
            (head("rough"), worker.join().unwrap())
        });
        if reply["revision"] == base + 3 {
            assert_eq!(reply["runId"], run);
            late.apply(&mut expected, base + 3);
        } else {
            assert!(
                matches!(
                    reply["code"].as_str(),
                    Some("CUT_MISMATCH" | "PERMISSION_DENIED")
                ),
                "{reply}"
            );
        }
        assert_eq!(*at_switch, expected);
        assert_eq!(submit(&queued)["code"], "CUT_MISMATCH");
        assert_eq!(*head("rough"), expected);
        assert_eq!(head("main"), original);
        assert_eq!(head("other"), original);
        watch("rough");
    }
}
