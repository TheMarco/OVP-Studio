//! OVP JSON-RPC 2.0 MCP server (2026-07-28 + 2025-11-25 compat) serving V4 and V5 projects
//! with per-request grant authorization, compact discovery filtering, real Metal frame previews,
//! and real BS.1770 audio analysis.

use ovp_format::{
    canonical_json, digest_json, parse_strict_json, EditorialIntent, ErrorCode, OvpError,
    OvpResult, Project, TrackKind, Transaction, SCHEMA_VERSION,
};
mod contract;
mod inspection;
pub mod install;
pub mod ipc;
pub mod studio;
mod transaction;
use contract::Page;
use ovp_plan::SceneRenderer;
use ovp_session::{Capability, Grant, SessionHost};
use ovp_time::AUDIO_RATE;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static PROJECT_V5: &str = include_str!("../../../OVP-Developer-Kit-v5/schemas/project.schema.json");
static TRANSACTION_V5: &str =
    include_str!("../../../OVP-Developer-Kit-v5/schemas/transaction.schema.json");
static MCP_TOOLS_JSON: &str = include_str!("../../../OVP-Developer-Kit-v5/schemas/mcp-tools.json");
// Existing projects may still have untagged previews for the same revision.
const PREVIEW_ENCODING: &str = "png-srgb-v2";
const SHADER_URI: &str = "ovp://studio/shaders";
const SHADER_SCHEMA_URI: &str = "ovp://studio/shaders/schema";
const SHADER_GUIDE: &str = include_str!("../../../OVP-Shader-SDK/README.md");
const SHADER_SCHEMA: &str = include_str!("../../../OVP-Shader-SDK/package.schema.json");
const GUIDE_URI: &str = "ovp://studio/guide";
const GUIDE: &str = include_str!("../../../OVP-Developer-Kit-v5/MCP-GUIDE.md");

// Both transports serve the same immutable documentation without project access.
// Never turn a resource URI into a filesystem lookup.
fn guide_resource(method: &str, params: &Value) -> Result<Value, (i32, String)> {
    match method {
        "resources/list" => Ok(json!({"resources":[{
            "uri":GUIDE_URI, "name":"OVP Studio editing guide", "mimeType":"text/markdown",
            "description":"Inspect a cut, import media, build motion and music edits, and stage a proposal."
        },{
            "uri":SHADER_URI, "name":"Shader authoring guide", "mimeType":"text/markdown",
            "description":"Write, validate and preview GLSL and WGSL packages, then request installation."
        },{
            "uri":SHADER_SCHEMA_URI, "name":"Shader package schema", "mimeType":"application/schema+json"
        }]})),
        "resources/templates/list" => Ok(json!({"resourceTemplates":[]})),
        "resources/read" => match params["uri"].as_str() {
            Some(SHADER_URI) => Ok(
                json!({"contents":[{"uri":SHADER_URI,"mimeType":"text/markdown","text":SHADER_GUIDE}]}),
            ),
            Some(SHADER_SCHEMA_URI) => Ok(
                json!({"contents":[{"uri":SHADER_SCHEMA_URI,"mimeType":"application/schema+json","text":SHADER_SCHEMA}]}),
            ),
            Some(GUIDE_URI) => Ok(json!({"contents":[{
                "uri":GUIDE_URI, "mimeType":"text/markdown", "text":GUIDE
            }]})),
            Some(_) => Err((-32002, "Unknown Studio resource".into())),
            None => Err((-32602, "Expected a resource URI".into())),
        },
        _ => Err((-32601, "Unknown method".into())),
    }
}
static EXPANDED_TOOLS_JSON: &str =
    include_str!("../../../OVP-Developer-Kit-v5/schemas/expanded-tools.json");
static PROJECT_SCHEMA: &str =
    include_str!("../../../OVP-Developer-Kit-v4/schemas/project.schema.json");
static TRANSACTION_SCHEMA: &str =
    include_str!("../../../OVP-Developer-Kit-v4/schemas/transaction.schema.json");
static RECEIPT_SCHEMA: &str =
    include_str!("../../../OVP-Developer-Kit-v4/schemas/receipt.schema.json");
static ERROR_SCHEMA: &str = include_str!("../../../OVP-Developer-Kit-v4/schemas/error.schema.json");
static INTENT_SCHEMA: &str =
    include_str!("../../../OVP-Developer-Kit-v4/schemas/intent.schema.json");
static PROPOSAL_SCHEMA: &str =
    include_str!("../../../OVP-Developer-Kit-v4/schemas/proposal.schema.json");
static INDEX_SCHEMA: &str = include_str!("../../../OVP-Developer-Kit-v4/schemas/index.schema.json");
static PLUGIN_SCHEMA: &str =
    include_str!("../../../OVP-Developer-Kit-v4/schemas/plugin.schema.json");
static JOB_INTENT_SCHEMA: &str =
    include_str!("../../../OVP-Developer-Kit-v4/schemas/job-intent.schema.json");
static HANDOFF_SCHEMA: &str =
    include_str!("../../../OVP-Developer-Kit-v4/schemas/handoff.schema.json");
static INSPECTOR_JSON: &str = include_str!("../../../OVP-Developer-Kit-v4/schemas/inspector.json");

struct PreviewEntry {
    path: PathBuf,
    digest: String,
    bytes: u64,
    warnings: Vec<String>,
}

impl PreviewEntry {
    fn intact(&self) -> bool {
        !self.path.is_symlink()
            && fs::metadata(&self.path).is_ok_and(|m| m.is_file() && m.len() == self.bytes)
            && fs::read(&self.path).is_ok_and(|bytes| ovp_format::sha256_hex(&bytes) == self.digest)
    }
}

pub struct McpServer {
    playback: ovp_plan::preview::PreviewCache,
    previews: Mutex<std::collections::VecDeque<PreviewEntry>>,
    pub session: std::sync::Arc<SessionHost>,
    pairing: Option<String>,
    pub project_dir: PathBuf,
    default_token: Option<String>,
    renderer: Mutex<Option<SceneRenderer>>,
    jobs: Mutex<BTreeMap<String, Value>>,
}

impl McpServer {
    pub fn open(
        project_dir: impl AsRef<Path>,
        db_path: impl AsRef<Path>,
        default_token: Option<String>,
    ) -> OvpResult<Self> {
        let project_dir = project_dir.as_ref().to_path_buf();
        let proj_file = project_dir.join("project.json");
        let initial: Option<Project> =
            if proj_file.exists() && !ovp_session::journal_initialized(db_path.as_ref())? {
                let raw = fs::read_to_string(&proj_file)
                    .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                Some(ovp_format::parse_dto(&raw)?)
            } else {
                None
            };
        ovp_plan::plugins::refresh()?;
        let session = SessionHost::open(db_path, initial.as_ref(), Some(proj_file))?;
        Ok(Self {
            playback: Default::default(),
            session: std::sync::Arc::new(session),
            pairing: None,
            project_dir,
            default_token,
            previews: Mutex::new(Default::default()),
            renderer: Mutex::new(None),
            jobs: Mutex::new(BTreeMap::new()),
        })
    }

