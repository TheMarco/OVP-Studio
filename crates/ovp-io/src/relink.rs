//! Explicit local relinking. Never search a directory on behalf of an imported locator.
use ovp_format::{
    ClipSource, ErrorCode, Operation, OvpError, OvpResult, Project, Stream, TrackKind, Transaction,
};
use std::{fs, path::Path};

use ovp_time::{Rational, WireRational};
use std::collections::BTreeMap;

// A placeholder has static timing. Keep the requested trim in a namespaced
// extension until the matching stream has been selected and validated.
pub(crate) fn offline_info(
    source_in: WireRational,
    hash: Option<&str>,
) -> Option<ovp_format::Extensions> {
    let mut info = BTreeMap::from([("sourceIn".into(), serde_json::json!(source_in))]);
    if let Some(hash) = hash {
        info.insert("sha256".into(), serde_json::json!(hash));
    }
    Some(BTreeMap::from([("studio.relink".into(), info)]))
}

// A relinked asset can still carry the original import metadata. Only
// placeholders defer their timing and media identity to this extension.
pub(crate) fn offline_metadata(
    clip: &ovp_format::Clip,
) -> Option<&BTreeMap<String, serde_json::Value>> {
    if !matches!(clip.source, ClipSource::Placeholder { .. }) {
        return None;
    }
    clip.extensions.as_ref()?.get("studio.relink")
}

pub(crate) fn offline_timing(
    clip: &ovp_format::Clip,
) -> OvpResult<(WireRational, Option<WireRational>)> {
    let info = offline_metadata(clip);
    let read = |key: &str| {
        info.and_then(|m| m.get(key))
            .map(|v| serde_json::from_value::<WireRational>(v.clone()))
            .transpose()
            .map_err(|e| OvpError::new(ErrorCode::InvalidInput, e.to_string()))
    };
    Ok((read("sourceIn")?.unwrap_or(clip.source_in), read("speed")?))
}

pub(crate) fn stream_index(stream: &Stream) -> Option<i64> {
    match stream {
        Stream::Audio { index, .. } | Stream::Video { index, .. } => Some(*index),
        Stream::Still { .. } => None,
    }
}

// Project stream IDs may be renamed. A container index identifies the
// selected stream across probes of the same media, even for alternate audio.
pub(crate) fn matching_stream(
    asset: &ovp_format::Asset,
    kind: TrackKind,
    requested: Option<i64>,
) -> Option<&str> {
    asset
        .streams
        .iter()
        .find(|(_, stream)| {
            matches!(
                (kind, stream),
                (
                    TrackKind::Video,
                    Stream::Video { .. } | Stream::Still { .. }
                ) | (TrackKind::Audio, Stream::Audio { .. })
            ) && (requested.is_none() || stream_index(stream) == requested)
        })
        .map(|(id, _)| id.as_str())
}

pub(crate) struct LinkedTiming {
    pub source_in: WireRational,
    pub speed: WireRational,
    pub leading_gap: i64,
}

/// Imported source ranges use the container clock. Keep the original end
/// and leave an empty timeline interval before a delayed stream starts.
pub(crate) fn linked_timing(
    stream: &Stream,
    source_in: WireRational,
    speed: WireRational,
    fps: WireRational,
    length: i64,
) -> OvpResult<LinkedTiming> {
    let mut timing = LinkedTiming {
        source_in,
        speed,
        leading_gap: 0,
    };
    let (start, rate) = match stream {
        Stream::Still { .. } => {
            timing.source_in = WireRational::from_reduced(0, 1);
            timing.speed = WireRational::from_reduced(1, 1);
            return Ok(timing);
        }
        Stream::Audio { start_offset, .. } => {
            (*start_offset, Rational::from_i64(ovp_time::AUDIO_RATE))
        }
        Stream::Video { start_offset, .. } => (*start_offset, Rational::from_wire_positive(fps)?),
    };
    let Some(start) = start else {
        return Ok(timing);
    };
    let origin = Rational::from_wire_nonneg(source_in)?;
    let delay = Rational::from_wire_nonneg(start)?.checked_sub(origin)?;
    let speed = Rational::from_wire(speed)?;
    if delay > Rational::ZERO && speed > Rational::ZERO {
        let gap = delay.checked_mul(rate)?.checked_div(speed)?.ceil_i64()?;
        if gap >= length {
            return Err(OvpError::new(
                ErrorCode::SourceOutOfRange,
                "The selected stream starts after this edit ends",
            ));
        }
        timing.leading_gap = gap;
        timing.source_in = ovp_time::source_time(origin, gap, rate, speed)?.to_wire_nonneg()?;
    }
    Ok(timing)
}

