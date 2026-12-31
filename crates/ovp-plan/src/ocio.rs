//! OpenColorIO display processors are pinned by configuration, view and resolved file digests.
//! A portable project's color strings never select a local file by path.
use ovp_format::{digest_serialize, ColorConfig, ErrorCode, OvpError, OvpResult};
use ovp_media::sha256_file;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ffi::{c_char, c_void, CStr, CString},
    fs,
    path::{Path, PathBuf},
    ptr::NonNull,
};

extern "C" {
    fn ovp_ocio_open(
        path: *const c_char,
        working: *const c_char,
        display: *const c_char,
        view: *const c_char,
        error: *mut c_char,
        len: usize,
    ) -> *mut c_void;
    fn ovp_ocio_metadata(ptr: *const c_void, index: usize) -> *const c_char;
    fn ovp_ocio_release(ptr: *mut c_void);
    fn ovp_ocio_render(
        ptr: *const c_void,
        bytes: *mut u8,
        width: u32,
        height: u32,
        error: *mut c_char,
        len: usize,
    ) -> bool;
}

fn invalid(e: impl std::fmt::Display) -> OvpError {
    OvpError::new(ErrorCode::EffectUnavailable, e.to_string())
}
fn mismatch() -> OvpError {
    OvpError::new(ErrorCode::HashMismatch,"OCIO configuration or a dependent transform changed. Review the color bundle before using it.")
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    config: PathBuf,
    color: ColorConfig,
    profile_version: String,
    files: BTreeMap<PathBuf, String>,
}

struct Handle(NonNull<c_void>);
// A const CPUProcessor owns no renderer state and may be moved between render threads.
// Only the owning DisplayProcessor may release this pointer.
unsafe impl Send for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { ovp_ocio_release(self.0.as_ptr()) }
    }
}

pub struct DisplayProcessor {
    handle: Handle,
    manifest: Manifest,
}

fn registry(color: &ColorConfig) -> OvpResult<PathBuf> {
    Ok(dirs::data_local_dir()
        .ok_or_else(|| invalid("missing application data directory"))?
        .join("OVP Studio/color")
        .join(format!("{}.json", digest_serialize(color)?)))
}

impl DisplayProcessor {
    pub fn color(&self) -> &ColorConfig {
        &self.manifest.color
    }
    pub fn info(&self) -> serde_json::Value {
        let mut info = serde_json::json!(self.manifest.color);
        info["profileVersion"] = serde_json::json!(self.manifest.profile_version);
        info["lutLoaded"] = serde_json::json!(true);
        info["dependencyCount"] = serde_json::json!(self.manifest.files.len());
        info
    }

    fn open(path: &Path, working: &str, display: &str, view: &str) -> OvpResult<Self> {
        let path = path.canonicalize().map_err(invalid)?;
        let hash = sha256_file(&path)?;
        let path_c = CString::new(
            path.to_str()
                .ok_or_else(|| invalid("invalid color config path"))?,
        )
        .map_err(invalid)?;
        let working = CString::new(working).map_err(invalid)?;
        let display = CString::new(display).map_err(invalid)?;
        let view = CString::new(view).map_err(invalid)?;
        let mut error = [0; 2048];
        let handle = Handle(
            NonNull::new(unsafe {
                ovp_ocio_open(
                    path_c.as_ptr(),
                    working.as_ptr(),
                    display.as_ptr(),
                    view.as_ptr(),
                    error.as_mut_ptr(),
                    error.len(),
                )
            })
            .ok_or_else(|| invalid(unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy()))?,
        );
        let mut values = Vec::new();
        for i in 0.. {
            let p = unsafe { ovp_ocio_metadata(handle.0.as_ptr(), i) };
            if p.is_null() {
                break;
            }
            values.push(
                unsafe { CStr::from_ptr(p) }
                    .to_str()
                    .map_err(invalid)?
                    .to_owned(),
            );
        }
        if values.len() < 4 {
            return Err(invalid("incomplete OCIO processor metadata"));
        }
        let color = ColorConfig::Ocio {
            config_hash: hash,
            working: values[1].clone(),
            display: values[2].clone(),
            view: values[3].clone(),
        };
        let mut files = BTreeMap::new();
        for file in &values[4..] {
            let resolved = Path::new(file).canonicalize().map_err(invalid)?;
            files.insert(resolved.clone(), sha256_file(&resolved)?);
        }
        let result = Self {
            handle,
            manifest: Manifest {
                config: path,
                color,
                profile_version: values[0].clone(),
                files,
            },
        };
        result.verify()?;
        Ok(result)
    }

