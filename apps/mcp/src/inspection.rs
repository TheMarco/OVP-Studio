//! Read-only editing guidance and picture checks on authorized snapshots.
use super::*;
use ovp_format::Sequence;
use ovp_plan::comparison_frame;
use ovp_session::AccessMode;

fn duration(seq: &Sequence) -> OvpResult<i64> {
    Ok(ovp_domain::sequence_duration(seq)?
        .checked_mul(ovp_time::Rational::from_wire_positive(seq.fps)?)?
        .ceil_i64()?)
}

fn invalid(reason: &str) -> OvpError {
    OvpError::new(ErrorCode::InvalidInput, reason)
}

fn actions(
    grant: &Grant,
    project: &Project,
    seq: &Sequence,
    br: &str,
    status: &str,
    args: &Value,
) -> OvpResult<Value> {
    let selected = args["clipId"]
        .as_str()
        .map(|id| {
            seq.clips
                .get(id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, id))
        })
        .transpose()?;
    let frames = duration(seq)?;
    let mut ready = vec![];
    let mut blocked = BTreeMap::new();
    let mut offer = |name: &'static str, required: bool, reason: &'static str| {
        if required {
            ready.push(name);
        } else {
            blocked.insert(name, reason);
        }
    };
    let writable = if br == "main" {
        grant.capabilities.contains(&Capability::CommitMain)
            || (grant.access_mode() == AccessMode::Autonomous
                && grant.allows_tool("proposal_stage"))
    } else {
        grant.capabilities.contains(&Capability::BranchWrite)
    };
    let active = status == "active";
    let can_commit = active && writable && grant.allows_tool("project_commit");
    let can_propose = active && grant.allows_tool("proposal_stage");
    let delivery = if can_commit {
        Some("project_commit")
    } else if grant.allows_tool("branch_create") {
        Some("branch_create")
    } else if can_propose {
        Some("proposal_stage")
    } else {
        None
    };
    if !active {
        offer(
            "project_commit",
            false,
            "This cut is closed. Create a new cut to continue editing.",
        );
    }
    if active && grant.allows_tool("editor_compile") {
        let unlocked = selected.is_some_and(|clip| !seq.tracks[&clip.track_id].locked);
        offer(
            "editor_compile.sourceEdit",
            !project.assets.is_empty(),
            "Import source media first.",
        );
        offer("editor_compile.marker", true, "");
        offer(
            "editor_compile.clipUsage",
            !project.assets.is_empty(),
            "Import media first.",
        );
        let params = selected
            .into_iter()
            .flat_map(|c| c.effects.values())
            .flat_map(|fx| {
                fx.params.iter().filter_map(move |(key, v)| {
                    ovp_plan::studio::numeric_range(fx, key)?;
                    ovp_domain::parse_param_value(v).ok()
                })
            });
        let mut numeric = false;
        let mut anchors = 0;
        for param in params {
            numeric = true;
            if let ovp_format::ParamValue::Curve(c) = param {
                anchors = anchors.max(c.keys.iter().filter(|k| !k.generated).count());
            }
        }
        offer(
            "editor_compile.animationInfo",
            selected.is_some(),
            "Select a clip.",
        );
        offer(
            "editor_compile.copyKeyframes",
            anchors > 0,
            "Select an animated control.",
        );
        offer(
            "editor_compile.pasteKeyframes",
            unlocked && numeric,
            "Select an unlocked clip with a numeric control.",
        );
        offer(
            "editor_compile.ease",
            unlocked && anchors >= 2,
            "Select an unlocked clip with two or more keys on one control.",
        );
        offer(
            "editor_compile.transition",
            unlocked
                && selected.is_some_and(|c| {
                    seq.tracks[&c.track_id].kind == TrackKind::Video
                        && seq.clips.values().any(|other| {
                            other.track_id == c.track_id && other.start == c.start + c.length
                        })
                }),
            "Choose an unlocked video cut with adjacent shots and spare source frames.",
        );
        let main = args["sequenceId"]
            .as_str()
            .is_none_or(|sid| sid == project.main_sequence_id);
        offer(
            "editor_compile.importCaptions",
            main,
            "Choose the main sequence for captions.",
        );
        offer(
            "editor_compile.exportCaptions",
            main && seq.tracks.values().any(|t| t.kind == TrackKind::Caption),
            "Choose a caption track on the main sequence.",
        );
        offer(
            "editor_compile.duplicate",
            unlocked,
            if selected.is_none() {
                "Choose a clipId from timeline_query."
            } else {
                "The selected track is locked."
            },
        );
        if grant.capabilities.contains(&Capability::PreviewRead) {
            offer(
                "editor_compile.previewRange",
                frames > 0,
                "Add clips to the timeline first.",
            );
            let audio =
                |clip: &ovp_format::Clip| seq.tracks[&clip.track_id].kind == TrackKind::Audio;
            offer(
                "editor_compile.syncAudio",
                unlocked
                    && selected.is_some_and(audio)
                    && seq.clips.values().filter(|c| audio(c)).take(2).count() == 2,
                "Select an unlocked audio take and a second audio reference.",
            );
            offer(
                "editor_compile.levelAudio",
                unlocked
                    && selected.is_some_and(|c| {
                        audio(c)
                            && matches!(c.source, ovp_format::ClipSource::Asset { .. })
                            && c.length <= 600 * 48_000
                    }),
                "Choose an unlocked recorded audio clip up to ten minutes long.",
            );
            offer(
                "editor_compile.duckMusic",
                unlocked
                    && selected.is_some_and(|music| {
                        audio(music)
                            && seq.clips.iter().any(|(id, voice)| {
                                Some(id.as_str()) != args["clipId"].as_str()
                                    && audio(voice)
                                    && music.start < voice.start + voice.length
                                    && voice.start < music.start + music.length
                            })
                    }),
                "Choose an unlocked music clip with an overlapping voice clip.",
            );
            offer(
                "editor_compile.remixMusic",
                args["clipId"].as_str().is_some_and(|id| ovp_plan::studio::music_fit_source(project,seq,id).is_ok()),
                "Select an unlinked, unlocked music clip up to ten minutes long, before effects, fades or retiming.",
            );
        }
    }
    for tool in [
        "preview_get_frame",
        "video_scopes",
        "preview_compare",
        "visual_qc",
        "audio_summary",
    ] {
        if grant.allows_tool(tool) {
            offer(tool, frames > 0, "Add clips to the timeline first.");
        }
    }
    let tracks: Vec<_> = seq
        .track_order
        .iter()
        .filter(|id| seq.tracks[*id].locked)
        .collect();
    Ok(
        json!({"branchId":br,"durationFrames":frames,"assetCount":project.assets.len(),
        "clipCount":seq.clips.len(),"lockedTracks":tracks,"available":ready,"blocked":blocked,
        "branchStatus":status,"canCommitHere":can_commit,"delivery":delivery,"canPropose":can_propose}),
    )
}

