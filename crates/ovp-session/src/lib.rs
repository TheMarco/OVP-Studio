//! OVP session controller, per-request grant authorization, OS-keyring/token pairing,
//! bounded timeline projections with explicit units, and event dispatch.

mod append;
mod collaboration;
pub use collaboration::ImportActivity;
mod cuts;
mod local;
pub mod package;
mod portable;
pub use local::{create_project_directory, journal_path, load_editor_project, open_demo};

use chrono::{DateTime, Duration, Utc};
use ovp_domain::{clip_end, compile_intent, CompiledIntent};
use ovp_format::{
    Clip, EditorialIntent, ErrorCode, OvpError, OvpResult, Project, Proposal, ProposalStatus,
    Receipt, ReviewResult, Track, TrackKind, Transaction,
};
use ovp_store::{
    BranchCompare, BranchMergeMode, BranchMergeStaged, ClaimRecord, DiffEntry, NoteRecord,
    WorkspaceStore,
};
use ovp_time::{frame_sample, Rational, WireRational, AUDIO_RATE};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Read,
    Compile,
    Stage,
    BranchWrite,
    CommitMain,
    ReviewDecide,
    Revert,
    NoteWrite,
    ClaimWrite,
    PreviewRead,
    JobRead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccessMode {
    Supervised,
    Trusted,
    Autonomous,
}

/// Stored in the device-bound grant. Never accepted from MCP arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopAccess {
    pub mode: AccessMode,
    pub media_folder: Option<PathBuf>,
    pub until_revoked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub token: String,
    pub actor: String,
    /// Device-local identity derived from the launcher of Studio's bundled bridge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_client: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<DesktopAccess>,
    pub project_id: String,
    pub allowed_branches: Vec<String>,
    pub capabilities: BTreeSet<Capability>,
    pub expires_at: DateTime<Utc>,
    pub revoked: bool,
}

impl Grant {
    pub fn access_mode(&self) -> AccessMode {
        match (&self.desktop_client, &self.access) {
            (Some(_), Some(access)) => access.mode,
            _ => AccessMode::Supervised,
        }
    }

    pub fn human_local(project_id: impl Into<String>) -> Self {
        Self {
            token: uuid::Uuid::new_v4().to_string(),
            actor: "human".into(),
            desktop_client: None,
            access: None,
            project_id: project_id.into(),
            allowed_branches: vec!["*".into()],
            capabilities: [
                Capability::Read,
                Capability::Compile,
                Capability::BranchWrite,
                Capability::CommitMain,
                Capability::ReviewDecide,
                Capability::Revert,
                Capability::NoteWrite,
                Capability::ClaimWrite,
                Capability::PreviewRead,
                Capability::JobRead,
            ]
            .into_iter()
            .collect(),
            expires_at: Utc::now() + Duration::days(365),
            revoked: false,
        }
    }

    pub fn agent_default(
        actor: impl Into<String>,
        project_id: impl Into<String>,
        ttl_minutes: i64,
    ) -> Self {
        Self {
            token: format!("ovp_{}", uuid::Uuid::new_v4().simple()),
            actor: actor.into(),
            desktop_client: None,
            access: None,
            project_id: project_id.into(),
            allowed_branches: vec!["main".into(), "*".into()],
            capabilities: [
                Capability::Read,
                Capability::Compile,
                Capability::Stage,
                Capability::BranchWrite,
                Capability::NoteWrite,
                Capability::ClaimWrite,
                Capability::PreviewRead,
                Capability::JobRead,
            ]
            .into_iter()
            .collect(),
            expires_at: Utc::now() + Duration::minutes(ttl_minutes),
            revoked: false,
        }
    }

    fn write<T>(
        &self,
        store: &mut WorkspaceStore,
        save: impl FnOnce(&WorkspaceStore) -> OvpResult<T>,
    ) -> OvpResult<T> {
        match self.pairing_id() {
            Some(id) => store.paired_write(id, self.expires_at, save),
            None => save(store),
        }
    }

    // Pairing tokens created by store_grant carry an encoded scope after the dot.
    // In-process grants use an opaque ID and have no persistent pairing.
    fn pairing_id(&self) -> Option<String> {
        (self.desktop_client.is_some()
            || (self.token.starts_with("ovp_") && self.token.contains('.')))
        .then(|| ovp_format::sha256_hex(self.token.as_bytes()))
    }

