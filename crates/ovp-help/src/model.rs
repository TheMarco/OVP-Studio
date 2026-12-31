//! One explicitly installed, local-only model. Neither a project nor a prompt
//! can specify a URL, executable, destination or model file.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, OnceLock,
};
use std::time::{Duration, Instant};

const MANIFEST: &str = include_str!("../../../licenses/ask-studio/model.json");
const LICENSE: &str = include_str!("../../../licenses/ask-studio/LFM-Open-License-v1.0.txt");
const PART: &str = "LFM3-1.7B-Q4_K_M.gguf.part";
const TERMS_FILE: &str = "LFM-Open-License-v1.0.txt";
const UNAVAILABLE: &str =
    "Local answers are unavailable in this build. You can still search the manual.";
const INVALID: &str =
    "The local model or its license failed verification. Remove the model and install it again.";
const BUSY: &str = "Ask Studio is busy. Wait for it to finish or cancel first.";
pub(crate) const CANCELLED: &str = "Cancelled.";
const LOCAL_ERROR: &str =
    "Studio could not access the local help folder. Check permissions and free space.";
const MODEL_ERROR: &str =
    "The local model could not finish. The relevant manual sections are still available.";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    name: String,
    file: String,
    url: String,
    bytes: u64,
    sha256: String,
    license: String,
    licensor: String,
    terms: String,
    license_sha256: String,
    summary: String,
}

pub fn manifest() -> &'static Manifest {
    static SPEC: OnceLock<Manifest> = OnceLock::new();
    SPEC.get_or_init(|| serde_json::from_str(MANIFEST).expect("checked Ask Studio model manifest"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub model: &'static Manifest,
    pub license_text: &'static str,
    pub status: Status,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub installed: bool,
    pub incomplete: bool,
    pub unavailable: Option<&'static str>,
    pub work: Option<Progress>,
}

#[derive(Copy, Clone, Serialize)]
pub struct Progress {
    stage: &'static str,
    bytes: u64,
}

struct Job {
    stop: AtomicBool,
    progress: Mutex<Progress>,
}

impl Job {
    fn report(&self, stage: &'static str, bytes: u64) -> Result<(), String> {
        *self.progress.lock().unwrap() = Progress { stage, bytes };
        if self.stop.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        Ok(())
    }
}

pub struct Runtime {
    root: PathBuf,
    helper: PathBuf,
    current: Mutex<Option<Arc<Job>>>,
}

pub fn local() -> Result<&'static Runtime, String> {
    static LOCAL: OnceLock<Option<Runtime>> = OnceLock::new();
    LOCAL
        .get_or_init(|| {
            let root = dirs::data_local_dir()?
                .join("OVP Studio")
                .join("Ask Studio");
            let helper = std::env::current_exe()
                .ok()?
                .with_file_name(format!("ovp-help-model{}", std::env::consts::EXE_SUFFIX));
            Some(Runtime {
                root,
                helper,
                current: Mutex::new(None),
            })
        })
        .as_ref()
        .ok_or_else(|| LOCAL_ERROR.into())
}

fn supported_cpu() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::is_x86_feature_detected!("avx2")
            && std::is_x86_feature_detected!("avx")
            && std::is_x86_feature_detected!("sse4.2")
            && std::is_x86_feature_detected!("fma")
            && std::is_x86_feature_detected!("f16c")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        true
    }
}

impl Runtime {
    fn folder(&self) -> PathBuf {
        self.root.join("LFM3-1.7B-Q4_K_M")
    }

