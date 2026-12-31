//! Volatile presence belongs to the open editor. Revision cursors, in contrast,
//! follow the durable parent chain and survive reconnects and editor restarts.
mod coordination;
mod events;
use super::*;
use ovp_store::EditGuards;
use serde_json::{json, Value};
use std::time::{Duration as Lease, Instant};

#[derive(Default)]
pub(super) struct Collaboration(BTreeMap<String, Cut>);
#[derive(Default)]
struct Cut {
    events: events::Events,
    // Shared with the store, only while agents are watching specific inputs.
    observed: Option<Arc<Project>>,
    agents: BTreeMap<String, Activity>,
    gestures: BTreeMap<String, Gesture>,
    // Keep cancellation separate from a task's lease so Resume cannot
    // resurrect a cancelled batch waiting for a local approval.
    import_cancellations: BTreeMap<String, u64>,
}
/// A local import retains its original attribution through task changes.
/// Access and the editor's controls are checked independently at save time.
#[derive(Clone)]
pub struct ImportActivity {
    actor: String,
    branch: String,
    cancellations: u64,
    checkpoint_revision: Option<i64>,
    run_id: Option<String>,
}
struct Gesture {
    transaction_id: Option<String>,
    saved: bool,
    ids: BTreeSet<String>,
    expires: Instant,
}
const TASK_IDLE_SECS: u64 = 300;
const MAX_TASK_SECS: u64 = 1800;
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClipPreview {
    clip_id: String,
    track_id: String,
    start_frame: i64,
    end_frame: i64,
}

struct Activity {
    color_index: u8,
    paired: bool,
    preview: Vec<ClipPreview>,
    renewal: Lease,
    reserved_until: Instant,
    pairing: String,
    valid_until: DateTime<Utc>,
    expires: Instant,
    run: String,
    checkpoint: i64,
    task: String,
    progress: Option<f64>,
    ids: BTreeSet<String>,
    range: Option<(i64, i64)>,
    reserved: bool,
    // Cleared only by an explicit inspection of the new revision.
    targets_changed: bool,
    // Keep the floor across heartbeats, re-reservation and acknowledgement.
    minimum_base_revision: Option<i64>,
    paused: bool,
    cancelled: bool,
}

impl Activity {
    fn targets(&self) -> EditGuards {
        EditGuards {
            clips: self.ids.clone(),
            ranges: self.range.into_iter().collect(),
            ..Default::default()
        }
    }
}

fn invalid(msg: &str) -> OvpError {
    OvpError::new(ErrorCode::InvalidInput, msg)
}
fn denied() -> OvpError {
    OvpError::new(
        ErrorCode::PermissionDenied,
        "This action isn't available to this participant.",
    )
}
fn paused() -> OvpError {
    OvpError::new(
        ErrorCode::PermissionDenied,
        "The editor paused this agent on this cut.",
    )
}

impl Cut {
    // Keep existing colors fixed as people join and leave. Use a distinct
    // Studio track color for each of the first six simultaneous participants.
    fn color_index(&self, actor: &str) -> u8 {
        if let Some(a) = self.agents.get(actor) {
            return a.color_index;
        }
        let hash = actor.bytes().fold(2166136261u32, |n, byte| {
            (n ^ u32::from(byte)).wrapping_mul(16777619)
        });
        let mut counts = [0; 6];
        for a in self.agents.values() {
            counts[usize::from(a.color_index)] += 1;
        }
        (0..6)
            .map(|i| (i + (hash % 6) as u8) % 6)
            .min_by_key(|&i| counts[usize::from(i)])
            .unwrap()
    }

    fn expire(&mut self, now: Instant) {
        let utc = Utc::now();
        self.gestures.retain(|id, g| {
            if g.expires <= now && !g.saved {
                self.events.gesture("edit.cancelled", id, &g.ids);
            }
            g.expires > now
        });
        // An agent cannot wait out a human pause or reacquire it via a heartbeat.
        self.agents.retain(|actor, a| {
            if a.valid_until <= utc || (!a.paused && a.expires <= now) {
                self.events.push(
                    "agent.activity",
                    actor,
                    json!({"action":"expired","runId":a.run}),
                );
                return false;
            }
            if a.reserved && a.reserved_until <= now {
                a.reserved = false;
                self.events.activity(actor, a, "reservationExpired");
            }
            true
        });
        if self.agents.is_empty() {
            self.observed = None;
        }
    }
    // Compute the complete set first. An invalid range must never yield
    // half of the reservations and then fail to register the gesture.
    fn yield_to_editor(&mut self, project: &Project, ids: &BTreeSet<String>) -> OvpResult<()> {
        let gesture = EditGuards {
            clips: ids.clone(),
            ..Default::default()
        };
        let mut affected = Vec::new();
        for (actor, a) in &self.agents {
            if (a.reserved || !a.preview.is_empty()) && gesture.overlaps(&a.targets(), project)? {
                affected.push(actor.clone());
            }
        }
        for actor in affected {
            let a = self.agents.get_mut(&actor).unwrap();
            let action = if a.reserved {
                "reservationYielded"
            } else {
                "previewCleared"
            };
            a.reserved = false;
            a.preview.clear();
            self.events.activity(&actor, a, action);
        }
        Ok(())
    }