    pub fn check(
        &self,
        project_id: &str,
        branch_id: Option<&str>,
        cap: Capability,
    ) -> OvpResult<()> {
        if self.revoked || Utc::now() > self.expires_at {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "grant expired or revoked",
            ));
        }
        if self.project_id != project_id {
            return Err(OvpError::new(
                ErrorCode::Scope,
                "grant scoped to a different project",
            ));
        }
        if let Some(br) = branch_id {
            if !self.allowed_branches.iter().any(|b| b == "*" || b == br) {
                return Err(OvpError::new(
                    ErrorCode::Scope,
                    format!("grant does not allow branch {br}"),
                ));
            }
        }
        if !self.capabilities.contains(&cap) {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                format!("missing capability {cap:?}"),
            ));
        }
        Ok(())
    }

    /// Filter advertised MCP tool names strictly by this grant's capabilities.
    pub fn allows_tool(&self, tool_name: &str) -> bool {
        let needed = match tool_name {
            "project_inspect" | "timeline_query" | "history_list" | "project_diff"
            | "schema_get" | "proposal_get" | "proposal_list" | "proposal_review"
            | "branch_compare" | "audio_summary" | "motion_catalog" | "music_analyze"
            | "shader_list" | "available_actions" => Capability::Read,
            "shader_submit" => {
                return self.capabilities.contains(&Capability::Read)
                    && self.capabilities.contains(&Capability::Compile)
                    && self.capabilities.contains(&Capability::Stage)
            }
            "shader_apply" | "shader_remove" | "shader_validate" | "motion_compile"
            | "music_video_import" | "vision_compile" | "editor_compile" => {
                return self.capabilities.contains(&Capability::Read)
                    && self.capabilities.contains(&Capability::Compile)
                    && (tool_name != "vision_compile"
                        || self.capabilities.contains(&Capability::PreviewRead));
            }
            "edit_compile" | "project_validate" => Capability::Compile,
            "proposal_stage" => Capability::Stage,
            "branch_create" => Capability::BranchWrite,
            "project_commit" => {
                // Allowed if actor has either CommitMain or BranchWrite (host still checks branch!)
                return self.capabilities.contains(&Capability::CommitMain)
                    || self.capabilities.contains(&Capability::BranchWrite);
            }
            "proposal_decide" => Capability::ReviewDecide,
            "run_revert" => Capability::Revert,
            "claim_range" => Capability::ClaimWrite,
            "note_put" => Capability::NoteWrite,
            "preview_contact_sheet"
            | "preview_get_frame"
            | "visual_qc"
            | "shader_preview"
            | "video_scopes"
            | "preview_compare" => Capability::PreviewRead,
            "job_status" => Capability::JobRead,
            _ => return false,
        };
        self.capabilities.contains(&needed)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnitsEnvelope {
    pub fps: WireRational,
    pub audio_rate: i64,
    pub tracks: BTreeMap<String, String>,
    pub source_in: String,
    pub speed: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineWindowData {
    pub project_id: String,
    pub branch_id: String,
    pub revision: i64,
    pub sequence_id: String,
    pub clips: BTreeMap<String, Clip>,
    pub clip_order: Vec<String>,
    pub tracks: BTreeMap<String, Track>,
    pub track_order: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineQueryResponse {
    pub revision: i64,
    pub units: UnitsEnvelope,
    pub data: TimelineWindowData,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectResponse {
    pub project_id: String,
    pub branch_id: String,
    pub revision: i64,
    pub name: String,
    pub main_sequence_id: String,
    pub sequence_ids: Vec<String>,
    pub missing_features: Vec<String>,
    pub branches: Vec<String>,
    pub authorized_profile: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum SessionEvent {
    ProjectChanged {
        parent_revision: i64,
        revision: i64,
        branch: String,
        paths: Vec<String>,
    },
    ProposalUpdated {
        proposal_id: String,
        status: String,
    },
}

type EventListener = Arc<dyn Fn(&SessionEvent) + Send + Sync>;

struct PreviewComparison {
    base: std::sync::Weak<Project>,
    branch: String,
    proposal: String,
    result: Arc<Project>,
}

pub fn journal_initialized(path: &Path) -> OvpResult<bool> {
    WorkspaceStore::initialized(path)
}

#[derive(Clone, Copy)]
enum EditOrigin<'a> {
    Normal,
    NewCut(&'a str),
    ApprovedImport(&'a ImportActivity),
}

#[derive(Default)]
enum AutomaticAccess {
    #[default]
    Enabled,
    // Older Original-access callers do not supply the viewed cut. New
    // editors narrow this further to the single draft on screen.
    OriginalPaused {
        viewed: Option<String>,
    },
}

pub struct SessionHost {
    automatic: Mutex<AutomaticAccess>,
    collaboration: Mutex<collaboration::Collaboration>,
    comparison: Mutex<Option<PreviewComparison>>,
    binding: String,
    store: Arc<Mutex<WorkspaceStore>>,
    writer: Option<portable::PortableWriter>,
    project_file: Option<PathBuf>,
    grants: Mutex<BTreeMap<String, Grant>>,
    // Never register persisted desktop grants in 'grants'. That registry
    // authorizes in-memory tokens independently of the journal's revocation list.
    desktop_grants: Mutex<BTreeMap<String, Grant>>,
    #[cfg(test)]
    pairing_reads: std::sync::atomic::AtomicUsize,
    listeners: Mutex<Vec<EventListener>>,
}

impl SessionHost {
    pub fn open(
        db_path: impl AsRef<Path>,
        initial: Option<&Project>,
        project_file: Option<PathBuf>,
    ) -> OvpResult<Self> {
        let store = WorkspaceStore::open(&db_path, initial)?;
        if let Some(path) = &project_file {
            // A divergent file never replaces the last good journal. Keep the
            // session readable for comparison. Main writes still require review.
            if let Err(e) = store.ensure_portable_current(path) {
                if e.code != ErrorCode::RevisionConflict {
                    return Err(e);
                }
            }
        }
        let binding = ovp_format::sha256_hex(db_path.as_ref().as_os_str().as_encoded_bytes());
        let grants = BTreeMap::new();
        Ok(Self {
            comparison: Mutex::new(None),
            automatic: Mutex::default(),
            collaboration: Mutex::default(),
            binding,
            store: Arc::new(Mutex::new(store)),
            writer: None,
            project_file,
            grants: Mutex::new(grants),
            desktop_grants: Mutex::new(BTreeMap::new()),
            #[cfg(test)]
            pairing_reads: std::sync::atomic::AtomicUsize::new(0),
            listeners: Mutex::new(Vec::new()),
        })
    }

    pub fn enable_editor(&mut self) -> OvpResult<()> {
        if self.writer.is_none() {
            if let Some(path) = &self.project_file {
                let store = self.store.lock().unwrap();
                store.protect_main()?;
                let pending = store.portable_write_pending(path)?;
                let writer = portable::PortableWriter::start(self.store.clone(), path.clone())?;
                if pending {
                    writer.schedule();
                }
                self.writer = Some(writer);
            }
        }
        Ok(())
    }

    /// Only the local editor sets this gate. It never confers branch ownership.
    pub fn set_original_access(&self, enabled: bool, viewed: Option<&str>) {
        // A completed switch has priority over every still-queued write.
        // Never hold this lock while waiting for an agent, media or the UI.
        let _store = self.store.lock().unwrap();
        *self.automatic.lock().unwrap() = if enabled {
            AutomaticAccess::Enabled
        } else {
            AutomaticAccess::OriginalPaused {
                viewed: viewed.map(str::to_owned),
            }
        };
    }

    pub fn permits_desktop_cut(&self, branch: &str) -> bool {
        match &*self.automatic.lock().unwrap() {
            AutomaticAccess::Enabled => true,
            AutomaticAccess::OriginalPaused { viewed } => {
                branch != "main" && viewed.as_deref().is_none_or(|cut| cut == branch)
            }
        }
    }

    pub fn editor_owned(&self) -> OvpResult<bool> {
        self.store.lock().unwrap().main_protected()
    }

    pub fn cli_reviewer(&self) -> OvpResult<Grant> {
        if self.store.lock().unwrap().main_protected()? {
            return Err(OvpError::new(ErrorCode::PermissionDenied,
                "This project is managed by Studio. Make changes and review proposals in the editor."));
        }
        Ok(self.local_reviewer())
    }

    pub fn flush_pending(&self) -> OvpResult<()> {
        if let (Some(writer), Some(path)) = (&self.writer, &self.project_file) {
            let store = self.store.lock().unwrap();
            if writer.pending().0 {
                store.materialize_portable_snapshot(path)?;
                writer.saved();
            }
        }
        Ok(())
    }

    pub fn project_file(&self) -> Option<&Path> {
        self.project_file.as_deref()
    }

    pub fn subscribe(&self, listener: EventListener) {
        self.listeners.lock().unwrap().push(listener);
    }

    fn emit(&self, ev: SessionEvent) {
        let list = self.listeners.lock().unwrap().clone();
        for cb in list {
            cb(&ev);
        }
    }

    pub fn register_grant(&self, grant: Grant) -> String {
        let tok = grant.token.clone();
        self.grants.lock().unwrap().insert(tok.clone(), grant);
        tok
    }

    pub fn revoke_token(&self, token: &str) -> bool {
        // Serialize revocation with requests already waiting for the writer.
        let _store = self.store.lock().unwrap();
        let mut grants = self.grants.lock().unwrap();
        let Some(grant) = grants.get_mut(token) else {
            return false;
        };
        grant.revoked = true;
        drop(grants);
        self.collaboration
            .lock()
            .unwrap()
            .revoke(&ovp_format::sha256_hex(token.as_bytes()));
        true
    }

    pub fn resolve_grant(&self, token: &str) -> OvpResult<Grant> {
        self.grants
            .lock()
            .unwrap()
            .get(token)
            .cloned()
            .ok_or_else(|| {
                OvpError::new(
                    ErrorCode::PermissionDenied,
                    "unknown or unpaired session token",
                )
            })
    }

    fn check_live(
        &self,
        store: &WorkspaceStore,
        grant: &Grant,
        branch: Option<&str>,
        cap: Capability,
    ) -> OvpResult<()> {
        grant.check(store.project_id(), branch, cap)?;
        if grant.desktop_client.is_some() && branch.is_some_and(|id| !self.permits_desktop_cut(id))
        {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "Agent access to this cut is paused. Check the cut and request again.",
            ));
        }
        if let Some(id) = grant.pairing_id() {
            store.require_pairing(&id)?;
        } else if grant.actor != "human"
            && self
                .grants
                .lock()
                .unwrap()
                .get(&grant.token)
                .is_some_and(|live| live != grant)
        {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "Agent access changed.",
            ));
        }
        Ok(())
    }

    pub fn list_grants(&self) -> Vec<Grant> {
        self.grants.lock().unwrap().values().cloned().collect()
    }

    pub fn inspect(&self, grant: &Grant, branch_id: &str) -> OvpResult<InspectResponse> {
        let store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some(branch_id), Capability::Read)?;
        let snap = store.snapshot(None, branch_id)?;
        let branches = store
            .branches()?
            .into_iter()
            .filter(|b| {
                b.status == "active"
                    && (b.branch_id == "main" || grant.actor == "human" || b.author == grant.actor)
            })
            .map(|b| b.branch_id)
            .collect();
        let missing_features = ovp_domain::validate::missing_features(&snap);
        Ok(InspectResponse {
            project_id: snap.project_id,
            branch_id: branch_id.into(),
            revision: snap.revision,
            name: snap.name,
            main_sequence_id: snap.main_sequence_id,
            sequence_ids: snap.sequences.keys().cloned().collect(),
            missing_features,
            branches,
            authorized_profile: format!("{}:{}", grant.actor, branch_id),
        })
    }

    /// Local editor diagnostics stay separate from the MCP inspect contract.
    pub fn editor_inspect(&self, grant: &Grant, branch: &str) -> OvpResult<serde_json::Value> {
        let mut result = serde_json::json!(self.inspect(grant, branch)?);
        let (head, size, required) = {
            let store = self.store.lock().unwrap();
            let size = store.journal_bytes()?;
            (
                store.shared_head(branch)?,
                size,
                store.storage_required(size)?,
            )
        };
        let mut offline = Vec::new();
        if let Some(root) = self.project_file.as_ref().and_then(|p| p.parent()) {
            for (id, asset) in &head.assets {
                if ovp_format::media_path::resolve(root, &asset.uri, Some(&asset.sha256)).is_err() {
                    offline.push(id);
                }
            }
        }
        result["offlineAssets"] = serde_json::json!(offline);
        result["storageRequired"] = serde_json::json!(required);
        result["historyBytes"] = serde_json::json!(size);
        if let Some(writer) = &self.writer {
            let (pending, error) = writer.pending();
            result["portablePending"] = serde_json::json!(pending);
            if let Some(message) = error {
                result["warning"] = serde_json::json!(format!(
                    "Saved in local history. Project file pending. {message}"
                ));
            }
        }
        if !ovp_domain::validate::missing_features(&head).is_empty() {
            result["warning"] = serde_json::json!(format!(
                "Inspection only. Required features: {}",
                ovp_domain::validate::missing_features(&head).join(", ")
            ));
        } else if size >= (1_i64 << 30) {
            result["warning"] = serde_json::json!(if required {
                "Choose how to store history before continuing."
            } else {
                "History exceeds 1 GiB. Check available local storage."
            });
        }
        Ok(result)
    }

    /// The edit schema is fixed for the project and independent of the viewed cut.
    pub fn schema_version(&self, grant: &Grant) -> OvpResult<String> {
        let store = self.store.lock().unwrap();
        self.check_live(&store, grant, None, Capability::Read)?;
        Ok(store.schema_version().to_owned())
    }

    pub fn preview_head(&self, grant: &Grant, branch: &str) -> OvpResult<Arc<Project>> {
        let store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some(branch), Capability::Read)?;
        let project = store.shared_head(branch)?;
        if !ovp_domain::validate::missing_features(&project).is_empty() {
            return Err(OvpError::new(
                ErrorCode::UnsupportedFeature,
                "Inspection only. Required features are unavailable.",
            ));
        }
        Ok(project)
    }

    /// Proposal transactions are immutable. Recompile only when the head
    /// changes or another proposal is selected, never once per displayed frame.
    pub fn preview_comparison(
        &self,
        grant: &Grant,
        branch: &str,
        pid: &str,
        base: &Arc<Project>,
    ) -> OvpResult<Arc<Project>> {
        grant.check(&base.project_id, Some(branch), Capability::Read)?;
        self.authorize_branch(grant, branch)?;
        let mut cache = self.comparison.lock().unwrap();
        if let Some(hit) = cache.as_ref() {
            if hit.branch == branch && hit.proposal == pid && hit.base.ptr_eq(&Arc::downgrade(base))
            {
                return Ok(hit.result.clone());
            }
        }
        let prop = self.get_proposal(grant, branch, pid)?;
        let mut tx = self.get_proposal_transaction(grant, branch, pid)?;
        tx.base_revision = base.revision;
        let mut sim = ovp_domain::ProjectReducer::new((**base).clone(), branch)?;
        sim.submit(&tx, &prop.author, false, None)?;
        let result = Arc::new(sim.project);
        *cache = Some(PreviewComparison {
            base: Arc::downgrade(base),
            branch: branch.into(),
            proposal: pid.into(),
            result: result.clone(),
        });
        Ok(result)
    }

    pub fn snapshot(&self, grant: &Grant, rev: Option<i64>, branch_id: &str) -> OvpResult<Project> {
        let store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some(branch_id), Capability::Read)?;
        store.snapshot(rev, branch_id)
    }

    /// Lower-level renderers know only their current snapshot. Replacing an
    /// existing delivery also needs to respect private branches and undo.
    pub fn protect_retained_inputs(&self, dir: &Path, output: &Path) -> OvpResult<()> {
        if !output
            .try_exists()
            .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?
        {
            return Ok(());
        }
        let retained = self.store.lock().unwrap().retained_inputs()?;
        ovp_format::media_path::check_output_for_inputs(
            dir,
            output,
            retained
                .iter()
                .map(|(uri, hash)| (uri.as_str(), hash.as_deref())),
        )
    }

    pub fn timeline_query(
        &self,
        grant: &Grant,
        branch_id: &str,
        revision: i64,
        sequence_id: &str,
        start_frame: i64,
        end_frame: i64,
        limit: Option<usize>,
    ) -> OvpResult<TimelineQueryResponse> {
        self.timeline_page(
            grant,
            branch_id,
            revision,
            sequence_id,
            start_frame,
            end_frame,
            limit,
            0,
        )
    }

    pub fn timeline_page(
        &self,
        grant: &Grant,
        branch_id: &str,
        revision: i64,
        sequence_id: &str,
        start_frame: i64,
        end_frame: i64,
        limit: Option<usize>,
        offset: usize,
    ) -> OvpResult<TimelineQueryResponse> {
        if start_frame < 0 || end_frame <= start_frame {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                "require 0 <= startFrame < endFrame",
            ));
        }
        let store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some(branch_id), Capability::Read)?;
        let snap = store.snapshot(Some(revision), branch_id)?;
        let seq = snap.sequences.get(sequence_id).ok_or_else(|| {
            OvpError::new(
                ErrorCode::NotFound,
                format!("sequence {sequence_id} not found"),
            )
        })?;
        let fps = Rational::from_wire_positive(seq.fps)?;
        let audio_lo = frame_sample(start_frame, fps)?;
        let audio_hi = frame_sample(end_frame, fps)?;

        let mut matched: Vec<(i64, String, Clip)> = Vec::new();
        for (cid, c) in &seq.clips {
            let is_audio = seq.tracks[&c.track_id].kind == TrackKind::Audio;
            let (lo, hi) = if is_audio {
                (audio_lo, audio_hi)
            } else {
                (start_frame, end_frame)
            };
            let c_end = clip_end(c)?;
            if c.start < hi && c_end > lo {
                matched.push((c.start, cid.clone(), c.clone()));
            }
        }
        matched.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let cap = limit.unwrap_or(100).clamp(1, 100);
        if offset > matched.len() {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                "offset out of range",
            ));
        }
        matched.drain(..offset);
        let next_cursor = if matched.len() > cap {
            Some(format!("offset:{}", offset + cap))
        } else {
            None
        };
        matched.truncate(cap);

        let mut clips = BTreeMap::new();
        let mut clip_order = Vec::new();
        for (_, cid, c) in matched {
            clip_order.push(cid.clone());
            clips.insert(cid, c);
        }

        let mut track_units = BTreeMap::new();
        for (tid, tr) in &seq.tracks {
            track_units.insert(
                tid.clone(),
                if tr.kind == TrackKind::Audio {
                    "sample".into()
                } else {
                    "frame".into()
                },
            );
        }

        Ok(TimelineQueryResponse {
            revision: snap.revision,
            units: UnitsEnvelope {
                fps: seq.fps,
                audio_rate: AUDIO_RATE,
                tracks: track_units,
                source_in: "rational_seconds".into(),
                speed: "ratio".into(),
            },
            data: TimelineWindowData {
                project_id: snap.project_id,
                branch_id: branch_id.into(),
                revision: snap.revision,
                sequence_id: sequence_id.into(),
                clips,
                clip_order,
                tracks: seq.tracks.clone(),
                track_order: seq.track_order.clone(),
            },
            next_cursor,
        })
    }

    pub fn compile_edit(
        &self,
        grant: &Grant,
        branch_id: &str,
        base_revision: i64,
        transaction_id: &str,
        intent: &EditorialIntent,
    ) -> OvpResult<CompiledIntent> {
        let store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some(branch_id), Capability::Compile)?;
        let snap = store.snapshot(Some(base_revision), branch_id)?;
        compile_intent(&snap, transaction_id, intent, branch_id)
    }

    fn verify_media(&self, tx: &Transaction) -> OvpResult<()> {
        let Some(dir) = self.project_file.as_ref().and_then(|p| p.parent()) else {
            return Ok(());
        };
        for op in &tx.operations {
            match op {
                ovp_format::Operation::AssetAdd { asset, .. } => {
                    ovp_format::media_path::verified(dir, &asset.uri, &asset.sha256)?;
                }
                ovp_format::Operation::AssetRelink {
                    uri, expected_hash, ..
                } => {
                    ovp_format::media_path::verified(dir, uri, expected_hash)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Read-only clip templates at the timeline origin for an editor drag.
    /// The editor chooses a track and a time, then submits place operations
    /// through the normal transaction path, including its overlap checks.
    pub fn prepare_asset_placement(
        &self,
        grant: &Grant,
        branch: &str,
        expected: i64,
        asset_id: &str,
    ) -> OvpResult<Transaction> {
        let head = self.snapshot(grant, None, branch)?;
        if head.revision != expected {
            return Err(OvpError::new(
                ErrorCode::RevisionConflict,
                "The cut changed. Drag the media again.",
            ));
        }
        append::template(&head, branch, asset_id)
    }

    /// Both editors append through the same exact frame/sample calculation.
    pub fn append_asset(
        &self,
        grant: &Grant,
        branch: &str,
        expected: i64,
        asset_id: &str,
    ) -> OvpResult<Receipt> {
        let head = self.snapshot(grant, None, branch)?;
        if head.revision != expected {
            return Err(OvpError::new(
                ErrorCode::RevisionConflict,
                "Project changed before append",
            ));
        }
        let tx = append::transaction(&head, branch, asset_id)?;
        self.commit_tx(grant, &tx)
    }

    pub fn validate_tx(&self, grant: &Grant, tx: &Transaction) -> OvpResult<Receipt> {
        grant.check(&tx.project_id, Some(&tx.branch_id), Capability::Compile)?;
        self.verify_media(tx)?;
        let store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some(&tx.branch_id), Capability::Compile)?;
        let guards = self
            .collaboration
            .lock()
            .unwrap()
            .guards(&tx.branch_id, grant);
        // Inspection and replanning may themselves be driven by notifications.
        // A read-only validation must never produce another notification.
        store.validate_with_guards(tx, &grant.actor, &guards)
    }

    pub fn commit_tx(&self, grant: &Grant, tx: &Transaction) -> OvpResult<Receipt> {
        self.commit_edit(grant, tx, EditOrigin::Normal, None)
    }

    pub fn commit_in_run(&self, grant: &Grant, tx: &Transaction, run: &str) -> OvpResult<Receipt> {
        if grant.desktop_client.is_none() || grant.actor == "human" {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "A paired agent is required.",
            ));
        }
        self.commit_edit(grant, tx, EditOrigin::Normal, Some(run))
    }

    pub fn branch_create_with_commit(
        &self,
        grant: &Grant,
        from_branch: &str,
        tx: &Transaction,
    ) -> OvpResult<Receipt> {
        grant.check(&tx.project_id, Some(from_branch), Capability::BranchWrite)?;
        self.commit_edit(grant, tx, EditOrigin::NewCut(from_branch), None)
    }

    /// Local editor API, called only for the assets prepared by the approved import worker.
    pub fn commit_approved_import(
        &self,
        grant: &Grant,
        tx: &Transaction,
        activity: &ImportActivity,
    ) -> OvpResult<Receipt> {
        self.commit_edit(grant, tx, EditOrigin::ApprovedImport(activity), None)
    }

    fn commit_edit(
        &self,
        grant: &Grant,
        tx: &Transaction,
        source: EditOrigin<'_>,
        expected_run: Option<&str>,
    ) -> OvpResult<Receipt> {
        let autonomous = tx.branch_id == "main" && grant.access_mode() == AccessMode::Autonomous;
        let import = matches!(source, EditOrigin::ApprovedImport(_));
        if import && (grant.desktop_client.is_none() || grant.actor == "human") {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "A paired import worker is required.",
            ));
        }
        let cap = if autonomous || (import && tx.branch_id == "main") {
            Capability::Stage
        } else if tx.branch_id == "main" {
            Capability::CommitMain
        } else {
            Capability::BranchWrite
        };
        grant.check(&tx.project_id, Some(&tx.branch_id), cap)?;
        self.verify_media(tx)?;
        let pairing = if autonomous || import {
            let id = ovp_format::sha256_hex(grant.token.as_bytes());
            if !self.editor_owned()?
                || self.paired_client(&id, grant.desktop_client.as_deref())? != *grant
            {
                return Err(OvpError::new(
                    ErrorCode::PermissionDenied,
                    "Agent access is no longer active.",
                ));
            }
            Some(id)
        } else {
            None
        };
        let rc = {
            let mut store = self.store.lock().unwrap();
            self.check_live(&store, grant, Some(&tx.branch_id), cap)?;
            if let Some(pf) = &self.project_file {
                store.ensure_portable_current(pf)?;
            }
            let conflict = |err: &OvpError| {
                self.collaboration.lock().unwrap().conflict(
                    &tx.branch_id,
                    &grant.actor,
                    Some(tx),
                    err,
                )
            };
            let previous = match source {
                EditOrigin::NewCut(_) => None,
                _ => Some(store.shared_head(&tx.branch_id)?.revision),
            };
            let rc = if let EditOrigin::NewCut(from) = source {
                // Preparing a derived cut can outlive access to its source.
                self.check_live(&store, grant, Some(from), Capability::BranchWrite)?;
                self.collaboration
                    .lock()
                    .unwrap()
                    .check_running(from, grant)?;
                grant.write(&mut store, |s| {
                    s.branch_create_with_commit(from, tx, &grant.actor)
                })?
            } else if grant.actor != "human" {
                // Gesture registration takes this same store lock first. No gap
                // between sampling the live protections and the journal write.
                if let EditOrigin::ApprovedImport(activity) = source {
                    let id = pairing.as_deref().ok_or_else(|| {
                        OvpError::new(ErrorCode::PermissionDenied, "Import requires a pairing.")
                    })?;
                    let guards = self.collaboration.lock().unwrap().import_guards(
                        &tx.branch_id,
                        grant,
                        activity,
                    )?;
                    grant
                        .write(&mut store, |s| {
                            s.commit_approved_import(tx, &grant.actor, id, &guards)
                        })
                        .inspect_err(conflict)?
                } else {
                    let mut guards = self
                        .collaboration
                        .lock()
                        .unwrap()
                        .guards(&tx.branch_id, grant);
                    guards.expected_run = expected_run.map(str::to_owned);
                    grant
                        .write(&mut store, |s| {
                            s.commit_with_guards(tx, &grant.actor, pairing.as_deref(), &guards)
                        })
                        .inspect_err(conflict)?
                }
            } else if tx.branch_id == "main" {
                store
                    .direct_commit(tx, &grant.actor)
                    .inspect_err(conflict)?
            } else {
                store
                    .branch_commit(&tx.branch_id, tx, &grant.actor)
                    .inspect_err(conflict)?
            };
            if rc.status != ovp_format::ReceiptStatus::Committed {
                return Ok(rc);
            }
            if previous.is_some_and(|rev| rc.revision <= rev) {
                if tx.branch_id == "main" {
                    self.retry_portable_save(&store);
                }
                return Ok(rc);
            }
            {
                let mut live = self.collaboration.lock().unwrap();
                if grant.actor != "human" {
                    live.renew_commit(&tx.branch_id, &rc);
                }
                live.recorded(&store, &tx.branch_id, &rc, Some(tx));
            }
            if tx.branch_id == "main" {
                if let Some(ref pf) = self.project_file {
                    self.save_committed(&store, pf);
                }
            }
            rc
        };
        if rc.status == ovp_format::ReceiptStatus::Committed {
            self.emit(SessionEvent::ProjectChanged {
                parent_revision: rc.previous_revision,
                revision: rc.revision,
                branch: tx.branch_id.clone(),
                paths: rc.paths.clone(),
            });
        }
        Ok(rc)
    }

    pub fn restore_revision(
        &self,
        grant: &Grant,
        branch: &str,
        target_rev: i64,
        expected_rev: i64,
    ) -> OvpResult<Receipt> {
        if branch != "main" {
            return Err(OvpError::new(ErrorCode::Scope, "Restore requires main"));
        }
        self.restore(grant, branch, Some(target_rev), false, expected_rev)
    }

    pub fn choose_storage(&self, grant: &Grant, archive: bool) -> OvpResult<Option<String>> {
        let store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some("main"), Capability::CommitMain)?;
        if archive {
            if let Some(path) = store.journal_path() {
                drop(store);
                // The independent WAL reader copies and verifies the snapshot
                // without holding the editor's shared workspace mutex.
                return WorkspaceStore::open(path, None)?.choose_storage(true);
            }
        }
        store.choose_storage(archive)
    }

    pub fn step_history(
        &self,
        grant: &Grant,
        branch: &str,
        redo: bool,
        expected_rev: i64,
    ) -> OvpResult<Receipt> {
        self.restore(grant, branch, None, redo, expected_rev)
    }

    fn restore(
        &self,
        grant: &Grant,
        branch: &str,
        target: Option<i64>,
        redo: bool,
        expected_rev: i64,
    ) -> OvpResult<Receipt> {
        let rc = {
            let store = self.store.lock().unwrap();
            grant.check(
                store.project_id(),
                Some(branch),
                if branch == "main" {
                    Capability::CommitMain
                } else {
                    Capability::BranchWrite
                },
            )?;
            if let Some(pf) = &self.project_file {
                store.ensure_portable_current(pf)?;
            }
            let rc = match target {
                Some(rev) => store.restore_to_revision(rev, expected_rev, &grant.actor),
                None => store.step_branch_history(branch, redo, expected_rev, &grant.actor),
            }
            .inspect_err(|err| {
                self.collaboration
                    .lock()
                    .unwrap()
                    .conflict(branch, &grant.actor, None, err)
            })?;
            self.collaboration
                .lock()
                .unwrap()
                .recorded(&store, branch, &rc, None);
            if branch == "main" {
                if let Some(ref pf) = self.project_file {
                    self.save_committed(&store, pf);
                }
            }
            rc
        };
        self.emit(SessionEvent::ProjectChanged {
            parent_revision: rc.previous_revision,
            revision: rc.revision,
            branch: branch.into(),
            paths: rc.paths.clone(),
        });
        Ok(rc)
    }

    pub fn stage_proposal(
        &self,
        grant: &Grant,
        pid: &str,
        run_id: &str,
        tx: &Transaction,
    ) -> OvpResult<Proposal> {
        grant.check(&tx.project_id, Some(&tx.branch_id), Capability::Stage)?;
        self.verify_media(tx)?;
        let prop = {
            let mut store = self.store.lock().unwrap();
            self.check_live(&store, grant, Some(&tx.branch_id), Capability::Stage)?;
            self.collaboration
                .lock()
                .unwrap()
                .check_running(&tx.branch_id, grant)?;
            let prior = store.proposal_status(pid, &tx.branch_id)?;
            let prop = grant.write(&mut store, |s| {
                s.stage_proposal(pid, &grant.actor, run_id, tx)
            })?;
            if prior.is_some() || prop.status != ProposalStatus::Pending {
                return Ok(prop);
            }
            prop
        };
        self.emit(SessionEvent::ProposalUpdated {
            proposal_id: prop.proposal_id.clone(),
            status: "pending".into(),
        });
        Ok(prop)
    }

    pub fn get_proposal(&self, grant: &Grant, branch_id: &str, pid: &str) -> OvpResult<Proposal> {
        let store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some(branch_id), Capability::Read)?;
        store.get_proposal(pid, branch_id)
    }

    pub fn get_proposal_transaction(
        &self,
        grant: &Grant,
        branch_id: &str,
        pid: &str,
    ) -> OvpResult<Transaction> {
        let store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some(branch_id), Capability::Read)?;
        store.get_proposal_transaction(pid, branch_id)
    }

    pub fn list_proposals(&self, grant: &Grant, branch_id: &str) -> OvpResult<Vec<Proposal>> {
        let store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some(branch_id), Capability::Read)?;
        store.list_proposals(branch_id)
    }

    pub fn review_proposal(&self, grant: &Grant, pid: &str) -> OvpResult<ReviewResult> {
        let store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some("main"), Capability::Read)?;
        store.review_proposal(pid)
    }

    /// Let a local editor play a pending proposal, including new audio and any
    /// duration changes. An alternate commit never changes the review on main.
    pub fn preview_proposal_cut(
        &self,
        grant: &Grant,
        pid: &str,
        expected: i64,
        digest: &str,
    ) -> OvpResult<String> {
        grant.check(&self.project_id(), Some("main"), Capability::ReviewDecide)?;
        let review = self.review_proposal(grant, pid)?;
        if review.review_digest != digest
            || review.expected_revision != expected
            || review.conflict.is_some()
        {
            return Err(OvpError::new(
                ErrorCode::StaleReview,
                "Refresh the proposal before previewing it.",
            ));
        }
        let mut tx = self.get_proposal_transaction(grant, "main", pid)?;
        tx.base_revision = expected;
        let prefix = format!("Preview_{}", &review.review_digest[..10]);
        let store = self.store.lock().unwrap();
        let branches = store.branches()?;
        for i in 0..=branches.len() {
            let id = if i == 0 {
                prefix.clone()
            } else {
                format!("{prefix}_{i}")
            };
            let Some(existing) = branches.iter().find(|b| b.branch_id == id) else {
                tx.branch_id = id;
                break;
            };
            if existing.status == "active" && existing.author == grant.actor {
                let mut snapshot = store.snapshot(None, &id)?;
                snapshot.revision = expected + 1;
                if Some(ovp_format::digest_serialize(&snapshot)?) == review.result_digest {
                    return Ok(id);
                }
            }
        }
        drop(store);
        self.branch_create_with_commit(grant, "main", &tx)?;
        Ok(tx.branch_id)
    }

    pub fn decide_proposal(
        &self,
        grant: &Grant,
        pid: &str,
        expected_rev: i64,
        review_digest: &str,
        decision: &str,
        reason: &str,
    ) -> OvpResult<Proposal> {
        let prop = {
            let store = self.store.lock().unwrap();
            self.check_live(&store, grant, Some("main"), Capability::ReviewDecide)?;
            if let Some(pf) = &self.project_file {
                store.ensure_portable_current(pf)?;
            }
            if decision == "accept" {
                self.verify_media(&store.get_proposal_transaction(pid, "main")?)?;
            }
            let prior = store.proposal_status(pid, "main")?;
            let prop = store
                .decide_proposal(
                    pid,
                    expected_rev,
                    review_digest,
                    decision,
                    reason,
                    &grant.actor,
                )
                .inspect_err(|err| {
                    self.collaboration
                        .lock()
                        .unwrap()
                        .conflict("main", &grant.actor, None, err)
                })?;
            if prior == Some(prop.status) {
                if prop.receipt.is_some() {
                    self.retry_portable_save(&store);
                }
                return Ok(prop);
            }
            if let Some(rc) = &prop.receipt {
                self.collaboration
                    .lock()
                    .unwrap()
                    .recorded(&store, "main", rc, None);
            }
            if decision == "accept" {
                if let Some(ref pf) = self.project_file {
                    self.save_committed(&store, pf);
                }
            }
            prop
        };
        if let Some(ref rc) = prop.receipt {
            self.emit(SessionEvent::ProjectChanged {
                parent_revision: rc.previous_revision,
                revision: rc.revision,
                branch: "main".into(),
                paths: rc.paths.clone(),
            });
        }
        self.emit(SessionEvent::ProposalUpdated {
            proposal_id: prop.proposal_id.clone(),
            status: if decision == "accept" {
                "accepted"
            } else {
                "rejected"
            }
            .into(),
        });
        Ok(prop)
    }

    pub fn revert_run(
        &self,
        grant: &Grant,
        branch: &str,
        run_id: &str,
        expected_rev: i64,
        apply: bool,
        tx_id: Option<&str>,
    ) -> OvpResult<Receipt> {
        if branch != "main" {
            return Err(OvpError::new(ErrorCode::Scope, "Run revert requires main"));
        }
        self.revert_selected(
            grant,
            (run_id, ovp_store::RunSelection::All),
            expected_rev,
            apply,
            tx_id,
        )
    }

    fn revert_selected(
        &self,
        grant: &Grant,
        target: (&str, ovp_store::RunSelection),
        expected_rev: i64,
        apply: bool,
        tx_id: Option<&str>,
    ) -> OvpResult<Receipt> {
        let rc = {
            let store = self.store.lock().unwrap();
            self.check_live(&store, grant, Some("main"), Capability::Revert)?;
            if let Some(pf) = &self.project_file {
                store.ensure_portable_current(pf)?;
            }
            let previous = store.shared_head("main")?.revision;
            let rc = store
                .revert_selected(target, expected_rev, &grant.actor, apply, tx_id)
                .inspect_err(|err| {
                    if apply {
                        self.collaboration.lock().unwrap().conflict(
                            "main",
                            &grant.actor,
                            None,
                            err,
                        );
                    }
                })?;
            if apply {
                if rc.revision <= previous {
                    self.retry_portable_save(&store);
                    return Ok(rc);
                }
                self.collaboration
                    .lock()
                    .unwrap()
                    .recorded(&store, "main", &rc, None);
                if let Some(ref pf) = self.project_file {
                    self.save_committed(&store, pf);
                }
            }
            rc
        };
        if apply && rc.status == ovp_format::ReceiptStatus::Committed {
            self.emit(SessionEvent::ProjectChanged {
                parent_revision: rc.previous_revision,
                revision: rc.revision,
                branch: "main".into(),
                paths: rc.paths.clone(),
            });
        }
        Ok(rc)
    }

    pub fn branch_create(
        &self,
        grant: &Grant,
        branch_id: &str,
        from_branch: &str,
        run_id: Option<&str>,
    ) -> OvpResult<ovp_format::BranchInfo> {
        let mut store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some(from_branch), Capability::BranchWrite)?;
        if grant.desktop_client.is_some() && !self.permits_desktop_cut(branch_id) {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "Creating cuts is paused.",
            ));
        }
        self.collaboration
            .lock()
            .unwrap()
            .check_running(from_branch, grant)?;
        grant.write(&mut store, |s| {
            s.branch_create(branch_id, from_branch, &grant.actor, run_id)
        })
    }

    pub fn branch_compare(
        &self,
        grant: &Grant,
        branch_id: &str,
        target_branch: &str,
    ) -> OvpResult<BranchCompare> {
        let store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some(branch_id), Capability::Read)?;
        self.check_live(&store, grant, Some(target_branch), Capability::Read)?;
        store.branch_compare(branch_id, target_branch)
    }

    pub fn branch_stage_merge(
        &self,
        grant: &Grant,
        branch_id: &str,
        target_branch: &str,
        mode: BranchMergeMode,
        proposal_id: &str,
        run_id: &str,
    ) -> OvpResult<BranchMergeStaged> {
        let staged = {
            let mut store = self.store.lock().unwrap();
            self.check_live(&store, grant, Some(branch_id), Capability::Read)?;
            self.check_live(&store, grant, Some(target_branch), Capability::Read)?;
            // Requires either Stage (agent) or CommitMain (human)
            if !grant.capabilities.contains(&Capability::Stage)
                && !grant.capabilities.contains(&Capability::CommitMain)
            {
                return Err(OvpError::new(
                    ErrorCode::PermissionDenied,
                    "missing stage or commit_main capability for branch merge",
                ));
            }
            {
                let mut live = self.collaboration.lock().unwrap();
                live.check_running(branch_id, grant)?;
                live.check_running(target_branch, grant)?;
            }
            let prior = store.proposal_status(proposal_id, target_branch)?;
            let staged = grant.write(&mut store, |s| {
                s.branch_stage_merge(
                    branch_id,
                    target_branch,
                    mode,
                    proposal_id,
                    &grant.actor,
                    run_id,
                )
            })?;
            if prior.is_some() || staged.proposal.status != ProposalStatus::Pending {
                return Ok(staged);
            }
            staged
        };
        self.emit(SessionEvent::ProposalUpdated {
            proposal_id: staged.proposal.proposal_id.clone(),
            status: "pending".into(),
        });
        Ok(staged)
    }

    pub fn branch_set_status(
        &self,
        grant: &Grant,
        branch_id: &str,
        status: &str,
    ) -> OvpResult<ovp_format::BranchInfo> {
        let store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some("main"), Capability::CommitMain)?;
        store.branch_set_status(branch_id, status)
    }

    pub fn history_list(
        &self,
        grant: &Grant,
        branch_id: &str,
        before_rev: Option<i64>,
        limit: usize,
    ) -> OvpResult<Vec<Receipt>> {
        let store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some(branch_id), Capability::Read)?;
        store.history_list(branch_id, before_rev, limit)
    }

    pub fn project_diff(
        &self,
        grant: &Grant,
        branch_id: &str,
        from_rev: i64,
        to_rev: i64,
    ) -> OvpResult<Vec<DiffEntry>> {
        let store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some(branch_id), Capability::Read)?;
        store.project_diff(branch_id, from_rev, to_rev)
    }

    pub fn put_note(
        &self,
        grant: &Grant,
        note_id: &str,
        text: &str,
        expected_rev: i64,
    ) -> OvpResult<NoteRecord> {
        let mut store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some("main"), Capability::NoteWrite)?;
        grant.write(&mut store, |s| {
            s.put_note(note_id, text, expected_rev, &grant.actor, None)
        })
    }

    pub fn claim_range(
        &self,
        grant: &Grant,
        sequence_id: &str,
        revision: i64,
        start_frame: i64,
        end_frame: i64,
        ttl_seconds: i64,
    ) -> OvpResult<ClaimRecord> {
        let mut store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some("main"), Capability::ClaimWrite)?;
        grant.write(&mut store, |s| {
            s.claim_range(
                sequence_id,
                revision,
                start_frame,
                end_frame,
                ttl_seconds,
                &grant.actor,
            )
        })
    }

    // A replay can finish an interrupted save. Publish the current head
    // without broadcasting another edit or resetting a healthy queue.
    fn retry_portable_save(&self, store: &WorkspaceStore) {
        let Some(path) = self.project_file() else {
            return;
        };
        let retry = match &self.writer {
            Some(writer) => writer.pending().1.is_some(),
            // If the probe fails, the writer checks the file again under
            // its lock and reports persistent errors.
            None => store.portable_write_pending(path).unwrap_or(true),
        };
        if retry {
            self.save_committed(store, path);
        }
    }

    fn save_committed(&self, store: &WorkspaceStore, path: &Path) {
        if let Some(writer) = &self.writer {
            writer.schedule();
            return;
        }
        if let Err(err) = store.materialize_portable_snapshot(path) {
            // The SQLite commit already succeeded. Keep its receipt, including
            // on a retry. The local review surface reports pending saves.
            eprintln!("Saved in history. Project file pending. {err}");
        }
    }

    pub fn external_review(&self, grant: &Grant) -> OvpResult<serde_json::Value> {
        let store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some("main"), Capability::ReviewDecide)?;
        store.external_review(
            self.project_file()
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, "no project file"))?,
        )
    }

    pub fn resolve_external(
        &self,
        grant: &Grant,
        digest: &str,
        revision: i64,
        action: &str,
    ) -> OvpResult<serde_json::Value> {
        let store = self.store.lock().unwrap();
        self.check_live(&store, grant, Some("main"), Capability::ReviewDecide)?;
        store.resolve_external(
            self.project_file()
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, "no project file"))?,
            digest,
            revision,
            action,
        )
    }

    pub fn flush_portable(&self, path: impl AsRef<Path>) -> OvpResult<String> {
        let store = self.store.lock().unwrap();
        let digest = store.materialize_portable_snapshot(&path)?;
        if Some(path.as_ref()) == self.project_file() {
            if let Some(writer) = &self.writer {
                writer.saved();
            }
        }
        Ok(digest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ovp_format::parse_dto;
    use std::path::PathBuf;
    use tempfile::TempDir;

    fn kit_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4")
    }

    #[test]
    fn proposal_and_run_retries_emit_only_actual_changes() {
        let tmp = TempDir::new().unwrap();
        let project: Project = parse_dto(include_str!(
            "../../../OVP-Developer-Kit-v4/fixture/project.json"
        ))
        .unwrap();
        let mut trim: Transaction = parse_dto(include_str!(
            "../../../OVP-Developer-Kit-v4/fixture/trim.json"
        ))
        .unwrap();
        let host = SessionHost::open(tmp.path().join("journal"), Some(&project), None).unwrap();
        let human = host.local_reviewer();
        let agent = Grant::agent_default("assistant", "film", 30);
        let updates = Arc::new(Mutex::new(Vec::new()));
        let seen = updates.clone();
        host.subscribe(Arc::new(move |event| {
            seen.lock().unwrap().push(match event {
                SessionEvent::ProjectChanged { revision, .. } => format!("r{revision}"),
                SessionEvent::ProposalUpdated {
                    proposal_id,
                    status,
                } => format!("{proposal_id} {status}"),
            });
        }));
        let stage = |id, tx: &Transaction| host.stage_proposal(&agent, id, "run", tx).unwrap();
        let review = |id: &str, choice: &str| {
            let view = host.review_proposal(&human, id).unwrap();
            let decide = || {
                host.decide_proposal(
                    &human,
                    id,
                    view.expected_revision,
                    &view.review_digest,
                    choice,
                    "Checked",
                )
                .unwrap()
            };
            let first = decide();
            assert_eq!(decide(), first);
            first
        };
        assert_eq!(stage("cut", &trim), stage("cut", &trim));
        let accepted = review("cut", "accept");
        // Retrying an earlier stage must not move the UI back to pending.
        assert_eq!(stage("cut", &trim), accepted);
        let undo = || {
            host.revert_run(&human, "main", "run", 1, true, Some("undo"))
                .unwrap()
        };
        assert_eq!(undo(), undo());
        trim.transaction_id = "alternative".into();
        trim.base_revision = 2;
        stage("alternative", &trim);
        review("alternative", "reject");

        host.branch_create(&agent, "draft", "main", None).unwrap();
        trim.branch_id = "draft".into();
        host.commit_tx(&agent, &trim).unwrap();
        let merge = || {
            host.branch_stage_merge(
                &agent,
                "draft",
                "main",
                BranchMergeMode::Squash,
                "merge",
                "alternate_task",
            )
            .unwrap()
        };
        assert_eq!(merge().proposal, merge().proposal);
        assert_eq!(host.preview_head(&human, "main").unwrap().revision, 2);
        assert_eq!(
            updates.lock().unwrap().as_slice(),
            [
                "cut pending",
                "r1",
                "cut accepted",
                "r2",
                "alternative pending",
                "alternative rejected",
                "r3",
                "merge pending",
            ]
        );
    }

    #[test]
    fn grant_enforcement_tool_filtering_and_revocation() {
        let tmp = TempDir::new().unwrap();
        let proj: Project =
            parse_dto(&std::fs::read_to_string(kit_root().join("fixture/project.json")).unwrap())
                .unwrap();
        let trim: Transaction =
            parse_dto(&std::fs::read_to_string(kit_root().join("fixture/trim.json")).unwrap())
                .unwrap();
        let host = SessionHost::open(
            tmp.path().join("s.sqlite"),
            Some(&proj),
            Some(tmp.path().join("project.json")),
        )
        .unwrap();

        let agent_tok = host.register_grant(Grant::agent_default("assistant", "film", 30));
        let agent = host.resolve_grant(&agent_tok).unwrap();
        let human = host.local_reviewer();

        assert!(agent.allows_tool("proposal_stage"));
        assert!(!agent.allows_tool("proposal_decide"));
        assert!(!agent.allows_tool("run_revert"));
        assert!(human.allows_tool("proposal_decide"));

        // Agent cannot direct-commit to main
        assert_eq!(
            host.commit_tx(&agent, &trim).unwrap_err().code,
            ErrorCode::PermissionDenied
        );
        // Agent can stage, human can decide
        host.stage_proposal(&agent, "p1", "r1", &trim).unwrap();
        let rv = host.review_proposal(&human, "p1").unwrap();
        // Agent cannot approve its own proposal
        assert_eq!(
            host.decide_proposal(
                &agent,
                "p1",
                rv.expected_revision,
                &rv.review_digest,
                "accept",
                "self"
            )
            .unwrap_err()
            .code,
            ErrorCode::PermissionDenied
        );
        host.decide_proposal(
            &human,
            "p1",
            rv.expected_revision,
            &rv.review_digest,
            "accept",
            "Approved",
        )
        .unwrap();
        // Portable project.json was materialized automatically!
        assert!(tmp.path().join("project.json").exists());

        // Revoking token immediately blocks agent reads
        assert!(host.revoke_token(&agent_tok));
        let revoked_grant = host.resolve_grant(&agent_tok).unwrap();
        // A request can still own the clone it resolved before revocation.
        assert_eq!(
            host.branch_create(&agent, "stale", "main", None)
                .unwrap_err()
                .code,
            ErrorCode::PermissionDenied
        );
        assert_eq!(
            host.preview_head(&agent, "main").unwrap_err().code,
            ErrorCode::PermissionDenied
        );
        assert_eq!(
            host.inspect(&revoked_grant, "main").unwrap_err().code,
            ErrorCode::PermissionDenied
        );
    }
}
