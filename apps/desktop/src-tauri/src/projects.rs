//! One live editor session per directory, and one foreground project. Each
//! activation gets a fresh number, so a delayed IPC call cannot follow focus
//! across tabs (including two copies with the very same OVP projectId).
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::ipc::{CommandArg, CommandItem, InvokeBody, InvokeError};

pub(super) struct ActiveWorkspace {
    pub(super) agent: Arc<ovp_mcp::ipc::DesktopHost>,
    pub dir: PathBuf,
    db: PathBuf,
    pub host: Arc<SessionHost>,
    pub human: Grant,
    demo: bool,
    events: Arc<AtomicU64>,
}

#[derive(Default)]
pub(super) struct OpenTabs {
    tabs: BTreeMap<String, ActiveWorkspace>,
    active: Option<String>,
}

pub(super) struct EditorState<'a> {
    pub state: &'a AppState,
    pub session: u64,
}

impl std::ops::Deref for EditorState<'_> {
    type Target = AppState;
    fn deref(&self) -> &AppState {
        self.state
    }
}

const CHANGED: &str = "The active project changed. Select the project and try again.";

impl EditorState<'_> {
    pub fn check(&self) -> Result<(), String> {
        if self.session == 0 || self.session != self.focus.load(Ordering::Acquire) {
            Err(CHANGED.to_string())
        } else {
            Ok(())
        }
    }
}

impl<'a, R: tauri::Runtime> CommandArg<'a, R> for EditorState<'a> {
    fn from_command(item: CommandItem<'a, R>) -> Result<Self, InvokeError> {
        let session = match item.message.payload() {
            InvokeBody::Json(value) => value["projectSession"].as_u64(),
            _ => None,
        }
        .ok_or_else(|| InvokeError::from(CHANGED))?;
        let editor = Self {
            state: State::<AppState>::from_command(item)?.inner(),
            session,
        };
        editor.check()?;
        Ok(editor)
    }
}

pub(super) fn with_ws<T>(
    state: &EditorState<'_>,
    f: impl FnOnce(&ActiveWorkspace) -> OvpResult<T>,
) -> Result<T, String> {
    let guard = state.workspace.lock().unwrap();
    state.check()?;
    let ws = guard
        .active
        .as_ref()
        .and_then(|key| guard.tabs.get(key))
        .ok_or(CHANGED)?;
    f(ws).map_err(err_str)
}

/// Resolve the active session once. A slow checksum or encoder must not
/// hold the tab mutex, run on the async command thread, or follow a tab switch.
pub(super) async fn workspace_worker<T: Send + 'static>(
    state: &EditorState<'_>,
    run: impl FnOnce(Arc<SessionHost>, Grant, PathBuf) -> OvpResult<T> + Send + 'static,
) -> Result<T, String> {
    let (host, human, dir) = with_ws(state, |ws| {
        Ok((ws.host.clone(), ws.human.clone(), ws.dir.clone()))
    })?;
    tauri::async_runtime::spawn_blocking(move || run(host, human, dir))
        .await
        .map_err(|e| e.to_string())?
        .map_err(err_str)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OpenProjectResponse {
    project_dir: String,
    project: Project,
    inspect: InspectResponse,
    project_session: u64,
    demo: bool,
}

impl ActiveWorkspace {
    fn snapshot(&self, session: u64) -> OvpResult<OpenProjectResponse> {
        Ok(OpenProjectResponse {
            project_dir: self.dir.to_string_lossy().into_owned(),
            project: self.host.snapshot(&self.human, None, "main")?,
            inspect: self.host.inspect(&self.human, "main")?,
            project_session: session,
            demo: self.demo,
        })
    }
}

impl OpenTabs {
    // Validate the incoming tab before retiring the previous one. On failure
    // the previous monitor, agent target and session number all remain valid.
    fn focus(
        &mut self,
        detach: impl FnOnce(),
        state: &AppState,
        dir: Option<String>,
        close: Option<String>,
        incoming: Option<ActiveWorkspace>,
    ) -> OvpResult<Option<OpenProjectResponse>> {
        if close.is_some() && dir == close {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                "Cannot close and select the same tab",
            ));
        }
        let change = incoming.is_some() || self.active != dir;
        let session = state.focus.load(Ordering::Acquire) + u64::from(change);
        let response = dir
            .as_ref()
            .map(|path| {
                incoming
                    .as_ref()
                    .or_else(|| self.tabs.get(path))
                    .ok_or_else(|| {
                        OvpError::new(ErrorCode::NotFound, "This project tab was closed.")
                    })?
                    .snapshot(session)
            })
            .transpose()?;

        if change {
            if let Some(old) = self.active.as_ref().and_then(|key| self.tabs.get(key)) {
                old.events.store(0, Ordering::Release);
            }
            state.focus.store(session, Ordering::Release);
            state.summary_generation.fetch_add(1, Ordering::Relaxed);
            state.audio_clock.lock().unwrap().take();
            state.renderer.lock().unwrap().take();
            state.monitor.lock().unwrap().clear();
            if state.viewer.lock().unwrap().take().is_some() {
                detach();
            }
            if let (Some(key), Some(tab)) = (&dir, incoming) {
                self.tabs.insert(key.clone(), tab);
            }
            self.active = dir;
            if let Some(tab) = self.active.as_ref().and_then(|key| self.tabs.get(key)) {
                tab.events.store(session, Ordering::Release);
                if let Ok(bridge) = &state.bridge {
                    bridge.select(&tab.agent);
                }
            } else if let Ok(bridge) = &state.bridge {
                bridge.clear();
            }
        }
        if let Some(key) = close {
            self.tabs.remove(&key);
        }
        Ok(response)
    }

    pub fn flush_demo(&self, path: &Path) -> OvpResult<()> {
        if let Some(tab) = self.tabs.values().find(|ws| ws.dir == path) {
            tab.host.flush_portable(tab.dir.join("project.json"))?;
        }
        Ok(())
    }
}

