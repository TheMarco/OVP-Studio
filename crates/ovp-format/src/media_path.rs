//! Portable media locators and device-only, file-specific import approvals.
use crate::{sha256_hex, ErrorCode, OvpError, OvpResult};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Component, Path, PathBuf};

fn denied() -> OvpError {
    OvpError::new(
        ErrorCode::PermissionDenied,
        "media location requires an explicit local import",
    )
}

fn io(e: std::io::Error) -> OvpError {
    OvpError::new(ErrorCode::IoFailure, e.to_string())
}

fn permission(project: &Path, file: &Path, hash: &str) -> OvpResult<PathBuf> {
    let binding = [
        project.as_os_str().as_encoded_bytes(),
        file.as_os_str().as_encoded_bytes(),
        hash.as_bytes(),
    ]
    .join(&0u8);
    let dir = dirs::data_local_dir()
        .ok_or_else(denied)?
        .join("OVP Studio/media-grants");
    if dir.starts_with(project) {
        return Err(denied());
    }
    Ok(dir.join(sha256_hex(&binding)))
}

/// Stage a complete copy before publishing it without clobbering any file.
/// Canonicalize both sides so a relative project or a symlink stays portable.
pub fn prepare_import(project: &Path, source: &Path, copy: bool) -> OvpResult<(PathBuf, String)> {
    let root = project.canonicalize().map_err(io)?;
    #[cfg(windows)]
    if matches!(source.components().next(), Some(Component::Prefix(p)) if !matches!(p.kind(),
        std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
    {
        return Err(denied());
    }
    let mut path = source.canonicalize().map_err(io)?;
    #[cfg(windows)]
    if !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(),
        std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
    {
        return Err(denied());
    }
    if !path.is_file() {
        return Err(OvpError::new(
            ErrorCode::MediaMissing,
            "Select a media file",
        ));
    }
    if copy {
        let dir = root.join("media");
        fs::create_dir_all(&dir).map_err(io)?;
        let dir = dir.canonicalize().map_err(io)?;
        if !dir.starts_with(&root) {
            return Err(denied());
        }
        if path.parent() != Some(dir.as_path()) {
            let mut staged = tempfile::NamedTempFile::new_in(&dir).map_err(io)?;
            std::io::copy(&mut fs::File::open(&path).map_err(io)?, &mut staged).map_err(io)?;
            staged.as_file().sync_all().map_err(io)?;
            let mut dst = dir.join(path.file_name().ok_or_else(denied)?);
            for i in 2u64.. {
                match staged.persist_noclobber(&dst) {
                    Ok(_) => break,
                    Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
                        staged = e.file;
                        let mut name = path.file_stem().ok_or_else(denied)?.to_owned();
                        name.push(format!("-{i}"));
                        if let Some(ext) = path.extension() {
                            name.push(".");
                            name.push(ext);
                        }
                        dst = dir.join(name);
                    }
                    Err(e) => return Err(io(e.error)),
                }
            }
            path = dst;
        }
    }
    let locator = path
        .strip_prefix(&root)
        .unwrap_or(&path)
        .to_str()
        .ok_or_else(|| OvpError::new(ErrorCode::InvalidInput, "Media filename must be UTF-8"))?;
    #[cfg(windows)]
    let locator = locator
        .strip_prefix(r"\\?\")
        .unwrap_or(locator)
        .replace('\\', "/");
    const SAFE: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~')
        .remove(b':');
    let uri = percent_encoding::utf8_percent_encode(&locator, SAFE).to_string();
    Ok((path, uri))
}

#[test]
fn copied_media_never_overwrites_a_namesake() {
    let root = tempfile::tempdir().unwrap();
    // Windows reserves '?' in file names. Exercise escaping and collision
    // handling on both platforms, retaining '?' coverage where it is legal.
    let (name, encoded) = if cfg!(windows) {
        ("a #+%é.mov", "media/a%20%23%2B%25%C3%A9.mov")
    } else {
        ("a #?%é.mov", "media/a%20%23%3F%25%C3%A9.mov")
    };
    let file = root.path().join(name);
    fs::write(&file, "first").unwrap();
    let (first, uri) = prepare_import(root.path(), &file, true).unwrap();
    assert_eq!(uri, encoded);
    fs::write(&file, "second").unwrap();
    let (second, other) = prepare_import(root.path(), &file, true).unwrap();
    assert_ne!(first, second);
    assert_eq!(fs::read_to_string(&first).unwrap(), "first");
    assert_eq!(fs::read_to_string(&second).unwrap(), "second");
    assert_eq!(resolve(root.path(), &other, None).unwrap(), second);
    assert_eq!(
        prepare_import(root.path(), &first, true).unwrap(),
        (first, uri)
    );
}

/// Called exclusively after the user selects a file for import.
pub fn approve_import(project: &Path, file: &Path, hash: &str) -> OvpResult<()> {
    let root = project.canonicalize().map_err(io)?;
    let target = file.canonicalize().map_err(io)?;
    if target.starts_with(&root) {
        return Ok(());
    }
    let marker = permission(&root, &target, hash)?;
    fs::create_dir_all(marker.parent().unwrap()).map_err(io)?;
    if !marker.exists() {
        fs::File::options()
            .write(true)
            .create_new(true)
            .open(marker)
            .map_err(io)?;
    }
    Ok(())
}

fn locator_path(uri: &str) -> OvpResult<PathBuf> {
    let locator = percent_encoding::percent_decode_str(uri)
        .decode_utf8()
        .map_err(|_| denied())?;
    #[cfg(windows)]
    let locator = match locator.strip_prefix("//?/") {
        Some(drive)
            if drive
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphabetic)
                && drive.as_bytes().get(1..3) == Some(b":/") =>
        {
            std::borrow::Cow::Owned(drive.to_string())
        }
        Some(_) => return Err(denied()),
        None => locator,
    };
    let path = Path::new(locator.as_ref());
    // Refuse UNC and device paths before any filesystem operations. The
    // Windows canonical local drive form (verbatim disk) is still supported.
    #[cfg(windows)]
    if let Some(Component::Prefix(prefix)) = path.components().next() {
        use std::path::Prefix;
        if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
            || !path.is_absolute()
        {
            return Err(denied());
        }
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) || locator.contains('\0') {
        return Err(denied());
    }
    Ok(path.to_path_buf())
}

/// Agent-authored transactions can reference only files under the project.
pub fn require_relative(uri: &str) -> OvpResult<()> {
    let path = locator_path(uri)?;
    let text = path.to_string_lossy();
    if text.is_empty()
        || path.has_root()
        || text.starts_with('\\')
        || text.as_bytes().get(1) == Some(&b':')
        || text.contains("://")
        || text.split('\\').any(|s| s == "..")
    {
        return Err(denied());
    }
    Ok(())
}

#[test]
fn agent_locators_are_checked_after_decoding() {
    for bad in [
        "%2FUsers%2Fa",
        "C%3A%5CUsers%5Ca",
        "%5C%5Chost%5Cfile",
        "%2e%2e/foo",
        "file%3A///Users/a",
    ] {
        assert_eq!(
            require_relative(bad).unwrap_err().code,
            ErrorCode::PermissionDenied
        );
    }
    require_relative("media/shot%20one.mov").unwrap();
}

pub fn resolve(project: &Path, uri: &str, expected: Option<&str>) -> OvpResult<PathBuf> {
    let path = locator_path(uri)?;
    let root = project.canonicalize().map_err(io)?;
    let file = root
        .join(&path)
        .canonicalize()
        .map_err(|_| OvpError::new(ErrorCode::MediaMissing, "media offline"))?;
    if !file.is_file() {
        return Err(denied());
    }
    if !file.starts_with(&root) {
        if !path.is_absolute() || !permission(&root, &file, expected.ok_or_else(denied)?)?.is_file()
        {
            return Err(denied());
        }
    }
    Ok(file)
}

// A cache entry is valid only for the same file generation. Platforms without
// a reliable change time take the full hash path. Explicit identity checks
// (import, relink and export) always read all bytes and seed this cache.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Stamp(u64, u128, u64, i64, i64, i64, i64);

#[cfg(unix)]
fn stamp(file: &fs::File) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata().ok()?;
    Some(Stamp(
        meta.dev(),
        meta.ino().into(),
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
    ))
}

