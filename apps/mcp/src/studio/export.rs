//! Desktop movie delivery. Only Studio chooses a destination. A job owns
//! one frozen cut, and can never replace a previous render or source file.
use super::*;
use ovp_plan::ExportPreset;

pub(super) fn tools() -> [Value; 2] {
    [
        json!({
            "name":"export_start",
            "description":"Render the main sequence of this exact cut revision to a new movie in the project's Exports folder. Trusted and Autonomous run automatically. Supervised asks once. Poll export_status using the returned jobId.",
            "inputSchema":{"type":"object","required":["projectId","branchId","revision"],"properties":{
                "projectId":{"type":"string"},"branchId":{"type":"string"},"revision":{"type":"integer","minimum":0},
                "preset":{"type":"string","enum":["master-sdr","review-720","share-1080","prores-mezzanine","master-hdr-pq10","master-hdr-hlg10","lossless-png-mov"],"default":"master-sdr"}
            },"additionalProperties":false}
        }),
        json!({
            "name":"export_status",
            "description":"Poll a movie job until complete, failed or denied. The completed job returns outputPath, revision and verified frame count.",
            "inputSchema":{"type":"object","required":["jobId"],"properties":{"jobId":{"type":"string"}},"additionalProperties":false}
        }),
    ]
}

fn invalid(message: impl Into<String>) -> OvpError {
    OvpError::new(ErrorCode::InvalidInput, message.into())
}
fn inactive() -> OvpError {
    OvpError::new(
        ErrorCode::PermissionDenied,
        "This export is no longer authorized or has expired.",
    )
}
fn io_error(error: io::Error) -> OvpError {
    OvpError::new(ErrorCode::IoFailure, error.to_string())
}

#[derive(Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Start {
    project_id: String,
    branch_id: String,
    revision: i64,
    preset: Option<ExportPreset>,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Status {
    job_id: String,
}

enum State {
    Waiting,
    Running(i64, i64),
    Finished(Value),
}
pub(super) struct Job {
    id: String,
    pairing: String,
    client: Client,
    input: Start,
    deadline: Instant,
    state: State,
}
impl Job {
    pub(super) fn active_at(&self, now: Instant) -> bool {
        matches!(self.state, State::Running(..)) || now < self.deadline
    }
    pub(super) fn prompt(&self, project: &str) -> Option<Value> {
        if !matches!(self.state, State::Waiting) {
            return None;
        }
        Some(
            json!({"id":self.id, "project":project,"name":self.client.name, "launcher":self.client.launcher,
            "exportCut":self.input.branch_id,"revision":self.input.revision,"preset":self.input.preset}),
        )
    }
    fn status(&self) -> Value {
        let mut value = match &self.state {
            State::Waiting => json!({"status":"awaitingApproval"}),
            State::Running(frame, total) => {
                json!({"status":"rendering","frame":frame,"totalFrames":total})
            }
            State::Finished(result) => result.clone(),
        };
        value["jobId"] = json!(self.id);
        value["branchId"] = json!(self.input.branch_id);
        value["revision"] = json!(self.input.revision);
        value
    }
    fn finish(&mut self, result: Value) {
        self.deadline = Instant::now() + Duration::from_secs(3600);
        self.state = State::Finished(result);
    }
}

impl ProjectAccess {
    pub(super) fn export_tool(
        self: &Arc<Self>,
        host: &ipc::DesktopHost,
        client: &Client,
        pairing: &str,
        grant: &Grant,
        req: &Value,
    ) -> Option<Value> {
        let params = &req["params"];
        let name = params["name"].as_str()?;
        if !matches!(name, "export_start" | "export_status") {
            return None;
        }
        let run = || -> OvpResult<Value> {
            if params["_meta"].get("io.ovp/grantToken").is_some() {
                return Err(inactive());
            }
            let args = params["arguments"].clone();
            if name == "export_status" {
                let Status { job_id } = serde_json::from_value(args)
                    .map_err(|_| invalid("Supply the jobId from export_start."))?;
                let mut d = self.decisions.lock().unwrap();
                d.prune();
                let find = |d: &Decisions| {
                    d.exports
                        .iter()
                        .position(|job| job.id == job_id && job.pairing == pairing)
                };
                let (guard, _) = self
                    .changed
                    .wait_timeout_while(d, Duration::from_secs(3), |d| {
                        find(d).is_some_and(|i| !matches!(d.exports[i].state, State::Finished(_)))
                    })
                    .unwrap();
                return Ok(guard.exports[find(&guard).ok_or_else(inactive)?].status());
            }
            let mut input:Start=serde_json::from_value(args).map_err(|_|invalid("Supply projectId, branchId, revision and an optional export preset. Studio selects a new filename."))?;
            input.preset.get_or_insert(ExportPreset::MasterSdr);
            grant.check(
                &input.project_id,
                Some(&input.branch_id),
                Capability::PreviewRead,
            )?;
            host.session.authorize_branch(grant, &input.branch_id)?;
            let head = host.session.preview_head(grant, &input.branch_id)?;
            if input.revision != head.revision {
                return Err(OvpError::new(
                    ErrorCode::RevisionConflict,
                    "Inspect the current cut before exporting.",
                )
                .with_current_revision(head.revision));
            }
            let mut d = self.decisions.lock().unwrap();
            d.prune();
            if d.closed {
                return Err(inactive());
            }
            if let Some(job) = d
                .exports
                .iter()
                .find(|j| !matches!(j.state, State::Finished(_)))
            {
                return if job.pairing == pairing && job.input == input {
                    Ok(job.status())
                } else {
                    Err(invalid("Wait for the current agent export to finish."))
                };
            }
            if d.exports.len() >= 16 {
                d.exports.remove(0);
            }
            let id = format!("export_{}", uuid::Uuid::new_v4().simple());
            let automatic = grant.access_mode() != AccessMode::Supervised;
            d.exports.push(Job {
                id: id.clone(),
                pairing: pairing.into(),
                client: client.clone(),
                input,
                deadline: Instant::now() + Duration::from_secs(300),
                state: State::Waiting,
            });
            let job = d.exports.last_mut().unwrap();
            if automatic {
                self.launch_export(job)?;
            }
            Ok(job.status())
        };
        Some(tool_reply(req, run()))
    }

