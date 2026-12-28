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

impl SessionHost {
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
