//! Private, same-user Unix socket. Resolve both endpoints via the kernel before
//! passing any MCP arguments. A clientInfo string alone never identifies a grant.
use super::*;
use std::os::unix::{
    ffi::OsStrExt,
    fs::{DirBuilderExt, MetadataExt},
    io::AsRawFd,
    net::{UnixListener, UnixStream},
};
use std::{
    io::Read,
    mem::size_of,
    sync::atomic::{AtomicUsize, Ordering},
};

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

fn endpoint() -> io::Result<PathBuf> {
    // Keep below Darwin's 104-byte sockaddr_un limit even with a long home path.
    let uid = unsafe { libc::geteuid() };
    #[cfg(target_os = "linux")]
    let base = dirs::runtime_dir()
        .or_else(dirs::cache_dir)
        .ok_or_else(denied)?;
    #[cfg(target_os = "macos")]
    let base = dirs::cache_dir().ok_or_else(denied)?;
    let dir = base.join("ovp-mcp");
    if !dir.is_absolute() {
        return Err(denied());
    }
    fs::create_dir_all(&base)?;
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return Err(denied());
    }
    // A preview and an installed build can be open at once. Peer checks
    // already require the exact sibling binary, so keep their listeners
    // separate too. A second copy must not strand the first one's clients.
    let exe = std::env::current_exe()?;
    let bundle = exe.parent().ok_or_else(denied)?.canonicalize()?;
    let key = ovp_format::sha256_hex(bundle.as_os_str().as_bytes());
    Ok(dir.join(format!("{}.sock", &key[..24])))
}

#[cfg(target_os = "macos")]
fn process(pid: i32) -> io::Result<(PathBuf, libc::proc_bsdinfo)> {
    if pid <= 1 {
        return Err(denied());
    }
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let mut path = [0u8; 4096];
    // SAFETY: both output buffers are sized as advertised and checked before use.
    unsafe {
        let size = size_of::<libc::proc_bsdinfo>() as i32;
        if libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        ) != size
        {
            return Err(denied());
        }
        let n = libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32);
        if n <= 0 || n as usize >= path.len() {
            return Err(denied());
        }
        let path = std::ffi::OsStr::from_bytes(&path[..n as usize]);
        Ok((PathBuf::from(path), info.assume_init()))
    }
}

#[cfg(target_os = "macos")]
fn verify_peer(s: &UnixStream, sibling: &str) -> io::Result<libc::proc_bsdinfo> {
    let mut pid: libc::pid_t = 0;
    let mut len = size_of::<libc::pid_t>() as libc::socklen_t;
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: getpeereid and getsockopt receive live socket and writable outputs.
    unsafe {
        if libc::getpeereid(s.as_raw_fd(), &mut uid, &mut gid) != 0
            || uid != libc::geteuid()
            || libc::getsockopt(
                s.as_raw_fd(),
                0,
                libc::LOCAL_PEERPID,
                (&mut pid as *mut libc::pid_t).cast(),
                &mut len,
            ) != 0
            || len as usize != size_of::<libc::pid_t>()
        {
            return Err(denied());
        }
    }
    let (path, info) = process(pid)?;
    let expected = std::env::current_exe()?.with_file_name(sibling);
    if path != expected.canonicalize()? {
        return Err(denied());
    }
    Ok(info)
}

#[cfg(target_os = "linux")]
struct Process {
    pbi_pid: i32,
    pbi_ppid: i32,
    start_ticks: u64,
}

#[cfg(target_os = "linux")]
fn process(pid: i32) -> io::Result<(PathBuf, Process)> {
    if pid <= 1 {
        return Err(denied());
    }
    let dir = PathBuf::from(format!("/proc/{pid}"));
    let exe = fs::read_link(dir.join("exe"))?;
    // The executable name in /proc/PID/stat may contain spaces and parentheses.
    let stat = fs::read(dir.join("stat"))?;
    let rest = stat.rsplitn(2, |b| *b == b')').next().ok_or_else(denied)?;
    let mut fields = std::str::from_utf8(rest)
        .map_err(|_| denied())?
        .split_ascii_whitespace();
    let ppid = fields
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(denied)?;
    let start_ticks = fields
        .nth(17)
        .and_then(|s| s.parse().ok())
        .ok_or_else(denied)?;
    Ok((
        exe,
        Process {
            pbi_pid: pid,
            pbi_ppid: ppid,
            start_ticks,
        },
    ))
}

#[cfg(target_os = "linux")]
fn verify_peer(s: &UnixStream, sibling: &str) -> io::Result<Process> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: SO_PEERCRED fills exactly one ucred on a connected local socket.
    unsafe {
        if libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        ) != 0
            || len as usize != size_of::<libc::ucred>()
            || cred.uid != libc::geteuid()
        {
            return Err(denied());
        }
    }
    let (exe, info) = process(cred.pid)?;
    if exe
        != std::env::current_exe()?
            .with_file_name(sibling)
            .canonicalize()?
    {
        return Err(denied());
    }
    Ok(info)
}