    fn resolve_grant_for_request(&self, params: &Value) -> OvpResult<Grant> {
        let provided = params
            .get("_meta")
            .and_then(|m| m.get("io.ovp/grantToken"))
            .and_then(Value::as_str);
        let token =
            self.default_token.as_deref().or(provided).ok_or_else(|| {
                OvpError::new(ErrorCode::PermissionDenied, "missing paired grant")
            })?;
        if provided.is_some_and(|p| p != token) {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "transport identity mismatch",
            ));
        }
        self.session.agent_for_request(token)
    }

    pub fn use_pairing(&mut self, id: &str) -> OvpResult<()> {
        self.default_token = Some(self.session.paired_agent(id)?.token);
        self.pairing = Some(id.to_owned());
        Ok(())
    }

    pub fn use_ephemeral_agent(&mut self, actor: String) -> OvpResult<()> {
        if self.session.editor_owned()? {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "Pair this agent in Studio",
            ));
        }
        let id = self.session.project_id();
        let grant = Grant::agent_default(actor, &id, 120);
        grant.check_agent(&id)?;
        self.default_token = Some(self.session.register_grant(grant));
        Ok(())
    }

    fn preview_path(&self, id: &str) -> OvpResult<PathBuf> {
        let mut dir = self
            .project_dir
            .canonicalize()
            .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
        for part in ["cache", "previews"] {
            dir.push(part);
            if dir.is_symlink() {
                return Err(OvpError::new(
                    ErrorCode::PermissionDenied,
                    "preview directory must be local",
                ));
            }
            if !dir.is_dir() {
                fs::create_dir(&dir)
                    .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
            }
        }
        let target = dir.join(format!("{id}.png"));
        if target.is_symlink() {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "invalid preview path",
            ));
        }
        Ok(target)
    }

    fn cached_preview(
        &self,
        path: &Path,
        render: impl FnOnce(&Path) -> OvpResult<Vec<String>>,
    ) -> OvpResult<Vec<String>> {
        // One writer per server. Only evict intact artifacts that this server produced.
        let mut cache = self.previews.lock().unwrap();
        if cache.is_empty() {
            // On first use after restart, sweep only Studio's content-addressed
            // previews. Leave recent files and all user-named files alone.
            if let Ok(files) = fs::read_dir(path.parent().unwrap()) {
                for file in files.flatten() {
                    let name = file.file_name();
                    let Some(stem) = name.to_str().and_then(|s| s.strip_suffix(".png")) else {
                        continue;
                    };
                    if !stem
                        .strip_prefix("frame_")
                        .or_else(|| stem.strip_prefix("sheet_"))
                        .is_some_and(ovp_format::is_valid_hash)
                    {
                        continue;
                    }
                    if file.file_type().is_ok_and(|t| t.is_file())
                        && file
                            .metadata()
                            .and_then(|m| m.modified())
                            .ok()
                            .and_then(|t| t.elapsed().ok())
                            .is_some_and(|age| age.as_secs() > 86400)
                    {
                        let _ = fs::remove_file(file.path());
                    }
                }
            }
        }
        if let Some(i) = cache.iter().position(|e| e.path == path) {
            let entry = cache.remove(i).unwrap();
            if entry.intact() {
                let warnings = entry.warnings.clone();
                cache.push_back(entry);
                return Ok(warnings);
            }
        }
        let io = |e: std::io::Error| OvpError::new(ErrorCode::IoFailure, e.to_string());
        // The PNG writer already validates the destination and atomically
        // publishes a complete image. A second, open NamedTempFile here
        // would make Windows rename over a live handle and deny the preview.
        let warnings = render(path)?;
        let bytes = fs::read(path).map_err(io)?;
        cache.push_back(PreviewEntry {
            path: path.into(),
            bytes: bytes.len() as u64,
            digest: ovp_format::sha256_hex(&bytes),
            warnings: warnings.clone(),
        });
        while cache.len() > 1
            && (cache.len() > 64 || cache.iter().map(|e| e.bytes).sum::<u64>() > 256 * 1024 * 1024)
        {
            let old = cache.pop_front().unwrap();
            if old.intact() {
                let _ = fs::remove_file(old.path);
            }
        }
        Ok(warnings)
    }

    fn with_renderer<T, F: FnOnce(&mut SceneRenderer) -> OvpResult<T>>(
        &self,
        f: F,
    ) -> OvpResult<T> {
        let mut guard = self.renderer.lock().unwrap();
        if guard.is_none() {
            *guard = Some(SceneRenderer::new(true)?);
        }
        f(guard.as_mut().unwrap())
    }

    pub fn handle_message(&self, raw_line: &str) -> Option<Value> {
        let req = match parse_strict_json(raw_line) {
            Ok(v) => v,
            Err(e) => {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": e.message, "data": e }
                }));
            }
        };
        if !req.is_object() || req.get("method").and_then(Value::as_str).is_none() {
            return Some(json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,
                "message":"Expected one JSON-RPC request object"}}));
        }
        let id = req.get("id").cloned();
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        // Notifications have no id -> no response.
        let id = match id {
            Some(v) => v,
            None => return None,
        };

        let proto = params
            .get("_meta")
            .and_then(|m| m.get("io.modelcontextprotocol/protocolVersion"))
            .and_then(Value::as_str)
            .unwrap_or("2026-07-28");

        let result = match method {
            "initialize" => Ok(Self::initialize(&params)),
            "ping" => Ok(json!({})),
            "resources/list" | "resources/templates/list" | "resources/read" => {
                guide_resource(method, &params)
            }
            "tools/list" => self.handle_tools_list(&params),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match self.dispatch_tool(&params, name, &args) {
                    Ok(payload) => {
                        let text = canonical_json(&payload).unwrap_or_else(|_| payload.to_string());
                        let mut res = json!({
                            "isError": false,
                            "content": [{ "type": "text", "text": text }],
                            "structuredContent": payload
                        });
                        if name == "shader_preview" {
                            res["content"] = json!([{"type":"image","mimeType":"image/png","data":payload["report"]["png"]}]);
                        }
                        if proto == "2026-07-28" {
                            res.as_object_mut()
                                .unwrap()
                                .insert("resultType".into(), json!("complete"));
                        }
                        Ok(res)
                    }
                    Err(ovp_err) => {
                        let err_val = serde_json::to_value(&ovp_err).unwrap();
                        let text = canonical_json(&err_val).unwrap_or_else(|_| err_val.to_string());
                        let mut res = json!({
                            "isError": true,
                            "content": [{ "type": "text", "text": text }]
                        });
                        if proto == "2026-07-28" {
                            res.as_object_mut()
                                .unwrap()
                                .insert("resultType".into(), json!("complete"));
                        }
                        Ok(res)
                    }
                }
            }
            _ => Err((-32601, format!("unknown method '{method}'"))),
        };

        Some(match result {
            Ok(res) => json!({ "jsonrpc": "2.0", "id": id, "result": res }),
            Err((code, msg)) => {
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": msg } })
            }
        })
    }

    fn initialize(params: &Value) -> Value {
        json!({
            "protocolVersion": match params["protocolVersion"].as_str() {
                Some(v @ ("2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25")) => v,
                _ => "2026-07-28",
            },
            "capabilities": { "tools": { "listChanged": false }, "resources": {} },
            "serverInfo": { "name": "ovp-mcp", "version": env!("CARGO_PKG_VERSION") },
            "instructions": "Read ovp://studio/guide for editing examples and ovp://studio/shaders for custom shaders. Start with project_inspect ({} on the desktop bridge), then available_actions for the cut or selected clip and media_list for sources. Use schema_get for exact operations and motion_catalog for effects. Use shader_list for editable GLSL/WGSL examples and shader_submit for approval. Validate transactions and use proposal_stage for human review. Reinspect after imports or a revision change."
        })
    }

    fn handle_tools_list(&self, params: &Value) -> Result<Value, (i32, String)> {
        let grant = self
            .resolve_grant_for_request(params)
            .map_err(|e| (-32001, e.message))?;
        Ok(Self::tools_for(&grant))
    }

    fn tools_for(grant: &Grant) -> Value {
        let catalog: Value = serde_json::from_str(MCP_TOOLS_JSON).unwrap();
        let filtered: Vec<Value> = catalog["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| {
                t.get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|n| grant.allows_tool(n))
            })
            .cloned()
            .collect();
        json!({ "tools": filtered })
    }

    fn req_str<'a>(args: &'a Value, key: &str) -> OvpResult<&'a str> {
        args.get(key).and_then(Value::as_str).ok_or_else(|| {
            OvpError::new(ErrorCode::SchemaInvalid, format!("missing string '{key}'"))
        })
    }

    fn req_i64(args: &Value, key: &str) -> OvpResult<i64> {
        args.get(key).and_then(Value::as_i64).ok_or_else(|| {
            OvpError::new(ErrorCode::SchemaInvalid, format!("missing integer '{key}'"))
        })
    }

    fn dispatch_tool(&self, params: &Value, name: &str, args: &Value) -> OvpResult<Value> {
        let grant = self.resolve_grant_for_request(params)?;
        self.execute(grant, name, args)
    }

    /// Only called by the local reviewer UI/CLI, never by JSON-RPC dispatch.
    pub fn review_locally(&self, name: &str, args: &Value) -> OvpResult<Value> {
        if !matches!(
            name,
            "proposal_get"
                | "proposal_review"
                | "proposal_decide"
                | "project_commit"
                | "run_revert"
        ) {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "unsupported local decision",
            ));
        }
        self.execute(self.session.local_reviewer(), name, args)
    }

    /// Apply a catalog-validated revert only in the local human surface. An
    /// idempotent retry must reach the store before checking today's head.
    pub fn apply_revert_locally(&self, args: &Value) -> OvpResult<Value> {
        contract::validate("run_revert", args, false)?;
        let grant = self.session.local_reviewer();
        let br = Self::req_str(args, "branchId")?;
        grant.check(
            Self::req_str(args, "projectId")?,
            Some(br),
            Capability::Revert,
        )?;
        if br != "main" {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                "revert requires main",
            ));
        }
        Ok(json!(self.session.revert_run(
            &grant,
            br,
            Self::req_str(args, "runId")?,
            Self::req_i64(args, "expectedRevision")?,
            true,
            Some(Self::req_str(args, "transactionId")?)
        )?))
    }

    fn check_arguments(
        session: &SessionHost,
        grant: &Grant,
        name: &str,
        args: &Value,
    ) -> OvpResult<()> {
        contract::validate(name, args, false)?;
        let tx = args.get("transaction").unwrap_or(args);
        for field in ["branchId", "targetBranchId", "fromBranchId"] {
            if name == "branch_create" && field == "branchId" {
                continue;
            }
            if let Some(br) = tx.get(field).and_then(Value::as_str) {
                session.authorize_branch(grant, br)?;
            }
        }
        if let Some(ops) = tx.get("operations").and_then(Value::as_array) {
            for op in ops {
                if let Some(uri) = op
                    .get("asset")
                    .unwrap_or(op)
                    .get("uri")
                    .and_then(Value::as_str)
                {
                    ovp_format::media_path::require_relative(uri)?;
                }
            }
        }
        Ok(())
    }

    fn execute(&self, grant: Grant, name: &str, args: &Value) -> OvpResult<Value> {
        // runId is a desktop transport precondition. It is deliberately outside
        // the project transaction, which stays identical on a retry.
        let mut request;
        let (args, run) = if name == "project_commit"
            && grant.desktop_client.is_some()
            && args.get("runId").is_some()
        {
            let run = Self::req_str(args, "runId")?;
            request = args.clone();
            request.as_object_mut().unwrap().remove("runId");
            (&request, Some(run))
        } else {
            (args, None)
        };
        Self::check_arguments(&self.session, &grant, name, args)?;
        let desktop = name == "project_inspect" && grant.desktop_client.is_some();
        let access = if desktop {
            let mode = grant.access_mode();
            let automatic = mode != ovp_session::AccessMode::Supervised;
            Some(json!({
                "mode": mode,
                "mediaFolder": grant.access.as_ref().and_then(|a| a.media_folder.as_deref()),
                "untilRevoked": grant.access.as_ref().is_some_and(|a| a.until_revoked),
                "canCommitOriginal": mode == ovp_session::AccessMode::Autonomous && !self.session.activity_paused(&grant, "main"),
                "automaticShaders": automatic, "automaticExports": automatic,
                "exportFolder":"Exports", "alternateEditing":true
            }))
        } else {
            None
        };
        let mut result = self.call_tool(grant, name, args, run)?;
        contract::validate(name, &result, true)?;
        // The desktop transport extends the versioned headless result, as
        // it does the catalog for media imports and movie exports.
        if let Some(access) = access {
            result["access"] = access;
        }
        Ok(result)
    }

    fn call_tool(
        &self,
        grant: Grant,
        name: &str,
        args: &Value,
        run: Option<&str>,
    ) -> OvpResult<Value> {
        if !grant.allows_tool(name) {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                format!("grant for '{}' does not permit tool '{name}'", grant.actor),
            ));
        }

        match name {
            "available_actions" | "video_scopes" | "preview_compare" => {
                self.inspect_cut(&grant, name, args)
            }
            "project_inspect" => {
                let pid = Self::req_str(args, "projectId")?;
                let br = Self::req_str(args, "branchId")?;
                grant.check(pid, Some(br), Capability::Read)?;
                Ok(serde_json::to_value(self.session.inspect(&grant, br)?).unwrap())
            }
            "timeline_query" => {
                let pid = Self::req_str(args, "projectId")?;
                let br = Self::req_str(args, "branchId")?;
                let rev = Self::req_i64(args, "revision")?;
                let seq = Self::req_str(args, "sequenceId")?;
                let s0 = Self::req_i64(args, "startFrame")?;
                let s1 = Self::req_i64(args, "endFrame")?;
                let limit = args
                    .get("limit")
                    .and_then(Value::as_u64)
                    .map(|v| v as usize);
                grant.check(pid, Some(br), Capability::Read)?;
                let page = Page::new(name, args, &grant, &json!(rev))?;
                let mut result =
                    self.session
                        .timeline_page(&grant, br, rev, seq, s0, s1, limit, page.offset)?;
                if result.next_cursor.is_some() {
                    result.next_cursor =
                        Some(page.cursor(page.offset + result.data.clip_order.len()));
                }
                Ok(json!(result))
            }
            "history_list" => {
                let pid = Self::req_str(args, "projectId")?;
                let br = Self::req_str(args, "branchId")?;
                let before = args.get("beforeRevision").and_then(Value::as_i64);
                grant.check(pid, Some(br), Capability::Read)?;
                let receipts = self.session.history_list(&grant, br, before, 100)?;
                let mut result = json!({ "projectId": pid, "branchId": br, "receipts": receipts });
                if receipts.len() == 100 {
                    let next = receipts[0].revision;
                    if !self
                        .session
                        .history_list(&grant, br, Some(next), 1)?
                        .is_empty()
                    {
                        result["nextBeforeRevision"] = json!(next);
                    }
                }
                Ok(result)
            }
            "project_diff" => {
                let pid = Self::req_str(args, "projectId")?;
                let br = Self::req_str(args, "branchId")?;
                let from_r = Self::req_i64(args, "fromRevision")?;
                let to_r = Self::req_i64(args, "toRevision")?;
                grant.check(pid, Some(br), Capability::Read)?;
                let all = self.session.project_diff(&grant, br, from_r, to_r)?;
                let count = all.len();
                Page::new(name, args, &grant, &json!([from_r,to_r]))?.slice(json!({
                    "projectId": pid, "branchId": br, "fromRevision": from_r, "toRevision": to_r,
                    "pathCount": count, "changes": all
                }), "changes", 128)
            }
            "editor_compile" | "motion_catalog" | "motion_compile" | "music_analyze"
            | "visual_qc" | "music_video_import" | "vision_compile" | "shader_list"
            | "shader_validate" | "shader_submit" | "shader_preview" | "shader_apply"
            | "shader_remove" => {
                let br = Self::req_str(args, "branchId")?;
                let pid = Self::req_str(args, "projectId")?;
                grant.check(pid, Some(br), Capability::Read)?;
                if matches!(name, "vision_compile" | "visual_qc" | "shader_preview") {
                    grant.check(pid, Some(br), Capability::PreviewRead)?;
                }
                let project = self.session.preview_head(&grant, br)?;
                let mut body = args.clone();
                if body["previewEdit"] == true {
                    grant.check(pid, Some(br), Capability::PreviewRead)?;
                }
                match name {
                    "shader_submit"
                        if grant.access_mode() != ovp_session::AccessMode::Supervised =>
                    {
                        body["action"] = json!("shader_install");
                    }
                    "shader_list" | "shader_validate" | "shader_submit" | "shader_preview"
                    | "shader_apply" | "shader_remove" => body["action"] = json!(name),
                    "motion_catalog" => body["action"] = json!("catalog"),
                    "music_analyze" => body["action"] = json!("music"),
                    "visual_qc" => body["action"] = json!("qc"),
                    "music_video_import" => body["action"] = json!("import"),
                    "editor_compile" => {
                        grant.check(pid, Some(br), Capability::Compile)?;
                        let action = Self::req_str(args, "action")?;
                        if action == "previewRange" {
                            grant.check(pid, Some(br), Capability::PreviewRead)?;
                            let owner = ovp_format::sha256_hex(grant.token.as_bytes());
                            return self.playback.request(
                                project,
                                &self.project_dir,
                                br,
                                args,
                                Some(&owner),
                            );
                        }
                        if action == "clipUsage" {
                            return self.session.clip_usage(
                                &grant,
                                br,
                                Self::req_str(args, "assetId")?,
                            );
                        }
                        if !matches!(
                            action,
                            "sourceEdit"
                                | "matchFrame"
                                | "organize"
                                | "pasteClips"
                                | "duplicate"
                                | "pasteAttributes"
                                | "slip"
                                | "roll"
                                | "slide"
                                | "closeGap"
                                | "marker"
                                | "captions"
                                | "importCaptions"
                                | "editCaption"
                                | "splitCaption"
                                | "mergeCaption"
                                | "exportCaptions"
                                | "captionVisibility"
                                | "captionStyle"
                                | "extractRange"
                                | "detectScenes"
                                | "stabilize"
                                | "syncAudio"
                                | "duckMusic"
                                | "levelAudio"
                                | "remixMusic"
                                | "reviewImport"
                                | "reviewExport"
                                | "exportChapters"
                                | "resolveNote"
                                | "transcriptSearch"
                                | "template"
                                | "ease"
                                | "copyKeyframes"
                                | "pasteKeyframes"
                                | "animationInfo"
                                | "beatCut"
                                | "angleCut"
                                | "angleTake"
                                | "visualSearch"
                                | "routeAudio"
                                | "audioMeter"
                                | "editCompound"
                                | "compound"
                                | "unpack"
                                | "interpolation"
                                | "mixTrack"
                                | "interchangeCheck"
                                | "portrait"
                                | "transition"
                        ) {
                            return Err(OvpError::new(
                                ErrorCode::PermissionDenied,
                                "Unsupported editor action",
                            ));
                        }
                        if matches!(
                            action,
                            "detectScenes"
                                | "stabilize"
                                | "syncAudio"
                                | "duckMusic"
                                | "levelAudio"
                                | "remixMusic"
                                | "portrait"
                                | "visualSearch"
                                | "audioMeter"
                        ) {
                            grant.check(pid, Some(br), Capability::PreviewRead)?;
                        }
                    }
                    "motion_compile"
                        if matches!(
                            body["action"].as_str(),
                            Some(
                                "layer"
                                    | "title"
                                    | "karaoke"
                                    | "effect"
                                    | "remove"
                                    | "link"
                                    | "markers"
                            )
                        ) => {}
                    "vision_compile"
                        if matches!(
                            body["action"].as_str(),
                            Some("track" | "reframe" | "avoid" | "segment" | "depth")
                        ) => {}
                    _ => {
                        return Err(OvpError::new(
                            ErrorCode::PermissionDenied,
                            "Use a supported action for this tool",
                        ))
                    }
                }
                let mut result = ovp_plan::studio::request(&project, &self.project_dir, br, &body)?;
                if name == "shader_list" {
                    if let Some(report) = result["report"].as_object_mut() {
                        report.remove("pending");
                        report.remove("warnings");
                        if let Some(items) = report.get_mut("plugins").and_then(Value::as_array_mut)
                        {
                            for item in items {
                                if item["builtin"] != true {
                                    item.as_object_mut().unwrap().remove("source");
                                }
                            }
                        }
                    }
                }
                Ok(result)
            }
            "edit_compile" => {
                let pid = Self::req_str(args, "projectId")?;
                let br = Self::req_str(args, "branchId")?;
                let base_rev = Self::req_i64(args, "baseRevision")?;
                let tx_id = Self::req_str(args, "transactionId")?;
                grant.check(pid, Some(br), Capability::Compile)?;
                let intent_v = args
                    .get("intent")
                    .ok_or_else(|| OvpError::new(ErrorCode::SchemaInvalid, "missing intent"))?;
                let intent: EditorialIntent =
                    serde_json::from_value(intent_v.clone()).map_err(|e| {
                        OvpError::new(ErrorCode::SchemaInvalid, format!("invalid intent: {e}"))
                    })?;
                Ok(serde_json::to_value(
                    self.session
                        .compile_edit(&grant, br, base_rev, tx_id, &intent)?,
                )
                .unwrap())
            }
            "schema_get" => {
                let target = Self::req_str(args, "name")?;
                let br = grant
                    .allowed_branches
                    .iter()
                    .find(|s| s.as_str() != "*")
                    .map(String::as_str)
                    .unwrap_or("main");
                let version = self
                    .session
                    .preview_head(&grant, br)?
                    .schema_version
                    .clone();
                let schema_val = schema_for(target, &version)?;
                let dig = digest_json(&schema_val)?;
                Ok(json!({
                    "version": version,
                    "name": target,
                    "digest": dig,
                    "schema": schema_val
                }))
            }
            "project_validate" => {
                let tx = transaction::parse(args)?;
                Ok(serde_json::to_value(self.session.validate_tx(&grant, &tx)?).unwrap())
            }
            "project_commit" => {
                let tx = transaction::parse(args)?;
                if grant.desktop_client.is_some()
                    && tx.branch_id == "main"
                    && grant.access_mode() != ovp_session::AccessMode::Autonomous
                {
                    return Err(OvpError::new(ErrorCode::PermissionDenied,
                        "Original Cut is protected. Create an alternate with branch_create and commit there, or use proposal_stage to request review."));
                }
                let receipt = match run {
                    Some(id) => self.session.commit_in_run(&grant, &tx, id)?,
                    None => self.session.commit_tx(&grant, &tx)?,
                };
                Ok(json!(receipt))
            }
            "proposal_stage" => {
                let pid = Self::req_str(args, "proposalId")?;
                let run = Self::req_str(args, "runId")?;
                let tx = transaction::parse(args)?;
                Ok(
                    serde_json::to_value(self.session.stage_proposal(&grant, pid, run, &tx)?)
                        .unwrap(),
                )
            }
            "proposal_get" => {
                let pid = Self::req_str(args, "projectId")?;
                let br = Self::req_str(args, "branchId")?;
                let prop_id = Self::req_str(args, "proposalId")?;
                grant.check(pid, Some(br), Capability::Read)?;
                Ok(serde_json::to_value(self.session.get_proposal(&grant, br, prop_id)?).unwrap())
            }
            "proposal_list" => {
                let pid = Self::req_str(args, "projectId")?;
                let br = Self::req_str(args, "branchId")?;
                grant.check(pid, Some(br), Capability::Read)?;
                let props = self.session.list_proposals(&grant, br)?;
                Page::new(name, args, &grant, &json!(props))?.slice(
                    json!({ "projectId": pid, "branchId": br, "proposals": props }),
                    "proposals",
                    100,
                )
            }
            "proposal_review" => {
                let pid = Self::req_str(args, "projectId")?;
                let br = Self::req_str(args, "branchId")?;
                let prop_id = Self::req_str(args, "proposalId")?;
                grant.check(pid, Some(br), Capability::Read)?;
                Ok(serde_json::to_value(self.session.review_proposal(&grant, prop_id)?).unwrap())
            }
            "proposal_decide" => {
                let pid = Self::req_str(args, "projectId")?;
                let br = Self::req_str(args, "branchId")?;
                let prop_id = Self::req_str(args, "proposalId")?;
                let rev_dig = Self::req_str(args, "reviewDigest")?;
                let exp_rev = Self::req_i64(args, "expectedRevision")?;
                let decision = Self::req_str(args, "decision")?;
                let reason = Self::req_str(args, "reason")?;
                grant.check(pid, Some(br), Capability::ReviewDecide)?;
                Ok(serde_json::to_value(
                    self.session
                        .decide_proposal(&grant, prop_id, exp_rev, rev_dig, decision, reason)?,
                )
                .unwrap())
            }
            "run_revert" => {
                let pid = Self::req_str(args, "projectId")?;
                let br = Self::req_str(args, "branchId")?;
                let run_id = Self::req_str(args, "runId")?;
                let exp_rev = Self::req_i64(args, "expectedRevision")?;
                let tx_id = args.get("transactionId").and_then(Value::as_str);
                grant.check(pid, Some(br), Capability::Revert)?;
                // The catalog tool proposes a reversal. A local user explicitly applies it.
                Ok(serde_json::to_value(
                    self.session
                        .revert_run(&grant, br, run_id, exp_rev, false, tx_id)?,
                )
                .unwrap())
            }
            "branch_create" => {
                let pid = Self::req_str(args, "projectId")?;
                let br = Self::req_str(args, "branchId")?;
                let from = Self::req_str(args, "fromBranchId")?;
                let run = args.get("runId").and_then(Value::as_str);
                grant.check(pid, Some(from), Capability::BranchWrite)?;
                Ok(
                    serde_json::to_value(self.session.branch_create(&grant, br, from, run)?)
                        .unwrap(),
                )
            }
            "branch_compare" => {
                let pid = Self::req_str(args, "projectId")?;
                let br = Self::req_str(args, "branchId")?;
                let tgt = Self::req_str(args, "targetBranchId")?;
                grant.check(pid, Some(br), Capability::Read)?;
                let diff = self.session.branch_compare(&grant, br, tgt)?;
                Page::new(
                    name,
                    args,
                    &grant,
                    &json!([diff.branch_head_revision, diff.target_head_revision]),
                )?
                .slice(json!(diff), "changes", 128)
            }
            "claim_range" => {
                let pid = Self::req_str(args, "projectId")?;
                let br = Self::req_str(args, "branchId")?;
                let rev = Self::req_i64(args, "revision")?;
                let seq = Self::req_str(args, "sequenceId")?;
                let s0 = Self::req_i64(args, "startFrame")?;
                let s1 = Self::req_i64(args, "endFrame")?;
                let ttl = Self::req_i64(args, "ttlSeconds")?;
                grant.check(pid, Some(br), Capability::ClaimWrite)?;
                Ok(
                    serde_json::to_value(self.session.claim_range(&grant, seq, rev, s0, s1, ttl)?)
                        .unwrap(),
                )
            }
            "note_put" => {
                let pid = Self::req_str(args, "projectId")?;
                let br = Self::req_str(args, "branchId")?;
                let nid = Self::req_str(args, "noteId")?;
                let text = Self::req_str(args, "text")?;
                let exp = Self::req_i64(args, "expectedRevision")?;
                grant.check(pid, Some(br), Capability::NoteWrite)?;
                Ok(serde_json::to_value(self.session.put_note(&grant, nid, text, exp)?).unwrap())
            }
            "audio_summary" => {
                let pid = Self::req_str(args, "projectId")?;
                let br = Self::req_str(args, "branchId")?;
                let rev = Self::req_i64(args, "revision")?;
                let seq_id = Self::req_str(args, "sequenceId")?;
                let s0 = Self::req_i64(args, "startFrame")?;
                let s1 = Self::req_i64(args, "endFrame")?;
                grant.check(pid, Some(br), Capability::Read)?;
                let snap = self.session.snapshot(&grant, Some(rev), br)?;
                let seq = snap
                    .sequences
                    .get(seq_id)
                    .ok_or_else(|| OvpError::new(ErrorCode::NotFound, seq_id))?;
                let fps = ovp_time::Rational::from_wire_positive(seq.fps)?;
                let duration = ovp_domain::sequence_duration(seq)?
                    .checked_mul(fps)?
                    .ceil_i64()?;
                let limit = ovp_time::Rational::from_i64(300)
                    .checked_mul(fps)?
                    .ceil_i64()?;
                if s0 < 0 || s1 <= s0 || s1 > duration || s1 - s0 > limit {
                    return Err(OvpError::new(ErrorCode::InvalidInput, format!(
                        "Choose a nonempty range inside frames 0..{duration}, up to {limit} frames (5 minutes) at a time.")));
                }
                let analysis = self
                    .with_renderer(|r| r.audio_summary(&snap, seq_id, s0, s1, &self.project_dir))?;
                let tracks_map: BTreeMap<String, &str> = seq
                    .tracks
                    .iter()
                    .map(|(k, t)| {
                        (
                            k.clone(),
                            if t.kind == TrackKind::Audio {
                                "sample"
                            } else {
                                "frame"
                            },
                        )
                    })
                    .collect();
                Ok(json!({
                    "revision": rev,
                    "units": {
                        "fps": seq.fps,
                        "audioRate": AUDIO_RATE,
                        "tracks": tracks_map,
                        "sourceIn": "rational_seconds",
                        "speed": "ratio"
                    },
                    "data": {
                        "projectId": pid, "branchId": br, "revision": rev, "sequenceId": seq_id,
                        "startSample": analysis.start_sample, "endSample": analysis.end_sample,
                        "source": "post-mix",
                        "analysisVersion": analysis.analysis_version,
                        "integratedLufs": analysis.integrated_lufs,
                        "truePeakDbtp": analysis.true_peak_dbtp,
                        "silence": analysis.silence,
                        "speech": analysis.speech
                    }
                }))
            }
            "preview_get_frame" => {
                let pid = Self::req_str(args, "projectId")?;
                let br = Self::req_str(args, "branchId")?;
                let rev = Self::req_i64(args, "revision")?;
                let seq_id = Self::req_str(args, "sequenceId")?;
                let frame = Self::req_i64(args, "frame")?;
                let max_w = Self::req_i64(args, "maxWidth")?;
                grant.check(pid, Some(br), Capability::PreviewRead)?;
                let snap = self.session.snapshot(&grant, Some(rev), br)?;
                let art_id = format!(
                    "frame_{}",
                    digest_json(&json!([
                        ovp_format::digest_serialize(&snap)?,
                        PREVIEW_ENCODING,
                        ovp_plan::missing_preview_packages(&snap),
                        pid,
                        br,
                        rev,
                        seq_id,
                        frame,
                        max_w
                    ]))?
                );
                let rel = format!("cache/previews/{art_id}.png");
                let out_path = self.preview_path(&art_id)?;
                let warnings = self.cached_preview(&out_path, |target| {
                    self.with_renderer(|r| {
                        r.write_preview_png(
                            &snap,
                            seq_id,
                            &[frame],
                            &self.project_dir,
                            target,
                            max_w as u32,
                        )
                    })
                })?;
                Ok(json!({
                    "projectId": pid, "branchId": br, "revision": rev,
                    "sequenceId": seq_id, "frame": frame,
                    "artifactId": art_id, "uri": rel,
                    "color": "srgb/rgb/full",
                    "quality": "original",
                    "warnings": warnings
                }))
            }
            "preview_contact_sheet" => {
                let pid = Self::req_str(args, "projectId")?;
                let br = Self::req_str(args, "branchId")?;
                let rev = Self::req_i64(args, "revision")?;
                let seq_id = Self::req_str(args, "sequenceId")?;
                let frames: Vec<i64> = args
                    .get("frames")
                    .and_then(Value::as_array)
                    .ok_or_else(|| OvpError::new(ErrorCode::SchemaInvalid, "missing frames array"))?
                    .iter()
                    .map(|v| {
                        v.as_i64()
                            .ok_or_else(|| OvpError::new(ErrorCode::SchemaInvalid, "non-int frame"))
                    })
                    .collect::<OvpResult<Vec<_>>>()?;
                grant.check(pid, Some(br), Capability::PreviewRead)?;
                let snap = self.session.snapshot(&grant, Some(rev), br)?;
                let art_id = format!(
                    "sheet_{}",
                    digest_json(&json!([
                        ovp_format::digest_serialize(&snap)?,
                        PREVIEW_ENCODING,
                        ovp_plan::missing_preview_packages(&snap),
                        pid,
                        br,
                        rev,
                        seq_id,
                        frames
                    ]))?
                );
                let rel = format!("cache/previews/{art_id}.png");
                let out_path = self.preview_path(&art_id)?;
                let warnings = self.cached_preview(&out_path, |target| {
                    self.with_renderer(|r| {
                        r.write_contact_sheet_png(&snap, seq_id, &frames, &self.project_dir, target)
                    })
                })?;
                Ok(json!({
                    "projectId": pid, "branchId": br, "revision": rev,
                    "sequenceId": seq_id, "frames": frames,
                    "artifactId": art_id, "uri": rel,
                    "color": "srgb/rgb/full",
                    "quality": "original",
                    "warnings": warnings
                }))
            }
            "job_status" => {
                let pid = Self::req_str(args, "projectId")?;
                let br = Self::req_str(args, "branchId")?;
                let jid = Self::req_str(args, "jobId")?;
                grant.check(pid, Some(br), Capability::JobRead)?;
                if let Ok(ledger) = ovp_suite::JobLedger::open(&self.project_dir, 5_000_000) {
                    if let Some(rec) = ledger.list().into_iter().find(|r| r.job_id == jid) {
                        return Ok(rec.mcp_status());
                    }
                }
                self.jobs.lock().unwrap().get(jid).cloned().ok_or_else(|| {
                    OvpError::new(ErrorCode::NotFound, format!("job {jid} not found"))
                })
            }
            _ => Err(OvpError::new(
                ErrorCode::NotFound,
                format!("unknown tool '{name}'"),
            )),
        }
    }

    pub fn serve_stdio<R: BufRead, W: Write>(
        &self,
        reader: R,
        mut writer: W,
    ) -> std::io::Result<()> {
        for line in reader.lines() {
            let line = line?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let response = if let Some(id) = &self.pairing {
                ipc::forward(self, id, trimmed).unwrap_or_else(|_| ipc::rejected(trimmed))
            } else if self.session.editor_owned().unwrap_or(true) {
                ipc::rejected(trimmed)
            } else {
                self.handle_message(trimmed)
            };
            if let Some(resp) = response {
                writeln!(writer, "{}", serde_json::to_string(&resp).unwrap())?;
                writer.flush()?;
            }
        }
        Ok(())
    }
}

