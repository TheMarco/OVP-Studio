//! Review local batches outside approved folders. Verified Hub results use the editor access mode.
use super::*;
use ovp_format::{media_path, Asset, Operation};
use std::{collections::BTreeSet, path::Component};

const MAX_FILES: usize = 128;
const PAGE: usize = 100;
const MEDIA_EXTENSIONS: &[&str] = &[
    "mov", "mp4", "m4v", "mkv", "webm", "avi", "mxf", "mts", "m2ts", "mpg", "mpeg", "mp3", "wav",
    "aif", "aiff", "flac", "m4a", "aac", "caf", "ogg", "opus", "jpg", "jpeg", "png", "tif", "tiff",
    "webp", "heic", "avif", "bmp", "gif", "exr",
];

pub(super) fn tools() -> [Value; 3] {
    [
        json!({
            "name":"media_list",
            "description":"List media on main or an alternate you own. Pass nextOffset as offset for more.",
            "inputSchema":{"type":"object","properties":{"branchId":{"type":"string"},"offset":{"type":"integer","minimum":0}},"additionalProperties":false}
        }),
        json!({
            "name":"media_import",
            "description":"Copy individual absolute media paths into the selected cut (default main). Use your alternate branchId to keep Original untouched. Files under the approved media folder import automatically. Otherwise Studio asks once per batch. Poll media_import_status with requestId.",
            "inputSchema":{"type":"object","required":["projectId","files"],"properties":{
                "projectId":{"type":"string","description":"From project_inspect or media_list."},
                "branchId":{"type":"string"},
                "files":{"type":"array","minItems":1,"maxItems":MAX_FILES,"uniqueItems":true,"items":{"type":"string","maxLength":4096}}
            },"additionalProperties":false}
        }),
        json!({
            "name":"media_import_status",
            "description":"Check one media_import request. While awaitingApproval or importing, keep checking this tool instead of submitting again. On complete, assets match input order. If denied, stop. For a failed batch, correct the indicated file before retrying.",
            "inputSchema":{"type":"object","required":["requestId"],"properties":{"requestId":{"type":"string"}},"additionalProperties":false}
        }),
    ]
}

fn invalid(message: &str) -> OvpError {
    OvpError::new(ErrorCode::InvalidInput, message)
}
fn stale() -> OvpError {
    OvpError::new(
        ErrorCode::PermissionDenied,
        "This import is no longer authorized for this project. Request a new import.",
    )
}
fn io_error(e: io::Error) -> OvpError {
    OvpError::new(ErrorCode::IoFailure, e.to_string())
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Batch {
    project_id: String,
    #[serde(default = "original")]
    branch_id: String,
    files: Vec<String>,
}
fn original() -> String {
    "main".into()
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct List {
    #[serde(default = "original")]
    branch_id: String,
    #[serde(default)]
    offset: usize,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Status {
    request_id: String,
}

fn validate_files(files: &[String]) -> OvpResult<()> {
    if !(1..=MAX_FILES).contains(&files.len()) {
        return Err(invalid("Select between 1 and 128 media files."));
    }
    let mut seen = BTreeSet::new();
    for file in files {
        let path = Path::new(file);
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        #[cfg(windows)]
        if !matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)))
            || file[2..].contains(':')
            || file.ends_with('\\')
        {
            return Err(invalid(
                "Choose a file on a local drive, using its full drive path.",
            ));
        }
        if !path.is_absolute()
            || file.len() > 4096
            || file.ends_with('/')
            || file.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
            || path.components().any(|c| matches!(c, Component::ParentDir))
            || !seen.insert(path)
            || !MEDIA_EXTENSIONS.contains(&ext.as_str())
        {
            return Err(invalid("Use distinct absolute paths to individual video, audio or image files. Folders, links and relative paths aren't supported."));
        }
    }
    Ok(())
}