    /// Only a local user action may register an OCIO bundle. A second registration
    /// with different dependent LUTs must never silently replace the first.
    pub fn install(
        path: &Path,
        working: &str,
        display: &str,
        view: &str,
        expected: Option<&ColorConfig>,
    ) -> OvpResult<Self> {
        if let Some(ColorConfig::Ocio { config_hash, .. }) = expected {
            if sha256_file(path)? != *config_hash {
                return Err(mismatch());
            }
        }
        let processor = Self::open(path, working, display, view)?;
        if expected.is_some_and(|x| x != processor.color()) {
            return Err(mismatch());
        }
        let file = registry(processor.color())?;
        let parent = file.parent().unwrap();
        fs::create_dir_all(parent).map_err(invalid)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(invalid)?;
        serde_json::to_writer_pretty(tmp.as_file_mut(), &processor.manifest).map_err(invalid)?;
        tmp.as_file().sync_all().map_err(invalid)?;
        if let Err(e) = tmp.persist_noclobber(&file) {
            if e.error.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(invalid(e));
            }
            let saved: Manifest =
                serde_json::from_slice(&fs::read(&file).map_err(invalid)?).map_err(invalid)?;
            let mut old: Vec<_> = saved.files.values().collect();
            old.sort();
            let mut new: Vec<_> = processor.manifest.files.values().collect();
            new.sort();
            if saved.color != *processor.color() || old != new {
                return Err(mismatch());
            }
            e.file.persist(&file).map_err(invalid)?;
        }
        Ok(processor)
    }
    // Keep cache hits tied to the installed view and all its dependent
    // transforms, even when no project transaction has occurred.
    pub(super) fn preview_digest(color: &ColorConfig) -> OvpResult<String> {
        let ColorConfig::Ocio { config_hash, .. } = color else {
            return Err(mismatch());
        };
        let saved: Manifest = serde_json::from_slice(&fs::read(registry(color)?).map_err(invalid)?)
            .map_err(invalid)?;
        if saved.color != *color {
            return Err(mismatch());
        }
        for (path, hash) in saved
            .files
            .iter()
            .chain(std::iter::once((&saved.config, config_hash)))
        {
            if ovp_format::media_path::content_hash(path, true, |_, _| {})? != *hash {
                return Err(mismatch());
            }
        }
        digest_serialize(&saved)
    }

    pub fn load(color: &ColorConfig) -> OvpResult<Self> {
        let ColorConfig::Ocio {
            config_hash,
            working,
            display,
            view,
        } = color
        else {
            return Err(invalid("expected OCIO color profile"));
        };
        let file = registry(color)?;
        let saved: Manifest = serde_json::from_slice(&fs::read(&file).map_err(|_| {
            invalid("Select the project's matching OCIO configuration on this device")
        })?)
        .map_err(invalid)?;
        if saved.color != *color || sha256_file(&saved.config)? != *config_hash {
            return Err(mismatch());
        }
        for (path, hash) in &saved.files {
            if sha256_file(path)? != *hash {
                return Err(mismatch());
            }
        }
        let actual = Self::open(&saved.config, working, display, view)?;
        if actual.manifest != saved {
            return Err(mismatch());
        }
        Ok(actual)
    }
    pub fn verify(&self) -> OvpResult<()> {
        let ColorConfig::Ocio { config_hash, .. } = self.color() else {
            return Err(mismatch());
        };
        if sha256_file(&self.manifest.config)? != *config_hash {
            return Err(mismatch());
        }
        for (path, hash) in &self.manifest.files {
            if sha256_file(path)? != *hash {
                return Err(mismatch());
            }
        }
        Ok(())
    }

    pub(crate) fn apply(
        &self,
        mut data: Vec<u8>,
        w: u32,
        h: u32,
        wide: bool,
    ) -> OvpResult<Vec<u8>> {
        let size = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(8));
        if size != Some(data.len()) || data.is_empty() {
            return Err(invalid("invalid RGBA16 buffer"));
        }
        let mut error = [0; 2048];
        if !unsafe {
            ovp_ocio_render(
                self.handle.0.as_ptr(),
                data.as_mut_ptr(),
                w,
                h,
                error.as_mut_ptr(),
                error.len(),
            )
        } {
            return Err(invalid(
                unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy(),
            ));
        }
        if wide {
            Ok(data)
        } else {
            Ok(data
                .chunks_exact(2)
                .map(|p| ((u16::from_le_bytes([p[0], p[1]]) as u32 + 128) / 257) as u8)
                .collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ocio_processor_uses_named_view_and_pins_external_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.ocio");
        let lut = dir.path().join("invert.cube");
        fs::write(&lut, "LUT_1D_SIZE 2\n1 1 1\n0 0 0\n").unwrap();
        fs::write(
            &path,
            r#"ocio_profile_version: 2
search_path: .
roles:
  default: lin
  scene_linear: lin
file_rules:
  - !<Rule> {name: Default, colorspace: lin}
displays:
  Monitor:
    - !<View> {name: Invert, colorspace: inverted}
    - !<View> {name: Half, colorspace: dim}
colorspaces:
  - !<ColorSpace>
    name: lin
  - !<ColorSpace>
    name: inverted
    from_scene_reference: !<FileTransform> {src: invert.cube}
  - !<ColorSpace>
    name: dim
    from_scene_reference: !<MatrixTransform> {matrix: [0.5,0,0,0,0,0.5,0,0,0,0,0.5,0,0,0,0,1]}
"#,
        )
        .unwrap();
        let v = DisplayProcessor::open(&path, "", "Monitor", "Half").unwrap();
        let x = v
            .apply(vec![254, 255, 0, 0, 0, 0, 255, 255], 1, 1, true)
            .unwrap();
        assert_eq!(u16::from_le_bytes([x[0], x[1]]), 32767);
        let v = DisplayProcessor::open(&path, "lin", "Monitor", "Invert").unwrap();
        assert_eq!(v.manifest.files.len(), 1);
        assert_eq!(
            v.apply(vec![0, 0, 255, 255, 0, 0, 255, 255], 1, 1, false)
                .unwrap(),
            [255, 0, 255, 255]
        );
        fs::write(&lut, "changed").unwrap();
        assert_eq!(v.verify().unwrap_err().code, ErrorCode::HashMismatch);
        assert!(DisplayProcessor::open(&path, "lin", "Monitor", "Unknown").is_err());
    }
}