#[cfg(windows)]
fn stamp(file: &fs::File) -> Option<Stamp> {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    #[repr(C)]
    #[derive(Default)]
    struct Id {
        volume: u64,
        id: [u8; 16],
    }
    #[repr(C)]
    #[derive(Default)]
    struct Basic {
        created: i64,
        accessed: i64,
        written: i64,
        changed: i64,
        attributes: u32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetFileInformationByHandleEx(
            handle: *mut c_void,
            class: i32,
            info: *mut c_void,
            len: u32,
        ) -> i32;
    }
    let mut id = Id::default();
    let mut basic = Basic::default();
    // FileIdInfo and FileBasicInfo are queried on the same open handle.
    // Refuse reuse on filesystems without a reliable identity or change time.
    unsafe {
        if GetFileInformationByHandleEx(
            file.as_raw_handle(),
            18,
            (&raw mut id).cast(),
            std::mem::size_of::<Id>() as u32,
        ) == 0
            || GetFileInformationByHandleEx(
                file.as_raw_handle(),
                0,
                (&raw mut basic).cast(),
                std::mem::size_of::<Basic>() as u32,
            ) == 0
        {
            return None;
        }
    }
    if id.id == [0; 16] || basic.changed == 0 {
        return None;
    }
    Some(Stamp(
        id.volume,
        u128::from_le_bytes(id.id),
        file.metadata().ok()?.len(),
        basic.created,
        basic.written,
        basic.changed,
        0,
    ))
}