fn wire_events(host: &SessionHost, app: AppHandle, events: Arc<AtomicU64>) {
    host.subscribe(Arc::new(move |ev: &SessionEvent| {
        let session = events.load(Ordering::Acquire);
        if session == 0 {
            return;
        }
        if let Ok(mut payload) = serde_json::to_value(ev) {
            payload["projectSession"] = json!(session);
            let _ = match ev {
                SessionEvent::ProjectChanged { .. } => {
                    payload["invalidatedRanges"] =
                        json!([{"start":0, "end":ovp_time::MAX_SAFE_INT}]);
                    app.emit("project-changed", payload)
                }
                SessionEvent::ProposalUpdated { .. } => app.emit("proposal-updated", payload),
            };
        }
    }));
}

pub(super) fn attach_workspace(
    state: &State<'_, AppState>,
    app: &AppHandle,
    dir: PathBuf,
    initial: Option<&Project>,
    demo: bool,
) -> OvpResult<OpenProjectResponse> {
    let db = ovp_session::journal_path(&dir)?;
    let mut tabs = state.workspace.lock().unwrap();
    let key = dir.to_string_lossy().into_owned();
    if initial.is_none() {
        // The journal is bound to the directory identity, including symlinks
        // and case aliases. Copies of a package have separate journals.
        if let Some((existing, _)) = tabs.tabs.iter().find(|(_, tab)| tab.db == db) {
            let target = existing.clone();
            return tabs
                .focus(|| monitor::detach(app), state, Some(target), None, None)
                .map(Option::unwrap);
        }
        if tabs.tabs.contains_key(&key) {
            return Err(OvpError::new(
                ErrorCode::InUse,
                "This folder was replaced. Close the old tab before reopening it.",
            ));
        }
    }
    let workspace = open_workspace(dir, db, initial, demo)?;
    wire_events(&workspace.host, app.clone(), workspace.events.clone());
    tabs.focus(
        || monitor::detach(app),
        state,
        Some(key),
        None,
        Some(workspace),
    )
    .map(Option::unwrap)
}

