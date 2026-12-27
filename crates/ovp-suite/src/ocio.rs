//! P4 SUITE-001: OpenColorIO (`.ocio`) config parser, SHA-256 `configHash` verification,
//! and Display/View → `.cube` 3D LUT resolver feeding the Metal linear RGBA16F compositor.

use ovp_format::{ErrorCode, OvpError, OvpResult};
use ovp_media::sha256_file;
use ovp_metal::CubeLut3D;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcioViewEntry {
    pub name: String,
    pub colorspace: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcioColorspaceInfo {
    pub name: String,
    pub lut_src: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcioConfig {
    pub config_path: PathBuf,
    pub config_hash: String,
    pub profile_version: String,
    pub search_paths: Vec<String>,
    pub roles: BTreeMap<String, String>,
    pub displays: BTreeMap<String, Vec<OcioViewEntry>>,
    pub colorspaces: BTreeMap<String, OcioColorspaceInfo>,
}

impl OcioConfig {
    /// Load and verify an OpenColorIO `.ocio` config file (and optionally check expected `configHash`).
    pub fn load(path: impl AsRef<Path>, expected_hash: Option<&str>) -> OvpResult<Self> {
        let p = path.as_ref();
        let config_hash = sha256_file(p)?;
        if let Some(exp) = expected_hash {
            if config_hash != exp {
                return Err(OvpError::new(
                    ErrorCode::HashMismatch,
                    format!("OCIO configHash mismatch: disk={config_hash} expected={exp}"),
                ));
            }
        }
        let raw = fs::read_to_string(p)
            .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;

        let mut profile_version = String::from("2");
        let mut search_paths: Vec<String> = vec!["luts".into()];
        let mut roles: BTreeMap<String, String> = BTreeMap::new();
        let mut displays: BTreeMap<String, Vec<OcioViewEntry>> = BTreeMap::new();
        let mut colorspaces: BTreeMap<String, OcioColorspaceInfo> = BTreeMap::new();

        #[derive(PartialEq)]
        enum Section {
            Top,
            Roles,
            Displays,
            Colorspaces,
        }
        let mut sec = Section::Top;
        let mut cur_display: Option<String> = None;
        let mut cur_cs: Option<String> = None;

        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let indent = line.len() - line.trim_start().len();
            if indent == 0 {
                cur_display = None;
                cur_cs = None;
                if let Some(v) = trimmed.strip_prefix("ocio_profile_version:") {
                    profile_version = v.trim().to_string();
                    sec = Section::Top;
                } else if let Some(v) = trimmed.strip_prefix("search_path:") {
                    search_paths = v
                        .trim()
                        .split(':')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    sec = Section::Top;
                } else if trimmed == "roles:" {
                    sec = Section::Roles;
                } else if trimmed == "displays:" {
                    sec = Section::Displays;
                } else if trimmed == "colorspaces:" {
                    sec = Section::Colorspaces;
                } else {
                    sec = Section::Top;
                }
                continue;
            }

            match sec {
                Section::Roles => {
                    if let Some((k, v)) = trimmed.split_once(':') {
                        roles.insert(k.trim().to_string(), v.trim().trim_matches('"').to_string());
                    }
                }
                Section::Displays => {
                    if indent <= 2 && trimmed.ends_with(':') {
                        let dname = trimmed
                            .trim_end_matches(':')
                            .trim()
                            .trim_matches('"')
                            .to_string();
                        displays.entry(dname.clone()).or_default();
                        cur_display = Some(dname);
                    } else if let Some(ref dname) = cur_display {
                        // Parse `- !<View> {name: ACES 1.0 - SDR Video, colorspace: Output - Rec.709}`
                        if trimmed.contains("name:") && trimmed.contains("colorspace:") {
                            let extract = |field: &str| -> Option<String> {
                                let idx = trimmed.find(field)? + field.len();
                                let rest = trimmed[idx..].trim_start();
                                let end = rest.find([',', '}']).unwrap_or(rest.len());
                                Some(rest[..end].trim().trim_matches('"').to_string())
                            };
                            if let (Some(vn), Some(cs)) = (extract("name:"), extract("colorspace:"))
                            {
                                displays
                                    .entry(dname.clone())
                                    .or_default()
                                    .push(OcioViewEntry {
                                        name: vn,
                                        colorspace: cs,
                                    });
                            }
                        }
                    }
                }
                Section::Colorspaces => {
                    if let Some(rest) = trimmed.strip_prefix("- !<ColorSpace>") {
                        let _ = rest;
                        cur_cs = None;
                    } else if let Some(rest) = trimmed.strip_prefix("name:") {
                        let name = rest.trim().trim_matches('"').to_string();
                        colorspaces
                            .entry(name.clone())
                            .or_insert_with(|| OcioColorspaceInfo {
                                name: name.clone(),
                                lut_src: None,
                            });
                        cur_cs = Some(name);
                    } else if let Some(ref cname) = cur_cs {
                        if trimmed.contains("src:") {
                            if let Some(idx) = trimmed.find("src:") {
                                let rest = trimmed[idx + 4..].trim_start();
                                let end = rest.find([',', '}']).unwrap_or(rest.len());
                                let lut = rest[..end].trim().trim_matches('"').to_string();
                                if lut.ends_with(".cube") {
                                    if let Some(entry) = colorspaces.get_mut(cname) {
                                        entry.lut_src = Some(lut);
                                    }
                                }
                            }
                        }
                    }
                }
                Section::Top => {}
            }
        }

        Ok(Self {
            config_path: p.to_path_buf(),
            config_hash,
            profile_version,
            search_paths,
            roles,
            displays,
            colorspaces,
        })
    }

    /// Resolve a Display + View pair into a loaded `CubeLut3D` (when backed by a `.cube` LUT file).
    pub fn resolve_view_lut(&self, display: &str, view: &str) -> OvpResult<Option<CubeLut3D>> {
        let views = self
            .displays
            .get(display)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, format!("OCIO display {display}")))?;
        let entry = views
            .iter()
            .find(|v| v.name == view)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, format!("OCIO view {view}")))?;
        let Some(cs) = self.colorspaces.get(&entry.colorspace) else {
            return Ok(None);
        };
        let Some(ref lut_rel) = cs.lut_src else {
            return Ok(None);
        };
        let base_dir = self.config_path.parent().unwrap_or_else(|| Path::new("."));
        let mut candidates = vec![base_dir.join(lut_rel)];
        for sp in &self.search_paths {
            candidates.push(base_dir.join(sp).join(lut_rel));
        }
        for c in candidates {
            if c.exists() {
                return Ok(Some(CubeLut3D::parse_cube_file(c)?));
            }
        }
        Err(OvpError::new(
            ErrorCode::MediaMissing,
            format!(
                "OCIO LUT '{lut_rel}' not found in search paths {:?}",
                self.search_paths
            ),
        ))
    }
}
