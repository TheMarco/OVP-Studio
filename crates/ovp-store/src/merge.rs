//! Branches restored from a package or an external edit have verified snapshots,
//! not executable requests. Build an ordinary review transaction locally. Never
//! submit archive patches, trust a foreign command, or accept a partial result.
use super::*;
use ovp_format::{EditMode, RemoveMode, Sequence};

pub(super) fn append_commands(
    commands: &mut Option<Vec<Operation>>,
    rev: i64,
    raw: &str,
) -> OvpResult<()> {
    match serde_json::from_str::<Vec<Operation>>(raw) {
        Ok(ops) => {
            if let Some(all) = commands {
                all.extend(ops);
            }
        }
        Err(e) => {
            let records = serde_json::from_str::<Vec<Value>>(raw).unwrap_or_default();
            let imported = matches!(records.as_slice(), [one] if
                (one["op"] == "history.import" && one["revision"] == rev) ||
                (one["op"] == "history.restore" && one["targetRevision"].is_i64()) ||
                (one["op"] == "external.import" && one["digest"].is_string()) ||
                (one["op"] == "run.revert" && one["revisions"].as_array().is_some_and(|ids|
                    !ids.is_empty() && ids.iter().all(|id| id.as_i64().is_some_and(|n| n>0 && n<rev)))));
            if !imported {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    format!("Invalid edit at r{rev}: {e}"),
                ));
            }
            *commands = None;
        }
    }
    Ok(())
}

pub(super) struct Merged {
    pub project: Project,
    pub inputs: BTreeSet<(String, String)>,
}

impl WorkspaceStore {
    // Collapse adjacent picks so that intermediate states do not escape into a
    // squash, and never include a skipped revision in a cherry-pick.
    fn merge_ranges(&self, selected: &[i64]) -> OvpResult<Vec<(i64, i64)>> {
        let mut ranges: Vec<(i64, i64)> = Vec::new();
        for &rev in selected {
            let parent = self.parent_of(rev)?.unwrap_or(self.initial.revision);
            if let Some((_, last)) = ranges.last_mut().filter(|(_, last)| *last == parent) {
                *last = rev;
            } else {
                ranges.push((parent, rev));
            }
        }
        Ok(ranges)
    }

    pub(super) fn merge_snapshots(
        &self,
        branch: &str,
        target: &Project,
        selected: &[i64],
        cherry_pick: bool,
    ) -> OvpResult<Merged> {
        let ranges = self.merge_ranges(selected)?;
        let by_tip = if target.schema_version == ovp_format::V5_SCHEMA_VERSION {
            self.merge_inputs_by_range(branch, selected, &ranges, cherry_pick)?
        } else {
            Default::default()
        };
        let mut inputs = BTreeSet::new();
        let mut merged = target.clone();
        for (parent, tip) in ranges {
            let theirs = self.snapshot(Some(tip), branch)?;
            // A later pick can include skipped edits in its source snapshot.
            // Verify each measurement at the point its own range enters the cut.
            let mut check = |result: &Project| -> OvpResult<()> {
                if let Some(edits) = by_tip.get(&tip) {
                    inputs.extend(rebase::guard_merge_inputs(self, &theirs, result, edits)?);
                }
                Ok(())
            };
            if parent == target.revision && &merged == target {
                check(&theirs)?;
                merged = theirs;
            } else {
                let base = self.snapshot(Some(parent), branch)?;
                let result = ovp_domain::semantic::merge(&base, &merged, &theirs)?;
                merged = result.project.ok_or_else(|| {
                    let why = result.conflicts.first().map_or_else(
                        || "the edits overlap".to_string(),
                        |c| format!("{} at {}", c.reason, c.path),
                    );
                    OvpError::new(ErrorCode::RevisionConflict,
                        format!("Cannot merge '{branch}' into main: {why}. Compare the cuts and resolve the conflict first."))
                })?;
                check(&merged)?;
            }
            merged.revision = target.revision;
        }
        inputs.retain(|(sid, cid)| {
            merged
                .sequences
                .get(sid)
                .is_some_and(|s| s.clips.contains_key(cid))
        });
        Ok(Merged {
            project: merged,
            inputs,
        })
    }
}

pub(super) fn attach_inputs(ops: &mut Vec<Operation>, required: &BTreeSet<(String, String)>) {
    if required.is_empty() {
        return;
    }
    let mut missing = required.clone();
    for op in ops.iter() {
        if let Operation::ClipRequire {
            sequence_id,
            clip_id,
        } = op
        {
            missing.remove(&(sequence_id.clone(), clip_id.clone()));
        }
    }
    ops.extend(
        missing
            .into_iter()
            .map(|(sequence_id, clip_id)| Operation::ClipRequire {
                sequence_id,
                clip_id,
            }),
    );
}