enum State {
    Waiting,
    Importing(usize),
    Finished(Value),
}
pub(super) struct Import {
    id: String,
    pairing: String,
    activity: ovp_session::ImportActivity,
    client: Client,
    branch: String,
    automatic: bool,
    hub_offer: Option<String>,
    files: Vec<String>,
    deadline: Instant,
    state: State,
}
impl Import {
    pub(super) fn active_at(&self, now: Instant) -> bool {
        self.deadline > now || matches!(self.state, State::Importing(_))
    }
    pub(super) fn prompt(&self, project: &str) -> Option<Value> {
        if self.automatic {
            return None;
        }
        let progress = match self.state {
            State::Waiting => None,
            State::Importing(n) => Some(n),
            State::Finished(_) => return None,
        };
        Some(
            json!({"id":self.id,"name":self.client.name,"launcher":self.client.launcher,
            "project":if self.branch == "main" { project.to_owned() } else { format!("{project} · {}",self.branch) },"files":self.files,"imported":progress}),
        )
    }
    fn status(&self) -> Value {
        let mut result = match &self.state {
            State::Waiting => {
                json!({"status":"awaitingApproval","message":"Approve the file list in OVP Studio."})
            }
            State::Importing(n) => json!({"status":"importing","processed":n}),
            State::Finished(v) => v.clone(),
        };
        result["requestId"] = json!(self.id);
        result["total"] = json!(self.files.len());
        result
    }
    fn finish(&mut self, result: Value) {
        self.state = State::Finished(result);
        self.deadline = Instant::now() + Duration::from_secs(900);
    }
}

fn entry(id: &str, asset: &Asset) -> Value {
    json!({"assetId":id,"name":asset.name,"streams":asset.streams})
}

impl ProjectAccess {
    pub(super) fn media_tool(
        self: &Arc<Self>,
        host: &ipc::DesktopHost,
        client: &Client,
        pairing: &str,
        grant: &Grant,
        req: &Value,
        hub_offer: Option<String>,
    ) -> Option<Value> {
        let params = &req["params"];
        let name = params["name"].as_str()?;
        if !matches!(name, "media_list" | "media_import" | "media_import_status") {
            return None;
        }
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let result = (|| -> OvpResult<Value> {
            if params["_meta"].get("io.ovp/grantToken").is_some() {
                return Err(stale());
            }
            let current = host.session.agent_for_request(&grant.token)?;
            if current.desktop_client.as_deref() != Some(&client.binding) {
                return Err(stale());
            }
            if name == "media_list" {
                let List { offset, branch_id } = serde_json::from_value(args)
                    .map_err(|_| invalid("Expected an optional nonnegative offset."))?;
                host.session.authorize_branch(&current, &branch_id)?;
                let p = host.session.preview_head(&current, &branch_id)?;
                let seq = &p.sequences[&p.main_sequence_id];
                let assets: Vec<_> = p
                    .assets
                    .iter()
                    .skip(offset)
                    .take(PAGE)
                    .map(|(id, a)| entry(id, a))
                    .collect();
                let next = offset.saturating_add(assets.len());
                return Ok(
                    json!({"projectId":p.project_id,"schemaVersion":p.schema_version,"revision":p.revision,"branchId":branch_id,
                    "sequenceId":p.main_sequence_id,"fps":seq.fps,"width":seq.width,"height":seq.height,
                    "assets":assets,"total":p.assets.len(),"nextOffset":(next<p.assets.len()).then_some(next)}),
                );
            }
            current.check(&host.session.project_id(), Some("main"), Capability::Stage)?;
            let mut d = self.decisions.lock().unwrap();
            d.prune();
            if d.closed {
                return Err(stale());
            }
            if name == "media_import_status" {
                let Status { request_id } = serde_json::from_value(args)
                    .map_err(|_| invalid("Supply the requestId from media_import."))?;
                let find = |d: &Decisions| {
                    d.imports
                        .iter()
                        .position(|j| j.id == request_id && j.pairing == pairing)
                };
                let (guard, _) = self
                    .changed
                    .wait_timeout_while(d, Duration::from_secs(3), |d| {
                        find(d).is_some_and(|i| !matches!(d.imports[i].state, State::Finished(_)))
                    })
                    .unwrap();
                let pos = find(&guard).ok_or_else(stale)?;
                return Ok(guard.imports[pos].status());
            }
            let batch: Batch = serde_json::from_value(args).map_err(|_| {
                invalid("Supply projectId and an array of absolute file paths in files.")
            })?;
            if batch.project_id != current.project_id {
                return Err(stale());
            }
            validate_files(&batch.files)?;
            let activity = host.session.import_activity(&current, &batch.branch_id)?;
            if let Some(job) = d
                .imports
                .iter()
                .find(|j| j.pairing == pairing && !matches!(j.state, State::Finished(_)))
            {
                return if job.files == batch.files
                    && job.branch == batch.branch_id
                    && job.hub_offer == hub_offer
                {
                    Ok(job.status())
                } else {
                    Err(invalid(
                        "Finish the pending import before starting another one.",
                    ))
                };
            }
            if d.imports.len() >= 16 {
                let pos = d
                    .imports
                    .iter()
                    .position(|j| matches!(j.state, State::Finished(_)))
                    .ok_or_else(|| invalid("Too many pending imports."))?;
                d.imports.remove(pos);
            }
            let automatic = automatic_import(&current, &batch.files, hub_offer.as_deref());
            let job = Import {
                id: format!("import_{}", uuid::Uuid::new_v4().simple()),
                pairing: pairing.into(),
                activity,
                client: client.clone(),
                branch: batch.branch_id,
                automatic,
                hub_offer,
                files: batch.files,
                deadline: Instant::now() + Duration::from_secs(300),
                state: if automatic {
                    State::Importing(0)
                } else {
                    State::Waiting
                },
            };
            let reply = job.status();
            let id = job.id.clone();
            d.imports.push(job);
            if automatic {
                let project = self.clone();
                if let Err(error) = std::thread::Builder::new()
                    .name("ovp-agent-import".into())
                    .spawn(move || {
                        let _ = project.process_import(&id);
                    })
                {
                    d.imports.pop();
                    return Err(io_error(error));
                }
            }
            Ok(reply)
        })();
        Some(tool_reply(req, result))
    }

