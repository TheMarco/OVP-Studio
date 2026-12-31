//! A reader-friendly summary for the two editor panels. The machine API
//! continues to return the complete structural diff with no display strings.
use super::*;

fn describe<T: PartialEq>(
    lines: &mut Vec<String>,
    label: &str,
    original: &BTreeMap<String, T>,
    alternate: &BTreeMap<String, T>,
) {
    let added = alternate
        .keys()
        .filter(|id| !original.contains_key(*id))
        .count();
    let removed = original
        .keys()
        .filter(|id| !alternate.contains_key(*id))
        .count();
    let changed = original
        .iter()
        .filter(|(key, value)| alternate.get(*key).is_some_and(|v| v != *value))
        .count();
    let details = [(added, "added"), (changed, "changed"), (removed, "removed")]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, kind)| format!("{n} {kind}"))
        .collect::<Vec<_>>();
    if !details.is_empty() {
        lines.push(format!("{label} · {}", details.join(", ")));
    }
}

fn rate(fps: WireRational) -> String {
    if fps.d == 1 {
        fps.n.to_string()
    } else {
        format!("{:.3}", fps.n as f64 / fps.d as f64)
    }
}

fn summary(original: &Project, alternate: &Project) -> Vec<String> {
    let mut lines = Vec::new();
    let a = &original.sequences[&original.main_sequence_id];
    let b = &alternate.sequences[&alternate.main_sequence_id];
    if (a.width, a.height) != (b.width, b.height) {
        lines.push(format!(
            "Canvas · {} × {} → {} × {}",
            a.width, a.height, b.width, b.height
        ));
    }
    if a.fps != b.fps {
        lines.push(format!(
            "Frame rate · {} → {} fps",
            rate(a.fps),
            rate(b.fps)
        ));
    }
    describe(&mut lines, "Clips", &a.clips, &b.clips);
    describe(&mut lines, "Transitions", &a.transitions, &b.transitions);
    describe(&mut lines, "Markers", &a.markers, &b.markers);
    describe(&mut lines, "Tracks", &a.tracks, &b.tracks);
    if a.track_order != b.track_order && a.tracks.keys().eq(b.tracks.keys()) {
        lines.push("Track order changed".into());
    }
    describe(&mut lines, "Media", &original.assets, &alternate.assets);
    describe(
        &mut lines,
        "Text styles",
        &original.styles,
        &alternate.styles,
    );
    if a.name != b.name || original.name != alternate.name {
        lines.push("Project or timeline renamed".into());
    }
    if original.color != alternate.color || original.blend_space != alternate.blend_space {
        lines.push("Color settings changed".into());
    }
    if original
        .sequences
        .iter()
        .filter(|(k, _)| *k != &original.main_sequence_id)
        .ne(alternate
            .sequences
            .iter()
            .filter(|(k, _)| *k != &alternate.main_sequence_id))
    {
        lines.push("Other sequences changed".into());
    }
    if a.extensions != b.extensions
        || original.extensions != alternate.extensions
        || original.required_features != alternate.required_features
    {
        lines.push("Project features or metadata changed".into());
    }
    lines
}

/// The audio in picture frame f covers [B(f), B(f+1)). Invert both
/// boundaries exactly, including rates where frame edges split a sample.
fn covering_frames(first: i64, end: i64, rate: WireRational) -> OvpResult<(i64, i64)> {
    let fps = Rational::from_wire_positive(rate)?;
    let boundary = |sample| {
        Rational::from_i64(sample)
            .checked_mul(fps)?
            .checked_div(Rational::from_i64(AUDIO_RATE))?
            .ceil_i64()
    };
    Ok((boundary(first + 1)? - 1, boundary(end)?))
}

#[cfg(test)]
#[test]
fn usage_maps_fractional_audio_boundaries_to_covering_frames() {
    let fps = WireRational::from_reduced(30000, 1001);
    assert_eq!(covering_frames(1601, 3203, fps).unwrap(), (1, 2));
    assert_eq!(covering_frames(1600, 1602, fps).unwrap(), (0, 2));
}