    fn human_clips(&self) -> BTreeSet<&String> {
        self.gestures.values().flat_map(|g| &g.ids).collect()
    }
    fn participants(&self, now: Instant, rev: i64, human: bool) -> Vec<Value> {
        self.agents.iter().map(|(actor,a)| {
            let label = actor.strip_prefix("agent_").and_then(|name|name.rsplit_once('_'))
                .map(|(name, suffix)|format!("{} · {}",name.replace('_', " "),suffix.chars().take(4).collect::<String>()))
                .unwrap_or_else(||actor.clone());
            let mut value = json!({"actor":actor,"label":label,"task":a.task,"clipIds":a.ids,"paused":a.paused,"cancelled":a.cancelled,
                "reserved":a.reserved,"targetsChanged":a.targets_changed,"checkpointRevision":a.checkpoint,"runId":a.run,
                "expiresInMs":a.expires.saturating_duration_since(now).as_millis(),
                "reservationExpiresInMs":if a.reserved {a.reserved_until.saturating_duration_since(now).as_millis()} else {0}});
            if let Some(rev) = a.minimum_base_revision {
                value["minimumBaseRevision"] = json!(rev);
            }
            value["colorIndex"] = json!(a.color_index);
            value["preview"] = json!(a.preview);
            if !a.preview.is_empty() {
                value["previewRevision"] = json!(rev);
            }
            if human && a.paired {
                value["pairingId"] = json!(a.pairing);
            }
            if let Some(progress) = a.progress {
                value["progress"] = json!(progress);
            }
            if let Some((lo,hi)) = a.range {
                value["startFrame"] = json!(lo);
                value["endFrame"] = json!(hi);
            }
            value
        }).collect()
    }

    fn guards(&self, actor: &str) -> EditGuards {
        let mut guards = EditGuards::default();
        if actor == "human" {
            return guards;
        }
        for g in self.gestures.values() {
            guards.clips.extend(g.ids.iter().cloned());
        }
        for (key, a) in &self.agents {
            if key == actor {
                guards.paused = a.paused;
                guards.minimum_base_revision = a.minimum_base_revision;
                guards.run_id = Some(a.run.clone());
                guards.checkpoint_revision = Some(a.checkpoint);
            } else if a.reserved {
                guards.clips.extend(a.ids.iter().cloned());
                guards.ranges.extend(a.range);
            }
        }
        guards
    }
}
impl Collaboration {
    // A successful edit is proof of activity. Keep the undo group alive
    // without silently extending the agent's exclusive reservation.
    pub(super) fn renew_commit(&mut self, branch: &str, rc: &Receipt) {
        if let Some(a) = self
            .0
            .get_mut(branch)
            .and_then(|c| c.agents.get_mut(&rc.actor))
        {
            if !a.paused && Some(&a.run) == rc.run_id.as_ref() {
                a.expires = Instant::now() + a.renewal;
            }
        }
    }

    pub(super) fn revoke(&mut self, pairing: &str) {
        for cut in self.0.values_mut() {
            cut.agents.retain(|actor, a| {
                if a.pairing != pairing {
                    return true;
                }
                cut.events.push(
                    "agent.activity",
                    actor,
                    json!({"action":"revoked","runId":a.run}),
                );
                false
            });
            if cut.agents.is_empty() {
                cut.observed = None;
            }
        }
    }
    pub(super) fn guards(&mut self, branch: &str, grant: &Grant) -> EditGuards {
        let Some(cut) = self.0.get_mut(branch) else {
            return EditGuards::default();
        };
        cut.expire(Instant::now());
        cut.guards(&grant.actor)
    }
    fn cancellations(&self, branch: &str, actor: &str) -> u64 {
        self.0
            .get(branch)
            .and_then(|cut| cut.import_cancellations.get(actor))
            .copied()
            .unwrap_or(0)
    }