fn open_workspace(
    dir: PathBuf,
    db: PathBuf,
    initial: Option<&Project>,
    demo: bool,
) -> OvpResult<ActiveWorkspace> {
    let pfile = dir.join("project.json");
    let loaded_init =
        if initial.is_none() && pfile.exists() && !ovp_session::journal_initialized(&db)? {
            Some(ovp_session::load_editor_project(&dir, false)?)
        } else {
            None
        };
    ovp_plan::plugins::refresh()?;
    let mut session =
        SessionHost::open(&db, initial.or(loaded_init.as_ref()), Some(pfile.clone()))?;
    session.enable_editor()?;
    let host = Arc::new(session);
    let events = Arc::new(AtomicU64::new(0));
    let human = host.local_reviewer();
    if initial.is_some() || (demo && !pfile.exists()) {
        host.flush_portable(&pfile)?;
    }
    if demo {
        let project = host.snapshot(&human, None, "main")?;
        host.register_grant(Grant::agent_default("assistant", &project.project_id, 120));
    }
    let agent = ovp_mcp::ipc::DesktopHost::start(&dir, &db, &host)?;
    Ok(ActiveWorkspace {
        agent,
        dir,
        db,
        host,
        human,
        demo,
        events,
    })
}

#[tauri::command]
pub(super) async fn project_focus(
    app: AppHandle,
    state: State<'_, AppState>,
    dir: Option<String>,
    close: Option<String>,
) -> Result<Option<OpenProjectResponse>, String> {
    state
        .workspace
        .lock()
        .unwrap()
        .focus(|| monitor::detach(&app), &state, dir, close, None)
        .map_err(err_str)
}

