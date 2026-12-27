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
    with_prepared_import(project, source, copy, |path, uri| {
        Ok((path.to_owned(), uri.to_owned()))
    })
}

/// Keep only a successfully imported copy. Never clean up a linked source,
/// pre-existing project media or a file replaced or edited during the probe.
pub fn with_prepared_import<T>(
    project: &Path,
    source: &Path,
    copy: bool,
    import: impl FnOnce(&Path, &str) -> OvpResult<T>,
) -> OvpResult<T> {
    struct NewCopy {
        path: PathBuf,
        stamp: Stamp,
        committed: bool,
    }
    impl Drop for NewCopy {
        fn drop(&mut self) {
            if !self.committed
                && !std::thread::panicking()
                && self.path.symlink_metadata().is_ok_and(|m| m.is_file())
                && fs::File::open(&self.path)
                    .ok()
                    .and_then(|file| stamp(&file))
                    .as_ref()
                    == Some(&self.stamp)
            {
                let _ = fs::remove_file(&self.path);
            }
        }
    }
    let mut pending = None;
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
                    Ok(file) => {
                        // Windows finalizes write timestamps on closing the writer.
                        let written = stamp(&file);
                        drop(file);
                        if let Some(original) = written {
                            if let Some(current) = fs::File::open(&dst).ok().and_then(|f| stamp(&f))
                            {
                                if (original.0, original.1) != (current.0, current.1) {
                                    return Err(denied());
                                }
                                pending = Some(NewCopy {
                                    path: dst.clone(),
                                    stamp: current,
                                    committed: false,
                                });
                            }
                        }
                        break;
                    }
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
    let result = import(&path, &uri)?;
    if let Some(copy) = &mut pending {
        copy.committed = true;
    }
    Ok(result)
}

#[test]
fn failed_import_only_removes_its_own_unchanged_copy() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("take.mov");
    let dest = root.path().join("media/take.mov");
    fs::write(&source, b"original").unwrap();
    let fail = |_: &Path, _: &str| -> OvpResult<()> { Err(denied()) };
    assert!(with_prepared_import(root.path(), &source, true, fail).is_err());
    assert!(!dest.exists());
    assert!(with_prepared_import(root.path(), &source, false, fail).is_err());
    assert_eq!(fs::read(&source).unwrap(), b"original");
    let result = with_prepared_import(root.path(), &source, true, |path, uri| {
        fs::rename(path, path.with_extension("away")).unwrap();
        fs::write(path, b"new take").unwrap();
        fail(path, uri)
    });
    assert!(result.is_err());
    assert!(with_prepared_import(root.path(), &dest, true, fail).is_err());
    assert!(with_prepared_import(root.path(), &source, true, fail).is_err());
    assert_eq!(fs::read(&dest).unwrap(), b"new take");
    assert!(!dest.with_file_name("take-2.mov").exists());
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

/// An export may replace an earlier delivery file, but it must not replace
/// the working document, its sidecars, or original media (including bin-only
/// assets). Check the current file identity too, for hard links and aliases.
pub fn check_output(dir: &Path, project: &crate::Project, output: &Path) -> OvpResult<()> {
    check_output_for_inputs(dir, output, project_inputs(project))
}

/// Media and LUTs must survive an overwrite even if a clip or effect is disabled.
pub fn project_inputs(project: &crate::Project) -> impl Iterator<Item = (&str, Option<&str>)> {
    let assets = project
        .assets
        .values()
        .map(|a| (a.uri.as_str(), Some(a.sha256.as_str())));
    let luts = project
        .sequences
        .values()
        .flat_map(|s| s.clips.values())
        .flat_map(|c| c.effects.values())
        .filter(|fx| fx.effect_type == "color.lut")
        .filter_map(|fx| fx.params.get("lutPath")?.as_str().map(|p| (p, None)));
    assets.chain(luts)
}

