//! Local Windows pipe. Check the OS user and the executable at both ends
//! before forwarding project arguments. The clientInfo name is only a label.
use super::*;
use std::os::windows::{
    ffi::OsStringExt,
    fs::MetadataExt,
    io::{AsRawHandle, FromRawHandle, OwnedHandle},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions},
    runtime::{Builder, Runtime},
    sync::{oneshot, Semaphore},
    time::{sleep, timeout},
};
use windows_sys::Win32::{
    Foundation::{ERROR_PIPE_BUSY, FILETIME, HANDLE, INVALID_HANDLE_VALUE},
    Security::{EqualSid, GetLengthSid, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
        Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId},
        Threading::{
            GetCurrentProcess, GetProcessTimes, OpenProcess, OpenProcessToken,
            QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
};

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: called only on successful ownership-returning kernel calls.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn user(process: HANDLE) -> io::Result<Vec<usize>> {
    // SAFETY: token access is query-only. The aligned buffer lives through
    // all reads of the TOKEN_USER and its embedded SID.
    unsafe {
        let mut raw = std::ptr::null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut raw) == 0 {
            return Err(denied());
        }
        let token = owned(raw)?;
        let mut len = 0;
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            std::ptr::null_mut(),
            0,
            &mut len,
        );
        if len < std::mem::size_of::<TOKEN_USER>() as u32 {
            return Err(denied());
        }
        let mut buffer = vec![0usize; (len as usize).div_ceil(std::mem::size_of::<usize>())];
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            len,
            &mut len,
        ) == 0
        {
            return Err(denied());
        }
        Ok(buffer)
    }
}

fn endpoint() -> io::Result<String> {
    let exe = std::env::current_exe()?;
    let dir = exe.parent().ok_or_else(denied)?.canonicalize()?;
    // SAFETY: user() returns an intact, aligned TOKEN_USER with a valid SID.
    let key = unsafe {
        let me = user(GetCurrentProcess())?;
        let sid = (*me.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let bytes = std::slice::from_raw_parts(sid.cast::<u8>(), GetLengthSid(sid) as usize);
        ovp_format::sha256_hex(&serde_json::to_vec(&(bytes, dir))?)
    };
    Ok(format!(r"\\.\pipe\ovp-studio-{}", &key[..32]))
}

fn process(pid: u32) -> io::Result<(OwnedHandle, PathBuf, u64)> {
    // SAFETY: query rights only, all output buffers sized for the Win32 calls.
    unsafe {
        let proc = owned(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid))?;
        let h = proc.as_raw_handle();
        let peer = user(h)?;
        let me = user(GetCurrentProcess())?;
        if EqualSid(
            (*peer.as_ptr().cast::<TOKEN_USER>()).User.Sid,
            (*me.as_ptr().cast::<TOKEN_USER>()).User.Sid,
        ) == 0
        {
            return Err(denied());
        }
        let mut path = vec![0u16; 32768];
        let mut len = path.len() as u32;
        if QueryFullProcessImageNameW(h, 0, path.as_mut_ptr(), &mut len) == 0 {
            return Err(denied());
        }
        let mut start = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut cpu = FILETIME::default();
        if GetProcessTimes(h, &mut start, &mut exit, &mut kernel, &mut cpu) == 0 {
            return Err(denied());
        }
        let stamp = (u64::from(start.dwHighDateTime) << 32) | u64::from(start.dwLowDateTime);
        Ok((
            proc,
            PathBuf::from(std::ffi::OsString::from_wide(&path[..len as usize])),
            stamp,
        ))
    }
}

fn verify_peer(pipe: &impl AsRawHandle, server: bool) -> io::Result<(OwnedHandle, u32, u64)> {
    let mut pid = 0;
    // SAFETY: live pipe handle and writable process ID.
    let ok = unsafe {
        if server {
            GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid)
        } else {
            GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut pid)
        }
    };
    if ok == 0 {
        return Err(denied());
    }
    let (handle, exe, start) = process(pid)?;
    let sibling = if server {
        "ovp-desktop.exe"
    } else {
        "ovp-mcp.exe"
    };
    if exe.canonicalize()?
        != std::env::current_exe()?
            .with_file_name(sibling)
            .canonicalize()?
    {
        return Err(denied());
    }
    Ok((handle, pid, start))
}

fn parent(pid: u32) -> io::Result<u32> {
    // SAFETY: snapshot is owned and dwSize is set before enumeration.
    unsafe {
        let snap = owned(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0))?;
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snap.as_raw_handle(), &mut entry);
        while ok != 0 {
            if entry.th32ProcessID == pid {
                return Ok(entry.th32ParentProcessID);
            }
            ok = Process32NextW(snap.as_raw_handle(), &mut entry);
        }
    }
    Err(denied())
}