    /// Only reached from the native editor's local Import / Decline buttons.
    pub(super) fn review_import(&self, id: &str, allow: bool) -> OvpResult<bool> {
        let host = self.host.upgrade().ok_or_else(stale)?;
        {
            let mut d = self.decisions.lock().unwrap();
            d.prune();
            let job = d
                .imports
                .iter_mut()
                .find(|j| j.id == id && matches!(j.state, State::Waiting))
                .ok_or_else(stale)?;
            if !allow {
                job.finish(json!({"status":"denied"}));
                self.changed.notify_all();
                return Ok(true);
            }
            if !host.permits_cut(&job.branch) {
                return Err(stale());
            }
            job.state = State::Importing(0);
        }
        self.process_import(id)
    }

    fn process_import(&self, id: &str) -> OvpResult<bool> {
        let host = self.host.upgrade().ok_or_else(stale)?;
        let result = self.import_files(&host, id);
        let mut d = self.decisions.lock().unwrap();
        if let Some(job) = d.imports.iter_mut().find(|j| j.id == id) {
            job.finish(match &result {
                Ok(data) => data.clone(),
                Err(err) => {
                    json!({"status":"failed","code":err.code.as_str(),"message":err.message})
                }
            });
        }
        self.changed.notify_all();
        result.map(|_| true)
    }
}

fn automatic_import(grant: &Grant, files: &[String], hub_offer: Option<&str>) -> bool {
    if !matches!(
        grant.access_mode(),
        AccessMode::Trusted | AccessMode::Autonomous
    ) {
        return false;
    }
    // Only hub_tool supplies this handle, after validating the job and getting
    // its single path from the SDK. The worker revalidates it before commit.
    // A media_import argument or a path inside the inbox never grants access.
    if let Some(offer) = hub_offer {
        return files.len() == 1 && !offer.is_empty();
    }
    let Some(folder) = grant
        .access
        .as_ref()
        .and_then(|a| a.media_folder.as_deref())
    else {
        return false;
    };
    files.iter().all(|file| {
        let path = Path::new(file);
        // The OS picker and shell may spell the same path differently. Never
        // resolve client-provided symlinks. open_source rejects linked components.
        #[cfg(target_os = "macos")]
        let alias = darwin_path(path);
        #[cfg(target_os = "macos")]
        let path = alias.as_path();
        !folder.as_os_str().is_empty()
            && path.starts_with(folder)
            && path != folder
            && !path.components().any(|c| matches!(c, Component::ParentDir))
    })
}
// Don't follow client-specified links or consume devices/pipes. Darwin's /tmp
// and /var are system aliases, so use their real locations when opening them.
#[cfg(target_os = "macos")]
fn darwin_path(source: &Path) -> PathBuf {
    if source.starts_with("/tmp") || source.starts_with("/var") {
        Path::new("/private").join(source.strip_prefix("/").unwrap())
    } else {
        source.to_owned()
    }
}
#[cfg(target_os = "macos")]
fn open_source(source: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let real = darwin_path(source);
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
        .open(real)
}