pub fn check_output_for_inputs<'a>(
    dir: &Path,
    output: &Path,
    mut inputs: impl Iterator<Item = (&'a str, Option<&'a str>)>,
) -> OvpResult<()> {
    let conflict = || {
        OvpError::new(
            ErrorCode::InvalidInput,
            "This file is part of the project. Choose a different export name or location.",
        )
    };
    let Some(name) = output.file_name() else {
        return Err(conflict());
    };
    let root = dir.canonicalize().map_err(io)?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let documents = ["project.json", "history.json", "collection.json"];
    let reserved = |path: &Path| {
        (path.parent() == Some(root.as_path())
            && path
                .file_name()
                .is_some_and(|n| documents.iter().any(|doc| n.eq_ignore_ascii_case(doc))))
            || (path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                && (path.starts_with(root.join("timing"))
                    || path.starts_with(root.join("segments"))))
    };
    if parent.canonicalize().is_ok_and(|p| reserved(&p.join(name))) {
        return Err(conflict());
    }
    if !output.try_exists().map_err(io)? {
        return if output.is_symlink() {
            Err(conflict())
        } else {
            Ok(())
        };
    }
    let target = output.canonicalize().map_err(io)?;
    // Outgoing working copies and unapproved returns are not yet assets in
    // the project snapshot. Preserve them until an editor has reviewed them.
    // Check only existing files so a new stem can still be written here.
    if !target.is_file()
        || reserved(&target)
        || target.starts_with(root.join("handoffs"))
        || target.starts_with(root.join("media").join("handoffs"))
    {
        return Err(conflict());
    }
    let identity = |path: &Path| {
        fs::File::open(path)
            .ok()
            .and_then(|f| stamp(&f))
            .map(|s| (s.0, s.1))
    };
    let target_id = identity(&target);
    let matches =
        |path: &Path| path == target || (target_id.is_some() && target_id == identity(path));
    for name in documents {
        let path = root.join(name);
        if path.is_file() && matches(&path) {
            return Err(conflict());
        }
    }
    let input = |uri: &str, hash: Option<&str>| {
        // A copied project may still need approval for a linked source.
        // Comparing the requested target itself doesn't require opening that source.
        locator_path(uri).is_ok_and(|p| root.join(p) == target)
            || resolve(&root, uri, hash).is_ok_and(|p| matches(&p))
    };
    if inputs.any(|(uri, hash)| input(uri, hash)) {
        return Err(conflict());
    }
    Ok(())
}

#[test]
fn output_guard_preserves_document_and_media_aliases_but_allows_replacing_a_master() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("edit.ovp");
    fs::create_dir_all(dir.join("media")).unwrap();
    let document = dir.join("project.json");
    let raw = include_str!("../../../OVP-Developer-Kit-v4/fixture/project.json");
    let mut p: crate::Project = crate::parse_dto(raw).unwrap();
    fs::write(&document, raw).unwrap();
    let source = dir.join("media/Shot #1.mov");
    fs::write(&source, b"source").unwrap();
    let asset = p.assets.values_mut().next().unwrap();
    asset.uri = "media/Shot%20%231.mov".into();
    let alias = tmp.path().join("alias.mov");
    fs::hard_link(&source, &alias).unwrap();
    for relative in [
        "handoffs/request/handoff.json",
        "handoffs/request/context.sha256",
        "handoffs/request/audacity_stem_48k.wav",
        "media/handoffs/ret_pending.wav",
    ] {
        let path = dir.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        check_output(&dir, &p, &path).unwrap();
        fs::write(&path, b"awaiting review").unwrap();
        assert!(check_output(&dir, &p, &path).is_err());
    }
    let delivery = tmp.path().join("earlier.mov");
    fs::write(&delivery, b"source").unwrap();
    for path in [&source, &alias, &document] {
        assert_eq!(
            check_output(&dir, &p, path).unwrap_err().code,
            ErrorCode::InvalidInput
        );
    }
    #[cfg(unix)]
    {
        let link = tmp.path().join("camera");
        std::os::unix::fs::symlink(dir.join("media"), &link).unwrap();
        assert!(check_output(&dir, &p, &link.join("Shot #1.mov")).is_err());
    }
    let collection = dir.join("collection.json");
    fs::write(&collection, b"collection").unwrap();
    assert!(check_output(&dir, &p, &collection).is_err());
    let lut = dir.join("grade.cube");
    fs::write(&lut, b"look").unwrap();
    let clip = p
        .sequences
        .get_mut("main")
        .unwrap()
        .clips
        .values_mut()
        .next()
        .unwrap();
    clip.effects.insert(
        "look".into(),
        crate::Effect {
            effect_type: "color.lut".into(),
            version: "1.0.0".into(),
            enabled: false,
            params: std::collections::BTreeMap::from([(
                "lutPath".into(),
                serde_json::json!("grade.cube"),
            )]),
            package_hash: None,
        },
    );
    assert!(check_output(&dir, &p, &lut).is_err());
    check_output(&dir, &p, &delivery).unwrap();
    check_output(&dir, &p, &dir.join("new.mov")).unwrap();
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