fn levels(rgba: &[u8]) -> Value {
    let mut hist = [[0u64; 256]; 4];
    for p in rgba.chunks_exact(4) {
        // Full-range Rec.709 coefficients on display code values, not scene luminance.
        let y = (2126 * p[0] as usize + 7152 * p[1] as usize + 722 * p[2] as usize + 5000) / 10000;
        for (channel, value) in
            hist.iter_mut()
                .zip([p[0] as usize, p[1] as usize, p[2] as usize, y])
        {
            channel[value] += 1;
        }
    }
    let mut out = json!({});
    for (name, bins) in ["red", "green", "blue", "luma"].iter().zip(hist) {
        let sum: u64 = bins.iter().enumerate().map(|(i, n)| i as u64 * n).sum();
        let histogram: Vec<u64> = bins.chunks(16).map(|b| b.iter().sum()).collect();
        out[*name] = json!({"min":bins.iter().position(|n| *n>0),"max":bins.iter().rposition(|n| *n>0),
            "mean":sum as f64 / (rgba.len()/4) as f64, "atZero":bins[0],"at255":bins[255],"bins":histogram});
    }
    out
}

fn difference(before: &[u8], after: &[u8]) -> Value {
    let mut hist = [0u64; 256];
    let mut squares = 0u64;
    for (a, b) in before.chunks_exact(4).zip(after.chunks_exact(4)) {
        let mut peak = 0;
        for c in 0..3 {
            let d = a[c].abs_diff(b[c]);
            peak = peak.max(d);
            squares += u64::from(d).pow(2);
        }
        hist[peak as usize] += 1;
    }
    let count = (before.len() / 4) as u64;
    let mut cumulative = 0;
    let p99 = hist.iter().position(|n| {
        cumulative += n;
        cumulative * 100 >= count * 99
    });
    let psnr = (squares > 0)
        .then(|| 10.0 * (255.0f64.powi(2) * 3.0 * count as f64 / squares as f64).log10());
    json!({"changedPixels":count-hist[0],"pixels":count,"maxDelta":hist.iter().rposition(|n| *n>0),
        "p99Delta":p99,"psnrDb":psnr})
}

