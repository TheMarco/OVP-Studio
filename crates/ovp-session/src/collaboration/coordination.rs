//! Read-only planning. The head, task states, blockers and event cursor all
//! come from one turn under the editor's writer lock. Commit checks again.
use super::*;

impl SessionHost {
    pub fn inspect_live_edit(
        &self,
        grant: &Grant,
        tx: &Transaction,
        run: Option<&str>,
    ) -> OvpResult<Value> {
        grant.check(&tx.project_id, Some(&tx.branch_id), Capability::Compile)?;
        self.authorize_branch(grant, &tx.branch_id)?;
        let request = Request {
            command: "changes".into(),
            project_id: Some(tx.project_id.clone()),
            since_revision: Some(tx.base_revision),
            run_id: run.map(str::to_owned),
            ..Default::default()
        };
        let plan = self.collaborate(grant, &tx.branch_id, request, Some(tx))?;
        // A saved receipt stays valid even if its media moved after the save.
        // Keep media I/O outside the session locks.
        if plan["safe"] == true {
            self.verify_media(tx)?;
        }
        Ok(plan)
    }
}

impl Cut {
    pub(super) fn inspect(
        &self,
        store: &WorkspaceStore,
        grant: &Grant,
        tx: &Transaction,
        run: Option<&str>,
        timeline: Value,
    ) -> OvpResult<Value> {
        let now = Instant::now();
        let current = self.agents.get(&grant.actor);
        let mut result = json!({
            "participants":self.participants(now, timeline["revision"].as_i64().unwrap(), false),
            "humanClipIds":self.human_clips(), "safe":false, "blockers":[],
            "targetsChanged":current.is_some_and(|a| a.targets_changed),
        });
        let closed = timeline["branchStatus"] != "active";
        result["timeline"] = timeline;
        let stop = |mut result: Value, action: &str, reason: &str| {
            result["action"] = json!(action);
            result["reason"] = json!(reason);
            Ok(result)
        };
        // Recovery takes precedence over advice about new work. A reply
        // can be lost just before a pause, task expiry or later revision.
        if let Some(receipt) = store.saved_edit(&grant.actor, tx)? {
            result["action"] = json!("alreadyCommitted");
            result["committedRevision"] = json!(receipt.revision);
            result["receipt"] = json!(receipt);
            return Ok(result);
        }
        if closed {
            return stop(result, "closed", "This cut is closed.");
        }
        if let Some(a) = current.filter(|a| a.paused) {
            return if a.cancelled {
                stop(result, "cancelled", "The editor cancelled this task.")
            } else {
                stop(result, "paused", "The editor paused this task.")
            };
        }
        if run.is_some_and(|id| current.is_none_or(|a| a.run != id)) {
            return stop(result, "taskEnded", "The task ended or changed.");
        }
        if current
            .and_then(|a| a.minimum_base_revision)
            .is_some_and(|rev| tx.base_revision < rev)
        {
            return stop(
                result,
                "replan",
                "Inputs monitored by this task changed after the edit was planned.",
            );
        }
        let mut protections = Vec::new();
        let mut owners = Vec::new();
        for (id, g) in &self.gestures {
            protections.push(EditGuards {
                clips: g.ids.clone(),
                ..Default::default()
            });
            owners.push(json!({"kind":"gesture","actor":"human","gestureId":id}));
        }
        for (actor, a) in &self.agents {
            if actor != &grant.actor && a.reserved {
                protections.push(a.targets());
                owners.push(json!({"kind":"reservation","actor":actor,"runId":a.run,
                    "expiresInMs":a.reserved_until.saturating_duration_since(now).as_millis()}));
            }
        }
        let (validation, blocked) = match store.inspect_edit(tx, &grant.actor, &protections) {
            Ok(pair) => pair,
            Err(e) if e.code == ErrorCode::RevisionConflict => {
                return stop(result, "replan", &e.message)
            }
            Err(e) if e.code == ErrorCode::TrackLocked => {
                return stop(result, "locked", &e.message)
            }
            Err(e) => return Err(e),
        };
        if !blocked.is_empty() {
            result["blockers"] =
                Value::Array(blocked.into_iter().map(|i| owners[i].take()).collect());
            return stop(result, "wait", "This edit overlaps active work.");
        }
        let review = tx.branch_id == "main" && grant.access_mode() != AccessMode::Autonomous;
        result["action"] = json!(if review { "propose" } else { "commit" });
        result["safe"] = json!(true);
        result["validation"] = json!(validation);
        Ok(result)
    }
}
