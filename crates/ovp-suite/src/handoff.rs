//! P4 SUITE-001: Audacity Studio & NeuralChroma `handoff.schema.json` round-trip bridge.

use ovp_format::{
    digest_serialize, is_valid_hash, is_valid_id, Clip, ClipSource, EditMode, ErrorCode, Operation,
    OvpError, OvpResult, Project, Provenance, ProvenanceOrigin, Sequence, Stream, Track, TrackKind,
    TrackMix, Transaction, SCHEMA_VERSION,
};
use ovp_media::{probe_media_asset, sha256_file, VideoDecoder};
use ovp_plan::SceneRenderer;
use ovp_time::{Rational, WireRational, AUDIO_RATE};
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

fn new_handoff(root: &Path, branch_id: &str, id: &str) -> OvpResult<PathBuf> {
    if branch_id != "main" {
        return Err(OvpError::new(
            ErrorCode::UnsupportedFeature,
            "Switch to main before sending a Suite handoff.",
        ));
    }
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

/// A video selection is unambiguous only when it has one linked audio clip.
fn stem_target<'a>(seq: &'a Sequence, selected: &'a str) -> OvpResult<(&'a str, &'a Clip)> {
    let select_audio = || {
        OvpError::new(
            ErrorCode::InvalidInput,
            "Select an audio clip or a shot with one linked audio clip.",
        )
    };
    let clip = seq
        .clips
        .get(selected)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, selected))?;
    let audio = |c: &Clip| {
        seq.tracks
            .get(&c.track_id)
            .is_some_and(|t| t.kind == TrackKind::Audio)
    };
    let (id, clip) = if audio(clip) {
        (selected, clip)
    } else {
        let group = clip.link_group.as_ref().ok_or_else(select_audio)?;
        let mut linked = seq
            .clips
            .iter()
            .filter(|(_, c)| audio(c) && c.link_group.as_ref() == Some(group));
        let (id, c) = linked.next().ok_or_else(select_audio)?;
        if linked.next().is_some() {
            return Err(select_audio());
        }
        (id.as_str(), c)
    };
    if clip.speed.n != clip.speed.d {
        return Err(OvpError::new(
            ErrorCode::UnsupportedFeature,
            "This clip is retimed. Choose a normal-speed audio clip for an Audacity handoff.",
        ));
    }
    Ok((id, clip))
}

/// Render only the source span and its real handles. The returned media will
/// inherit all of the original clip's processing when the edit is accepted.
fn dry_stem(
    project: &Project,
    sequence_id: &str,
    clip: &Clip,
    pre: i64,
    post: i64,
) -> OvpResult<(Project, i64, i64)> {
    let ClipSource::Asset {
        asset_id,
        stream_id,
    } = &clip.source
    else {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "Select a recorded audio clip for the handoff.",
        ));
    };
    let Some(Stream::Audio {
        duration,
        start_offset,
        ..
    }) = project
        .assets
        .get(asset_id)
        .and_then(|a| a.streams.get(stream_id))
    else {
        return Err(unsafe_handoff());
    };
    let rate = Rational::from_i64(AUDIO_RATE);
    let origin = Rational::from_wire_nonneg(clip.source_in)?;
    let offset = start_offset
        .map(Rational::from_wire_nonneg)
        .transpose()?
        .unwrap_or(Rational::ZERO);
    let start = origin.checked_sub(offset)?;
    let available_before = start.checked_mul(rate)?.floor_i64()?;
    let available_after = Rational::from_wire_nonneg(*duration)?
        .checked_sub(start)?
        .checked_mul(rate)?
        .floor_i64()?
        .saturating_sub(clip.length);
    // Handles come from the source, even for a clip at timeline zero.
    let pre = pre.min(available_before).max(0);
    let post = post.min(available_after).max(0);
    let mut source = clip.clone();
    source.start = 0;
    source.length = clip
        .length
        .checked_add(pre)
        .and_then(|n| n.checked_add(post))
        .ok_or_else(unsafe_handoff)?;
    source.source_in = origin
        .checked_sub(Rational::from_i64(pre).checked_div(rate)?)?
        .to_wire_nonneg()?;
    source.enabled = true;
    source.effects.clear();
    source.effect_order.clear();
    source.fades = None;
    source.link_group = None;
    source.extensions = None;

    let mut dry = project.clone();
    let lane = source.track_id.clone();
    let seq = dry
        .sequences
        .get_mut(sequence_id)
        .ok_or_else(unsafe_handoff)?;
    seq.clips.clear();
    seq.clips.insert("source".into(), source);
    seq.track_order = vec![lane.clone()];
    seq.tracks.retain(|id, _| id == &lane);
    let track = seq.tracks.get_mut(&lane).ok_or_else(unsafe_handoff)?;
    track.enabled = true;
    track.mix = Some(TrackMix {
        gain_db: 0.,
        pan: 0.,
    });
    track.extensions = None;
    seq.transitions.clear();
    seq.extensions = None;
    Ok((dry, pre, post))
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
    let (clip_id, clip) = stem_target(seq, clip_id)?;
    let (dry, pre, post) = dry_stem(
        project,
        sequence_id,
        clip,
        pre_roll_samples,
        post_roll_samples,
    )?;
    let first_sample = clip.start;
    let length_samples = clip.length;
    let ClipSource::Asset { asset_id, .. } = &clip.source else {
        return Err(unsafe_handoff());
    };
    let input_hash = project.assets[asset_id].sha256.clone();
    let mix_end = length_samples
        .checked_add(pre)
        .and_then(|n| n.checked_add(post))
        .ok_or_else(unsafe_handoff)?;

    let handoff_dir = new_handoff(project_dir, branch_id, request_id)?;
    let wav_path = handoff_dir.join("audacity_stem_48k.wav");

    ovp_media::bounce_sequence(&dry, sequence_id, 0, mix_end, project_dir, &wav_path)?;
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

