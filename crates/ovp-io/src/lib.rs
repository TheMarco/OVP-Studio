//! P5 IO-001: Timeline Interchange crate — OpenTimelineIO (`.otio`), Apple Final Cut Pro XML
//! (`.fcpxml` v1.11), and CMX 3600 `.edl`, every export and import returning an explicit
//! per-feature `LossReport`.

pub mod aaf;
pub mod caption_exchange;
pub mod edl;
pub mod fcpxml;
pub mod otio;
mod premiere;
pub use premiere::import_prproj;
mod relink;
pub use relink::{recover_folder, relink_transaction};

pub use aaf::{export_aaf, export_aaf_manifest, import_aaf};
pub use edl::export_cmx3600_edl;
pub use fcpxml::{export_fcpxml, import_fcpxml};
pub use otio::{export_otio, import_otio};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LossEntry {
    pub severity: String, // "warning" | "approximated" | "dropped"
    pub path: String,
    pub feature: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LossReport {
    pub format: String,
    pub direction: String, // "export" | "import"
    pub preserved_tracks: usize,
    pub preserved_clips: usize,
    pub preserved_transitions: usize,
    pub preserved_markers: usize,
    pub losses: Vec<LossEntry>,
}

impl LossReport {
    pub fn new(format: impl Into<String>, direction: impl Into<String>) -> Self {
        Self {
            format: format.into(),
            direction: direction.into(),
            preserved_tracks: 0,
            preserved_clips: 0,
            preserved_transitions: 0,
            preserved_markers: 0,
            losses: Vec::new(),
        }
    }

    pub fn add_loss(
        &mut self,
        severity: impl Into<String>,
        path: impl Into<String>,
        feature: impl Into<String>,
        detail: impl Into<String>,
    ) {
        self.losses.push(LossEntry {
            severity: severity.into(),
            path: path.into(),
            feature: feature.into(),
            detail: detail.into(),
        });
    }
}

/// Parse imported references offline. The user chooses external files via relink.
pub fn read_timeline(
    input: &std::path::Path,
) -> ovp_format::OvpResult<(ovp_format::Project, LossReport)> {
    use ovp_format::{ErrorCode, OvpError};
    let read = || {
        std::fs::read_to_string(input)
            .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))
    };
    match input
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "aaf" => import_aaf(input),
        "prproj" => import_prproj(input),
        "otio" => import_otio(&read()?, None),
        "fcpxml" => import_fcpxml(&read()?),
        _ => Err(OvpError::new(
            ErrorCode::InvalidInput,
            "expected .otio, .fcpxml, .prproj or .aaf",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ovp_format::{parse_dto, Project};
    use std::path::PathBuf;

    fn fixture_project() -> Project {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../OVP-Developer-Kit-v4/fixture/project.json");
        parse_dto(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    #[test]
    fn p5_otio_fcpxml_and_edl_roundtrip_with_explicit_loss_reports() {
        let proj = fixture_project();
        let fixture_dir =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4/fixture");

        // 1. OTIO export -> import round-trip resolving real fixture media on disk!
        let (otio_str, exp_rep) = export_otio(&proj, "main").unwrap();
        assert!(otio_str.contains("Timeline.1"));
        assert_eq!(exp_rep.preserved_tracks, 1);
        assert_eq!(exp_rep.preserved_clips, 1);

        let (reimp, imp_rep) = import_otio(&otio_str, Some(&fixture_dir)).unwrap();
        assert_eq!(imp_rep.preserved_clips, 1);
        assert_eq!(reimp.sequences["main"].clips.len(), 1);
        assert_eq!(
            reimp.assets.len(),
            1,
            "OTIO import should probe existing media on disk"
        );

        // 2. FCPXML v1.11 export -> import round-trip
        let (fcpxml_str, f_exp) = export_fcpxml(&proj, "main").unwrap();
        assert!(fcpxml_str.contains("<fcpxml version=\"1.11\">"));
        assert_eq!(f_exp.preserved_clips, 1);
        let (f_imp, f_rep) = import_fcpxml(&fcpxml_str).unwrap();
        assert_eq!(f_imp.sequences["main"].clips.len(), 1);
        assert!(
            !f_rep.losses.is_empty(),
            "FCPXML import should explicitly report relink requirement"
        );

        // 3. CMX 3600 EDL export
        let (edl_str, e_rep) = export_cmx3600_edl(&proj, "main").unwrap();
        assert!(edl_str.contains("TITLE:"));
        assert!(edl_str.contains("001 "));
        assert_eq!(e_rep.preserved_clips, 1);

        // 4. Structured AAF CompositionMob manifest export
        let (aaf_str, a_rep) = export_aaf_manifest(&proj, "main").unwrap();
        assert!(aaf_str.contains("CompositionMob"));
        assert_eq!(a_rep.preserved_clips, 1);
    }
}

/// Publish text interchange only after the complete file has reached disk.
pub fn write_interchange(path: &std::path::Path, text: &str) -> ovp_format::OvpResult<()> {
    use std::io::Write;
    let io = |e: std::io::Error| {
        ovp_format::OvpError::new(ovp_format::ErrorCode::IoFailure, e.to_string())
    };
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    std::fs::create_dir_all(dir).map_err(io)?;
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Match normal creation under umask, without widening an existing export.
        let mode = path
            .symlink_metadata()
            .ok()
            .filter(|m| m.is_file())
            .map_or(0o666, |m| m.permissions().mode() & 0o666);
        builder.permissions(std::fs::Permissions::from_mode(mode));
    }
    let mut tmp = builder.tempfile_in(dir).map_err(io)?;
    tmp.write_all(text.as_bytes()).map_err(io)?;
    tmp.as_file().sync_all().map_err(io)?;
    tmp.persist(path).map_err(|e| io(e.error))?;
    Ok(())
}

#[cfg(all(test, unix))]
#[test]
fn interchange_respects_umask_and_private_files() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("cut.otio");
    let mode = || path.metadata().unwrap().permissions().mode() & 0o777;
    std::fs::write(&path, "old").unwrap();
    let regular = mode();
    write_interchange(&d.path().join("other.otio"), "new").unwrap();
    assert_eq!(
        d.path()
            .join("other.otio")
            .metadata()
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        regular
    );
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    write_interchange(&path, "new").unwrap();
    assert_eq!(mode(), 0o600);
}