pub fn relink_transaction(
    project: &Project,
    branch: &str,
    sequence: &str,
    clip_id: &str,
    root: &Path,
    file: &Path,
) -> OvpResult<Transaction> {
    let io = |e: std::io::Error| OvpError::new(ErrorCode::IoFailure, e.to_string());
    let seq = project
        .sequences
        .get(sequence)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence))?;
    let clip = seq
        .clips
        .get(clip_id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?;
    let root = root.canonicalize().map_err(io)?;
    let file = file.canonicalize().map_err(io)?;
    let uri = file
        .strip_prefix(&root)
        .unwrap_or(&file)
        .to_str()
        .ok_or_else(|| OvpError::new(ErrorCode::InvalidInput, "media path is not UTF-8"))?
        .replace('%', "%25")
        .replace(' ', "%20");
    let mut ops = vec![];
    let hash = match &clip.source {
        ClipSource::Asset { asset_id, .. } => {
            let hash = ovp_media::sha256_file(&file)?;
            if hash != project.assets[asset_id].sha256 {
                return Err(OvpError::new(
                    ErrorCode::HashMismatch,
                    "The selected file does not match the original asset",
                ));
            }
            ops.push(Operation::AssetRelink {
                asset_id: asset_id.clone(),
                expected_hash: hash.clone(),
                uri,
            });
            hash
        }
        ClipSource::Placeholder { .. } => {
            let media = ovp_media::probe_media_asset(&file, &uri, None)?;
            let hash = media.asset.sha256.clone();
            if offline_metadata(clip)
                .and_then(|m| m.get("sha256"))
                .and_then(|v| v.as_str())
                .is_some_and(|h| !h.eq_ignore_ascii_case(&hash))
            {
                return Err(OvpError::new(
                    ErrorCode::HashMismatch,
                    "Selected file differs from the imported media checksum",
                ));
            }
            let kind = seq.tracks[&clip.track_id].kind;
            let requested = offline_metadata(clip)
                .and_then(|m| m.get("streamIndex"))
                .and_then(serde_json::Value::as_i64);
            let sid = matching_stream(&media.asset, kind, requested)
                .map(str::to_owned)
                .ok_or_else(|| {
                    OvpError::new(ErrorCode::StreamType, "No matching stream in this file")
                })?;
            let (source_in, speed) = offline_timing(clip)?;
            let timing = linked_timing(
                &media.asset.streams[&sid],
                source_in,
                speed.unwrap_or(clip.speed),
                seq.fps,
                clip.length,
            )?;
            let aid = format!("linked_{}", hash);
            if let Some(existing) = project.assets.get(&aid) {
                if existing.sha256 != hash {
                    return Err(OvpError::new(
                        ErrorCode::HashMismatch,
                        "Existing asset ID conflict",
                    ));
                }
                if existing.uri != uri {
                    ops.push(Operation::AssetRelink {
                        asset_id: aid.clone(),
                        expected_hash: hash.clone(),
                        uri,
                    });
                }
            } else {
                ops.push(Operation::AssetAdd {
                    asset_id: aid.clone(),
                    asset: media.asset,
                });
            }
            for (_, (key, index)) in media.vfr_indices {
                let dir = root.join("timing");
                fs::create_dir_all(&dir).map_err(io)?;
                if !dir.canonicalize().map_err(io)?.starts_with(&root) {
                    return Err(OvpError::new(
                        ErrorCode::PermissionDenied,
                        "Invalid timing directory",
                    ));
                }
                let tmp = tempfile::NamedTempFile::new_in(&dir).map_err(io)?;
                fs::write(tmp.path(), ovp_format::to_pretty_json(&index)?).map_err(io)?;
                tmp.persist(dir.join(format!("{key}.json")))
                    .map_err(|e| io(e.error))?;
            }
            if timing.leading_gap > 0 {
                ops.push(Operation::ClipTrim {
                    sequence_id: sequence.into(),
                    clip_id: clip_id.into(),
                    edge: ovp_format::EditEdge::Head,
                    to: None,
                    delta: Some(timing.leading_gap),
                    mode: ovp_format::EditMode::Place,
                });
            }
            ops.push(Operation::ClipReplace {
                sequence_id: sequence.into(),
                clip_id: clip_id.into(),
                source: ClipSource::Asset {
                    asset_id: aid,
                    stream_id: sid,
                },
                source_in: timing.source_in,
            });
            if timing.speed != clip.speed {
                ops.push(Operation::ClipSpeed {
                    sequence_id: sequence.into(),
                    clip_id: clip_id.into(),
                    speed: timing.speed,
                });
            }
            hash
        }
        _ => {
            return Err(OvpError::new(
                ErrorCode::StreamType,
                "Select a media clip or offline placeholder",
            ))
        }
    };
    let tx = Transaction {
        api_version: project.schema_version.clone(),
        project_id: project.project_id.clone(),
        branch_id: branch.into(),
        base_revision: project.revision,
        transaction_id: format!(
            "relink_{}",
            ovp_format::digest_serialize(&(project.revision, &ops))?
        ),
        description: format!("Relink {clip_id}"),
        operations: ops,
    };
    let mut reducer = ovp_domain::ProjectReducer::new(project.clone(), branch)?;
    reducer.submit(&tx, "human", false, None)?;
    ovp_format::media_path::approve_import(&root, &file, &hash)?;
    Ok(tx)
}