#[cfg(not(any(unix, windows)))]
fn stamp(_: &fs::File) -> Option<Stamp> {
    None
}

pub fn content_hash(
    file: &Path,
    reuse: bool,
    mut progress: impl FnMut(u64, u64),
) -> OvpResult<String> {
    use std::io::Read;
    let mut stream = fs::File::open(file).map_err(io)?;
    let total = stream.metadata().map_err(io)?.len();
    type HashCache = std::collections::BTreeMap<Stamp, String>;
    static CACHE: std::sync::LazyLock<std::sync::Mutex<HashCache>> =
        std::sync::LazyLock::new(Default::default);
    let initial = stamp(&stream);
    if let Some(key) = initial.as_ref().filter(|_| reuse) {
        if let Some(hit) = CACHE.lock().unwrap().get(key).cloned() {
            return Ok(hit);
        }
    }
    let mut hash = Sha256::new();
    let mut buf = vec![0; 1024 * 1024];
    let mut read = 0u64;
    progress(read, total);
    loop {
        let n = stream.read(&mut buf).map_err(io)?;
        if n == 0 {
            break;
        }
        read += n as u64;
        hash.update(&buf[..n]);
        progress(read, total);
    }
    let digest = hex::encode(hash.finalize());
    let changed = || OvpError::new(ErrorCode::HashMismatch, "Media changed while being read");
    if read != total {
        return Err(changed());
    }
    if let Some(key) = initial {
        if stamp(&stream).as_ref() != Some(&key)
            || stamp(&fs::File::open(file).map_err(io)?).as_ref() != Some(&key)
        {
            return Err(changed());
        }
        let mut cache = CACHE.lock().unwrap();
        if cache.len() >= 512 {
            cache.pop_first();
        }
        cache.insert(key, digest.clone());
    }
    Ok(digest)
}

pub fn verified(project: &Path, uri: &str, expected: &str) -> OvpResult<PathBuf> {
    let file = resolve(project, uri, Some(expected))?;
    if content_hash(&file, true, |_, _| {})? != expected {
        return Err(OvpError::new(
            ErrorCode::HashMismatch,
            "selected media has changed",
        ));
    }
    Ok(file)
}

#[cfg(windows)]
#[test]
fn linked_local_media_roundtrips_with_a_grant() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    fs::create_dir(&project).unwrap();
    let source = root.path().join("outside #1.mov");
    fs::write(&source, b"sample").unwrap();
    let hash = sha256_hex(b"sample");
    let (path, uri) = prepare_import(&project, &source, false).unwrap();
    assert!(!uri.starts_with("//"));
    approve_import(&project, &path, &hash).unwrap();
    assert_eq!(resolve(&project, &uri, Some(&hash)).unwrap(), path);
    assert_eq!(
        resolve(&project, &format!("//%3F/{uri}"), Some(&hash)).unwrap(),
        path
    );
    assert!(locator_path("//%3F/UNC/host/path").is_err());
    fs::remove_file(permission(&project.canonicalize().unwrap(), &path, &hash).unwrap()).unwrap();
}

#[test]
fn cached_hash_observes_file_replacement() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("test.cube");
    fs::write(&file, b"red").unwrap();
    let first = content_hash(&file, true, |_, _| {}).unwrap();
    let can_cache = stamp(&fs::File::open(&file).unwrap()).is_some();
    let mut read = false;
    assert_eq!(
        first,
        content_hash(&file, true, |_, _| read = true).unwrap()
    );
    assert_eq!(read, !can_cache);
    let replacement = temp.path().join("other.cube");
    fs::write(&replacement, b"new").unwrap();
    fs::rename(replacement, &file).unwrap();
    assert_ne!(first, content_hash(&file, true, |_, _| {}).unwrap());
}
