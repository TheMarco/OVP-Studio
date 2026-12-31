//! One authenticated message per local connection. This endpoint is neither
//! HTTP nor an MCP transport. RPC arguments never contain the vault credential.
use super::*;
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    io::{self, Read},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

pub(crate) const MAX: usize = 16 * 1024 * 1024;
fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}
fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    SystemRandom::new().fill(&mut bytes).map_err(|_| denied())?;
    Ok(bytes)
}
fn key(grant: &Grant) -> io::Result<aead::LessSafeKey> {
    let digest = ring::digest::digest(&ring::digest::SHA256, grant.token.as_bytes());
    Ok(aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_256_GCM, digest.as_ref()).map_err(|_| denied())?,
    ))
}
fn send(s: &mut TcpStream, grant: &Grant, context: &[u8], mut bytes: Vec<u8>) -> io::Result<()> {
    if bytes.len() > MAX {
        return Err(denied());
    }
    let nonce = random::<12>()?;
    key(grant)?
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(context),
            &mut bytes,
        )
        .map_err(|_| denied())?;
    s.write_all(&nonce)?;
    s.write_all(&(bytes.len() as u32).to_be_bytes())?;
    s.write_all(&bytes)
}
fn receive(s: &mut TcpStream, grant: &Grant, context: &[u8]) -> io::Result<Vec<u8>> {
    let mut nonce = [0; 12];
    let mut len = [0; 4];
    s.read_exact(&mut nonce)?;
    s.read_exact(&mut len)?;
    let len = u32::from_be_bytes(len) as usize;
    if !(16..=MAX + 16).contains(&len) {
        return Err(denied());
    }
    let mut data = vec![0; len];
    s.read_exact(&mut data)?;
    let plain = key(grant)?
        .open_in_place(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(context),
            &mut data,
        )
        .map_err(|_| denied())?;
    Ok(plain.to_vec())
}

fn configure(s: &TcpStream, seconds: u64) -> io::Result<()> {
    s.set_nodelay(true)?;
    s.set_read_timeout(Some(Duration::from_secs(seconds)))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))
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

pub struct DesktopHost {
    pub playback: ovp_plan::preview::PreviewCache,
    port: u16,
    path: PathBuf,
    pub(crate) dir: PathBuf,
    pub(crate) session: Arc<SessionHost>,
    clients: Mutex<BTreeMap<String, Arc<McpServer>>>,
    active: AtomicUsize,
    automatic: Mutex<AutomaticAccess>,
}
impl DesktopHost {
    pub fn set_automatic_access(&self, enabled: bool) {
        self.set_original_access(enabled, None);
    }

    /// Only the local editor sets this gate. It never confers branch ownership.
    pub fn set_original_access(&self, enabled: bool, viewed: Option<&str>) {
        *self.automatic.lock().unwrap() = if enabled {
            AutomaticAccess::Enabled
        } else {
            AutomaticAccess::OriginalPaused {
                viewed: viewed.map(str::to_owned),
            }
        };
    }

    pub(crate) fn permits_cut(&self, branch: &str) -> bool {
        match &*self.automatic.lock().unwrap() {
            AutomaticAccess::Enabled => true,
            AutomaticAccess::OriginalPaused { viewed } => {
                branch != "main" && viewed.as_deref().is_none_or(|cut| cut == branch)
            }
        }
    }