    pub(super) fn review_export(self: &Arc<Self>, id: &str, allow: bool) -> OvpResult<bool> {
        let mut d = self.decisions.lock().unwrap();
        d.prune();
        let job = d
            .exports
            .iter_mut()
            .find(|j| j.id == id && matches!(j.state, State::Waiting))
            .ok_or_else(inactive)?;
        if allow {
            self.launch_export(job)?;
        } else {
            job.finish(json!({"status":"denied"}));
        }
        self.changed.notify_all();
        Ok(true)
    }
    fn launch_export(self: &Arc<Self>, job: &mut Job) -> OvpResult<()> {
        job.state = State::Running(0, 0);
        let project = self.clone();
        let id = job.id.clone();
        let pairing = job.pairing.clone();
        let binding = job.client.binding.clone();
        let input = job.input.clone();
        let worker = std::thread::Builder::new()
            .name("ovp-agent-export".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    project.render_export(&id, &pairing, &binding, input)
                }))
                .unwrap_or_else(|_| {
                    Err(OvpError::new(
                        ErrorCode::WorkerCrash,
                        "Movie renderer stopped unexpectedly.",
                    ))
                });
                let mut d = project.decisions.lock().unwrap();
                if let Some(job) = d.exports.iter_mut().find(|j| j.id == id) {
                    job.finish(result.unwrap_or_else(
                        |e| json!({"status":"failed","code":e.code.as_str(),"message":e.message}),
                    ));
                }
                project.changed.notify_all();
            });
        if let Err(error) = worker {
            job.finish(json!({"status":"failed","message":error.to_string()}));
            return Err(io_error(error));
        }
        Ok(())
    }

    fn render_export(
        &self,
        id: &str,
        pairing: &str,
        binding: &str,
        input: Start,
    ) -> OvpResult<Value> {
        let host = self.host.upgrade().ok_or_else(inactive)?;
        let grant = host.session.paired_client(pairing, Some(binding))?;
        host.session.authorize_branch(&grant, &input.branch_id)?;
        let head = host.session.preview_head(&grant, &input.branch_id)?;
        if head.revision != input.revision {
            return Err(OvpError::new(
                ErrorCode::RevisionConflict,
                "The cut changed before export began.",
            ));
        }
        let root = host.dir.canonicalize().map_err(io_error)?;
        let folder = media::local_folder(&root, "Exports")?;
        let preset = input.preset.unwrap_or(ExportPreset::MasterSdr);
        let ext = if matches!(
            preset,
            ExportPreset::ProresMezzanine | ExportPreset::LosslessPngMov
        ) {
            "mov"
        } else {
            "mp4"
        };
        let filename = format!("OVP-r{}-{}.{}", head.revision, &id[7..19], ext);
        let output = folder.join(&filename);
        let staging = tempfile::tempdir_in(&folder).map_err(io_error)?;
        let stage = staging.path().join(&filename);
        let mut checked = None;
        let mut renderer = SceneRenderer::new(true)?;
        let report = renderer.export_controlled(
            &head,
            &head.main_sequence_id,
            &root,
            &stage,
            preset,
            |frame, total| {
                if !host.permits_cut(&input.branch_id) {
                    return Err(inactive());
                }
                if checked.is_none_or(|t: Instant| t.elapsed() >= Duration::from_millis(500))
                    || frame == total
                {
                    host.session.agent_for_request(&grant.token)?;
                    checked = Some(Instant::now());
                }
                let mut d = self.decisions.lock().unwrap();
                let job = d
                    .exports
                    .iter_mut()
                    .find(|j| j.id == id)
                    .ok_or_else(inactive)?;
                job.state = State::Running(frame, total);
                Ok(())
            },
        )?;
        host.session.paired_client(pairing, Some(binding))?;
        let d = self.decisions.lock().unwrap();
        if d.closed
            || !host.permits_cut(&input.branch_id)
            || folder.canonicalize().map_err(io_error)? != folder
        {
            return Err(inactive());
        }
        tempfile::TempPath::try_from_path(stage)
            .map_err(io_error)?
            .persist_noclobber(&output)
            .map_err(|e| io_error(e.error))?;
        Ok(
            json!({"status":"complete","outputPath":output,"preset":preset,"frames":report.frames,
            "verifiedDecodedFrames":report.verified_decoded_frames,"width":report.width,"height":report.height}),
        )
    }
}