fn append_row(sheet: &mut Vec<u8>, a: &[u8], b: &[u8], w: usize, h: usize, tw: usize, th: usize) {
    for y in 0..th {
        let row = (2 * y + 1) * h / (2 * th) * w;
        for col in 0..3 {
            for x in 0..tw {
                let i = 4 * (row + (2 * x + 1) * w / (2 * tw));
                match col {
                    0 => sheet.extend_from_slice(&a[i..i + 4]),
                    1 => sheet.extend_from_slice(&b[i..i + 4]),
                    _ => {
                        for c in i..i + 3 {
                            sheet.push(a[c].abs_diff(b[c]).saturating_mul(8));
                        }
                        sheet.push(255);
                    }
                }
            }
        }
    }
}

impl McpServer {
    fn picture_snapshot(
        &self,
        grant: &Grant,
        pid: &str,
        branch: &str,
        revision: i64,
    ) -> OvpResult<Project> {
        grant.check(pid, Some(branch), Capability::PreviewRead)?;
        let project = self.session.snapshot(grant, Some(revision), branch)?;
        if !ovp_domain::validate::missing_features(&project).is_empty() {
            return Err(OvpError::new(
                ErrorCode::UnsupportedFeature,
                "Required features are unavailable.",
            ));
        }
        Ok(project)
    }