/// Only search the folder explicitly chosen by the editor. Never follow
/// symlinks or accept a name or fast fingerprint as proof of identity.
pub fn recover_folder(
    project: &Project,
    branch: &str,
    root: &Path,
    folder: &Path,
) -> OvpResult<Transaction> {
    let io = |e: std::io::Error| OvpError::new(ErrorCode::IoFailure, e.to_string());
    let mut missing: Vec<_> = project
        .assets
        .iter()
        .filter(|(_, asset)| {
            ovp_format::media_path::verified(root, &asset.uri, &asset.sha256).is_err()
        })
        .collect();
    let root_dir = folder.canonicalize().map_err(io)?;
    // An unreadable search root is a hard failure; unreadable subdirectories
    // below it are skipped so one bad folder cannot block the recovery.
    fs::read_dir(&root_dir).map_err(io)?;
    let mut dirs = vec![root_dir.clone()];
    let mut operations = Vec::new();
    while let Some(dir) = dirs.pop() {
        if missing.is_empty() {
            break;
        }
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) => {
                if dir == root_dir {
                    return Err(io(e));
                }
                continue;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else {
                continue;
            };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                dirs.push(path);
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            let Ok(fp) = ovp_media::fingerprint_ovp_fp1(&path) else {
                continue;
            };
            if !missing
                .iter()
                .any(|(_, a)| a.fingerprint.as_ref().is_none_or(|f| f == &fp))
            {
                continue;
            }
            let Ok(hash) = ovp_media::sha256_file(&path) else {
                continue;
            };
            if missing.iter().any(|(_, a)| a.sha256 == hash) {
                let (target, uri) = ovp_format::media_path::prepare_import(root, &path, false)?;
                ovp_format::media_path::approve_import(root, &target, &hash)?;
                missing.retain(|(id, a)| {
                    if a.sha256 != hash {
                        return true;
                    }
                    operations.push(Operation::AssetRelink {
                        asset_id: (*id).clone(),
                        expected_hash: hash.clone(),
                        uri: uri.clone(),
                    });
                    false
                });
            }
            if missing.is_empty() {
                break;
            }
        }
    }
    if operations.is_empty() {
        return Err(OvpError::new(
            ErrorCode::MediaMissing,
            "No matching offline media found in this folder",
        ));
    }
    Ok(Transaction {
        api_version: project.schema_version.clone(),
        project_id: project.project_id.clone(),
        branch_id: branch.into(),
        base_revision: project.revision,
        transaction_id: format!(
            "recover_{}",
            ovp_format::digest_serialize(&(project.revision, &operations))?
        ),
        description: format!("Recover {} offline assets", operations.len()),
        operations,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folder_recovery_matches_renamed_media_by_content() {
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4/fixture");
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("replacement");
        fs::create_dir_all(dir.join("camera")).unwrap();
        let p: Project =
            ovp_format::parse_dto(&fs::read_to_string(fixture.join("project.json")).unwrap())
                .unwrap();
        fs::write(dir.join("numbered.mov"), b"wrong namesake").unwrap();
        assert!(recover_folder(&p, "main", tmp.path(), &dir).is_err());
        fs::copy(
            fixture.join("media/numbered.mov"),
            dir.join("camera/renamed file.mov"),
        )
        .unwrap();
        let tx = recover_folder(&p, "main", tmp.path(), &dir).unwrap();
        assert!(
            matches!(&tx.operations[0],Operation::AssetRelink{uri,..} if uri=="replacement/camera/renamed%20file.mov")
        );
        let mut reducer = ovp_domain::ProjectReducer::new(p.clone(), "main").unwrap();
        reducer.submit(&tx, "human", false, None).unwrap();
        assert_eq!(reducer.project.sequences, p.sequences);
    }

    #[test]
    fn relink_uses_the_project_schema_for_reverse_and_freeze() {
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v5/examples");
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("numbered.mov");
        fs::copy(fixture.join("media/numbered.mov"), &file).unwrap();
        let mut p: Project =
            ovp_format::parse_dto(&fs::read_to_string(fixture.join("project.json")).unwrap())
                .unwrap();
        for numerator in [-1, 0] {
            let c = p
                .sequences
                .get_mut("main")
                .unwrap()
                .clips
                .get_mut("opening")
                .unwrap();
            c.source_in = WireRational::from_reduced(8, 1);
            c.speed = WireRational::from_reduced(numerator, 1);
            ovp_domain::validate::validate_snapshot(&p).unwrap();
            let data = crate::export_otio(&p, "main").unwrap().0;
            let offline = crate::import_otio(&data, None).unwrap().0;
            let tx =
                relink_transaction(&offline, "main", "main", "v1_c1", tmp.path(), &file).unwrap();
            assert_eq!(tx.api_version, offline.schema_version);
            let mut editor = ovp_domain::ProjectReducer::new(offline, "main").unwrap();
            editor.submit(&tx, "human", false, None).unwrap();
            let linked = &editor.project.sequences["main"].clips["v1_c1"];
            assert_eq!(linked.speed.n, numerator);
            assert_eq!(linked.source_in, WireRational::from_reduced(8, 1));
        }
    }

    #[test]
    fn explicit_relink_preserves_source_time_and_checks_known_assets() {
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4/fixture");
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("new location.mov");
        fs::copy(fixture.join("media/numbered.mov"), &file).unwrap();
        let mut p: Project =
            ovp_format::parse_dto(&fs::read_to_string(fixture.join("project.json")).unwrap())
                .unwrap();
        let tx = |p: &Project| relink_transaction(p, "main", "main", "opening", tmp.path(), &file);
        assert!(matches!(
            tx(&p).unwrap().operations[0],
            Operation::AssetRelink { .. }
        ));
        let clip = p
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap();
        let trim = clip.source_in;
        clip.extensions = offline_info(trim, None);
        clip.source_in = WireRational::from_reduced(0, 1);
        clip.source = ClipSource::Placeholder {
            brief: "camera A".into(),
            media_kind: ovp_format::PlaceholderKind::Video,
        };
        let change = tx(&p).unwrap();
        assert_eq!(change.api_version, ovp_format::SCHEMA_VERSION);
        let ops = change.operations;
        assert!(matches!(ops[1],Operation::ClipReplace{source_in,..} if source_in==trim));
        let mut editor = ovp_domain::ProjectReducer::new(p.clone(), "main").unwrap();
        editor
            .submit(&tx(&p).unwrap(), "human", false, None)
            .unwrap();
        fs::write(file.as_path(), b"changed bytes").unwrap();
        assert_eq!(
            tx(&editor.project).unwrap_err().code,
            ErrorCode::HashMismatch
        );
    }

    #[test]
    fn folder_recovery_skips_bad_subdir_but_fails_bad_root() {
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4/fixture");
        let p: Project =
            ovp_format::parse_dto(&fs::read_to_string(fixture.join("project.json")).unwrap())
                .unwrap();
        assert!(recover_folder(
            &p,
            "main",
            Path::new("/nonexistent-ovp-root-xyz"),
            &Path::new("/nonexistent-ovp-root-xyz")
        )
        .is_err());
        let tmp = tempfile::tempdir().unwrap();
        fs::copy(
            fixture.join("media/numbered.mov"),
            tmp.path().join("good.mov"),
        )
        .unwrap();
        let bad = tmp.path().join("bad");
        fs::create_dir_all(&bad).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&bad, fs::Permissions::from_mode(0o000)).unwrap();
            if fs::read_dir(&bad).is_ok() {
                fs::set_permissions(&bad, fs::Permissions::from_mode(0o755)).unwrap();
                return;
            }
            let tx = recover_folder(&p, "main", tmp.path(), tmp.path()).unwrap();
            fs::set_permissions(&bad, fs::Permissions::from_mode(0o755)).unwrap();
            assert!(!tx.operations.is_empty());
        }
    }
}