#[cfg(target_os = "linux")]
fn open_source(source: &Path) -> io::Result<fs::File> {
    use std::os::unix::{ffi::OsStrExt, io::FromRawFd};
    let name = std::ffi::CString::new(source.as_os_str().as_bytes())?;
    // SAFETY: open_how consists only of integer flags, with zero as the ABI default.
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NONBLOCK) as u64;
    how.resolve = libc::RESOLVE_NO_SYMLINKS;
    // SAFETY: both input buffers live for the call. Transfer the returned fd once.
    unsafe {
        let fd = libc::syscall(
            libc::SYS_openat2,
            libc::AT_FDCWD,
            name.as_ptr(),
            &how,
            std::mem::size_of_val(&how),
        );
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(fs::File::from_raw_fd(fd as i32))
    }
}

#[cfg(windows)]
fn open_source(source: &Path) -> io::Result<fs::File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    // Keep each directory open without delete sharing through the final open.
    let mut dirs = Vec::new();
    let mut path = PathBuf::new();
    for part in source.components() {
        path.push(part);
        if !matches!(part, Component::Normal(_)) {
            continue;
        }
        let mut opts = fs::OpenOptions::new();
        opts.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
        if path == source {
            opts.read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        } else {
            opts.access_mode(FILE_READ_ATTRIBUTES)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
        }
        let handle = opts.open(&path)?;
        if handle.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if path == source {
            return Ok(handle);
        }
        dirs.push(handle);
    }
    Err(io::ErrorKind::InvalidInput.into())
}

fn copy_source(source: &Path, dest: &Path) -> OvpResult<()> {
    let mut file =
        open_source(source).map_err(|_| invalid("Choose a readable local file, not a link."))?;
    let before = file.metadata().map_err(io_error)?;
    if !before.is_file() {
        return Err(invalid("Choose a regular media file."));
    }
    let mut output = fs::File::create_new(dest).map_err(io_error)?;
    let size = io::copy(&mut file, &mut output).map_err(io_error)?;
    if size != before.len()
        || before.modified().ok() != file.metadata().map_err(io_error)?.modified().ok()
    {
        return Err(invalid("Source changed during import. Try again."));
    }
    output.sync_all().map_err(io_error)
}

pub(super) fn local_folder(root: &Path, name: &str) -> OvpResult<PathBuf> {
    let dir = root.join(name);
    match fs::create_dir(&dir) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(io_error(e)),
    }
    if !dir.symlink_metadata().map_err(io_error)?.is_dir()
        || dir.canonicalize().map_err(io_error)? != dir
    {
        return Err(invalid(
            "Project media and timing folders must be real directories.",
        ));
    }
    Ok(dir)
}