pub(super) fn require_exact_edit(actual: &Project, desired: &Project) -> OvpResult<()> {
    if actual == desired {
        return Ok(());
    }
    let path = ovp_domain::semantic::diff(actual, desired)?
        .into_iter()
        .next()
        .map(|d| d.path)
        .unwrap_or_default();
    Err(OvpError::new(
        ErrorCode::RevisionConflict,
        format!(
            "Cannot reproduce the complete branch edit at {path}. Compare the cuts before merging."
        ),
    ))
}

pub(super) fn commands_for(old: &Project, new: &Project) -> OvpResult<Vec<Operation>> {
    let mut ops = Vec::new();
    if old.name != new.name {
        ops.push(Operation::ProjectRename {
            name: new.name.clone(),
        });
    }
    for (id, asset) in &new.assets {
        match old.assets.get(id) {
            None => ops.push(Operation::AssetAdd {
                asset_id: id.clone(),
                asset: asset.clone(),
            }),
            Some(a) if a.uri != asset.uri => ops.push(Operation::AssetRelink {
                asset_id: id.clone(),
                expected_hash: a.sha256.clone(),
                uri: asset.uri.clone(),
            }),
            _ => {}
        }
    }
    for (id, asset) in &new.assets {
        if let Some(prior) = old.assets.get(id) {
            let before = prior.extensions.as_ref().and_then(|e| e.get("ovp.library"));
            let after = asset.extensions.as_ref().and_then(|e| e.get("ovp.library"));
            if before != after {
                ops.push(Operation::AssetOrganize {
                    asset_id: id.clone(),
                    library: after.cloned().unwrap_or_default(),
                });
            }
        }
    }
    for (id, style) in &new.styles {
        if old.styles.get(id) != Some(style) {
            ops.push(Operation::StylePut {
                style_id: id.clone(),
                style: style.clone(),
            });
        }
    }
    for (id, seq) in &new.sequences {
        match old.sequences.get(id) {
            None => ops.push(Operation::SequenceAdd {
                sequence_id: id.clone(),
                sequence: seq.clone(),
            }),
            Some(before) if before != seq => sequence_ops(id, before, seq, &mut ops)?,
            _ => {}
        }
    }
    // Remove dependants before their inputs. The reducer checks references again.
    let sequences = old
        .sequences
        .keys()
        .filter(|k| !new.sequences.contains_key(*k));
    for id in removal_order(sequences, |k| {
        old.sequences[k]
            .clips
            .values()
            .filter_map(|clip| match &clip.source {
                ovp_format::ClipSource::Sequence { sequence_id } => Some(sequence_id),
                _ => None,
            })
            .collect()
    })? {
        ops.push(Operation::SequenceRemove {
            sequence_id: id.clone(),
        });
    }
    for id in old.styles.keys().filter(|k| !new.styles.contains_key(*k)) {
        ops.push(Operation::StyleRemove {
            style_id: id.clone(),
        });
    }
    let assets = old.assets.keys().filter(|k| !new.assets.contains_key(*k));
    for id in removal_order(assets, |k| {
        old.assets[k].provenance.parents.iter().collect()
    })? {
        ops.push(Operation::AssetRemove {
            asset_id: id.clone(),
        });
    }
    ovp_domain::reducer::pack_timeline_edits(old, &mut ops);
    Ok(ops)
}

// Topological order within the deleted subset. Counting edges once keeps long
// chains of nested sequences and derived media from repeatedly scanning the cut.
fn removal_order<'a>(
    removed: impl Iterator<Item = &'a String>,
    inputs: impl Fn(&'a String) -> Vec<&'a String>,
) -> OvpResult<Vec<&'a String>> {
    use std::collections::BTreeMap;
    let links: BTreeMap<_, _> = removed.map(|id| (id, inputs(id))).collect();
    let mut counts: BTreeMap<_, usize> = links.keys().map(|&k| (k, 0)).collect();
    for input in links.values().flatten() {
        if let Some(n) = counts.get_mut(input) {
            *n += 1;
        }
    }
    let mut ready: Vec<_> = counts
        .iter()
        .filter_map(|(&k, &n)| (n == 0).then_some(k))
        .collect();
    let mut order = Vec::with_capacity(links.len());
    while let Some(id) = ready.pop() {
        order.push(id);
        for &input in &links[id] {
            if let Some(n) = counts.get_mut(input) {
                *n -= 1;
                if *n == 0 {
                    ready.push(input);
                }
            }
        }
    }
    if order.len() != links.len() {
        return Err(OvpError::new(
            ErrorCode::InUse,
            "Cannot remove circular dependencies in a branch merge",
        ));
    }
    Ok(order)
}