impl SessionHost {
    /// Search the live cut heads under the same read and ownership rules as
    /// branch_status. Never load a private snapshot to decide whether to show it.
    pub fn clip_usage(
        &self,
        grant: &Grant,
        branch: &str,
        asset_id: &str,
    ) -> OvpResult<serde_json::Value> {
        use ovp_format::{ClipSource, TransitionKind};
        use serde_json::json;
        self.authorize_branch(grant, branch)?;
        let store = self.store.lock().unwrap();
        let current = store.shared_head(branch)?;
        let source = current
            .assets
            .get(asset_id)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, "Unknown media asset"))?;
        let mut uses = Vec::new();
        let mut searched = Vec::new();
        for cut in store.branches()? {
            let id = cut.branch_id;
            if (cut.status != "active" && id != branch)
                || (id != "main" && grant.actor != "human" && grant.actor != cut.author)
                || grant
                    .check(store.project_id(), Some(&id), Capability::Read)
                    .is_err()
            {
                continue;
            }
            let head = store.shared_head(&id)?;
            searched.push(id.clone());
            // IDs can be allocated independently after a fork.
            if !head
                .assets
                .get(asset_id)
                .is_some_and(|a| a.sha256 == source.sha256)
            {
                continue;
            }
            for (sid, seq) in &head.sequences {
                let row = |cid: &str, clip: &Clip, start: i64, end: i64, role: &str| {
                    let track = &seq.tracks[&clip.track_id];
                    json!({"branchId":id,"revision":head.revision,"sequenceId":sid,"sequenceName":seq.name,
                        "main":sid == &head.main_sequence_id, "fps":seq.fps,"trackId":clip.track_id,
                        "trackName":track.name,"trackKind":track.kind,"clipId":cid,"clipName":clip.name,
                        "start":start,"end":end,"role":role,"enabled":track.enabled && clip.enabled})
                };
                for (cid, clip) in &seq.clips {
                    let end = clip_end(clip)?;
                    if matches!(&clip.source, ClipSource::Asset { asset_id: aid,.. } if aid == asset_id)
                    {
                        let mut item = row(cid, clip, clip.start, end, "clip");
                        if seq.tracks[&clip.track_id].kind == TrackKind::Audio {
                            let (first, stop) = covering_frames(clip.start, end, seq.fps)?;
                            item["startSample"] = json!(clip.start);
                            item["endSample"] = json!(end);
                            item["start"] = json!(first);
                            item["end"] = json!(stop);
                        }
                        item["sourceIn"] = json!(clip.source_in);
                        item["sourceStartSeconds"] =
                            json!(Rational::from_wire_nonneg(clip.source_in)?.to_f64());
                        item["sourceEndSeconds"] =
                            json!(
                                ovp_domain::validate::clip_handle(seq, clip, clip.length)?.to_f64()
                            );
                        uses.push(item);
                    }
                    for (eid, fx) in &clip.effects {
                        if matches!(fx.effect_type.as_str(), "motion.mask" | "motion.depth")
                            && ovp_domain::motion::option(fx, "assetId") == asset_id
                        {
                            let mut item = row(cid, clip, clip.start, end, "effect");
                            item["effectId"] = json!(eid);
                            item["enabled"] = json!(fx.enabled && item["enabled"] == true);
                            uses.push(item);
                        }
                    }
                }
                for (tid, t) in &seq.transitions {
                    if matches!(&t.kind,TransitionKind::Mask(m) if m.asset_id == asset_id) {
                        let left = &seq.clips[&t.left];
                        let cut = clip_end(left)?;
                        let mut item =
                            row(&t.left, left, cut - t.before, cut + t.after, "transition");
                        item["transitionId"] = json!(tid);
                        item["enabled"] = json!(seq.tracks[&left.track_id].enabled);
                        uses.push(item);
                    }
                }
            }
        }
        uses.sort_by(|a, b| {
            let order = |v: &serde_json::Value| {
                (
                    v["branchId"] != branch,
                    v["start"].as_i64().unwrap_or_default(),
                )
            };
            order(a).cmp(&order(b))
        });
        Ok(
            json!({"revision":current.revision,"report":{"assetId":asset_id,"branches":searched,"uses":uses}}),
        )
    }

    pub fn editor_branch_compare(
        &self,
        grant: &Grant,
        branch: &str,
        target: &str,
    ) -> OvpResult<serde_json::Value> {
        let store = self.store.lock().unwrap();
        for id in [branch, target] {
            grant.check(store.project_id(), Some(id), Capability::Read)?;
        }
        let comparison = store.branch_compare(branch, target)?;
        let original = store.shared_head(target)?;
        let alternate = store.shared_head(branch)?;
        if (original.revision, alternate.revision)
            != (
                comparison.target_head_revision,
                comparison.branch_head_revision,
            )
        {
            return Err(OvpError::new(
                ErrorCode::RevisionConflict,
                "One of the cuts changed. Compare them again.",
            ));
        }
        drop(store);
        let mut lines = summary(&original, &alternate);
        if lines.is_empty() && comparison.changes.iter().any(|c| c.path != "/revision") {
            lines.push("Project details changed".into());
        }
        let mut result = serde_json::json!(comparison);
        result["summary"] = serde_json::json!(lines);
        Ok(result)
    }
}