    pub(super) fn import_guards(
        &mut self,
        branch: &str,
        grant: &Grant,
        activity: &ImportActivity,
    ) -> OvpResult<EditGuards> {
        if activity.branch != branch || activity.actor != grant.actor {
            return Err(denied());
        }
        if self.cancellations(branch, &grant.actor) != activity.cancellations {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "The editor cancelled this import.",
            ));
        }
        let mut guards = self.guards(branch, grant);
        if guards.paused {
            return Err(paused());
        }
        // An approved media import does not depend on timeline analysis.
        guards.minimum_base_revision = None;
        guards.run_id.clone_from(&activity.run_id);
        guards.checkpoint_revision = activity.checkpoint_revision;
        Ok(guards)
    }
    pub(super) fn check_running(&mut self, branch: &str, grant: &Grant) -> OvpResult<()> {
        if self.guards(branch, grant).paused {
            Err(paused())
        } else {
            Ok(())
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    #[serde(rename = "action")]
    _action: Option<String>,
    command: String,
    actor: Option<String>,
    project_id: Option<String>,
    gesture_id: Option<String>,
    transaction_id: Option<String>,
    clip_ids: Option<Vec<String>>,
    preview: Option<Vec<ClipPreview>>,
    preview_revision: Option<i64>,
    start_frame: Option<i64>,
    end_frame: Option<i64>,
    ttl_seconds: Option<u64>,
    task: Option<String>,
    progress: Option<f64>,
    since_revision: Option<i64>,
    since_event: Option<String>,
    run_id: Option<String>,
    expected_revision: Option<i64>,
    reservation_only: Option<bool>,
    selection: Option<String>,
    confirmation: Option<String>,
    revision: Option<i64>,
    apply: Option<bool>,
}

impl SessionHost {
    pub fn import_activity(&self, grant: &Grant, branch: &str) -> OvpResult<ImportActivity> {
        self.authorize_branch(grant, branch)?;
        let mut live = self.collaboration.lock().unwrap();
        let guards = live.guards(branch, grant);
        if guards.paused {
            return Err(paused());
        }
        Ok(ImportActivity {
            actor: grant.actor.clone(),
            branch: branch.into(),
            cancellations: live.cancellations(branch, &grant.actor),
            run_id: guards.run_id,
            checkpoint_revision: guards.checkpoint_revision,
        })
    }

    pub fn check_import(&self, grant: &Grant, activity: &ImportActivity) -> OvpResult<()> {
        self.authorize_branch(grant, &activity.branch)?;
        self.collaboration
            .lock()
            .unwrap()
            .import_guards(&activity.branch, grant, activity)?;
        Ok(())
    }

    pub fn activity_paused(&self, grant: &Grant, branch: &str) -> bool {
        self.collaboration
            .lock()
            .unwrap()
            .guards(branch, grant)
            .paused
    }

    /// All callers, including the native clients, use the same store -> presence
    /// lock order as commit_edit. No I/O to the client while either is held.
    pub fn collaboration_request(
        &self,
        grant: &Grant,
        branch: &str,
        args: &Value,
    ) -> OvpResult<Value> {
        let r: Request =
            serde_json::from_value(args.clone()).map_err(|e| invalid(&e.to_string()))?;
        self.collaborate(grant, branch, r, None)
    }

    fn collaborate(
        &self,
        grant: &Grant,
        branch: &str,
        r: Request,
        inspection: Option<&Transaction>,
    ) -> OvpResult<Value> {
        if r.project_id
            .as_ref()
            .is_some_and(|id| id != &grant.project_id)
        {
            return Err(OvpError::new(
                ErrorCode::Scope,
                "Different project. Inspect again.",
            ));
        }
        let human = grant.actor == "human";
        let command = r.command.as_str();
        if command == "recovery" {
            if !human {
                return Err(denied());
            }
            let apply = r.apply.unwrap_or(false);
            let confirmation = if apply {
                Some(
                    r.confirmation
                        .as_deref()
                        .ok_or_else(|| invalid("Preview the recovery first."))?,
                )
            } else {
                None
            };
            let store = self.store.lock().unwrap();
            grant.check(store.project_id(), Some(branch), Capability::Revert)?;
            if let Some(pf) = &self.project_file {
                store.ensure_portable_current(pf)?;
            }
            let response = store.review_recovery(
                branch,
                r.expected_revision
                    .ok_or_else(|| invalid("Supply expectedRevision."))?,
                r.selection
                    .as_deref()
                    .ok_or_else(|| invalid("Choose a recovery action."))?,
                r.revision,
                confirmation,
                &grant.actor,
            )?;
            if apply {
                let rc: Receipt = serde_json::from_value(response.clone())
                    .map_err(|_| invalid("Invalid recovery receipt."))?;
                self.collaboration
                    .lock()
                    .unwrap()
                    .recorded(&store, branch, &rc, None);
                if branch == "main" {
                    if let Some(pf) = &self.project_file {
                        self.save_committed(&store, pf);
                    }
                }
                drop(store);
                self.emit(SessionEvent::ProjectChanged {
                    parent_revision: rc.previous_revision,
                    revision: rc.revision,
                    branch: branch.into(),
                    paths: rc.paths,
                });
            }
            return Ok(response);
        }
        if command == "revert" && human && branch == "main" {
            let selection = match r.selection.as_deref() {
                Some("audio") => ovp_store::RunSelection::AudioMix,
                Some("revision") => ovp_store::RunSelection::Revision(
                    r.revision.ok_or_else(|| invalid("Supply revision."))?,
                ),
                _ => return Err(invalid("Choose audio or one revision.")),
            };
            let run = r.run_id.ok_or_else(|| invalid("Supply runId."))?;
            let expected = r
                .expected_revision
                .ok_or_else(|| invalid("Supply expectedRevision."))?;
            return Ok(json!(self.revert_selected(
                grant,
                (&run, selection),
                expected,
                r.apply.unwrap_or(false),
                None
            )?));
        }
        let store = self.store.lock().unwrap();
        let state = Self::branch_status_locked(&store, grant, branch)?;
        if grant.desktop_client.is_some()
            && !store
                .pairings()?
                .contains(&ovp_format::sha256_hex(grant.token.as_bytes()))
        {
            return Err(denied());
        }
        let p = store.shared_head(branch)?;
        let rev = p.revision;
        if command == "changes" {
            let since = r
                .since_revision
                .filter(|n| *n >= 0)
                .ok_or_else(|| invalid("Supply sinceRevision from your last inspection."))?;
            let mut changes = Vec::new();
            let mut cursor = since;
            if since != rev {
                // history_list returns the last 100 ancestors in chronological order.
                // Global revision numbers need not be contiguous across cuts.
                for rc in store.history_list(branch, None, 100)? {
                    if rc.previous_revision == cursor {
                        cursor = rc.revision;
                        let count = rc.path_count.unwrap_or(rc.paths.len());
                        changes.push(json!({"actor":rc.actor,"previousRevision":rc.previous_revision,
                            "revision":rc.revision,"paths":rc.paths.iter().take(64).collect::<Vec<_>>(),
                            "pathsTruncated":count>rc.paths.len().min(64),"runId":rc.run_id}));
                    }
                }
            }
            if cursor != rev {
                changes.clear();
            }
            let mut live = self.collaboration.lock().unwrap();
            let cut = live.0.entry(branch.into()).or_default();
            cut.observe(&store, branch, rev)?;
            cut.expire(Instant::now());
            let mut response = json!({"projectId":p.project_id,"branchId":branch,"revision":rev,
                "changes":changes,"resyncRequired":cursor!=rev,"branchStatus":state});
            cut.events.attach(&mut response, r.since_event.as_deref());
            if response["eventsResyncRequired"] == true {
                response["resyncRequired"] = json!(true);
            }
            if let Some(tx) = inspection {
                return cut.inspect(&store, grant, tx, r.run_id.as_deref(), response);
            }
            return Ok(response);
        }
        if command == "preview" && !human {
            let run = r.run_id.ok_or_else(|| invalid("Supply runId."))?;
            let revision = r
                .expected_revision
                .ok_or_else(|| invalid("Supply expectedRevision."))?;
            let selection = match (r.selection.as_deref(), r.revision) {
                (None | Some("run"), None) => ovp_store::RunSelection::All,
                (Some("audio"), None) => ovp_store::RunSelection::AudioMix,
                (Some("revision"), Some(n)) => ovp_store::RunSelection::Revision(n),
                _ => {
                    return Err(invalid(
                        "Choose run, audio, or revision with a revision number.",
                    ))
                }
            };
            return store.preview_agent_recovery(branch, revision, &run, selection, &grant.actor);
        }
        let now = Instant::now();
        let mut live = self.collaboration.lock().unwrap();
        let cut = live.0.entry(branch.into()).or_default();
        cut.observe(&store, branch, rev)?;
        cut.expire(now);
        let sequence = p
            .sequences
            .get(&p.main_sequence_id)
            .ok_or_else(|| invalid("Missing active sequence."))?;
        let clips = |items: Vec<String>| -> OvpResult<BTreeSet<String>> {
            if items.len() > 256 || items.iter().any(|id| !sequence.clips.contains_key(id)) {
                return Err(invalid(
                    "Supply up to 256 existing clip IDs on the current sequence.",
                ));
            }
            Ok(items.into_iter().collect())
        };
        let gesture = || {
            r.gesture_id
                .as_ref()
                .filter(|id| !id.is_empty() && id.len() <= 100)
                .ok_or_else(|| invalid("Missing gestureId."))
        };
        match command {
            "status" => {
                if human && r.gesture_id.is_some() {
                    if let Some(g) = cut.gestures.get_mut(gesture()?) {
                        g.expires = now + Lease::from_secs(10);
                    }
                }
            }
            "begin" if human && state == "active" => {
                let ids = clips(r.clip_ids.unwrap_or_default())?;
                if ids.is_empty() {
                    return Err(invalid("Select a clip first."));
                }
                let id = gesture()?;
                if let Some(tx) = &r.transaction_id {
                    if !ovp_format::is_valid_id(tx)
                        || cut
                            .gestures
                            .iter()
                            .any(|(other, g)| other != id && g.transaction_id.as_ref() == Some(tx))
                    {
                        return Err(invalid("Use a unique transactionId for this gesture."));
                    }
                }
                if let Some(g) = cut.gestures.get(id) {
                    if g.transaction_id != r.transaction_id {
                        return Err(invalid("A gesture cannot change transactions."));
                    }
                }
                if cut.gestures.get(id).is_none_or(|g| g.ids != ids) {
                    cut.yield_to_editor(&p, &ids)?;
                    cut.events.gesture("edit.started", id, &ids);
                }
                let saved = cut
                    .gestures
                    .get(id)
                    .is_some_and(|g| g.saved && g.ids == ids);
                cut.gestures.insert(
                    id.clone(),
                    Gesture {
                        transaction_id: r.transaction_id,
                        saved,
                        ids,
                        expires: now + Lease::from_secs(10),
                    },
                );
            }
            "end" if human => {
                let id = gesture()?;
                if let Some(g) = cut.gestures.remove(id) {
                    if !g.saved {
                        cut.events.gesture("edit.cancelled", id, &g.ids);
                    }
                }
            }
            "pause" | "resume" | "cancel" if human => {
                let actor = r.actor.as_ref().ok_or_else(|| invalid("Supply actor."))?;
                let a = cut
                    .agents
                    .get_mut(actor)
                    .ok_or_else(|| invalid("Activity ended."))?;
                if r.run_id.as_deref() != Some(a.run.as_str()) {
                    return Err(OvpError::new(
                        ErrorCode::RevisionConflict,
                        "The agent started a different task. Check its current status.",
                    ));
                }
                if command == "resume" && a.cancelled {
                    cut.events.push(
                        "agent.activity",
                        actor,
                        json!({"action":"resume","runId":a.run}),
                    );
                    cut.agents.remove(actor);
                } else {
                    a.preview.clear();
                    a.paused = command != "resume";
                    a.reserved = false;
                    a.expires = now + a.renewal;
                    if command == "cancel" {
                        *cut.import_cancellations.entry(actor.clone()).or_default() += 1;
                        if !a.cancelled {
                            cut.events
                                .push("edit.cancelled", actor, json!({"runId":a.run}));
                        }
                        a.cancelled = true;
                        a.task = "Cancelled · edits paused".into();
                        a.ids.clear();
                        a.progress = None;
                        a.range = None;
                    }
                    cut.events.activity(actor, a, command);
                }
            }
            "update" | "reserve" | "release" if !human && state == "active" => {
                grant.check(&p.project_id, Some(branch), Capability::Compile)?;
                let actor = &grant.actor;
                let old = cut.agents.get(actor);
                let pairing = ovp_format::sha256_hex(grant.token.as_bytes());
                if old.is_some_and(|a| a.pairing != pairing) {
                    return Err(denied());
                }
                if r.run_id
                    .as_ref()
                    .is_some_and(|run| old.is_none_or(|a| a.run != *run))
                {
                    return Err(OvpError::new(
                        ErrorCode::RevisionConflict,
                        "Activity expired or changed. Inspect again.",
                    ));
                }
                if old.is_some_and(|a| a.paused) {
                    return Err(paused());
                }
                if command == "release" {
                    if r.reservation_only == Some(true) {
                        if let Some(a) = cut.agents.get_mut(actor).filter(|a| a.reserved) {
                            a.reserved = false;
                            a.preview.clear();
                            cut.events.activity(actor, a, "reservationReleased");
                        }
                    } else if let Some(a) = cut.agents.remove(actor) {
                        cut.events.push(
                            "agent.activity",
                            actor,
                            json!({"action":"release","runId":a.run}),
                        );
                    }
                } else {
                    if r.expected_revision.is_some_and(|expected| expected != rev) {
                        return Err(OvpError::new(ErrorCode::RevisionConflict,
                            "The cut changed. Inspect the current revision before updating your targets.")
                            .with_current_revision(rev));
                    }
                    let ttl = r.ttl_seconds.unwrap_or(TASK_IDLE_SECS);
                    if !(1..=MAX_TASK_SECS).contains(&ttl)
                        || r.progress.is_some_and(|x| !(0.0..=1.0).contains(&x))
                    {
                        return Err(invalid("Use 1–1800 seconds and progress from 0 to 1."));
                    }
                    let task = r
                        .task
                        .or_else(|| old.map(|a| a.task.clone()))
                        .unwrap_or_else(|| "Editing".into());
                    if task.trim().is_empty()
                        || task.chars().count() > 160
                        || task.chars().any(char::is_control)
                    {
                        return Err(invalid("Use a single line of up to 160 characters."));
                    }
                    let targets =
                        r.clip_ids.is_some() || r.start_frame.is_some() || r.end_frame.is_some();
                    let ids = if targets {
                        clips(r.clip_ids.unwrap_or_default())?
                    } else {
                        old.map(|a| a.ids.clone()).unwrap_or_default()
                    };
                    if r.expected_revision.is_some()
                        && ids.iter().any(|id| !sequence.clips.contains_key(id))
                    {
                        return Err(invalid(
                            "A targeted clip was removed. Supply the updated clipIds.",
                        ));
                    }
                    let range = match (r.start_frame, r.end_frame) {
                        (Some(a), Some(b)) if a >= 0 && b > a && b <= ovp_time::MAX_SAFE_INT => {
                            // The same bounds must also be representable on audio lanes.
                            frame_sample(b, Rational::from_wire_positive(sequence.fps)?)?;
                            Some((a, b))
                        }
                        (None, None) if !targets => old.and_then(|a| a.range),
                        (None, None) => None,
                        _ => return Err(invalid("Supply a non-empty half-open frame range.")),
                    };
                    // A preview is a display hint from the agent. It never
                    // changes the project, its bounds or the reservation.
                    let preview = match r.preview {
                        Some(items) if !items.is_empty() => {
                            if r.preview_revision != Some(rev) {
                                return Err(OvpError::new(ErrorCode::RevisionConflict,
                                    "Inspect the cut and send previewRevision for the current revision."));
                            }
                            let mut seen = BTreeSet::new();
                            if items.len() > 24 {
                                return Err(invalid("Preview up to 24 clips at once."));
                            }
                            for item in &items {
                                let valid = ids.contains(&item.clip_id)
                                    && seen.insert(item.clip_id.clone())
                                    && sequence
                                        .clips
                                        .get(&item.clip_id)
                                        .and_then(|clip| sequence.tracks.get(&clip.track_id))
                                        .zip(sequence.tracks.get(&item.track_id))
                                        .is_some_and(|(source, target)| source.kind == target.kind)
                                    && item.start_frame >= 0
                                    && item.start_frame < item.end_frame
                                    && item.end_frame <= ovp_time::MAX_SAFE_INT;
                                if !valid {
                                    return Err(invalid("Preview each targeted clip once on a compatible track with a nonempty frame range."));
                                }
                                frame_sample(
                                    item.end_frame,
                                    Rational::from_wire_positive(sequence.fps)?,
                                )?;
                            }
                            if !cut.gestures.is_empty() {
                                let foreground = EditGuards {
                                    clips: cut.human_clips().into_iter().cloned().collect(),
                                    ..Default::default()
                                };
                                let proposed = EditGuards {
                                    clips: seen,
                                    ..Default::default()
                                };
                                if foreground.overlaps(&proposed, &p)? {
                                    return Err(OvpError::new(ErrorCode::RevisionConflict,
                                        "The editor is working on this clip. Wait before showing a preview.")
                                        .with_current_revision(rev));
                                }
                            }
                            items
                        }
                        Some(_) => vec![],
                        None if r.preview_revision.is_some() => {
                            return Err(invalid("Supply preview with previewRevision."))
                        }
                        None => old
                            .filter(|a| a.ids == ids && a.range == range && a.task == task)
                            .map(|a| a.preview.clone())
                            .unwrap_or_default(),
                    };
                    // Presence is advisory. A heartbeat must neither silently
                    // renew exclusivity nor transfer it to a different target.
                    let reserving = command == "reserve";
                    let keep = old.filter(|a| a.reserved && a.ids == ids && a.range == range);
                    let reserved = reserving || keep.is_some();
                    let reserved_until = if reserving {
                        now + Lease::from_secs(r.ttl_seconds.unwrap_or(30).min(120))
                    } else {
                        keep.map_or(now, |a| a.reserved_until)
                    };
                    let targets_changed =
                        old.is_some_and(|a| a.targets_changed) && r.expected_revision.is_none();
                    if reserving {
                        if ids.is_empty() && range.is_none() {
                            return Err(invalid("Reserve clips or a frame range."));
                        }
                        if targets_changed {
                            return Err(OvpError::new(
                                ErrorCode::RevisionConflict,
                                "Your targets changed. Inspect again and supply expectedRevision.",
                            )
                            .with_current_revision(rev));
                        }
                        for id in &ids {
                            let c = sequence
                                .clips
                                .get(id)
                                .ok_or_else(|| invalid("Inspect the current clip IDs."))?;
                            if sequence.tracks[&c.track_id].locked {
                                return Err(OvpError::new(
                                    ErrorCode::TrackLocked,
                                    "A target track is locked. Ask the editor before continuing.",
                                ));
                            }
                        }
                        let claim = EditGuards {
                            clips: ids.clone(),
                            ranges: range.into_iter().collect(),
                            ..Default::default()
                        };
                        if cut.guards(actor).overlaps(&claim, &p)? {
                            cut.events.push(
                                "conflict.detected",
                                actor,
                                json!({"code":"REVISION_CONFLICT","action":"reserve"}),
                            );
                            return Err(OvpError::new(
                                ErrorCode::RevisionConflict,
                                "Another participant is working here. Check collaboration_status.",
                            )
                            .with_current_revision(rev));
                        }
                    }
                    let run = old
                        .map(|a| a.run.clone())
                        .unwrap_or_else(|| format!("live_{}", uuid::Uuid::new_v4().simple()));
                    let checkpoint = old.map_or(rev, |a| a.checkpoint);
                    let progress = r.progress.or_else(|| old.and_then(|a| a.progress));
                    let changed = old.is_none_or(|a| {
                        a.task != task
                            || a.ids != ids
                            || a.range != range
                            || a.reserved != reserved
                            || a.targets_changed != targets_changed
                            || a.progress != progress
                            || a.preview != preview
                    });
                    if old.is_none() {
                        cut.events.push("edit.started", actor, json!({"runId":run}));
                    }
                    cut.agents.insert(
                        actor.clone(),
                        Activity {
                            color_index: cut.color_index(actor),
                            paired: grant.desktop_client.is_some(),
                            preview,
                            pairing,
                            valid_until: grant.expires_at,
                            expires: now + Lease::from_secs(ttl),
                            renewal: Lease::from_secs(ttl.max(TASK_IDLE_SECS)),
                            reserved_until,
                            targets_changed,
                            minimum_base_revision: old.and_then(|a| a.minimum_base_revision),
                            run,
                            checkpoint,
                            task,
                            progress,
                            ids,
                            range,
                            reserved,
                            paused: false,
                            cancelled: false,
                        },
                    );
                    if changed {
                        cut.events.activity(actor, &cut.agents[actor], command);
                    }
                }
            }
            _ => return Err(denied()),
        }
        if command != "status" {
            cut.observe_targets(&p);
        }
        let participants = cut.participants(now, rev, human);
        let human_clips = cut.human_clips();
        let mut response = json!({"branchId":branch,"branchStatus":state,"projectId":p.project_id,"revision":rev,
            "actor":grant.actor,"runId":cut.agents.get(&grant.actor).map(|a|&a.run),
            "humanClipIds":human_clips,"participants":participants});
        cut.events.attach(&mut response, r.since_event.as_deref());
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopening_preserves_journal_changes_but_expires_the_live_cursor() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("timeline");
        let p: Project = serde_json::from_str(include_str!(
            "../../../OVP-Developer-Kit-v5/examples/project.json"
        ))
        .unwrap();
        let host = SessionHost::open(&db, Some(&p), None).unwrap();
        let h = host.local_reviewer();
        let baseline = host
            .collaboration_request(&h, "main", &json!({"command":"status"}))
            .unwrap();
        let tx: Transaction = serde_json::from_str(include_str!(
            "../../../OVP-Developer-Kit-v5/examples/trim.json"
        ))
        .unwrap();
        host.commit_tx(&h, &tx).unwrap();
        drop(host);
        let reopened = SessionHost::open(&db, None, None).unwrap();
        let after=reopened.collaboration_request(&reopened.local_reviewer(),"main",&json!({
            "command":"changes","sinceRevision":baseline["revision"],"sinceEvent":baseline["eventCursor"]
        })).unwrap();
        assert_eq!(after["resyncRequired"], true);
        assert_eq!(after["eventsResyncRequired"], true);
        assert_eq!(after["events"], json!([]));
        assert_eq!(after["changes"][0]["revision"], 1);
        assert_ne!(after["eventCursor"], baseline["eventCursor"]);
    }

    #[test]
    fn simultaneous_agents_keep_distinct_colors_during_heartbeats_and_releases() {
        let temp = tempfile::tempdir().unwrap();
        let p: Project = serde_json::from_str(include_str!(
            "../../../OVP-Developer-Kit-v5/examples/project.json"
        ))
        .unwrap();
        let host = SessionHost::open(temp.path().join("timeline"), Some(&p), None).unwrap();
        let agents: Vec<_> = (0..6)
            .map(|i| Grant::agent_default(format!("actor_{i}"), "film", 5))
            .collect();
        let update = |grant: &Grant| {
            host.collaboration_request(
                grant,
                "main",
                &json!({
                    "command":"update","clipIds":["opening"],"startFrame":0,"endFrame":64
                }),
            )
            .unwrap()
        };
        for agent in &agents {
            update(agent);
        }
        let all = update(&agents[0]);
        let colors: BTreeSet<_> = all["participants"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["colorIndex"].as_u64().unwrap())
            .collect();
        assert_eq!(colors, (0..6).collect());
        host.collaboration_request(
            &agents[0],
            "main",
            &json!({"command":"release","runId":all["runId"]}),
        )
        .unwrap();
        assert_eq!(
            update(&agents[4])["participants"][3]["colorIndex"],
            all["participants"][4]["colorIndex"]
        );
    }

    #[test]
    fn only_an_explicit_reservation_renews_protection_and_humans_preempt_it() {
        let temp = tempfile::tempdir().unwrap();
        let p: Project = serde_json::from_str(include_str!(
            "../../../OVP-Developer-Kit-v5/examples/project.json"
        ))
        .unwrap();
        let host = SessionHost::open(temp.path().join("timeline"), Some(&p), None).unwrap();
        let human = host.local_reviewer();
        let agent = Grant::agent_default("agent", "film", 5);
        let call = |who: &Grant, args: Value| host.collaboration_request(who, "main", &args);
        let reserve = json!({"command":"reserve","startFrame":143,"endFrame":150,"ttlSeconds":5});
        let task = call(&agent, reserve.clone()).unwrap();
        let update = json!({"command":"update","runId":task["runId"],"progress":0.3});
        let heartbeat = call(&agent, update.clone()).unwrap();
        assert!(
            heartbeat["participants"][0]["reservationExpiresInMs"]
                .as_u64()
                .unwrap()
                <= 5000
        );
        let begin = json!({"command":"begin","gestureId":"drag","clipIds":["opening"]});
        let yielded = call(&human, begin).unwrap();
        assert_eq!(yielded["participants"][0]["reserved"], false);
        assert_eq!(
            call(&agent, update.clone()).unwrap()["runId"],
            task["runId"]
        );
        assert_eq!(
            call(&agent, reserve.clone()).unwrap_err().code,
            ErrorCode::RevisionConflict
        );
        call(&human, json!({"command":"end","gestureId":"drag"})).unwrap();
        assert_eq!(
            call(&agent, update).unwrap()["participants"][0]["reserved"],
            false
        );
        assert_eq!(
            call(&agent, reserve).unwrap()["participants"][0]["reserved"],
            true
        );
        let release = json!({"command":"release","runId":task["runId"],"reservationOnly":true});
        let released = call(&agent, release).unwrap();
        assert_eq!(released["participants"][0]["reserved"], false);
        assert_eq!(released["runId"], task["runId"]);
    }

    #[test]
    fn leases_expire_per_cut_and_control_clicks_only_affect_the_displayed_task() {
        let temp = tempfile::tempdir().unwrap();
        let p: Project = serde_json::from_str(include_str!(
            "../../../OVP-Developer-Kit-v5/examples/project.json"
        ))
        .unwrap();
        let host = SessionHost::open(temp.path().join("timeline"), Some(&p), None).unwrap();
        let user = host.local_reviewer();
        let agent = Grant::agent_default("agent", "film", 5);
        let other = Grant::agent_default("other", "film", 5);
        host.branch_create(&agent, "mine", "main", None).unwrap();
        let call =
            |who: &Grant, branch: &str, args: Value| host.collaboration_request(who, branch, &args);
        let claim = json!({"command":"reserve","clipIds":["opening"],"ttlSeconds":5});
        let task = call(&agent, "main", claim.clone()).unwrap();
        assert!(call(&other, "mine", json!({"command":"status"})).is_err());
        assert!(
            call(&agent, "mine", json!({"command":"status"})).unwrap()["participants"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(call(&other, "main", claim.clone()).is_err());
        call(
            &user,
            "main",
            json!({"command":"begin","gestureId":"drag","clipIds":["opening"]}),
        )
        .unwrap();
        let advance = || {
            host.collaboration
                .lock()
                .unwrap()
                .0
                .get_mut("main")
                .unwrap()
                .expire(Instant::now() + Lease::from_secs(60))
        };
        let pending = host.import_activity(&agent, "main").unwrap();
        advance();
        host.check_import(&agent, &pending).unwrap();
        let fresh = call(&agent, "main", claim.clone()).unwrap();
        host.check_import(&agent, &pending).unwrap();
        assert_ne!(fresh["runId"], task["runId"]);
        let pause = |t: &Value| {
            call(
                &user,
                "main",
                json!({"command":"pause","actor":"agent","runId":t["runId"]}),
            )
        };
        assert!(pause(&task).is_err());
        assert!(!host.activity_paused(&agent, "main"));
        pause(&fresh).unwrap();
        assert_eq!(
            host.check_import(&agent, &pending).unwrap_err().code,
            ErrorCode::PermissionDenied
        );
        advance();
        assert!(host.activity_paused(&agent, "main"));
        assert!(!host.activity_paused(&agent, "mine"));
        // A pause releases the claim immediately. Neither old edits nor
        // stale heartbeats can reacquire it while the editor is paused.
        call(&other, "main", claim.clone()).unwrap();
        assert!(call(&agent, "main", claim).is_err());
    }
}