    pub fn start(dir: &Path, db: &Path, session: &Arc<SessionHost>) -> OvpResult<Arc<Self>> {
        let failure = |e: io::Error| OvpError::new(ErrorCode::IoFailure, e.to_string());
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(failure)?;
        let port = listener.local_addr().map_err(failure)?.port();
        let path = db.with_extension("ipc");
        let host = Arc::new(Self {
            port,
            path,
            dir: dir.to_owned(),
            playback: Default::default(),
            session: session.clone(),
            clients: Mutex::new(BTreeMap::new()),
            active: AtomicUsize::new(0),
            automatic: Mutex::default(),
        });
        let mut tmp =
            tempfile::NamedTempFile::new_in(db.parent().ok_or_else(|| failure(denied()))?)
                .map_err(failure)?;
        write!(tmp, "{port}").map_err(failure)?;
        tmp.persist(&host.path).map_err(|e| failure(e.error))?;
        let weak = Arc::downgrade(&host);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let Some(host) = weak.upgrade() else { break };
                if host.active.load(Ordering::Acquire) >= 8 {
                    continue;
                }
                host.active.fetch_add(1, Ordering::AcqRel);
                std::thread::spawn(move || {
                    let _ = host.serve(stream);
                    host.active.fetch_sub(1, Ordering::AcqRel);
                });
            }
        });
        Ok(host)
    }
    fn serve(&self, mut s: TcpStream) -> io::Result<()> {
        configure(&s, 5)?;
        let mut id = [0; 64];
        s.read_exact(&mut id)?;
        let id = std::str::from_utf8(&id).map_err(|_| denied())?;
        let grant = self.session.paired_agent(id).map_err(|_| denied())?;
        let mut context = random::<33>()?;
        context[0] = 0;
        s.write_all(&context[1..])?;
        let raw = receive(&mut s, &grant, &context)?;
        let line = std::str::from_utf8(&raw).map_err(|_| denied())?;
        let response = self.dispatch(id, &grant, line)?;
        context[0] = 1;
        send(&mut s, &grant, &context, serde_json::to_vec(&response)?)
    }
    pub(crate) fn dispatch(
        &self,
        id: &str,
        grant: &Grant,
        line: &str,
    ) -> io::Result<Option<Value>> {
        self.session
            .agent_for_request(&grant.token)
            .map_err(|_| denied())?;
        let server = {
            let mut clients = self.clients.lock().unwrap();
            if clients.len() >= 16 && !clients.contains_key(id) {
                clients.pop_first();
            }
            clients
                .entry(id.to_string())
                .or_insert_with(|| {
                    Arc::new(McpServer::bound(
                        &self.session,
                        self.playback.clone(),
                        &self.dir,
                        grant.token.clone(),
                    ))
                })
                .clone()
        };
        Ok(server.handle_message(line))
    }
}
impl Drop for DesktopHost {
    fn drop(&mut self) {
        if fs::read_to_string(&self.path).ok() == Some(self.port.to_string()) {
            let _ = fs::remove_file(&self.path);
        }
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port));
    }
}

impl McpServer {
    fn bound(
        session: &Arc<SessionHost>,
        playback: ovp_plan::preview::PreviewCache,
        dir: &Path,
        token: String,
    ) -> Self {
        Self {
            playback,
            session: session.clone(),
            project_dir: dir.to_owned(),
            default_token: Some(token),
            pairing: None,
            previews: Mutex::new(Default::default()),
            renderer: Mutex::new(None),
            jobs: Mutex::new(BTreeMap::new()),
        }
    }
}

pub(super) fn forward(adapter: &McpServer, id: &str, line: &str) -> io::Result<Option<Value>> {
    let grant = adapter.session.paired_agent(id).map_err(|_| denied())?;
    if !adapter.session.editor_owned().map_err(|_| denied())? {
        // Headless projects have no editor. Keep their CLI-owned session local.
        return Ok(adapter.handle_message(line));
    }
    let db = ovp_session::journal_path(&adapter.project_dir).map_err(|_| denied())?;
    let port = fs::read_to_string(db.with_extension("ipc"))?
        .parse::<u16>()
        .map_err(|_| denied())?;
    let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    configure(&s, 60)?;
    s.write_all(id.as_bytes())?;
    let mut context = [0; 33];
    s.read_exact(&mut context[1..])?;
    send(&mut s, &grant, &context, line.as_bytes().to_vec())?;
    context[0] = 1;
    Ok(serde_json::from_slice(&receive(&mut s, &grant, &context)?)?)
}

pub(super) fn rejected(line: &str) -> Option<Value> {
    let req: Value = serde_json::from_str(line).ok()?;
    let id = req.get("id")?;
    let err = json!({"code":"PERMISSION_DENIED","message":"Open the paired project in Studio and confirm access."});
    Some(
        json!({"jsonrpc":"2.0","id":id,"result":{"isError":true,"resultType":"complete",
        "structuredContent":err,"content":[{"type":"text","text":err.to_string()}]}}),
    )
}
