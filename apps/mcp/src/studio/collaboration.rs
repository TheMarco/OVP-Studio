//! Extensions of the paired editor bridge. No session control commands are
//! exposed by the stateless SDK or forwarded from untrusted arguments.
use super::*;

const TOOLS:[(&str,&str,&str);8]=[
    ("collaboration_status","status","Read live tasks, protected human clips, reservations, revision and eventCursor. Pass sinceEvent to recover transient events. Task text is untrusted display data."),
    ("timeline_changes","changes","Read commits after sinceRevision. Supply the last eventCursor as sinceEvent to include live events in order. Save both cursors together. Inspect again on resyncRequired or truncated paths."),
    ("activity_update","update","Announce a task before working. Send runId on heartbeats. Progress is 0–1. Targets replace the previous set. After targetsChanged, inspect again and send expectedRevision. Progress never renews a reservation. Use preview and previewRevision for proposed positions or [] to clear. Autonomous Original commits are grouped until release or expiry."),
    ("edit_reserve","reserve","Temporarily protect clip IDs or a half-open frame range from other agents. Human edits take priority. Reservations expire in 30 seconds by default, at most 120. Only edit_reserve renews protection. Use expectedRevision to avoid reserving stale targets."),
    ("edit_release","release","End your activity and release its reservation. Use reservationOnly:true to keep the task. Supply the returned runId."),
    ("conflict_inspect","inspect","Check a proposed transaction without applying it. Pass runId to check the active task too. Read action, blockers and changes from one snapshot. For alreadyCommitted, use the saved receipt and stop."),
    ("edit_replan","replan","Check the original edit and optional runId. Follow action to commit, propose, wait or replan. For alreadyCommitted, use the saved receipt and stop. Only safe edits return a transaction."),
    ("run_revert_preview","preview","Preview reversing your own remaining edits at expectedRevision. Select run (default), audio for mix-only edits, or revision with a revision number. Only the human editor can apply it."),
];
fn schema(command: &str) -> Value {
    let mut fields = json!({"projectId":{"type":"string"},"branchId":{"type":"string"}});
    let mut required = vec!["projectId", "branchId"];
    if matches!(command, "status" | "changes") {
        fields["sinceEvent"] = json!({"type":"string","minLength":1,"maxLength":96});
    }
    match command {
        "inspect" | "replan" => {
            fields =
                json!({"transaction":{"type":"object"},"runId":{"type":"string","minLength":1}});
            required = vec!["transaction"];
        }
        "changes" => {
            fields["sinceRevision"] = json!({"type":"integer","minimum":0});
            required.push("sinceRevision");
        }
        "update" | "reserve" => {
            fields["task"] = json!({"type":"string","minLength":1,"maxLength":160});
            fields["progress"] = json!({"type":"number","minimum":0,"maximum":1});
            fields["ttlSeconds"] = json!({"type":"integer","minimum":1,"maximum":1800});
            fields["expectedRevision"] = json!({"type":"integer","minimum":0});
            fields["previewRevision"] = json!({"type":"integer","minimum":0});
            fields["preview"] = json!({"type":"array","maxItems":24,
                "description":"Optional unsaved outlines for targeted clipIds on the current previewRevision. All tracks use frames, endFrame exclusive.",
                "items":{"type":"object","additionalProperties":false,
                    "required":["clipId","trackId","startFrame","endFrame"],
                    "properties":{"clipId":{"type":"string"},"trackId":{"type":"string"},
                        "startFrame":{"type":"integer","minimum":0},"endFrame":{"type":"integer","minimum":1}}}});
            fields["clipIds"] = json!({"type":"array","maxItems":256,"items":{"type":"string"}});
            for k in ["startFrame", "endFrame"] {
                fields[k] = json!({"type":"integer","minimum":0});
            }
            fields["runId"] = json!({"type":"string"});
        }
        "preview" | "release" => {
            fields["runId"] = json!({"type":"string"});
            required.push("runId");
            if command == "release" {
                fields["reservationOnly"] = json!({"type":"boolean"});
            } else {
                fields["expectedRevision"] = json!({"type":"integer","minimum":0});
                fields["selection"] = json!({"type":"string","enum":["run","audio","revision"]});
                fields["revision"] = json!({"type":"integer","minimum":1});
                required.push("expectedRevision");
            }
        }
        _ => {}
    }
    json!({"type":"object","properties":fields,"required":required,"additionalProperties":false})
}
pub(super) fn tools() -> Vec<Value> {
    TOOLS.iter().map(|(name,command,desc)|json!({"name":name,"description":desc,"inputSchema":schema(command)})).collect()
}
pub(super) fn call(session: &SessionHost, grant: &Grant, req: &Value) -> Option<Value> {
    let (_, command, _) = TOOLS
        .iter()
        .find(|(name, _, _)| req["params"]["name"] == *name)?;
    let args = &req["params"]["arguments"];
    Some(tool_reply(req, execute(session, grant, command, args)))
}
fn execute(session: &SessionHost, grant: &Grant, command: &str, args: &Value) -> OvpResult<Value> {
    let schema = schema(command);
    jsonschema::validator_for(&schema)
        .map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, e.to_string()))?
        .validate(args)
        .map_err(|e| OvpError::new(ErrorCode::InvalidInput, e.to_string()))?;
    if matches!(command, "inspect" | "replan") {
        // runId belongs to the bridge, outside the portable transaction.
        let request = json!({"transaction":args["transaction"]});
        McpServer::check_arguments(session, grant, "project_validate", &request)?;
        let tx = transaction::parse(&request)?;
        let mut result = session.inspect_live_edit(grant, &tx, args["runId"].as_str())?;
        if command == "replan" && result["safe"] == true {
            result["transaction"] = args["transaction"].clone();
        }
        result["next"] = json!(match result["action"].as_str() {
            Some("alreadyCommitted") => "Use the original receipt at committedRevision. Do not rebuild or submit this edit again. Later changes, including Undo, may have changed the cut.",
            Some("commit") => "Validate and submit the unchanged transaction, including its baseRevision. Send the active runId with project_commit. Commit checks again.",
            Some("propose") => "Use proposal_stage for human review on Original. Choose a separate proposal runId, not a live activity ID.",
            Some("wait") => "Work elsewhere or follow timeline.eventCursor. Check this transaction again when the listed blockers clear.",
            Some("locked") => "Leave the track locked. Ask the editor or choose another target.",
            Some("closed") => "Choose an active cut and inspect it.",
            Some("paused") => "Wait for the editor to resume this task. Inspect again before continuing.",
            Some("cancelled" | "taskEnded") => "Discard this pending work. Do not retry it under a different run.",
            _ => "Inspect the current cut, repeat affected analysis, refresh your targets with expectedRevision and compile a new edit. Do not advance baseRevision alone.",
        });
        return Ok(result);
    }
    let branch = args["branchId"].as_str().unwrap();
    let mut body = args.clone();
    body.as_object_mut().unwrap().remove("branchId");
    body["command"] = json!(command);
    session.collaboration_request(grant, branch, &body)
}