    pub(super) fn inspect_cut(&self, grant: &Grant, name: &str, args: &Value) -> OvpResult<Value> {
        let pid = Self::req_str(args, "projectId")?;
        let br = Self::req_str(args, "branchId")?;
        grant.check(pid, Some(br), Capability::Read)?;
        if name == "available_actions" {
            let project = self.session.preview_head(grant, br)?;
            let id = args["sequenceId"]
                .as_str()
                .unwrap_or(&project.main_sequence_id);
            let seq = project
                .sequences
                .get(id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, id))?;
            let status = self.session.branch_status(grant, br)?;
            let mut report = actions(grant, &project, seq, br, &status, args)?;
            if self.session.activity_paused(grant, br) {
                report["canCommitHere"] = json!(false);
                report["canPropose"] = json!(false);
                report["delivery"] = Value::Null;
                for tool in ["project_commit", "proposal_stage"] {
                    report["blocked"][tool] =
                        json!("The editor paused this agent. Wait for the editor to resume it.");
                }
            }
            report["sequenceId"] = json!(id);
            return Ok(json!({"revision":project.revision,"report":report}));
        }
        let rev = Self::req_i64(args, "revision")?;
        let source = self.picture_snapshot(grant, pid, br, rev)?;
        let sid = args["sequenceId"]
            .as_str()
            .unwrap_or(&source.main_sequence_id);
        let seq = source
            .sequences
            .get(sid)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sid))?;
        let end = duration(seq)?;
        let frames = args["frames"]
            .as_array()
            .ok_or_else(|| invalid("Supply frames."))?;
        let (w, h) = (seq.width as usize, seq.height as usize);
        let target = if name == "preview_compare" {
            let cut = Self::req_str(args, "targetBranchId")?;
            let revision = Self::req_i64(args, "targetRevision")?;
            let p = self.picture_snapshot(grant, pid, cut, revision)?;
            let s = p
                .sequences
                .get(sid)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sid))?;
            let limit = duration(s)?;
            Some((p, limit))
        } else {
            None
        };
        let mut report = json!({"branchId":br,"sequenceId":sid,"width":w,"height":h,
            "transfer":source.color,"units":"display RGB 0–255"});
        let (tw, th) = (w * 384 / w.max(h), h * 384 / w.max(h));
        let (tw, th) = (tw.clamp(1, w), th.clamp(1, h));
        let mut sheet = Vec::new();
        let mut rows = vec![];
        for f in frames {
            let frame = f
                .as_i64()
                .filter(|n| (0..end).contains(n))
                .ok_or_else(|| invalid("Frame outside source duration."))?;
            let mut row = json!({"frame":frame});
            self.with_renderer(|renderer| {
                let (a, warnings) = renderer.render_frame_rgba(
                    &source,
                    sid,
                    frame,
                    &self.project_dir,
                    true,
                    None,
                )?;
                row["warnings"] = json!(warnings);
                if let Some((p, limit)) = &target {
                    let s = &p.sequences[sid];
                    let at = comparison_frame(frame, seq.fps, s.fps)?;
                    if !(0..*limit).contains(&at) {
                        return Err(invalid("Frame outside target duration."));
                    }
                    let (b, issues) =
                        renderer.render_frame_rgba(p, sid, at, &self.project_dir, true, None)?;
                    let b =
                        ovp_plan::fit_rgba_to_canvas(b, s.width as usize, s.height as usize, w, h)?;
                    row["targetFrame"] = json!(at);
                    row["targetWarnings"] = json!(issues);
                    row["difference"] = difference(&a, &b);
                    append_row(&mut sheet, &a, &b, w, h, tw, th);
                } else {
                    row["levels"] = levels(&a);
                }
                Ok(())
            })?;
            rows.push(row);
        }
        report["frames"] = json!(rows);
        if let Some((p, _)) = &target {
            let s = &p.sequences[sid];
            let id = format!(
                "sheet_{}",
                digest_json(&json!(["compare-v1", args, ovp_format::sha256_hex(&sheet)]))?
            );
            let path = self.preview_path(&id)?;
            ovp_format::media_path::check_output(&self.project_dir, &source, &path)?;
            ovp_format::media_path::check_output(&self.project_dir, p, &path)?;
            self.cached_preview(&path, |out| {
                ovp_plan::write_png_rgba(out, (tw * 3) as u32, (th * rows.len()) as u32, &sheet)?;
                Ok(vec![])
            })?;
            report["sheet"] = json!({"uri":format!("cache/previews/{id}.png"),"columns":["source","target","difference8x"]});
            report["targetBranchId"] = args["targetBranchId"].clone();
            report["targetRevision"] = args["targetRevision"].clone();
            report["targetWidth"] = json!(s.width);
            report["targetHeight"] = json!(s.height);
            report["targetTransfer"] = json!(p.color);
            report["sameColorConfig"] = json!(source.color == p.color);
        }
        Ok(json!({"report":report,"revision":rev}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspection_compares_the_covering_frame_at_fractional_boundaries() {
        use ovp_time::WireRational as Rate;
        let slow = Rate::from_reduced(24, 1);
        let fast = Rate::from_reduced(60, 1);
        assert_eq!(comparison_frame(599, fast, slow).unwrap(), 239);
        assert_eq!(comparison_frame(2, fast, slow).unwrap(), 0);
        assert_eq!(comparison_frame(5, fast, slow).unwrap(), 2);
        assert_eq!(
            comparison_frame(1000, Rate::from_reduced(30000, 1001), slow).unwrap(),
            800
        );
    }

    #[test]
    fn inspection_metrics_count_pixels_and_bound_histograms() {
        let a = [0, 0, 0, 255, 255, 255, 255, 255];
        let b = [0, 0, 0, 255, 237, 253, 255, 255];
        let level = levels(&a);
        assert_eq!(level["luma"]["mean"], 127.5);
        assert_eq!(level["red"]["bins"][15], 1);
        let delta = difference(&a, &b);
        assert_eq!(delta["maxDelta"], 18);
        assert_eq!(delta["p99Delta"], 18);
        assert_eq!(delta["changedPixels"], 1);
        assert!(delta["psnrDb"].as_f64().unwrap().is_finite());
    }

    #[test]
    fn inspection_uses_real_frames_and_checks_both_grants() {
        let dir = tempfile::tempdir().unwrap();
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4/fixture");
        fs::create_dir(dir.path().join("media")).unwrap();
        for file in ["project.json", "media/numbered.mov"] {
            fs::copy(fixture.join(file), dir.path().join(file)).unwrap();
        }
        let srv = McpServer::open(dir.path(), dir.path().join("test.sqlite"), None).unwrap();
        let agent = Grant::agent_default("filmmaker", "film", 5);
        let base = json!({"projectId":"film","branchId":"main","clipId":"opening"});
        let info = srv
            .execute(agent.clone(), "available_actions", &base)
            .unwrap();
        assert_eq!(info["report"]["delivery"], "branch_create");
        assert!(info["report"]["blocked"]["editor_compile.remixMusic"].is_string());
        let scopes = json!({"projectId":"film","branchId":"main","revision":0,"frames":[0,73]});
        let result = srv.execute(agent.clone(), "video_scopes", &scopes).unwrap();
        assert_eq!(result["report"]["frames"].as_array().unwrap().len(), 2);
        let mut limited = agent.clone();
        limited.capabilities.remove(&Capability::PreviewRead);
        assert!(srv
            .execute(limited.clone(), "video_scopes", &scopes)
            .is_err());
        let info = srv.execute(limited, "available_actions", &base).unwrap();
        assert!(!info["report"]["available"]
            .as_array()
            .unwrap()
            .contains(&json!("video_scopes")));
        srv.session
            .branch_create(&agent, "ending", "main", None)
            .unwrap();
        let mut compare = scopes.clone();
        compare["targetBranchId"] = json!("ending");
        compare["targetRevision"] = json!(0);
        let other = Grant::agent_default("other", "film", 5);
        let usage =
            json!({"projectId":"film","branchId":"main","action":"clipUsage","assetId":"roll"});
        let own = srv
            .execute(agent.clone(), "editor_compile", &usage)
            .unwrap();
        assert!(own["report"]["uses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["branchId"] == "ending" && u["clipId"] == "opening"));
        assert!(own.get("transaction").is_none());
        let mut restricted = agent.clone();
        restricted.allowed_branches = vec!["main".into()];
        let original_only = srv.execute(restricted, "editor_compile", &usage).unwrap();
        assert_eq!(original_only["report"]["branches"], json!(["main"]));
        let visible = srv
            .execute(other.clone(), "editor_compile", &usage)
            .unwrap();
        assert_eq!(visible["report"]["branches"], json!(["main"]));
        assert!(visible["report"]["uses"]
            .as_array()
            .unwrap()
            .iter()
            .all(|u| u["branchId"] == "main"));
        assert_eq!(
            srv.execute(other, "preview_compare", &compare)
                .unwrap_err()
                .code,
            ErrorCode::PermissionDenied
        );
        let out = srv
            .execute(agent.clone(), "preview_compare", &compare)
            .unwrap();
        for row in out["report"]["frames"].as_array().unwrap() {
            assert_eq!(row["difference"]["changedPixels"], 0);
            assert_eq!(row["difference"]["psnrDb"], Value::Null);
        }
        let png = fs::read(
            dir.path()
                .join(out["report"]["sheet"]["uri"].as_str().unwrap()),
        )
        .unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        let edit: Transaction = serde_json::from_value(json!({
            "apiVersion":ovp_format::V5_SCHEMA_VERSION,"projectId":"film","branchId":"ending",
            "baseRevision":0,"transactionId":"hide_opening","description":"Hide the opening",
            "operations":[{"op":"clip.enable","sequenceId":"main","clipId":"opening","enabled":false}]
        })).unwrap();
        srv.session.commit_tx(&agent, &edit).unwrap();
        compare["targetRevision"] = json!(1);
        let changed = srv
            .execute(agent.clone(), "preview_compare", &compare)
            .unwrap();
        assert!(
            changed["report"]["frames"][0]["difference"]["changedPixels"]
                .as_u64()
                .unwrap()
                > 0
        );
        assert_ne!(
            changed["report"]["sheet"]["uri"],
            out["report"]["sheet"]["uri"]
        );
        let cut = json!({"projectId":"film","branchId":"ending"});
        for state in ["merged", "abandoned", "active"] {
            srv.session
                .branch_set_status(&Grant::human_local("film"), "ending", state)
                .unwrap();
            let info = srv
                .execute(agent.clone(), "available_actions", &cut)
                .unwrap();
            let report = &info["report"];
            assert_eq!(report["branchStatus"], state);
            assert_eq!(report["canCommitHere"], state == "active");
            assert_eq!(report["canPropose"], state == "active");
            assert_eq!(
                report["delivery"],
                if state == "active" {
                    "project_commit"
                } else {
                    "branch_create"
                }
            );
        }
        compare["targetRevision"] = json!(999);
        assert_eq!(
            srv.execute(agent, "preview_compare", &compare)
                .unwrap_err()
                .code,
            ErrorCode::RevisionConflict
        );
    }
}
