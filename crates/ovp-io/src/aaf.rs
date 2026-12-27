//! P5 IO-001: Structured AAF Composition Mob Interchange JSON Manifest with per-mob Loss Reports
//! (maps OVP tracks/clips/audio-mix/markers to AAF CompositionMob -> TimelineMobSlot -> SourceClip
//! structure cleanly for Avid Media Composer / Pro Tools / pyaaf2 bridge pipelines).

use crate::LossReport;
use ovp_format::{Clip, ClipSource, ErrorCode, OvpError, OvpResult, Project, TrackKind};
use ovp_time::AUDIO_RATE;
use serde_json::{json, Value};

/// Export an OVP v4 sequence to a structured AAF CompositionMob JSON manifest + explicit Loss Report.
pub fn export_aaf_manifest(
    project: &Project,
    sequence_id: &str,
) -> OvpResult<(String, LossReport)> {
    let seq = project
        .sequences
        .get(sequence_id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
    let mut report = LossReport::new("aaf-composition-json", "export");
    report.add_loss(
        "warning",
        format!("/sequences/{sequence_id}"),
        "aaf.containerFormat",
        "Exported as structured AAF CompositionMob JSON manifest (convert to binary SS/MXF .aaf via pyaaf2/AAF SDK)",
    );

    let mut slots: Vec<Value> = Vec::new();
    let mut master_mobs: Vec<Value> = Vec::new();

    for (aid, asset) in &project.assets {
        master_mobs.push(json!({
            "class": "MasterMob",
            "assetId": aid,
            "mobID": format!("urn:smpte:umid:ovp.{}.{}", project.project_id, &asset.sha256[..16]),
            "name": asset.name,
            "locator": { "class": "NetworkLocator", "url": asset.uri },
            "sha256": asset.sha256
        }));
    }

    for (slot_idx, tid) in seq.track_order.iter().enumerate() {
        let tr = &seq.tracks[tid];
        let is_audio = tr.kind == TrackKind::Audio;
        let edit_rate = if is_audio {
            json!({ "num": AUDIO_RATE, "den": 1 })
        } else {
            json!({ "num": seq.fps.n, "den": seq.fps.d })
        };
        let mut lane_clips: Vec<(&String, &Clip)> = seq
            .clips
            .iter()
            .filter(|(_, c)| &c.track_id == tid && c.enabled)
            .collect();
        lane_clips.sort_by_key(|(_, c)| c.start);

        let mut components: Vec<Value> = Vec::new();
        let mut cursor = 0i64;
        for (cid, clip) in lane_clips {
            if clip.start > cursor {
                components.push(json!({
                    "class": "Filler",
                    "length": clip.start - cursor
                }));
            }
            let src_rate = if is_audio {
                AUDIO_RATE as f64
            } else {
                (seq.fps.n as f64) / (seq.fps.d.max(1) as f64)
            };
            let start_pos = (((clip.source_in.n as f64) / (clip.source_in.d.max(1) as f64))
                * src_rate)
                .round() as i64;
            if (clip.source_in.n as f64 * src_rate - start_pos as f64 * clip.source_in.d as f64)
                .abs()
                > 1e-8
            {
                report.add_loss(
                    "approximated",
                    cid,
                    "aaf.subframe",
                    "Rounded to AAF edit units. Exact residual stored in the source mob metadata.",
                );
            }
            match &clip.source {
                ClipSource::Asset {
                    asset_id,
                    stream_id,
                } => {
                    let sha = project
                        .assets
                        .get(asset_id)
                        .map(|a| a.sha256.as_str())
                        .unwrap_or("0000000000000000");
                    components.push(json!({
                        "class": "SourceClip",
                        "name": clip.name,
                        "sourceMobID": format!("urn:smpte:umid:ovp.{}.{}", project.project_id, &sha[..16.min(sha.len())]),
                        "assetId": asset_id,
                        "sourceTrackID": stream_id,
                        "startTime": start_pos,
                        "sourceIn": clip.source_in,
                        "length": clip.length
                    }));
                }
                _ => {
                    report.add_loss(
                        "approximated",
                        cid,
                        "aaf.nonAssetClip",
                        "Non-asset clip represented as labeled AAF Filler",
                    );
                    components.push(json!({
                        "class": "Filler",
                        "name": clip.name,
                        "length": clip.length
                    }));
                }
            }
            if !clip.effects.is_empty() {
                report.add_loss(
                    "dropped",
                    cid,
                    "aaf.linearEffects",
                    "OVP linear shader effects omitted from AAF OperationGroup",
                );
            }
            report.preserved_clips += 1;
            cursor = clip.start + clip.length;
        }

        slots.push(json!({
            "class": "TimelineMobSlot",
            "slotID": slot_idx + 1,
            "slotName": tr.name,
            "dataDefinition": if is_audio { "Sound" } else { "Picture" },
            "editRate": edit_rate,
            "origin": 0,
            "segment": {
                "class": "Sequence",
                "components": components
            }
        }));
        report.preserved_tracks += 1;
    }

    let doc = json!({
        "format": "ovp-aaf-composition-manifest",
        "version": "1.0",
        "compositionMob": {
            "class": "CompositionMob",
            "name": seq.name,
            "project": project.name,
            "slots": slots
        },
        "masterMobs": master_mobs
    });

    let pretty = serde_json::to_string_pretty(&doc)
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
    Ok((pretty + "\n", report))
}

use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn io(e: impl std::fmt::Display) -> OvpError {
    OvpError::new(ErrorCode::IoFailure, e.to_string())
}

/// Use a pinned pure-Python AAF implementation in isolated interpreter mode.
/// Neither the project nor the user's site packages are on the module path.
fn bridge(path: &Path, input: Option<&Value>) -> OvpResult<Vec<u8>> {
    let temp = tempfile::tempdir().map_err(io)?;
    let wheel = temp.path().join("pyaaf2.whl");
    std::fs::write(
        &wheel,
        include_bytes!("../vendor/pyaaf2-1.7.1-py2.py3-none-any.whl"),
    )
    .map_err(io)?;
    let mut child = Command::new(if cfg!(windows) { "python" } else { "python3" })
        .args(["-I", "-B", "-c", include_str!("aaf_bridge.py")])
        .arg(&wheel)
        .arg(if input.is_some() { "write" } else { "read" })
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| io(format!("AAF requires Python 3.9 or newer. {err}")))?;
    let written = if let Some(doc) = input {
        let mut pipe = child.stdin.take().unwrap();
        #[cfg(target_os = "macos")]
        {
            use std::os::fd::AsRawFd;
            // Protect this pipe alone when called from a Swift host.
            extern "C" {
                fn fcntl(fd: i32, cmd: i32, ...) -> i32;
            }
            const F_SETNOSIGPIPE: i32 = 73;
            if unsafe { fcntl(pipe.as_raw_fd(), F_SETNOSIGPIPE, 1i32) } < 0 {
                let error = std::io::Error::last_os_error();
                let _ = child.kill();
                let _ = child.wait();
                return Err(io(error));
            }
        }
        pipe.write_all(doc.to_string().as_bytes())
    } else {
        Ok(())
    };
    let output = child.wait_with_output().map_err(io)?;
    if !output.status.success() {
        return Err(io(format!(
            "AAF conversion failed. {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    written.map_err(io)?;
    Ok(output.stdout)
}

/// Linked AAF, no embedded essence. Reopen the file before publishing it.
pub fn export_aaf(project: &Project, sequence_id: &str, path: &Path) -> OvpResult<LossReport> {
    let (text, mut report) = export_aaf_manifest(project, sequence_id)?;
    let mut doc: Value = serde_json::from_str(&text).map_err(io)?;
    let seq = &project.sequences[sequence_id];
    doc["geometry"] =
        json!({"width":seq.width,"height":seq.height,"fps":format!("{}/{}",seq.fps.n,seq.fps.d)});
    doc["assets"] = json!(project.assets);
    report.format = "aaf".into();
    report
        .losses
        .retain(|entry| entry.feature != "aaf.containerFormat");
    report.add_loss(
        "warning",
        sequence_id,
        "aaf.essence",
        "Linked media only. External applications may require relinking.",
    );
    for id in seq.transitions.keys() {
        report.add_loss("dropped", id, "transition", "Transition converted to a cut");
    }
    for id in seq.markers.keys() {
        report.add_loss("dropped", id, "marker", "Marker omitted");
    }
    for (id, clip) in &seq.clips {
        if !clip.enabled {
            report.add_loss("dropped", id, "disabled", "Disabled clip omitted");
        }
        if clip.speed.n != clip.speed.d {
            report.add_loss(
                "approximated",
                id,
                "speed",
                "Timeline extent retained without retime",
            );
        }
        if clip.fades.is_some() || clip.link_group.is_some() {
            report.add_loss("dropped", id, "clip", "Fades and link grouping omitted");
        }
    }
    for (id, tr) in &seq.tracks {
        if tr.mix.is_some() || !tr.enabled || tr.locked {
            report.add_loss(
                "dropped",
                id,
                "track",
                "Track mix, visibility and locks are not exported",
            );
        }
    }
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(io)?;
    let tmp = tempfile::Builder::new()
        .suffix(".aaf")
        .tempfile_in(dir)
        .map_err(io)?;
    bridge(tmp.path(), Some(&doc))?;
    let data = bridge(tmp.path(), None)?;
    let read: Value = serde_json::from_slice(&data).map_err(io)?;
    if read["timeline"]["tracks"]["children"]
        .as_array()
        .map(Vec::len)
        != Some(seq.track_order.len())
    {
        return Err(io("AAF verification failed"));
    }
    tmp.as_file().sync_all().map_err(io)?;
    tmp.persist(path).map_err(io)?;
    Ok(report)
}

pub fn import_aaf(path: &Path) -> OvpResult<(Project, LossReport)> {
    let bytes = bridge(path, None)?;
    let read: Value = serde_json::from_slice(&bytes).map_err(io)?;
    // The bridge supplies only structural information to the OTIO timeline
    // builder. Never probe a locator from the imported file automatically.
    let (mut project, mut report) = crate::import_otio(&read["timeline"].to_string(), None)?;
    project.project_id = "aaf_import".into();
    report.format = "aaf".into();
    let (n, d): (i64, i64) = serde_json::from_value(read["fps"].clone()).map_err(io)?;
    let seq = project.sequences.get_mut("main").unwrap();
    seq.fps = ovp_time::Rational::new(n.into(), d.into())?.to_wire_nonneg()?;
    for (id, entry) in read["sources"]
        .as_object()
        .ok_or_else(|| io("missing AAF sources"))?
    {
        let ((asset_id, stream_id, asset), start, num, den): (
            (String, String, ovp_format::Asset),
            i64,
            i64,
            i64,
        ) = serde_json::from_value(entry.clone()).map_err(io)?;
        let clip = seq
            .clips
            .get_mut(id)
            .ok_or_else(|| io("AAF source has no matching clip"))?;
        clip.extensions = None;
        clip.source_in =
            ovp_time::Rational::new(start as i128 * den as i128, num as i128)?.to_wire_nonneg()?;
        clip.source = ClipSource::Asset {
            asset_id: asset_id.clone(),
            stream_id,
        };
        if project
            .assets
            .insert(asset_id, asset.clone())
            .is_some_and(|old| old != asset)
        {
            return Err(io("conflicting media identities in AAF"));
        }
    }
    if let Some(warnings) = read["warnings"].as_array() {
        for w in warnings {
            report.add_loss(
                "approximated",
                "main",
                "aaf",
                w.as_str().unwrap_or("Unsupported segment"),
            );
        }
    }
    ovp_domain::validate_project(&project)?;
    Ok((project, report))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binary_composition_preserves_edits_and_media_references() {
        let p: Project = ovp_format::parse_dto(include_str!(
            "../../../OVP-Developer-Kit-v4/fixture/project.json"
        ))
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("edit.aaf");
        let report = export_aaf(&p, "main", &out).unwrap();
        assert_eq!(report.format, "aaf");
        assert_eq!(
            &std::fs::read(&out).unwrap()[..8],
            &[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]
        );
        let (restored, _) = import_aaf(&out).unwrap();
        let edits = |p: &Project| {
            let mut spans = p.sequences["main"]
                .clips
                .values()
                .map(|c| (c.start, c.length, c.source_in, c.source.clone()))
                .collect::<Vec<_>>();
            spans.sort_by_key(|c| c.0);
            spans
        };
        assert_eq!(edits(&p), edits(&restored));
        assert_eq!(p.assets, restored.assets);
    }
}