/// Export a full-size sRGB PNG of the composited frame without editable captions.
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

    if !seq
        .tracks
        .get(&clip.track_id)
        .is_some_and(|t| t.kind == TrackKind::Video && t.enabled)
        || !clip.enabled
        || frame < clip.start
        || frame >= clip.start.saturating_add(clip.length)
    {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "Choose a frame inside the selected video clip.",
        ));
    }
    let input_hash = match &clip.source {
        ClipSource::Asset { asset_id, .. } => project.assets[asset_id].sha256.clone(),
        _ => digest_serialize(clip)?,
    };

    let handoff_dir = new_handoff(project_dir, branch_id, request_id)?;
    let plate_path = handoff_dir.join(format!("neuralchroma_plate_f{frame:06}.png"));
    // Captions remain editable above the returned plate. Baking them into
    // this frame as well would draw their antialiased edges twice.
    let mut picture = project.clone();
    for track in picture
        .sequences
        .get_mut(sequence_id)
        .unwrap()
        .tracks
        .values_mut()
    {
        if track.kind == TrackKind::Caption {
            track.enabled = false;
        }
    }
    let (rgba, _) = renderer.render_frame_rgba(
        &picture,
        sequence_id,
        frame,
        project_dir,
        true,
        Some(ovp_metal::TransferMode::Srgb),
    )?;
    ovp_plan::write_srgb_png(&plate_path, seq.width as u32, seq.height as u32, &rgba)?;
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
            frame,
            width: seq.width,
            height: seq.height,
            space: "srgb/rgb/full".into(),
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
/// trim audio handles, verify the staged bytes and prepare a transaction for review.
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
            let (target, _) = stem_target(seq, &manifest.clip_id)?;
            if target != manifest.clip_id {
                return Err(unsafe_handoff());
            }
            let (start, len) = (clip.start, clip.length);
            // Old manifests used timeline handles. New exports can also
            // include source audio before the first edit of the sequence.
            let source_start = Rational::from_wire_nonneg(clip.source_in)?
                .checked_mul(Rational::from_i64(AUDIO_RATE))?
                .floor_i64()?;
            if (first_sample, length_samples) != (start, len)
                || pre_roll_samples > start.max(source_start)
                || pre_roll_samples
                    .checked_add(len)
                    .and_then(|v| v.checked_add(post_roll_samples))
                    .is_none()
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
            if (width, height) != (seq.width, seq.height)
                || frame < clip.start
                || frame >= clip.start.saturating_add(clip.length)
                || !seq
                    .tracks
                    .get(&clip.track_id)
                    .is_some_and(|t| t.kind == TrackKind::Video)
            {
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
    let ext = match manifest.payload {
        HandoffPayload::Audio { .. } => "wav".to_owned(),
        HandoffPayload::Picture { .. } => returned_media_path
            .extension()
            .and_then(|s| s.to_str())
            .filter(|s| s.bytes().all(|b| b.is_ascii_alphanumeric()) && !s.is_empty())
            .unwrap_or("png")
            .to_ascii_lowercase(),
    };
    let staging = tempfile::Builder::new()
        .suffix(&format!(".{ext}"))
        .tempfile_in(&media_dir)
        .map_err(io)?;

    // Identify the actual staged bytes after trimming/padding. A second edit
    // must never overwrite a file referenced by a pending proposal.
    let trimmed_samples = match manifest.payload {
        HandoffPayload::Audio {
            length_samples,
            pre_roll_samples,
            ..
        } => {
            ovp_media::trim_audio_to_wav(
                &returned,
                pre_roll_samples,
                length_samples,
                staging.path(),
            )?;
            Some(length_samples)
        }
        HandoffPayload::Picture { .. } => {
            fs::copy(&returned, staging.path()).map_err(io)?;
            None
        }
    };
    let media_hash = sha256_file(staging.path())?;
    let take = digest_serialize(&(&recipe_hash, &media_hash, &ext))?;
    let new_asset_id = format!("ret_{take}");
    let label = format!("{} take {}", manifest.request_id, &take[..8]);
    let fname = format!("{new_asset_id}.{ext}");
    let final_file = media_dir.join(&fname);
    let rel_uri = format!("media/handoffs/{fname}");
    // Inspect the staged bytes, never invent the expected dimensions from
    // the manifest or trust the selected filename as proof of an image.
    let probed = probe_media_asset(staging.path(), &rel_uri, Some(&label))?;
    let mut probed_asset = probed.asset;
    if probed_asset.sha256 != media_hash {
        return Err(unsafe_handoff());
    }
    let stream_id = match manifest.payload {
        HandoffPayload::Picture { width, height, .. } => {
            let (id, (index, w, h)) = probed_asset
                .streams
                .iter()
                .find_map(|(id, stream)| match stream {
                    Stream::Still { width, height, .. } => Some((id, (0, *width, *height))),
                    Stream::Video {
                        index,
                        width,
                        height,
                        ..
                    } => Some((id, (*index, *width, *height))),
                    _ => None,
                })
                .ok_or_else(|| {
                    OvpError::new(ErrorCode::StreamType, "The return must contain a picture.")
                })?;
            if (w, h) != (width, height) {
                return Err(OvpError::new(ErrorCode::InvalidInput, format!(
                    "Returned plate is {w}×{h}. Export it at the original {width}×{height} resolution.")));
            }
            let mut decoder = VideoDecoder::open(staging.path(), index as i32, false)?;
            decoder.decode_rgba_at_seconds(Rational::ZERO)?;
            id.clone()
        }
        HandoffPayload::Audio { .. } => probed_asset
            .streams
            .iter()
            .find(|(_, stream)| matches!(stream, Stream::Audio { .. }))
            .map(|(id, _)| id.clone())
            .ok_or_else(unsafe_handoff)?,
    };
    // A movie may contain just one frame at a faster rate than the
    // timeline. Fit that sample exactly without extending its source bounds.
    let (source_in, speed) = match &probed_asset.streams[&stream_id] {
        Stream::Video {
            start_offset,
            duration,
            ..
        } => (
            start_offset.unwrap_or(WireRational::from_reduced(0, 1)),
            Rational::from_wire_positive(*duration)?
                .checked_mul(Rational::from_wire_positive(seq.fps)?)?
                .min(Rational::ONE)
                .to_wire_nonneg()?,
        ),
        _ => (
            WireRational::from_reduced(0, 1),
            WireRational::from_reduced(1, 1),
        ),
    };
    for (hash, index) in probed.vfr_indices.values() {
        crate::media_import::publish_index(project_dir, hash, index)?;
    }
    publish_return(staging, &final_file)?;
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

    let source = ClipSource::Asset {
        asset_id: new_asset_id.clone(),
        stream_id,
    };
    let mut operations = vec![Operation::AssetAdd {
        asset_id: new_asset_id.clone(),
        asset: probed_asset,
    }];
    match manifest.payload {
        HandoffPayload::Audio { .. } => operations.push(Operation::ClipReplace {
            sequence_id: manifest.sequence_id.clone(),
            clip_id: manifest.clip_id.clone(),
            source,
            source_in,
        }),
        HandoffPayload::Picture { frame, .. } => {
            // A plate describes a single output frame. Keep the moving clip,
            // its links and its effects untouched, even for movie returns.
            let track_id = format!("retouch_{take}");
            operations.push(Operation::TrackAdd {
                sequence_id: manifest.sequence_id.clone(),
                track_id: track_id.clone(),
                index: seq.track_order.len() as i64,
                track: Track {
                    name: format!("Retouch • frame {frame}"),
                    kind: TrackKind::Video,
                    enabled: true,
                    locked: false,
                    mix: None,
                    extensions: None,
                },
            });
            operations.push(Operation::ClipInsert {
                sequence_id: manifest.sequence_id.clone(),
                clip_id: format!("plate_{take}"),
                mode: EditMode::Place,
                clip: Clip {
                    name: label.clone(),
                    track_id,
                    source,
                    start: frame,
                    length: 1,
                    source_in,
                    speed,
                    enabled: true,
                    effects: Default::default(),
                    effect_order: vec![],
                    link_group: None,
                    extensions: None,
                    fades: None,
                },
            });
        }
    }
    let tx = Transaction {
        api_version: SCHEMA_VERSION.into(),
        project_id: project.project_id.clone(),
        branch_id: "main".into(),
        base_revision: project.revision,
        transaction_id: format!("handoff_ret_{take}"),
        description: match manifest.payload {
            HandoffPayload::Audio { .. } => format!(
                "Replace audio on {} with the verified Audacity return {label}",
                manifest.clip_id
            ),
            HandoffPayload::Picture { frame, .. } => {
                format!("Overlay the verified NeuralChroma return {label} on frame {frame}")
            }
        },
        operations,
    };

    Ok(HandoffImportPlan {
        new_asset_id,
        trimmed_samples,
        transaction: tx,
    })
}