    fn unavailable(&self) -> Option<&'static str> {
        if !supported_cpu() {
            Some("The local model needs an AVX2 processor with SSE4.2, AVX, FMA and F16C.")
        } else if !self.helper.is_file() {
            Some(UNAVAILABLE)
        } else {
            None
        }
    }

    pub fn status(&self) -> Status {
        let work = self
            .current
            .lock()
            .unwrap()
            .as_ref()
            .map(|job| *job.progress.lock().unwrap());
        Status {
            installed: self.folder().join(&manifest().file).is_file(),
            incomplete: self.folder().join(PART).exists(),
            unavailable: self.unavailable(),
            work,
        }
    }

    pub fn info(&self) -> ModelInfo {
        ModelInfo {
            model: manifest(),
            license_text: LICENSE,
            status: self.status(),
        }
    }

    pub fn cancel(&self) {
        if let Some(job) = self.current.lock().unwrap().as_ref() {
            job.stop.store(true, Ordering::Relaxed);
        }
    }

    fn run<T>(
        &self,
        stage: &'static str,
        action: impl FnOnce(&Job) -> Result<T, String>,
    ) -> Result<T, String> {
        let job = Arc::new(Job {
            stop: AtomicBool::new(false),
            progress: Mutex::new(Progress { stage, bytes: 0 }),
        });
        {
            let mut current = self.current.lock().unwrap();
            if current.is_some() {
                return Err(BUSY.into());
            }
            *current = Some(Arc::clone(&job));
        }
        let result = (|| {
            fs::create_dir_all(&self.root).map_err(|_| LOCAL_ERROR)?;
            let lock = File::options()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(self.root.join("help.lock"))
                .map_err(|_| LOCAL_ERROR)?;
            lock.try_lock().map_err(|_| BUSY)?;
            let result = action(&job);
            // Another thread may have forked a decoder while we held the
            // descriptor. Release the lock explicitly before the next request.
            let _ = lock.unlock();
            result
        })();
        *self.current.lock().unwrap() = None;
        result
    }

    /// The UI passes back the digest displayed with the complete license only
    /// after explicit consent. A different revision cannot silently reuse it.
    pub fn install(&self, accepted_license_sha256: &str) -> Result<(), String> {
        let spec = manifest();
        if accepted_license_sha256 != spec.license_sha256
            || hex::encode(Sha256::digest(LICENSE)) != spec.license_sha256
        {
            return Err("Read and accept the current Liquid AI model license first.".into());
        }
        if let Some(reason) = self.unavailable() {
            return Err(reason.into());
        }
        self.run("download", |job| {
            let dir = self.folder();
            if dir.is_symlink() {
                return Err(LOCAL_ERROR.into());
            }
            let final_file = dir.join(&spec.file);
            if final_file.try_exists().map_err(|_| LOCAL_ERROR)? {
                return Err("Remove the existing model before installing another copy.".into());
            }
            fs::create_dir_all(&dir).map_err(|_| LOCAL_ERROR)?;
            clear_partial(&dir)?;
            let path = dir.join(PART);
            let result = (|| {
                download(job, &path, spec)?;
                verify(job, &path, spec.bytes, &spec.sha256)?;
                for (file, data) in [(TERMS_FILE, LICENSE), ("model.json", MANIFEST)] {
                    File::create_new(dir.join(file))
                        .and_then(|mut f| f.write_all(data.as_bytes()))
                        .map_err(|_| LOCAL_ERROR)?;
                }
                job.report("verify", spec.bytes)?;
                fs::rename(&path, final_file).map_err(|_| LOCAL_ERROR.to_string())
            })();
            if result.is_err() {
                clear_partial(&dir)?;
            }
            result
        })
    }

    /// Keep user-created files and metadata, including Finder's .DS_Store.
    pub fn remove(&self) -> Result<(), String> {
        self.run("remove", |_| {
            let dir = self.folder();
            if dir.is_symlink() {
                return Err(LOCAL_ERROR.into());
            }
            remove_if_present(&dir.join(&manifest().file))?;
            clear_partial(&dir)?;
            match fs::remove_dir(dir) {
                Ok(()) => Ok(()),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::DirectoryNotEmpty
                    ) =>
                {
                    Ok(())
                }
                Err(_) => Err(LOCAL_ERROR.into()),
            }
        })
    }

    pub(crate) fn complete(
        &self,
        system: &str,
        question: &str,
        choices: usize,
    ) -> Result<String, String> {
        if !(1..=23).contains(&choices) {
            return Err(MODEL_ERROR.into());
        }
        let last = char::from(b'A' + choices as u8 - 1);
        if let Some(reason) = self.unavailable() {
            return Err(reason.into());
        }
        self.run("verify", |job| {
            let spec = manifest();
            let dir = self.folder();
            let path = dir.join(&spec.file);
            if dir.is_symlink()
                || !matches_file(&dir.join(TERMS_FILE), LICENSE)
                || !matches_file(&dir.join("model.json"), MANIFEST)
            {
                return Err(INVALID.into());
            }
            verify(job, &path, spec.bytes, &spec.sha256)?;
            let path = path.to_str().ok_or(LOCAL_ERROR)?;
            let prompt = format!("{path}\0{system}\0{question}");
            if prompt.len() > 32768 || system.contains('\0') || question.contains('\0') {
                return Err(MODEL_ERROR.into());
            }
            job.report("answer", 0)?;
            infer(job, &self.helper, prompt, last)
        })
    }
}

fn remove_if_present(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(LOCAL_ERROR.into()),
    }
}

fn clear_partial(dir: &Path) -> Result<(), String> {
    for name in [PART, TERMS_FILE, "model.json"] {
        remove_if_present(&dir.join(name))?;
    }
    Ok(())
}

fn matches_file(path: &Path, expected: &str) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == expected.len() as u64)
        && fs::read(path).is_ok_and(|data| data == expected.as_bytes())
}