fn identity(pipe: &NamedPipeServer, reported: &str) -> io::Result<Client> {
    let (_peer, pid, created) = verify_peer(pipe, false)?;
    let ppid = parent(pid)?;
    let (_launcher, exe, start) = process(ppid)?;
    if start > created {
        return Err(denied());
    }
    let meta = exe.metadata()?;
    let launcher = exe.to_string_lossy().into_owned();
    let known = match exe
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
        .as_str()
    {
        "codex.exe" => Some("Codex"),
        "cursor.exe" => Some("Cursor"),
        "claude.exe"
            if launcher.to_ascii_lowercase().contains(r"\anthropicclaude")
                || launcher.to_ascii_lowercase().contains(r"\claude\app-") =>
        {
            Some("Claude Desktop")
        }
        "claude.exe" => Some("Claude Code"),
        _ => None,
    };
    let instance = known.is_none().then_some((ppid, start));
    // A client cannot bypass a denial by changing its reported name.
    // Keep the original, more specific grant binding for approvals.
    let denial_key = ovp_format::sha256_hex(&serde_json::to_vec(&(
        &launcher,
        meta.creation_time(),
        meta.last_write_time(),
        meta.file_size(),
        instance,
    ))?);
    let binding = ovp_format::sha256_hex(&serde_json::to_vec(&(
        &launcher,
        meta.creation_time(),
        meta.last_write_time(),
        meta.file_size(),
        instance,
        reported,
    ))?);
    Ok(Client {
        name: known.unwrap_or(reported).to_owned(),
        launcher,
        denial_key,
        binding,
    })
}

fn runtime() -> io::Result<Runtime> {
    Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
}
async fn read(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<Value> {
    let n = stream.read_u32().await? as usize;
    if n > ipc::MAX {
        return Err(denied());
    }
    let mut data = vec![0; n];
    stream.read_exact(&mut data).await?;
    Ok(serde_json::from_slice(&data)?)
}
async fn write(stream: &mut (impl AsyncWrite + Unpin), value: &Value) -> io::Result<()> {
    let data = serde_json::to_vec(value)?;
    if data.len() > ipc::MAX {
        return Err(denied());
    }
    stream.write_u32(data.len() as u32).await?;
    stream.write_all(&data).await
}

pub(super) fn send(client: &str, request: &Value) -> io::Result<Value> {
    let name = endpoint()?;
    runtime()?.block_on(async {
        let mut pipe = timeout(Duration::from_secs(1), async {
            loop {
                match ClientOptions::new().open(&name) {
                    Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                        sleep(Duration::from_millis(25)).await
                    }
                    result => break result,
                }
            }
        })
        .await??;
        let _peer = verify_peer(&pipe, true)?;
        timeout(
            Duration::from_secs(5),
            write(&mut pipe, &json!({"client":client,"request":request})),
        )
        .await??;
        timeout(
            Duration::from_secs(
                if request.is_null() || request["method"] == "studio/watch" {
                    2
                } else {
                    90
                },
            ),
            read(&mut pipe),
        )
        .await?
    })
}

pub(super) struct Listener {
    shutdown: Option<oneshot::Sender<()>>,
}
impl Listener {
    pub(super) fn start(active: Arc<Mutex<Option<Arc<ProjectAccess>>>>) -> io::Result<Self> {
        let name = endpoint()?;
        let rt = runtime()?;
        let mut listener = {
            let _enter = rt.enter();
            ServerOptions::new()
                .reject_remote_clients(true)
                .first_pipe_instance(true)
                .create(&name)?
        };
        let (shutdown, stop) = oneshot::channel();
        std::thread::spawn(move || {
            rt.block_on(async {
                let permits = Arc::new(Semaphore::new(12));
                let accept = tokio::spawn(async move {
                    while listener.connect().await.is_ok() {
                        let Ok(next) = ServerOptions::new()
                            .reject_remote_clients(true)
                            .create(&name)
                        else {
                            break;
                        };
                        let pipe = std::mem::replace(&mut listener, next);
                        let Ok(permit) = permits.clone().try_acquire_owned() else {
                            continue;
                        };
                        let project = active.lock().unwrap().clone();
                        tokio::spawn(async move {
                            let _permit = permit;
                            let _ = serve(pipe, project).await;
                        });
                    }
                });
                let _ = stop.await;
                accept.abort();
            });
        });
        Ok(Self {
            shutdown: Some(shutdown),
        })
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(stop) = self.shutdown.take() {
            let _ = stop.send(());
        }
    }
}

async fn serve(mut pipe: NamedPipeServer, project: Option<Arc<ProjectAccess>>) -> io::Result<()> {
    let msg = timeout(Duration::from_secs(5), read(&mut pipe)).await??;
    let client = identity(&pipe, &client_name(&msg["client"]))?;
    let result = tokio::task::spawn_blocking(move || match project {
        Some(p) => p.request(client, &msg["request"]),
        None => waiting_for_project(&msg["request"]),
    })
    .await?;
    timeout(Duration::from_secs(5), write(&mut pipe, &result)).await?
}