#[tauri::command]
pub(super) fn launch_demo() -> bool {
    std::env::args_os().any(|arg| arg == "--demo")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_worker_releases_editor_during_file_checks() {
        let root = tempfile::tempdir().unwrap();
        let app = Arc::new(AppState::with_bridge(Err("no discovery in tests".into())));
        let dir = root.path().join("cut");
        fs::create_dir(&dir).unwrap();
        let project = empty_project("Cut".into(), 24, 1, 1920, 1080).unwrap();
        let ws = open_workspace(
            dir.clone(),
            root.path().join("test.sqlite"),
            Some(&project),
            false,
        )
        .unwrap();
        let project_session = app
            .workspace
            .lock()
            .unwrap()
            .focus(
                || panic!("unexpected viewer"),
                &app,
                Some("cut".into()),
                None,
                Some(ws),
            )
            .unwrap()
            .unwrap()
            .project_session;
        let state = EditorState {
            state: &app,
            session: project_session,
        };
        let caller = std::thread::current().id();
        let editor = app.clone();
        tauri::async_runtime::block_on(workspace_worker(&state, move |host, human, folder| {
            assert_ne!(caller, std::thread::current().id());
            assert_eq!(folder, dir);
            assert!(editor.workspace.try_lock().is_ok());
            let other = EditorState {
                state: &editor,
                session: project_session,
            };
            assert_eq!(
                with_ws(&other, |ws| ws.host.snapshot(&ws.human, None, "main"))
                    .unwrap()
                    .project_id,
                project.project_id
            );
            let stale = ovp_suite::media_import::generate_asset_proxy(
                &host,
                &human,
                &folder,
                "main",
                Some(9),
                "absent",
            )
            .unwrap_err();
            assert_eq!(stale.code, ErrorCode::RevisionConflict);
            Ok(())
        }))
        .unwrap();
        // Exercise the command itself, including source verification and
        // publication. A changed source must leave a completed proxy alone.
        let original = root.path().join("numbered.mov");
        fs::write(
            &original,
            include_bytes!("../../../../OVP-Developer-Kit-v4/fixture/media/numbered.mov"),
        )
        .unwrap();
        let (revision, source, proxy) = with_ws(&state, |ws| {
            ovp_suite::media_import::import_media(
                &ws.host,
                &ws.human,
                &ws.dir,
                &original,
                "shot",
                true,
                |_| {},
            )?;
            let p = ws.host.snapshot(&ws.human, None, "main")?;
            let asset = &p.assets["shot"];
            Ok((
                p.revision,
                ovp_format::media_path::resolve(&ws.dir, &asset.uri, Some(&asset.sha256))?,
                proxy_path_for(&ws.dir, &asset.sha256),
            ))
        })
        .unwrap();
        let run = || {
            tauri::async_runtime::block_on(proxy_generate(
                EditorState {
                    state: &app,
                    session: project_session,
                },
                "main".into(),
                revision,
                "shot".into(),
            ))
        };
        let info = run().unwrap();
        let encoded = fs::read(&proxy).unwrap();
        assert!(!encoded.is_empty());
        assert_eq!(info["sizeBytes"], encoded.len());
        fs::write(source, b"changed source").unwrap();
        let error: Value = serde_json::from_str(&run().unwrap_err()).unwrap();
        assert_eq!(error["code"], "HASH_MISMATCH");
        assert_eq!(fs::read(proxy).unwrap(), encoded);
        let stale = EditorState {
            state: &app,
            session: project_session + 1,
        };
        assert!(tauri::async_runtime::block_on(workspace_worker(
            &stale,
            |_, _, _| -> OvpResult<()> { panic!("stale worker started") }
        ))
        .is_err());
    }

    #[test]
    fn stale_commits_cannot_cross_copies_or_reactivated_tabs() {
        let temp = tempfile::tempdir().unwrap();
        // Keep all IPC files, databases and projects in this test folder.
        let app = AppState::with_bridge(Err("no discovery in tests".into()));
        let project = empty_project("Same".into(), 24000, 1001, 1920, 1080).unwrap();
        let workspace = |key: &str| {
            let path = temp.path().join(key);
            fs::create_dir(&path).unwrap();
            let db = temp.path().join(format!("{key}.sqlite"));
            open_workspace(path, db, Some(&project), false).unwrap()
        };
        let focus = |key: Option<&str>, close: Option<&str>, incoming| {
            app.workspace.lock().unwrap().focus(
                || panic!("no native viewer attached"),
                &app,
                key.map(str::to_owned),
                close.map(str::to_owned),
                incoming,
            )
        };
        let state = |session| EditorState {
            state: &app,
            session,
        };
        let first = focus(Some("one"), None, Some(workspace("one")))
            .unwrap()
            .unwrap();
        let first_session = first.project_session;
        let tx = Transaction {
            api_version: project.schema_version.clone(),
            project_id: project.project_id.clone(),
            transaction_id: "change_format".into(),
            description: "Change resolution".into(),
            base_revision: 0,
            branch_id: "main".into(),
            operations: vec![ovp_format::Operation::SequenceSettings {
                sequence_id: "main".into(),
                fps: ovp_time::WireRational { n: 24, d: 1 },
                width: Some(1080),
                height: Some(1920),
            }],
        };
        assert!(focus(Some("missing"), None, None).is_err());
        project_validate(state(first_session), tx.clone()).unwrap();
        let copy = focus(Some("copy"), None, Some(workspace("copy")))
            .unwrap()
            .unwrap();
        assert_eq!(copy.project.project_id, first.project.project_id);
        assert_ne!(copy.project_dir, first.project_dir);
        assert_eq!(
            project_commit(state(first_session), tx.clone()).unwrap_err(),
            CHANGED
        );
        let original = focus(Some("one"), None, None).unwrap().unwrap();
        assert_ne!(original.project_session, first_session);
        assert_eq!(
            project_commit(state(first_session), tx.clone()).unwrap_err(),
            CHANGED
        );
        project_commit(state(original.project_session), tx.clone()).unwrap();
        project_save(state(original.project_session)).unwrap();
        let copy = focus(Some("copy"), None, None).unwrap().unwrap();
        for (key, width) in [("one", 1080), ("copy", 1920)] {
            let document = fs::read_to_string(temp.path().join(key).join("project.json")).unwrap();
            let disk: Project = ovp_format::parse_dto(&document).unwrap();
            assert_eq!(disk.sequences["main"].width, width);
        }
        assert_eq!(copy.project.sequences["main"].width, 1920);
        assert_eq!(copy.project.revision, 0);
        assert_eq!(
            focus(Some("one"), None, None)
                .unwrap()
                .unwrap()
                .project
                .sequences["main"]
                .width,
            1080
        );
        assert!(focus(None, None, None).unwrap().is_none());
        assert_eq!(
            project_commit(state(copy.project_session), tx).unwrap_err(),
            CHANGED
        );
        assert!(focus(None, Some("one"), None).unwrap().is_none());
        assert!(focus(Some("one"), None, None).is_err());
        assert_eq!(
            focus(Some("copy"), None, None)
                .unwrap()
                .unwrap()
                .project
                .revision,
            0
        );
    }
}
