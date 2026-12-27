//! P4 SUITE-001: Audacity Studio & NeuralChroma `handoff.schema.json` round-trip bridge.

use ovp_format::{
    digest_serialize, is_valid_hash, is_valid_id, ClipSource, ErrorCode, Operation, OvpError,
    OvpResult, Project, Provenance, ProvenanceOrigin, TrackKind, Transaction, SCHEMA_VERSION,
};
use ovp_media::{probe_media_asset, sha256_file};
use ovp_plan::SceneRenderer;
use ovp_time::{frame_sample, Rational, WireRational, AUDIO_RATE};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Strict 1:1 Rust model of `OVP-Developer-Kit-v4/schemas/handoff.schema.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HandoffManifest {
    pub project_id: String,
    pub branch_id: String,
    pub request_id: String,
    pub base_revision: i64,
    pub sequence_id: String,
    pub clip_id: String,
    pub input_hash: String,
    pub source_in: WireRational,
    pub payload_hash: String,
    pub payload: HandoffPayload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum HandoffPayload {
    #[serde(rename_all = "camelCase")]
    Picture {
        frame: i64,
        width: i64,
        height: i64,
        space: String,
    },
    #[serde(rename_all = "camelCase")]
    Audio {
        first_sample: i64,
        length_samples: i64,
        sample_rate: i64,
        layout: String,
        pre_roll_samples: i64,
        post_roll_samples: i64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffExportResult {
    pub manifest: HandoffManifest,
    pub manifest_path: String,
    pub payload_path: String,
    pub target_app: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffImportPlan {
    pub new_asset_id: String,
    pub trimmed_samples: Option<i64>,
    pub transaction: Transaction,
}

fn io(e: std::io::Error) -> OvpError {
    OvpError::new(ErrorCode::IoFailure, e.to_string())
}
fn unsafe_handoff() -> OvpError {
    OvpError::new(
        ErrorCode::Scope,
        "Invalid or stale handoff. Export this clip again.",
    )
}

fn local_directory(root: &Path, components: &[&str]) -> OvpResult<PathBuf> {
    let root = root.canonicalize().map_err(io)?;
    let mut path = root.clone();
    for name in components {
        path.push(name);
        if path.is_symlink() {
            return Err(unsafe_handoff());
        }
        if !path.is_dir() {
            fs::create_dir(&path).map_err(io)?;
        }
        if !path.canonicalize().map_err(io)?.starts_with(&root) {
            return Err(unsafe_handoff());
        }
    }
    Ok(path)
}

fn new_handoff(root: &Path, id: &str) -> OvpResult<PathBuf> {
    if !is_valid_id(id) || matches!(id, "." | "..") {
        return Err(unsafe_handoff());
    }
    let path = local_directory(root, &["handoffs"])?.join(id);
    fs::create_dir(&path).map_err(io)?;
    Ok(path)
}

// Bind the outgoing manifest to the actual target, independently of
// project-wide revision numbers and of the editable working file.
fn context_digest(
    m: &HandoffManifest,
    seq: &ovp_format::Sequence,
    clip: &ovp_format::Clip,
) -> OvpResult<String> {
    digest_serialize(&(
        m,
        seq.fps,
        seq.width,
        seq.height,
        clip,
        seq.tracks.get(&clip.track_id),
    ))
}

fn publish_return(staged: tempfile::NamedTempFile, dst: &Path) -> OvpResult<()> {
    staged.as_file().sync_all().map_err(io)?;
    match staged.persist_noclobber(dst) {
        Ok(_) => Ok(()),
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
            if !dst.is_symlink()
                && dst.is_file()
                && sha256_file(e.file.path())? == sha256_file(dst)?
            {
                Ok(())
            } else {
                Err(OvpError::new(
                    ErrorCode::RevisionConflict,
                    "The staged handoff file changed on disk. Restore it before retrying.",
                ))
            }
        }
        Err(e) => Err(io(e.error)),
    }
}

pub fn validate_handoff(m: &HandoffManifest) -> OvpResult<()> {
    if !is_valid_id(&m.project_id)
        || !is_valid_id(&m.branch_id)
        || !is_valid_id(&m.request_id)
        || !is_valid_id(&m.sequence_id)
        || !is_valid_id(&m.clip_id)
    {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "invalid identifier in handoff manifest",
        ));
    }
    if !is_valid_hash(&m.input_hash) || !is_valid_hash(&m.payload_hash) {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "invalid sha256 hash in handoff manifest",
        ));
    }
    if m.base_revision < 0 {
        return Err(OvpError::new(
            ErrorCode::NumberRange,
            "negative baseRevision",
        ));
    }
    Rational::from_wire_nonneg(m.source_in)?;
    match &m.payload {
        HandoffPayload::Picture {
            frame,
            width,
            height,
            space,
        } => {
            if *frame < 0 || *width < 1 || *height < 1 || space.is_empty() {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    "invalid picture handoff payload",
                ));
            }
        }
        HandoffPayload::Audio {
            first_sample,
            length_samples,
            sample_rate,
            layout,
            pre_roll_samples,
            post_roll_samples,
        } => {
            if *first_sample < 0
                || *length_samples < 1
                || *sample_rate != AUDIO_RATE
                || layout.is_empty()
                || *pre_roll_samples < 0
                || *post_roll_samples < 0
            {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    "invalid audio handoff payload",
                ));
            }
        }
    }
    Ok(())
}

/// Export an exact 48 kHz WAV stem + strict `handoff.json` for **Audacity Studio** round-trip mastering/cleanup.
pub fn export_audacity_stem_handoff(
    project: &Project,
    project_dir: &Path,
    _renderer: &mut SceneRenderer,
    branch_id: &str,
    sequence_id: &str,
    clip_id: &str,
    request_id: &str,
    pre_roll_samples: i64,
    post_roll_samples: i64,
) -> OvpResult<HandoffExportResult> {
    let seq = project
        .sequences
        .get(sequence_id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
    let clip = seq
        .clips
        .get(clip_id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?;
    let tr = &seq.tracks[&clip.track_id];

    let (first_sample, length_samples) = if tr.kind == TrackKind::Audio {
        (clip.start, clip.length)
    } else {
        let fps = Rational::from_wire_positive(seq.fps)?;
        let s0 = frame_sample(clip.start, fps)?;
        let s1 = frame_sample(clip.start + clip.length, fps)?;
        (s0, (s1 - s0).max(1))
    };

    let input_hash = match &clip.source {
        ClipSource::Asset { asset_id, .. } => project.assets[asset_id].sha256.clone(),
        _ => digest_serialize(clip)?,
    };

    let pre = pre_roll_samples.max(0).min(first_sample);
    let post = post_roll_samples.max(0);
    let mix_start = first_sample - pre;
    let mix_end = first_sample
        .checked_add(length_samples)
        .and_then(|s| s.checked_add(post))
        .ok_or_else(unsafe_handoff)?;

    let handoff_dir = new_handoff(project_dir, request_id)?;
    let wav_path = handoff_dir.join("audacity_stem_48k.wav");

    ovp_media::bounce_sequence(
        project,
        sequence_id,
        mix_start,
        mix_end,
        project_dir,
        &wav_path,
    )?;
    let payload_hash = sha256_file(&wav_path)?;

    let manifest = HandoffManifest {
        project_id: project.project_id.clone(),
        branch_id: branch_id.to_string(),
        request_id: request_id.to_string(),
        base_revision: project.revision,
        sequence_id: sequence_id.to_string(),
        clip_id: clip_id.to_string(),
        input_hash,
        source_in: clip.source_in,
        payload_hash,
        payload: HandoffPayload::Audio {
            first_sample,
            length_samples,
            sample_rate: AUDIO_RATE,
            layout: "stereo".into(),
            pre_roll_samples: pre,
            post_roll_samples: post,
        },
    };
    validate_handoff(&manifest)?;

    fs::write(
        handoff_dir.join("context.sha256"),
        context_digest(&manifest, seq, clip)?,
    )
    .map_err(io)?;
    let manifest_path = handoff_dir.join("handoff.json");
    let pretty = serde_json::to_string_pretty(&manifest)
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
    fs::write(&manifest_path, pretty + "\n")
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;

    Ok(HandoffExportResult {
        manifest,
        manifest_path: manifest_path.display().to_string(),
        payload_path: wav_path.display().to_string(),
        target_app: "Audacity Studio".into(),
    })
}

/// Export a lossless linear-composited plate PNG + strict `handoff.json` for **NeuralChroma** VFX/relighting.
pub fn export_neuralchroma_plate_handoff(
    project: &Project,
    project_dir: &Path,
    renderer: &mut SceneRenderer,
    branch_id: &str,
    sequence_id: &str,
    clip_id: &str,
    frame: i64,
    request_id: &str,
) -> OvpResult<HandoffExportResult> {
    let seq = project
        .sequences
        .get(sequence_id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
    let clip = seq
        .clips
        .get(clip_id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?;

    let input_hash = match &clip.source {
        ClipSource::Asset { asset_id, .. } => project.assets[asset_id].sha256.clone(),
        _ => digest_serialize(clip)?,
    };

    let handoff_dir = new_handoff(project_dir, request_id)?;
    let plate_path = handoff_dir.join(format!("neuralchroma_plate_f{frame:06}.png"));
    renderer.write_frame_png(project, sequence_id, frame, project_dir, &plate_path)?;
    let payload_hash = sha256_file(&plate_path)?;

    let manifest = HandoffManifest {
        project_id: project.project_id.clone(),
        branch_id: branch_id.to_string(),
        request_id: request_id.to_string(),
        base_revision: project.revision,
        sequence_id: sequence_id.to_string(),
        clip_id: clip_id.to_string(),
        input_hash,
        source_in: clip.source_in,
        payload_hash,
        payload: HandoffPayload::Picture {
            frame: frame.max(0),
            width: seq.width,
            height: seq.height,
            space: "linear-rec709".into(),
        },
    };
    validate_handoff(&manifest)?;

    fs::write(
        handoff_dir.join("context.sha256"),
        context_digest(&manifest, seq, clip)?,
    )
    .map_err(io)?;
    let manifest_path = handoff_dir.join("handoff.json");
    let pretty = serde_json::to_string_pretty(&manifest)
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
    fs::write(&manifest_path, pretty + "\n")
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;

    Ok(HandoffExportResult {
        manifest,
        manifest_path: manifest_path.display().to_string(),
        payload_path: plate_path.display().to_string(),
        target_app: "NeuralChroma".into(),
    })
}

/// Import a returned Audacity Studio stem or NeuralChroma plate with provenance tracking,
/// timing pre-roll/post-roll compensation (for audio), SHA-256 verification, and a ready-to-stage V4 Transaction!
pub fn build_handoff_return_transaction(
    project: &Project,
    project_dir: &Path,
    manifest_path: &Path,
    returned_media_path: &Path,
) -> OvpResult<HandoffImportPlan> {
    let raw = String::from_utf8(ovp_format::read_document(manifest_path, 65536).map_err(io)?)
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
    let manifest: HandoffManifest = serde_json::from_str(&raw)
        .map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, format!("handoff json: {e}")))?;
    validate_handoff(&manifest)?;

    if manifest.project_id != project.project_id
        || manifest.branch_id != "main"
        || manifest.base_revision > project.revision
        || matches!(manifest.request_id.as_str(), "." | "..")
    {
        return Err(unsafe_handoff());
    }
    let original = |filename: &str| {
        ovp_format::media_path::resolve(
            project_dir,
            &format!("handoffs/{}/{}", manifest.request_id, filename),
            None,
        )
    };
    let trusted = ovp_format::read_document(&original("handoff.json")?, 65536).map_err(io)?;
    if serde_json::from_slice::<HandoffManifest>(&trusted).map_err(|_| unsafe_handoff())?
        != manifest
    {
        return Err(unsafe_handoff());
    }
    let seq = project
        .sequences
        .get(&manifest.sequence_id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, &manifest.sequence_id))?;
    let clip = seq
        .clips
        .get(&manifest.clip_id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, &manifest.clip_id))?;

    let hash = match &clip.source {
        ClipSource::Asset { asset_id, .. } => project
            .assets
            .get(asset_id)
            .ok_or_else(unsafe_handoff)?
            .sha256
            .clone(),
        _ => digest_serialize(clip)?,
    };
    if manifest.input_hash != hash || manifest.source_in != clip.source_in {
        return Err(unsafe_handoff());
    }
    let payload = match manifest.payload {
        HandoffPayload::Audio {
            first_sample,
            length_samples,
            pre_roll_samples,
            post_roll_samples,
            ..
        } => {
            let (start, len) = if seq.tracks[&clip.track_id].kind == TrackKind::Audio {
                (clip.start, clip.length)
            } else {
                let fps = Rational::from_wire_positive(seq.fps)?;
                let s = frame_sample(clip.start, fps)?;
                (
                    s,
                    (frame_sample(
                        clip.start
                            .checked_add(clip.length)
                            .ok_or_else(unsafe_handoff)?,
                        fps,
                    )? - s)
                        .max(1),
                )
            };
            if (first_sample, length_samples) != (start, len)
                || pre_roll_samples > start
                || post_roll_samples.checked_add(len).is_none()
            {
                return Err(unsafe_handoff());
            }
            original("audacity_stem_48k.wav")?
        }
        HandoffPayload::Picture {
            frame,
            width,
            height,
            ..
        } => {
            if (width, height) != (seq.width, seq.height) {
                return Err(unsafe_handoff());
            }
            original(&format!("neuralchroma_plate_f{frame:06}.png"))?
        }
    };
    let returned = project_dir
        .join(returned_media_path)
        .canonicalize()
        .map_err(io)?;
    let context = payload
        .parent()
        .ok_or_else(unsafe_handoff)?
        .join("context.sha256");
    if context.try_exists().map_err(io)? {
        let stamp = ovp_format::read_document(&original("context.sha256")?, 64).map_err(io)?;
        if stamp != context_digest(&manifest, seq, clip)?.as_bytes() {
            return Err(unsafe_handoff());
        }
    } else if project.revision != manifest.base_revision
        || sha256_file(&payload)? != manifest.payload_hash
    {
        // A legacy export has no record of the target's speed, effects or placement.
        return Err(unsafe_handoff());
    }
    // An explicitly selected working file can be edited in place. A separate
    // return still requires an intact outgoing reference.
    if returned != payload && sha256_file(&payload)? != manifest.payload_hash {
        return Err(unsafe_handoff());
    }
    let parent_asset_ids: Vec<String> = match &clip.source {
        ClipSource::Asset { asset_id, .. } => vec![asset_id.clone()],
        _ => Vec::new(),
    };
    let recipe_hash = digest_serialize(&manifest)?;

    let media_dir = local_directory(project_dir, &["media", "handoffs"])?;
    let staging = tempfile::NamedTempFile::new_in(&media_dir).map_err(io)?;

    // Identify the actual staged bytes after trimming/padding. A second edit
    // must never overwrite a file referenced by a pending proposal.
    let (trimmed_samples, target_stream_hint, ext) = match &manifest.payload {
        HandoffPayload::Audio {
            length_samples,
            pre_roll_samples,
            ..
        } => {
            ovp_media::trim_audio_to_wav(
                &returned,
                *pre_roll_samples,
                *length_samples,
                staging.path(),
            )?;
            (Some(*length_samples), "sound", "wav".to_owned())
        }
        HandoffPayload::Picture { .. } => {
            let ext = returned_media_path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("png")
                .to_ascii_lowercase();
            fs::copy(&returned, staging.path()).map_err(io)?;
            (None, "picture", ext)
        }
    };
    let media_hash = sha256_file(staging.path())?;
    let take = digest_serialize(&(&recipe_hash, &media_hash, &ext))?;
    let new_asset_id = format!("ret_{take}");
    let label = format!("{} take {}", manifest.request_id, &take[..8]);
    let fname = format!("{new_asset_id}.{ext}");
    let final_file = media_dir.join(&fname);
    let rel_uri = format!("media/handoffs/{fname}");
    publish_return(staging, &final_file)?;

    let mut probed_asset = match &manifest.payload {
        HandoffPayload::Picture { width, height, .. }
            if matches!(
                final_file
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .as_deref(),
                Some("png" | "jpg" | "jpeg" | "webp" | "tif" | "tiff" | "exr")
            ) =>
        {
            let sha = sha256_file(&final_file)?;
            let mut streams = std::collections::BTreeMap::new();
            streams.insert(
                "picture".to_string(),
                ovp_format::Stream::Still {
                    width: *width,
                    height: *height,
                    color: "srgb/rgb/full".into(),
                },
            );
            ovp_format::Asset {
                name: label.clone(),
                uri: rel_uri.clone(),
                sha256: sha,
                streams,
                provenance: Provenance {
                    origin: ProvenanceOrigin::Derived,
                    parents: vec![],
                    recipe_hash: None,
                    provider: None,
                    model: None,
                    take: None,
                },
                extensions: None,
                reel: None,
                source_timecode: None,
                fingerprint: None,
                essence_hash: None,
            }
        }
        _ => probe_media_asset(&final_file, &rel_uri, Some(&label))?.asset,
    };

    if probed_asset.sha256 != media_hash {
        return Err(unsafe_handoff());
    }
    probed_asset.provenance = Provenance {
        origin: ProvenanceOrigin::Derived,
        parents: parent_asset_ids,
        recipe_hash: Some(recipe_hash),
        provider: Some(match manifest.payload {
            HandoffPayload::Audio { .. } => "audacity-studio".into(),
            HandoffPayload::Picture { .. } => "neuralchroma".into(),
        }),
        model: None,
        take: Some(manifest.request_id.clone()),
    };

    let stream_id = if probed_asset.streams.contains_key(target_stream_hint) {
        target_stream_hint.to_string()
    } else {
        probed_asset.streams.keys().next().cloned().ok_or_else(|| {
            OvpError::new(
                ErrorCode::StreamType,
                "returned handoff asset has no streams",
            )
        })?
    };

    let tx = Transaction {
        api_version: SCHEMA_VERSION.into(),
        project_id: project.project_id.clone(),
        branch_id: "main".into(),
        base_revision: project.revision,
        transaction_id: format!("handoff_ret_{take}"),
        description: format!(
            "Import verified {} handoff return ({}) onto {}",
            probed_asset
                .provenance
                .provider
                .as_deref()
                .unwrap_or("suite"),
            label,
            manifest.clip_id
        ),
        operations: vec![
            Operation::AssetAdd {
                asset_id: new_asset_id.clone(),
                asset: probed_asset,
            },
            Operation::ClipReplace {
                sequence_id: manifest.sequence_id.clone(),
                clip_id: manifest.clip_id.clone(),
                source: ClipSource::Asset {
                    asset_id: new_asset_id.clone(),
                    stream_id,
                },
                source_in: WireRational::from_reduced(0, 1),
            },
        ],
    };

    Ok(HandoffImportPlan {
        new_asset_id,
        trimmed_samples,
        transaction: tx,
    })
}