/// Copy only files resolved by the installed processor. Re-open the staged
/// config to ensure all LUT references still resolve inside the new bundle.
pub fn collect(color: &ColorConfig, dir: &Path) -> OvpResult<()> {
    let ColorConfig::Ocio {
        working,
        display,
        view,
        ..
    } = color
    else {
        return Ok(());
    };
    let src = DisplayProcessor::load(color)?.manifest;
    let root = src
        .config
        .parent()
        .ok_or_else(|| invalid("missing OCIO parent"))?;
    let dest = dir.join("color").join(digest_serialize(color)?);
    fs::create_dir_all(&dest).map_err(invalid)?;
    let config = dest.join(
        src.config
            .file_name()
            .ok_or_else(|| invalid("bad OCIO filename"))?,
    );
    fs::copy(&src.config, &config).map_err(invalid)?;
    let mut files = BTreeMap::new();
    for (file, hash) in &src.files {
        let rel = file.strip_prefix(root).map_err(|_| {
            invalid("To collect this view, keep the LUTs inside the OCIO configuration folder")
        })?;
        let to = dest.join(rel);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(invalid)?;
        }
        if to != config {
            fs::copy(file, &to).map_err(invalid)?;
        }
        files.insert(to.canonicalize().map_err(invalid)?, hash.clone());
    }
    let collected = DisplayProcessor::open(&config, working, display, view)?;
    if collected.color() != color || collected.manifest.files != files {
        return Err(invalid(
            "The OCIO bundle has absolute or nonportable dependencies",
        ));
    }
    Ok(())
}