impl ProjectAccess {
    fn import_files(&self, host: &ipc::DesktopHost, id: &str) -> OvpResult<Value> {
        let (pairing, binding, branch, files, automatic, activity, hub_offer) = {
            let d = self.decisions.lock().unwrap();
            let job = d.imports.iter().find(|j| j.id == id).ok_or_else(stale)?;
            (
                job.pairing.clone(),
                job.client.binding.clone(),
                job.branch.clone(),
                job.files.clone(),
                job.automatic,
                job.activity.clone(),
                job.hub_offer.clone(),
            )
        };
        let grant = host
            .session
            .paired_client(&pairing, Some(&binding))
            .map_err(|_| stale())?;
        grant.check(&host.session.project_id(), Some("main"), Capability::Stage)?;
        let check_import = || {
            if !host.permits_cut(&branch) {
                return Err(stale());
            }
            host.session.check_import(&grant, &activity)
        };
        check_import()?;
        if automatic && !automatic_import(&grant, &files, hub_offer.as_deref()) {
            return Err(stale());
        }
        let head = host.session.preview_head(&grant, &branch)?;
        let root = host.dir.canonicalize().map_err(io_error)?;
        let media = local_folder(&root, "media")?;
        // One private directory owns only new copies. Dropping it rolls back
        // a failed batch without deleting any pre-existing project media.
        let batch = tempfile::Builder::new()
            .prefix("import-")
            .tempdir_in(&media)
            .map_err(io_error)?;
        let mut assets = Vec::new();
        let mut operations = Vec::new();
        let mut indices = BTreeMap::new();
        let mut known: BTreeMap<(String, String), String> = BTreeMap::new();
        for (i, src) in files.iter().enumerate() {
            if i > 0 {
                check_import()?;
            }
            {
                let mut d = self.decisions.lock().unwrap();
                let job = d
                    .imports
                    .iter_mut()
                    .find(|j| j.id == id)
                    .ok_or_else(stale)?;
                job.state = State::Importing(i);
            }
            host.session
                .agent_for_request(&grant.token)
                .map_err(|_| stale())?;
            let source = Path::new(src);
            let name = source
                .file_name()
                .and_then(|v| v.to_str())
                .ok_or_else(stale)?;
            // Preserve the source name, including when separate folders
            // contain different files with the same basename.
            let path = if batch.path().join(name).exists() {
                local_folder(batch.path(), &format!("{i:03}"))?.join(name)
            } else {
                batch.path().join(name)
            };
            let probe = (|| {
                copy_source(source, &path)?;
                let (_, uri) = media_path::prepare_import(&root, &path, false)?;
                if !uri.starts_with("media/") {
                    return Err(stale());
                }
                ovp_media::probe_media_asset(&path, &uri, Some(name))
            })()
            .map_err(|e| OvpError::new(e.code, format!("Couldn’t import {name}. {}", e.message)))?;
            let asset = probe.asset;
            let key = (asset.name.clone(), asset.sha256.clone());
            // Reuse verified copies from manual imports or earlier requests.
            let existing = known.get(&key).cloned().or_else(|| {
                head.assets
                    .iter()
                    .find(|(_, a)| {
                        a.sha256 == asset.sha256
                            && a.name == asset.name
                            && a.uri.starts_with("media/")
                            && media_path::verified(&root, &a.uri, &a.sha256).is_ok()
                    })
                    .map(|(id, _)| id.clone())
            });
            if let Some(aid) = existing {
                fs::remove_file(&path).map_err(io_error)?;
                assets.push(entry(&aid, head.assets.get(&aid).unwrap_or(&asset)));
                continue;
            }
            for (_, (hash, index)) in probe.vfr_indices {
                indices.insert(hash, index);
            }
            let aid = format!("a_{}", uuid::Uuid::new_v4().simple());
            assets.push(entry(&aid, &asset));
            known.insert(key, aid.clone());
            operations.push(Operation::AssetAdd {
                asset_id: aid,
                asset,
            });
        }
        check_import()?;
        if hub_offer
            .as_ref()
            .is_some_and(|offer| !hub::intake(offer, None))
        {
            return Err(stale());
        }
        let added = operations.len();
        for (hash, index) in indices {
            ovp_suite::media_import::publish_index(&root, &hash, &index)?;
        }
        let d = self.decisions.lock().unwrap();
        if d.closed || !host.permits_cut(&branch) || !d.imports.iter().any(|j| j.id == id) {
            return Err(stale());
        }
        host.session
            .paired_client(&pairing, Some(&binding))
            .map_err(|_| stale())?;
        let revision = if added == 0 {
            head.revision
        } else {
            // Approval authorizes exactly these generated AssetAdd
            // operations. No caller-supplied transaction or clip edit is run.
            let tx = Transaction {
                api_version: head.schema_version.clone(),
                project_id: head.project_id.clone(),
                branch_id: branch.clone(),
                base_revision: head.revision,
                transaction_id: id.into(),
                description: format!("Import {added} media files from an agent request"),
                operations,
            };
            let receipt = host
                .session
                .commit_approved_import(&grant, &tx, &activity)?;
            let _ = batch.keep();
            receipt.revision
        };
        drop(d);
        let mut reply = json!({"status":"complete","projectId":head.project_id,"revision":revision,"branchId":branch,"added":added,"assets":assets});
        if let Some(offer) = hub_offer {
            reply["hubAcknowledged"] = json!(hub::intake(&offer, Some(id)));
        }
        Ok(reply)
    }
}