fn sequence_ops(
    id: &str,
    old: &Sequence,
    new: &Sequence,
    ops: &mut Vec<Operation>,
) -> OvpResult<()> {
    let sid = || id.to_owned();
    // Restored packages contain snapshots, not commands. Diff against the
    // conformed timeline so an unchanged clip cannot be converted twice.
    let mut adjusted;
    let old = if old.fps != new.fps || old.width != new.width || old.height != new.height {
        adjusted = old.clone();
        ovp_domain::conform::sequence(&mut adjusted, new.fps, new.width, new.height)?;
        ops.push(Operation::SequenceConform {
            sequence_id: sid(),
            fps: new.fps,
            width: new.width,
            height: new.height,
        });
        &adjusted
    } else {
        old
    };
    // Never implicitly unlock a protected track to make an edit fit.
    for (tid, track) in &old.tracks {
        if track.locked && new.tracks.get(tid).is_some_and(|t| !t.locked) {
            ops.push(Operation::TrackLock {
                sequence_id: sid(),
                track_id: tid.clone(),
                locked: false,
            });
        }
    }
    for tid in old
        .transitions
        .keys()
        .filter(|k| !new.transitions.contains_key(*k))
    {
        ops.push(Operation::TransitionRemove {
            sequence_id: sid(),
            transition_id: tid.clone(),
        });
    }
    // A lift followed by a placement preserves all clip properties, including
    // retiming, link groups, shader pins and automation, without moving neighbours.
    let changed = |cid: &str| old.clips.get(cid) != new.clips.get(cid);
    for cid in old.clips.keys().filter(|k| changed(k)) {
        ops.push(Operation::ClipRemove {
            sequence_id: sid(),
            clip_id: cid.clone(),
            mode: RemoveMode::Lift,
        });
    }
    for tid in old.tracks.keys().filter(|k| !new.tracks.contains_key(*k)) {
        ops.push(Operation::TrackRemove {
            sequence_id: sid(),
            track_id: tid.clone(),
        });
    }
    for (tid, track) in &new.tracks {
        if let Some(prev) = old.tracks.get(tid) {
            if track.enabled != prev.enabled {
                ops.push(Operation::TrackEnable {
                    sequence_id: sid(),
                    track_id: tid.clone(),
                    enabled: track.enabled,
                });
            }
            if let Some(mix) = track.mix.filter(|_| track.mix != prev.mix) {
                ops.push(Operation::TrackMix {
                    sequence_id: sid(),
                    track_id: tid.clone(),
                    gain_db: mix.gain_db,
                    pan: mix.pan,
                });
            }
        } else {
            let mut track = track.clone();
            track.locked = false;
            ops.push(Operation::TrackAdd {
                sequence_id: sid(),
                track_id: tid.clone(),
                track,
                index: 0,
            });
        }
    }
    if old.track_order != new.track_order {
        ops.push(Operation::TrackOrder {
            sequence_id: sid(),
            order: new.track_order.clone(),
        });
    }
    let routing = |s: &Sequence| {
        s.extensions
            .as_ref()
            .and_then(|e| e.get("ovp.routing"))
            .cloned()
    };
    if routing(old) != routing(new) {
        ops.push(Operation::SequenceRouting {
            sequence_id: sid(),
            routing: routing(new).unwrap_or_default(),
        });
    }
    for (cid, clip) in new.clips.iter().filter(|(k, _)| changed(k)) {
        ops.push(Operation::ClipInsert {
            sequence_id: sid(),
            clip_id: cid.clone(),
            clip: clip.clone(),
            mode: EditMode::Place,
        });
    }
    for (tid, transition) in &new.transitions {
        // Removing either clip also removed its transitions.
        if old.transitions.get(tid) != Some(transition)
            || changed(&transition.left)
            || changed(&transition.right)
        {
            ops.push(Operation::TransitionPut {
                sequence_id: sid(),
                transition_id: tid.clone(),
                transition: transition.clone(),
            });
        }
    }
    for mid in old.markers.keys().filter(|k| !new.markers.contains_key(*k)) {
        ops.push(Operation::MarkerRemove {
            sequence_id: sid(),
            marker_id: mid.clone(),
        });
    }
    for (mid, marker) in &new.markers {
        if old.markers.get(mid) != Some(marker) {
            ops.push(Operation::MarkerPut {
                sequence_id: sid(),
                marker_id: mid.clone(),
                marker: marker.clone(),
            });
        }
    }
    for (tid, track) in &new.tracks {
        if track.locked && !old.tracks.get(tid).is_some_and(|t| t.locked) {
            ops.push(Operation::TrackLock {
                sequence_id: sid(),
                track_id: tid.clone(),
                locked: true,
            });
        }
    }
    Ok(())
}