pub fn lookup_schema(name: &str) -> OvpResult<Value> {
    schema_for(name, SCHEMA_VERSION)
}
fn schema_for(name: &str, version: &str) -> OvpResult<Value> {
    let v5 = version == ovp_format::V5_SCHEMA_VERSION;
    let tx = if v5 {
        TRANSACTION_V5
    } else {
        TRANSACTION_SCHEMA
    };
    let raw = match name {
        "project" => Some(if v5 { PROJECT_V5 } else { PROJECT_SCHEMA }),
        "transaction" => Some(tx),
        "receipt" => Some(RECEIPT_SCHEMA),
        "error" => Some(ERROR_SCHEMA),
        "intent" => Some(INTENT_SCHEMA),
        "proposal" => Some(PROPOSAL_SCHEMA),
        "index" => Some(INDEX_SCHEMA),
        "plugin" => Some(PLUGIN_SCHEMA),
        "job-intent" => Some(JOB_INTENT_SCHEMA),
        "handoff" => Some(HANDOFF_SCHEMA),
        "inspector" => Some(INSPECTOR_JSON),
        _ => None,
    };
    if let Some(s) = raw {
        return Ok(serde_json::from_str(s).unwrap());
    }
    let exp: Value = serde_json::from_str(EXPANDED_TOOLS_JSON).unwrap();
    if let Some(tool) = exp["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"].as_str() == Some(name))
    {
        return Ok(tool.clone());
    }
    // Also support fetching individual operation schema by op name (e.g. "clip.trim")!
    let tx_schema: Value = serde_json::from_str(tx).unwrap();
    if let Some(ops) = tx_schema["$defs"]["operation"]["oneOf"].as_array() {
        for op in ops {
            let matches_direct = op["properties"]["op"]["const"].as_str() == Some(name);
            let matches_oneof = op["oneOf"].as_array().is_some_and(|subs| {
                subs.iter()
                    .any(|sub| sub["properties"]["op"]["const"].as_str() == Some(name))
            });
            if matches_direct || matches_oneof {
                let mut standalone = op.clone();
                standalone["$defs"] = tx_schema["$defs"].clone();
                standalone["$schema"] = tx_schema["$schema"].clone();
                return Ok(standalone);
            }
        }
    }
    Err(OvpError::new(
        ErrorCode::NotFound,
        format!("unknown schema or operation '{name}'"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn kit_fixture_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4/fixture")
    }

    #[test]
    fn guide_discovery_is_static_and_the_example_compiles() {
        let dir = TempDir::new().unwrap();
        let project = include_str!("../../../OVP-Developer-Kit-v5/examples/project.json");
        fs::write(dir.path().join("project.json"), project).unwrap();
        let server = McpServer::open(dir.path(), dir.path().join("test.sqlite"), None).unwrap();
        let init = McpServer::initialize(&json!({}));
        assert!(init["capabilities"]["resources"].is_object());
        assert!(init["instructions"].as_str().unwrap().contains(GUIDE_URI));
        for (method, params) in [
            ("resources/list", json!({})),
            ("resources/templates/list", json!({})),
            ("resources/read", json!({"uri":GUIDE_URI})),
            ("resources/read", json!({"uri":SHADER_URI})),
            ("resources/read", json!({"uri":SHADER_SCHEMA_URI})),
            ("resources/read", json!({"uri":"file:///project.json"})),
            ("resources/read", json!({})),
        ] {
            let line = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string();
            let reply = server.handle_message(&line).unwrap();
            let mut out = Vec::new();
            studio::serve_stdio(line.as_bytes(), &mut out).unwrap();
            let bridge: Value = serde_json::from_slice(&out).unwrap();
            assert_eq!(reply, bridge);
            match method {
                "resources/list" => assert_eq!(reply["result"]["resources"][0]["uri"], GUIDE_URI),
                "resources/templates/list" => {
                    assert_eq!(reply["result"]["resourceTemplates"], json!([]))
                }
                _ if params["uri"] == SHADER_URI => {
                    assert_eq!(reply["result"]["contents"][0]["text"], SHADER_GUIDE)
                }
                _ if params["uri"] == SHADER_SCHEMA_URI => {
                    assert_eq!(reply["result"]["contents"][0]["text"], SHADER_SCHEMA)
                }
                _ if params["uri"] == GUIDE_URI => {
                    assert_eq!(reply["result"]["contents"][0]["text"], GUIDE)
                }
                _ if params["uri"].is_null() => assert_eq!(reply["error"]["code"], -32602),
                _ => assert_eq!(reply["error"]["code"], -32002),
            }
        }
        fn example_args(guide: &str) -> Value {
            let (_, rest) = guide
                .split_once("```json")
                .expect("missing MCP guide JSON example");
            let (example, _) = rest.split_once("```").expect("missing end of JSON example");
            serde_json::from_str(example).expect("invalid MCP guide example")
        }
        // Each guide section has its own tool and input schema.
        let section = |heading: &str| {
            GUIDE
                .split_once(heading)
                .unwrap()
                .1
                .split("\n## ")
                .next()
                .unwrap()
        };
        let examples = section("## Editor commands")
            .split("```json")
            .skip(1)
            .collect::<Vec<_>>();
        assert!(examples.len() >= 2);
        for example in examples {
            let body: Value = serde_json::from_str(example.split_once("```").unwrap().0).unwrap();
            let result = server
                .execute(
                    Grant::agent_default("editor", "film", 5),
                    "editor_compile",
                    &body,
                )
                .unwrap();
            assert!(result["transaction"]["operations"]
                .as_array()
                .is_some_and(|ops| !ops.is_empty()));
        }
        let motion = section("## Motion, sound and analysis");
        let args = example_args(motion);
        assert_eq!(args, example_args(&motion.replace('\n', "\r\n")));
        let result = server
            .execute(
                Grant::agent_default("editor", "film", 5),
                "motion_compile",
                &args,
            )
            .unwrap();
        assert!(result["transaction"]["operations"]
            .as_array()
            .is_some_and(|ops| !ops.is_empty()));
    }

    #[test]
    fn shader_tools_only_stage_and_cannot_dispatch_local_file_actions() {
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join("project.json"),
            include_str!("../../../OVP-Developer-Kit-v5/examples/project.json"),
        )
        .unwrap();
        let srv = McpServer::open(dir.path(), dir.path().join("shader.sqlite"), None).unwrap();
        let agent = Grant::agent_default("shader-editor", "film", 5);
        let call = |name, args: Value| srv.execute(agent.clone(), name, &args);
        let catalog = call("shader_list", json!({"projectId":"film","branchId":"main"})).unwrap();
        assert!(catalog["report"].get("pending").is_none());
        let item = catalog["report"]["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["manifest"]["type"] == "generator")
            .unwrap();
        let pkg = json!({"manifest":item["manifest"],"source":item["source"]});
        let v = call(
            "shader_validate",
            json!({"projectId":"film","branchId":"main","package":pkg}),
        )
        .unwrap();
        assert_eq!(v["report"]["hash"], item["hash"]);
        let example = GUIDE
            .split_once("## Make or use a shader")
            .unwrap()
            .1
            .split_once("```json")
            .unwrap()
            .1
            .split_once("```")
            .unwrap()
            .0;
        let draft: Value = serde_json::from_str(example).unwrap();
        let valid = call("shader_validate", draft.clone()).unwrap();
        assert!(valid["report"]["hash"]
            .as_str()
            .is_some_and(|s| s.len() == 64));
        let preview = call(
            "shader_preview",
            json!({"projectId":"film","branchId":"main","hash":item["hash"],"frame":10}),
        )
        .unwrap();
        assert!(preview["report"]["png"]
            .as_str()
            .unwrap()
            .starts_with("iVBOR"));
        assert!(!agent.allows_tool("shader_install"));
        assert!(!agent.allows_tool("shader_export"));
        assert!(agent.allows_tool("shader_submit"));
        let mut reader = agent.clone();
        reader.capabilities.remove(&Capability::Stage);
        assert!(!reader.allows_tool("shader_submit"));
        assert!(call(
            "motion_compile",
            json!({"projectId":"film","branchId":"main","action":"shader_install","package":pkg})
        )
        .is_err());
        let r = call(
            "shader_apply",
            json!({"projectId":"film","branchId":"main","hash":item["hash"],"start":1,"length":24}),
        )
        .unwrap();
        let prop = call(
            "proposal_stage",
            json!({"proposalId":"test_shader","runId":"mv","transaction":r["transaction"]}),
        )
        .unwrap();
        assert_eq!(prop["status"], "pending");
        assert_eq!(
            srv.session.preview_head(&agent, "main").unwrap().revision,
            0
        );
    }

    #[test]
    fn phase_three_actions_require_preview_access_and_stay_on_the_granted_cut() {
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join("project.json"),
            include_bytes!("../../../OVP-Developer-Kit-v5/examples/project.json"),
        )
        .unwrap();
        let srv = McpServer::open(dir.path(), dir.path().join("test.sqlite"), None).unwrap();
        let agent = Grant::agent_default("editor", "film", 5);
        let mut restricted = agent.clone();
        restricted.capabilities.remove(&Capability::PreviewRead);
        let mut args = json!({"projectId":"film","branchId":"main","action":"previewRange","command":"status"});
        assert_eq!(
            srv.execute(restricted.clone(), "editor_compile", &args)
                .unwrap_err()
                .code,
            ErrorCode::PermissionDenied
        );
        let status = srv.execute(agent.clone(), "editor_compile", &args).unwrap();
        assert_eq!(status["report"]["state"], "idle");
        assert!(status.get("transaction").is_none());
        args["branchId"] = json!("other");
        assert_eq!(
            srv.execute(agent.clone(), "editor_compile", &args)
                .unwrap_err()
                .code,
            ErrorCode::PermissionDenied
        );
        let audio = json!({"projectId":"film","branchId":"main","action":"levelAudio","clipId":"opening","targetLufs":-16,"maxGainDb":8});
        assert_eq!(
            srv.execute(restricted, "editor_compile", &audio)
                .unwrap_err()
                .code,
            ErrorCode::PermissionDenied
        );
        assert!(srv
            .execute(agent.clone(), "editor_compile", &audio)
            .unwrap_err()
            .message
            .contains("audio track"));
        assert_eq!(
            srv.session.preview_head(&agent, "main").unwrap().revision,
            0
        );
    }

    #[test]
    fn editor_compiles_animation_and_media_masks_through_the_tool_contract() {
        let dir = TempDir::new().unwrap();
        let mut doc: Value = serde_json::from_str(include_str!(
            "../../../OVP-Developer-Kit-v5/examples/project.json"
        ))
        .unwrap();
        let clips = &mut doc["sequences"]["main"]["clips"];
        clips["opening"]["length"] = json!(24);
        clips["opening"]["effects"]["fade"] = json!({"type":"core.opacity","version":"1.0.0","enabled":true,
            "params":{"amount":{"keys":[{"at":0,"value":0.0,"toNext":"linear"},{"at":10,"value":1.0,"toNext":"hold"}]}}});
        clips["opening"]["effectOrder"] = json!(["fade"]);
        clips["next"] = clips["opening"].clone();
        clips["next"]["start"] = json!(24);
        fs::write(
            dir.path().join("project.json"),
            serde_json::to_vec(&doc).unwrap(),
        )
        .unwrap();
        let srv = McpServer::open(dir.path(), dir.path().join("test.sqlite"), None).unwrap();
        let agent = Grant::agent_default("editor", "film", 5);
        let run = |mut args: Value| {
            args["projectId"] = json!("film");
            args["branchId"] = json!("main");
            let result = srv.execute(agent.clone(), "editor_compile", &args).unwrap();
            if let Some(tx) = result.get("transaction") {
                srv.execute(
                    agent.clone(),
                    "project_validate",
                    &json!({"transaction":tx}),
                )
                .unwrap();
            }
            result
        };
        let copy = run(
            json!({"action":"copyKeyframes","clipId":"opening","effectId":"fade","param":"amount","firstKey":0,"lastKey":10}),
        );
        let paste = run(
            json!({"action":"pasteKeyframes","clipId":"next","effectId":"fade","param":"amount",
            "keyRate":copy["report"]["keyRate"],"keyframes":copy["report"]["keyframes"],"at":25}),
        );
        assert_eq!(paste["report"]["span"], json!([1, 11]));
        let ease = run(
            json!({"action":"ease","clipId":"opening","effectId":"fade","param":"amount",
            "curve":"bezier","controlPoints":[0.42,0,0.58,1]}),
        );
        assert_eq!(ease["report"]["keyCount"], 11);
        let mix = run(
            json!({"action":"transition","clipId":"opening","kind":"mask","length":8,
            "mask":{"assetId":"roll","streamId":"picture","softness":100,"direction":"mirrorX","invert":true,"reverse":true}}),
        );
        assert_eq!(mix["report"]["cut"], 24);
        assert_eq!(
            srv.session.preview_head(&agent, "main").unwrap().revision,
            0
        );
    }

    #[test]
    fn motion_discovery_compilation_and_agent_review() {
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join("project.json"),
            include_str!("../../../OVP-Developer-Kit-v5/examples/project.json"),
        )
        .unwrap();
        let srv = McpServer::open(dir.path(), dir.path().join("test.sqlite"), None).unwrap();
        let agent = Grant::agent_default("editor", "film", 5);
        let call = |name, args: Value| srv.execute(agent.clone(), name, &args);
        let invalid = call(
            "audio_summary",
            json!({"projectId":"film","branchId":"main","sequenceId":"main",
            "revision":0,"startFrame":0,"endFrame":999999999}),
        )
        .unwrap_err();
        assert_eq!(invalid.code, ErrorCode::InvalidInput);
        let catalog = call(
            "motion_catalog",
            json!({"projectId":"film","branchId":"main"}),
        )
        .unwrap();
        assert_eq!(
            catalog["report"]["effects"]["motion.shader"]["params"]["program"]["type"],
            "program"
        );
        let font = &catalog["report"]["font"];
        assert_eq!(font["family"], "OVP Manrope");
        assert_eq!(font["fontHash"], ovp_plan::font_fingerprint("OVP Manrope"));
        assert!(call(
            "motion_catalog",
            json!({"projectId":"film","branchId":"main","family":"Missing OVP Test Family 947"})
        )
        .is_err());
        for tool in ["motion_compile", "editor_compile", "vision_compile"] {
            assert!(call(tool, json!({"projectId":"film","branchId":"main","action":"sourcePreview","assetId":"source","frame":0})).is_err());
        }
        let note = call("editor_compile", json!({"projectId":"film","branchId":"main","action":"marker","label":"Chorus","at":32})).unwrap();
        assert_eq!(note["transaction"]["operations"][0]["op"], "marker.put");
        let bus=call("editor_compile",json!({"projectId":"film","branchId":"main","action":"routeAudio","busId":"music","gainDb":-3})).unwrap();
        assert_eq!(
            bus["transaction"]["operations"][0]["op"],
            "sequence.routing"
        );
        let pass=call("editor_compile",json!({"projectId":"film","branchId":"main","action":"angleTake","at":0,"end":20,"switches":[{"at":0,"assetId":"roll","sourceIn":5},{"at":10,"assetId":"roll","sourceIn":30}]})).unwrap();
        assert!(pass["transaction"]["operations"].as_array().unwrap().len() > 2);
        let flow=call("editor_compile",json!({"projectId":"film","branchId":"main","action":"interpolation","clipId":"opening","mode":"flow"})).unwrap();
        assert_eq!(flow["transaction"]["operations"][0]["mode"], "flow");
        let result=call("motion_compile",json!({"projectId":"film","branchId":"main","action":"layer","text":"Title","length":48,"effects":[{"type":"motion.type","params":{"mode":"wave"}}]})).unwrap();
        call(
            "proposal_stage",
            json!({"proposalId":"animated","runId":"mv","transaction":result["transaction"]}),
        )
        .unwrap();
        assert_eq!(
            srv.session.preview_head(&agent, "main").unwrap().revision,
            0
        );
        assert!(call("motion_compile",json!({"projectId":"film","branchId":"main","action":"layer","effects":[{"type":"motion.shader","params":{"program":"add"}}]})).is_err());
    }

    #[test]
    fn agent_can_configure_empty_timeline_then_stage_frame_exact_cut() {
        let dir = TempDir::new().unwrap();
        let mut project: Value = serde_json::from_str(include_str!(
            "../../../OVP-Developer-Kit-v5/examples/project.json"
        ))
        .unwrap();
        let seq = &mut project["sequences"]["main"];
        let mut clip = seq["clips"]["opening"].take();
        seq["clips"] = json!({});
        seq["markers"] = json!({});
        seq["transitions"] = json!({});
        fs::write(dir.path().join("project.json"), project.to_string()).unwrap();
        let srv = McpServer::open(dir.path(), dir.path().join("test.sqlite"), None).unwrap();
        let agent = Grant::agent_default("editor", "film", 5);
        let call = |name, args: Value| srv.execute(agent.clone(), name, &args);
        let mut tx = json!({
            "apiVersion":ovp_format::V5_SCHEMA_VERSION,"projectId":"film","branchId":"main",
            "baseRevision":0,"transactionId":"first_cut","description":"24 fps assembly",
            "operations":[{"op":"sequence.remove","sequenceId":"main"}]
        });
        assert_eq!(
            call("project_validate", json!({"transaction":tx}))
                .unwrap_err()
                .code,
            ErrorCode::InUse
        );
        clip["sourceIn"] = json!({"n":0,"d":24000});
        clip["speed"] = json!({"n":24,"d":24});
        tx["operations"] = json!([{"op":"clip.insert","sequenceId":"main","clipId":"shot","mode":"place","clip":clip}]);
        let raw: Transaction = serde_json::from_value(tx.clone()).unwrap();
        assert_eq!(
            srv.session.validate_tx(&agent, &raw).unwrap_err().code,
            ErrorCode::NoncanonicalRational
        );
        call("project_validate", json!({"transaction":tx})).unwrap();
        let mut batched = tx.clone();
        batched["operations"] = json!([{"op":"sequence.editMany","sequenceId":"main",
            "entries":[{"op":"clip.place","clipId":"shot","clip":clip}]}]);
        call("project_validate", json!({"transaction":batched})).unwrap();
        tx["operations"].as_array_mut().unwrap().insert(
            0,
            json!({
                "op":"sequence.settings","sequenceId":"main","fps":{"n":24000,"d":1000},
                "width":1920,"height":1080
            }),
        );
        call("project_validate", json!({"transaction":tx})).unwrap();
        let staged = call(
            "proposal_stage",
            json!({"proposalId":"first","runId":"test","transaction":tx}),
        )
        .unwrap();
        assert_eq!(staged["status"], "pending");
        let stored = srv
            .session
            .get_proposal_transaction(&agent, "main", "first")
            .unwrap();
        let ops = serde_json::to_value(stored.operations).unwrap();
        assert_eq!(ops[0]["fps"], json!({"n":24,"d":1}));
        assert_eq!(ops[1]["clip"]["sourceIn"], json!({"n":0,"d":1}));
        assert_eq!(ops[1]["clip"]["speed"], json!({"n":1,"d":1}));
        assert_eq!(
            srv.session.preview_head(&agent, "main").unwrap().revision,
            0
        );
        tx["operations"][1]["clip"]["speed"]["d"] = json!(0);
        assert!(call("project_validate", json!({"transaction":tx})).is_err());
        let human = srv.session.local_reviewer();
        let review = srv.session.review_proposal(&human, "first").unwrap();
        srv.session
            .decide_proposal(
                &human,
                "first",
                0,
                &review.review_digest,
                "accept",
                "approved",
            )
            .unwrap();
        let head = srv.session.preview_head(&agent, "main").unwrap();
        let seq = &head.sequences["main"];
        assert_eq!(
            (seq.width, seq.height, seq.fps.n, seq.fps.d),
            (1920, 1080, 24, 1)
        );
        assert_eq!(seq.clips["shot"].source_in.d, 1);
        tx["baseRevision"] = json!(1);
        tx["transactionId"] = json!("resize");
        tx["operations"].as_array_mut().unwrap().truncate(1);
        tx["operations"][0]["fps"] = json!({"n":25,"d":1});
        assert_eq!(
            call("project_validate", json!({"transaction":tx}))
                .unwrap_err()
                .code,
            ErrorCode::InUse
        );
        // Agents can discover and propose a format change after the first edit.
        // As with any edit, staging it must leave the current cut alone.
        let schema = call("schema_get", json!({"name":"sequence.conform"})).unwrap();
        assert_eq!(
            schema["schema"]["properties"]["op"]["const"],
            "sequence.conform"
        );
        tx["operations"][0] = json!({
            "op":"sequence.conform","sequenceId":"main","fps":{"n":25000,"d":1000},
            "width":1080,"height":1920
        });
        call("project_validate", json!({"transaction":tx})).unwrap();
        let staged = call(
            "proposal_stage",
            json!({"proposalId":"portrait","runId":"test","transaction":tx}),
        )
        .unwrap();
        assert_eq!(staged["status"], "pending");
        let stored = srv
            .session
            .get_proposal_transaction(&agent, "main", "portrait")
            .unwrap();
        let ops = serde_json::to_value(stored.operations).unwrap();
        assert_eq!(ops[0]["fps"], json!({"n":25,"d":1}));
        assert_eq!(srv.session.preview_head(&agent, "main").unwrap(), head);
        assert!(srv
            .session
            .step_history(&human, "private", false, 1)
            .is_err());
        assert!(srv
            .session
            .restore_revision(&human, "private", 0, 1)
            .is_err());
        assert!(srv
            .session
            .revert_run(&human, "private", "run", 1, true, None)
            .is_err());
        srv.session.step_history(&human, "main", false, 1).unwrap();
        let original = srv.session.preview_head(&agent, "main").unwrap();
        assert_eq!(
            serde_json::to_value(&original.sequences["main"]).unwrap(),
            project["sequences"]["main"]
        );
    }

    #[test]
    fn desktop_ipc_rechecks_interleaved_clients_and_reconnects() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path();
        fs::copy(
            kit_fixture_dir().join("project.json"),
            dir.join("project.json"),
        )
        .unwrap();
        let db = ovp_session::journal_path(dir).unwrap();
        let mut editor = McpServer::open(dir, &db, None).unwrap();
        std::sync::Arc::get_mut(&mut editor.session)
            .unwrap()
            .enable_editor()
            .unwrap();
        let _host = ipc::DesktopHost::start(dir, &db, &editor.session).unwrap();
        let pair = |name: &str| {
            let info = editor
                .session
                .begin_pairing(Grant::agent_default(name, "film", 5))
                .unwrap();
            let id = info["pairingId"].as_str().unwrap();
            editor
                .session
                .confirm_pairing(id, info["challenge"].as_str().unwrap())
                .unwrap();
            id.to_string()
        };
        let a = pair("editor_a");
        let b = pair("editor_b");
        let s = McpServer::open(dir, &db, None).unwrap();
        let req = r#"{"jsonrpc":"2.0","method":"tools/list","id":1,"params":{}}"#;
        for id in [&a, &b, &a] {
            let reply = ipc::forward(&s, id, req).unwrap().unwrap();
            assert!(reply["result"]["tools"].is_array(), "{reply}");
        }
        editor.session.unpair_id(&a).unwrap();
        assert!(ipc::forward(&s, &a, req).is_err());
        let reopened = McpServer::open(dir, &db, None).unwrap();
        assert!(ipc::forward(&reopened, &b, req).is_ok());
        editor.session.unpair_id(&b).unwrap();
    }

    #[test]
    fn mcp_server_end_to_end_two_actors_restart_preview_and_revocation() {
        let tmp = TempDir::new().unwrap();
        let proj_dir = tmp.path().join("film");
        fs::create_dir_all(proj_dir.join("media")).unwrap();
        fs::copy(
            kit_fixture_dir().join("project.json"),
            proj_dir.join("project.json"),
        )
        .unwrap();
        fs::copy(
            kit_fixture_dir().join("media/numbered.mov"),
            proj_dir.join("media/numbered.mov"),
        )
        .unwrap();
        let db = tmp.path().join("journal.sqlite");

        let agent = Grant::agent_default("assistant", "film", 60);
        let human = Grant::human_local("film");
        let agent_tok = agent.token.clone();
        let human_tok = human.token.clone();

        let call =
            |srv: &McpServer, tok: &str, method: &str, name: Option<&str>, args: Value| -> Value {
                let req = if let Some(tname) = name {
                    json!({
                        "jsonrpc": "2.0", "id": 1, "method": method,
                        "params": {
                            "_meta": {
                                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                                "io.ovp/grantToken": tok
                            },
                            "name": tname,
                            "arguments": args
                        }
                    })
                } else {
                    json!({
                        "jsonrpc": "2.0", "id": 1, "method": method,
                        "params": { "_meta": { "io.ovp/grantToken": tok } }
                    })
                };
                srv.handle_message(&serde_json::to_string(&req).unwrap())
                    .unwrap()
            };

        let srv = McpServer::open(&proj_dir, &db, Some(agent_tok.clone())).unwrap();
        srv.session.register_grant(agent.clone());

        // 1. Grant-filtered tools/list: agent MUST NOT see proposal_decide or run_revert!
        let agent_tools = call(&srv, &agent_tok, "tools/list", None, json!({}));
        let names: Vec<&str> = agent_tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"proposal_stage"));
        assert!(names.contains(&"branch_create"));
        assert!(!names.contains(&"proposal_decide"));
        assert!(!names.contains(&"run_revert"));

        // 2. schema_get works for both tools ("timeline_query") and operations ("clip.trim")
        let sg = call(
            &srv,
            &agent_tok,
            "tools/call",
            Some("schema_get"),
            json!({"name": "clip.trim"}),
        );
        assert_eq!(sg["result"]["isError"], false);
        assert_eq!(sg["result"]["resultType"], "complete");

        // 3. timeline_query returns unified envelope { revision, units, data }
        let tq = call(
            &srv,
            &agent_tok,
            "tools/call",
            Some("timeline_query"),
            json!({"projectId": "film", "branchId": "main", "revision": 0, "sequenceId": "main", "startFrame": 0, "endFrame": 144}),
        );
        assert_eq!(tq["result"]["isError"], false);
        assert_eq!(
            tq["result"]["structuredContent"]["units"]["audioRate"],
            48000
        );
        assert_eq!(
            tq["result"]["structuredContent"]["data"]["clips"]["opening"]["length"],
            144
        );

        // 4. edit_compile -> proposal_stage by assistant
        let comp = call(
            &srv,
            &agent_tok,
            "tools/call",
            Some("edit_compile"),
            json!({
                "projectId": "film", "branchId": "main", "baseRevision": 0, "transactionId": "opening96",
                "intent": {"kind": "trim.linked", "sequenceId": "main", "clipId": "opening", "edge": "tail", "toFrame": 96}
            }),
        );
        let tx = comp["result"]["structuredContent"]["transaction"].clone();
        let st = call(
            &srv,
            &agent_tok,
            "tools/call",
            Some("proposal_stage"),
            json!({"proposalId": "first", "runId": "assembly", "transaction": tx}),
        );
        assert_eq!(st["result"]["structuredContent"]["status"], "pending");

        // 5. Simulate restart: drop and reopen McpServer!
        drop(srv);
        let srv = McpServer::open(&proj_dir, &db, Some(agent_tok.clone())).unwrap();
        srv.session.register_grant(agent.clone());

        assert!(call(&srv, &human_tok, "tools/list", None, json!({}))
            .get("error")
            .is_some());
        assert!(srv.session.agent_for_request("local-human").is_err());
        let rv = srv
            .review_locally(
                "proposal_review",
                &json!({"projectId":"film","branchId":"main","proposalId":"first"}),
            )
            .unwrap();
        let dec = srv
            .review_locally(
                "proposal_decide",
                &json!({
                    "projectId":"film", "branchId":"main","proposalId":"first",
                    "reviewDigest":rv["reviewDigest"], "expectedRevision":0,
                    "decision":"accept", "reason":"Ship tighter opening"
                }),
            )
            .unwrap();
        assert_eq!(dec["status"], "accepted");
        let invalid = json!({"projectId":"film","branchId":"main","runId":"assembly","expectedRevision":1,"apply":true});
        assert!(contract::validate("run_revert", &invalid, false).is_err());

        // 6. Real Metal frame preview via preview_get_frame!
        let pf = call(
            &srv,
            &agent_tok,
            "tools/call",
            Some("preview_get_frame"),
            json!({"projectId": "film", "branchId": "main", "revision": 1, "sequenceId": "main", "frame": 95, "maxWidth": 320}),
        );
        assert_eq!(pf["result"]["isError"], false, "{pf}");
        let rel_uri = pf["result"]["structuredContent"]["uri"].as_str().unwrap();
        assert!(
            proj_dir.join(rel_uri).exists(),
            "Metal preview PNG must be created on disk"
        );
        let path = proj_dir.join(rel_uri).canonicalize().unwrap();
        srv.cached_preview(&path, |_| panic!("identical frame should hit the cache"))
            .unwrap();
        fs::write(&path, b"partial").unwrap();
        let failed = srv.cached_preview(&path, |target| {
            assert_eq!(target, path);
            ovp_plan::write_png_rgba(target, 1, 1, &[0; 3])?;
            Ok(vec![])
        });
        assert!(failed.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"partial");
        srv.cached_preview(&path, |target| {
            ovp_plan::write_png_rgba(target, 1, 1, &[0; 4])?;
            Ok(vec![])
        })
        .unwrap();
        assert!(fs::read(&path).unwrap().starts_with(b"\x89PNG"));
        let small = call(
            &srv,
            &agent_tok,
            "tools/call",
            Some("preview_get_frame"),
            json!({"projectId":"film","branchId":"main","revision":1,"sequenceId":"main","frame":95,"maxWidth":80}),
        );
        let png = fs::read(
            proj_dir.join(
                small["result"]["structuredContent"]["uri"]
                    .as_str()
                    .unwrap(),
            ),
        )
        .unwrap();
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 80);
        let mut sheets = Vec::new();
        for frames in [[10, 12], [12, 10]] {
            let sheet = call(
                &srv,
                &agent_tok,
                "tools/call",
                Some("preview_contact_sheet"),
                json!({"projectId":"film","branchId":"main","revision":1,"sequenceId":"main","frames":frames}),
            );
            assert_eq!(sheet["result"]["isError"], false, "{sheet}");
            sheets.push(sheet["result"]["structuredContent"]["artifactId"].clone());
        }
        assert_ne!(sheets[0], sheets[1]);

        assert!(srv.session.revoke_token(&agent_tok));
        let denied = call(
            &srv,
            &agent_tok,
            "tools/call",
            Some("project_inspect"),
            json!({"projectId": "film", "branchId": "main"}),
        );
        assert_eq!(denied["result"]["isError"], true);
        assert!(denied["result"].get("structuredContent").is_none());
        let error: Value =
            serde_json::from_str(denied["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(error["code"], "PERMISSION_DENIED");
    }
}