fn identity(s: &UnixStream, reported: &str) -> io::Result<Client> {
    let peer = verify_peer(s, "ovp-mcp")?;
    #[cfg(target_os = "macos")]
    let (exe, parent) = process(peer.pbi_ppid as i32)?;
    #[cfg(target_os = "linux")]
    let (exe, parent) = process(peer.pbi_ppid)?;
    #[cfg(target_os = "linux")]
    if peer.pbi_ppid <= 1 || parent.start_ticks > peer.start_ticks {
        return Err(denied());
    }
    let metadata = exe.metadata()?;
    let path = exe.to_string_lossy();
    let binary = exe.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let known = if path.contains("/Claude.app/Contents/") {
        Some("Claude Desktop")
    } else if path.contains("/Cursor.app/Contents/") || binary == "cursor" {
        Some("Cursor")
    } else if path.contains("/Codex.app/Contents/") || binary == "codex" {
        Some("Codex")
    } else if binary == "claude" || path.contains("/.local/share/claude/versions/") {
        Some("Claude Code")
    } else {
        None
    };
    // Shared runtimes (node, shell, etc.) can host unrelated clients. In that
    // case only reconnects from this particular parent process share a grant.
    let instance = if known.is_some() {
        String::new()
    } else {
        #[cfg(target_os = "linux")]
        {
            format!("{}:{}", parent.pbi_pid, parent.start_ticks)
        }
        #[cfg(target_os = "macos")]
        format!(
            "{}:{}:{}",
            parent.pbi_pid, parent.pbi_start_tvsec, parent.pbi_start_tvusec
        )
    };
    let name = known.unwrap_or(reported);
    // A client cannot bypass a denial by changing its reported name.
    // Keep the original, more specific grant binding for approvals.
    let denial_key = ovp_format::sha256_hex(&serde_json::to_vec(&(
        path.as_ref(),
        metadata.dev(),
        metadata.ino(),
        &instance,
    ))?);
    let binding = ovp_format::sha256_hex(&serde_json::to_vec(&(
        path.as_ref(),
        metadata.dev(),
        metadata.ino(),
        instance,
        reported,
    ))?);
    Ok(Client {
        name: name.to_owned(),
        launcher: path.into_owned(),
        denial_key,
        binding,
    })
}

fn read(s: &mut UnixStream) -> io::Result<Value> {
    let mut bytes = [0; 4];
    s.read_exact(&mut bytes)?;
    let n = u32::from_be_bytes(bytes) as usize;
    if n > ipc::MAX {
        return Err(denied());
    }
    let mut data = vec![0; n];
    s.read_exact(&mut data)?;
    Ok(serde_json::from_slice(&data)?)
}
fn write(s: &mut UnixStream, value: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > ipc::MAX {
        return Err(denied());
    }
    s.write_all(&(bytes.len() as u32).to_be_bytes())?;
    s.write_all(&bytes)
}

pub(super) fn send(client: &str, request: &Value) -> io::Result<Value> {
    let mut s = UnixStream::connect(endpoint()?)?;
    #[cfg(target_os = "macos")]
    verify_peer(&s, "OVPStudio")?;
    #[cfg(target_os = "linux")]
    verify_peer(&s, "ovp-desktop")?;
    s.set_read_timeout(Some(Duration::from_secs(
        if request.is_null() || request["method"] == "studio/watch" {
            2
        } else {
            90
        },
    )))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))?;
    write(&mut s, &json!({"client":client,"request":request}))?;
    read(&mut s)
}

pub(super) struct Listener {
    path: PathBuf,
    inode: u64,
    shutdown: UnixListener,
}
impl Listener {
    pub(super) fn start(active: Arc<Mutex<Option<Arc<ProjectAccess>>>>) -> io::Result<Self> {
        let path = endpoint()?;
        let tmp = path.with_file_name(uuid::Uuid::new_v4().simple().to_string());
        let listener = UnixListener::bind(&tmp)?;
        let inode = tmp.symlink_metadata()?.ino();
        fs::rename(&tmp, &path)?;
        let shutdown = listener.try_clone()?;
        let running = Arc::new(AtomicUsize::new(0));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { break };
                let count = running.clone();
                if count.load(Ordering::Acquire) >= 12 {
                    continue;
                }
                let project = active.lock().unwrap().clone();
                count.fetch_add(1, Ordering::AcqRel);
                std::thread::spawn(move || {
                    let _ = serve(&mut s, project);
                    count.fetch_sub(1, Ordering::AcqRel);
                });
            }
        });
        Ok(Self {
            path,
            inode,
            shutdown,
        })
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        // Wake the accept loop even if another copy has taken over the path.
        unsafe {
            libc::shutdown(self.shutdown.as_raw_fd(), libc::SHUT_RDWR);
        }
        if self
            .path
            .symlink_metadata()
            .is_ok_and(|m| m.ino() == self.inode)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn serve(s: &mut UnixStream, project: Option<Arc<ProjectAccess>>) -> io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))?;
    let message = read(s)?;
    let client = identity(s, &client_name(&message["client"]))?;
    let request = &message["request"];
    let result = match project {
        Some(p) => p.request(client, request),
        None => waiting_for_project(request),
    };
    write(s, &result)
}