fn verify(job: &Job, path: &Path, size: u64, hash: &str) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|_| INVALID)?;
    if !meta.is_file() || meta.len() != size {
        return Err(INVALID.into());
    }
    let mut file = File::open(path).map_err(|_| INVALID)?.take(size + 1);
    let mut digest = Sha256::new();
    let mut buf = vec![0; 1024 * 1024];
    let mut count = 0;
    job.report("verify", 0)?;
    loop {
        let n = file.read(&mut buf).map_err(|_| INVALID)?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
        count += n as u64;
        job.report("verify", count)?;
    }
    if count != size || hex::encode(digest.finalize()) != hash {
        return Err(INVALID.into());
    }
    Ok(())
}

fn command(path: &Path) -> Command {
    let mut cmd = Command::new(path);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    cmd
}

// Reap children on every exit path, including cancellation or a lost pipe.
fn wait(
    job: &Job,
    child: &mut std::process::Child,
    timeout: Option<Duration>,
    error: &str,
) -> Result<(), String> {
    let start = Instant::now();
    let result = loop {
        if job.stop.load(Ordering::Relaxed) {
            break Err(CANCELLED.into());
        }
        if timeout.is_some_and(|deadline| start.elapsed() >= deadline) {
            break Err(error.into());
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err(error.into()),
            Err(_) => break Err(error.into()),
            Ok(None) => {}
        }
        std::thread::sleep(Duration::from_millis(75));
    };
    let _ = child.kill();
    let _ = child.wait();
    result
}

fn download(job: &Job, path: &Path, spec: &Manifest) -> Result<(), String> {
    const FAILED: &str = "Download failed. Check your connection and free space, then retry.";
    #[cfg(windows)]
    let curl =
        PathBuf::from(std::env::var_os("SystemRoot").ok_or(FAILED)?).join("System32/curl.exe");
    #[cfg(not(windows))]
    let curl = PathBuf::from("/usr/bin/curl");
    job.report("download", 0)?;
    // Ignore user curl configuration. Only the pinned public URL is sent.
    let mut file = File::create_new(path).map_err(|_| LOCAL_ERROR)?;
    let mut child = command(&curl)
        .args([
            "-q",
            "--fail",
            "--silent",
            "--location",
            "--max-redirs",
            "6",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "20",
            "--speed-limit",
            "1024",
            "--speed-time",
            "90",
            "--max-filesize",
            &spec.bytes.to_string(),
        ])
        .stdout(Stdio::piped())
        .arg(&spec.url)
        .spawn()
        .map_err(|_| "The system curl downloader is unavailable.")?;
    // Only Studio writes the single recoverable .part file. If Studio exits
    // unexpectedly the pipe closes. An orphan cannot keep writing to disk.
    let mut output = child.stdout.take().unwrap();
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || -> Result<(), String> {
            let mut buf = vec![0; 128 * 1024];
            let mut count = 0;
            loop {
                let n = output.read(&mut buf).map_err(|_| FAILED)?;
                if n == 0 {
                    break;
                }
                count += n as u64;
                if count > spec.bytes {
                    return Err(INVALID.into());
                }
                file.write_all(&buf[..n]).map_err(|_| LOCAL_ERROR)?;
                job.report("download", count)?;
            }
            file.sync_all().map_err(|_| LOCAL_ERROR.into())
        });
        // curl's connect and low-speed timeouts bound stalls without a
        // deadline that would reject healthy transfers over a slow link.
        wait(job, &mut child, None, FAILED)?;
        writer.join().map_err(|_| FAILED)?
    })
}

fn infer(job: &Job, helper: &Path, prompt: String, last: char) -> Result<String, String> {
    let mut child = command(helper)
        .arg(last.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .current_dir(helper.parent().ok_or(UNAVAILABLE)?)
        .spawn()
        .map_err(|_| UNAVAILABLE)?;
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let bytes = std::thread::scope(|scope| {
        let io = scope.spawn(move || {
            input.write_all(prompt.as_bytes())?;
            drop(input);
            let mut response = Vec::new();
            output.take(4097).read_to_end(&mut response)?;
            Ok::<_, std::io::Error>(response)
        });
        wait(job, &mut child, Some(Duration::from_secs(75)), MODEL_ERROR)?;
        io.join()
            .map_err(|_| MODEL_ERROR)?
            .map_err(|_| MODEL_ERROR.to_owned())
    })?;
    job.report("answer", 0)?;
    if bytes.len() > 4096 {
        return Err(MODEL_ERROR.into());
    }
    String::from_utf8(bytes).map_err(|_| MODEL_ERROR.into())
}

#[cfg(test)]
mod tests;
