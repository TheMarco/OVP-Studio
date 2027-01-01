use super::*;
use ovp_format::{ClipSource, EditMode, Operation, Stream};

pub(super) fn transaction(project: &Project, branch: &str, aid: &str) -> OvpResult<Transaction> {
    build(project, branch, aid, Origin::End)
}

// Prepared once per drag. Both placement and append use the same first
// streams, still duration, linked IDs, source offsets and sample rounding.
pub(super) fn template(project: &Project, branch: &str, aid: &str) -> OvpResult<Transaction> {
    build(project, branch, aid, Origin::Zero)
}

#[derive(Clone, Copy)]
enum Origin {
    End,
    Zero,
}

fn build(project: &Project, branch: &str, aid: &str, origin: Origin) -> OvpResult<Transaction> {
    let seq = &project.sequences[&project.main_sequence_id];
    let asset = project
        .assets
        .get(aid)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, "Asset not found"))?;
    let fps = Rational::from_wire_positive(seq.fps)?;
    let rate = Rational::from_i64(AUDIO_RATE);
    let mut picture = None;
    let mut sound = None;
    for (id, stream) in &asset.streams {
        let (slot, offset, length) = match stream {
            Stream::Video {
                duration,
                start_offset,
                ..
            } => (
                &mut picture,
                start_offset,
                Rational::from_wire_positive(*duration)?
                    .checked_mul(fps)?
                    .floor_i64()?,
            ),
            Stream::Audio {
                duration,
                start_offset,
                ..
            } => (
                &mut sound,
                start_offset,
                Rational::from_wire_positive(*duration)?
                    .checked_mul(rate)?
                    .floor_i64()?,
            ),
            Stream::Still { .. } => (
                &mut picture,
                &None,
                fps.checked_mul(Rational::from_i64(5))?.ceil_i64()?,
            ),
        };
        if slot.is_none() {
            *slot = Some((
                id,
                offset
                    .map(Rational::from_wire_nonneg)
                    .transpose()?
                    .unwrap_or(Rational::ZERO),
                length,
            ));
        }
    }
    let lane = |kind| seq.track_order.iter().find(|t| seq.tracks[*t].kind == kind);
    let video = lane(TrackKind::Video);
    let audio = lane(TrackKind::Audio);
    let end = |track: Option<&String>| {
        if matches!(origin, Origin::Zero) {
            return 0;
        }
        seq.clips
            .values()
            .filter(|c| Some(&c.track_id) == track)
            .map(|c| c.start + c.length)
            .max()
            .unwrap_or(0)
    };
    let token = uuid::Uuid::new_v4().simple().to_string();
    let linked = picture.is_some() && sound.is_some();
    let mut frame = end(video);
    let mut sample = end(audio);
    if let (Some((_, v, _)), Some((_, a, _))) = (picture, sound) {
        // Preserve the streams' relative container delay to the nearest sample.
        let delay = a
            .checked_sub(v)?
            .checked_mul(rate)?
            .checked_add(Rational::new(1, 2)?)?
            .floor_i64()?;
        let required = sample
            .checked_sub(delay)
            .ok_or_else(|| OvpError::new(ErrorCode::InvalidInput, "Invalid stream offset"))?;
        if frame_sample(frame, fps)? < required {
            frame = Rational::from_i64(required)
                .checked_div(rate)?
                .checked_mul(fps)?
                .ceil_i64()?;
            if frame > 0 && frame_sample(frame - 1, fps)? >= required {
                frame -= 1;
            }
        }
        sample = frame_sample(frame, fps)?
            .checked_add(delay)
            .ok_or_else(|| OvpError::new(ErrorCode::InvalidInput, "Invalid stream offset"))?;
    }
    let mut operations = Vec::new();
    for (stream, track, start, prefix) in
        [(picture, video, frame, "v"), (sound, audio, sample, "a")]
    {
        let Some((id, offset, length)) = stream else {
            continue;
        };
        let track_id = track.ok_or_else(|| {
            OvpError::new(
                ErrorCode::TrackKind,
                match origin {
                    Origin::End => "Add a matching track before appending media",
                    Origin::Zero => "Add a matching track before placing this media",
                },
            )
        })?;
        if length < 1 {
            return Err(OvpError::new(
                ErrorCode::SourceOutOfRange,
                "Stream is shorter than a timeline unit",
            ));
        }
        operations.push(Operation::ClipInsert {
            sequence_id: project.main_sequence_id.clone(),
            clip_id: format!("{prefix}_{token}"),
            mode: EditMode::Place,
            clip: Clip {
                name: asset.name.clone(),
                track_id: track_id.clone(),
                start,
                length,
                source: ClipSource::Asset {
                    asset_id: aid.into(),
                    stream_id: id.clone(),
                },
                source_in: offset.to_wire_nonneg()?,
                speed: WireRational { n: 1, d: 1 },
                enabled: true,
                effects: Default::default(),
                effect_order: vec![],
                link_group: linked.then(|| format!("lg_{token}")),
                extensions: None,
                fades: None,
            },
        });
    }
    if operations.is_empty() {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "This asset has no usable streams",
        ));
    }
    Ok(Transaction {
        api_version: project.schema_version.clone(),
        project_id: project.project_id.clone(),
        branch_id: branch.into(),
        base_revision: project.revision,
        transaction_id: format!("append_{token}"),
        description: match origin {
            Origin::End => "Append media",
            Origin::Zero => "Place media",
        }
        .into(),
        operations,
    })
}

#[test]
fn append_uses_both_lane_ends_and_container_offsets() {
    use serde_json::json;
    let mut doc: serde_json::Value = serde_json::from_str(include_str!(
        "../../../OVP-Developer-Kit-v4/fixture/project.json"
    ))
    .unwrap();
    let seq = &mut doc["sequences"]["main"];
    seq["tracks"]["a1"] = json!({"name":"Sound","kind":"audio","locked":false,"enabled":true,"mix":{"gainDb":0,"pan":0}});
    seq["trackOrder"] = json!(["v1", "a1"]);
    let mut old = seq["clips"]["opening"].clone();
    old["trackId"] = json!("a1");
    old["source"]["streamId"] = json!("sound");
    old["sourceIn"] = json!({"n":1,"d":2});
    old["length"] = json!(360000);
    seq["clips"]["existing"] = old;
    let streams = &mut doc["assets"]["roll"]["streams"];
    streams["sound"] = json!({"kind":"audio","index":1,"sampleRate":48000,"channels":2,"layout":"stereo",
        "startOffset":{"n":1,"d":2},"timeBase":{"n":1,"d":48000},"duration":{"n":10,"d":1}});
    let project: Project = serde_json::from_value(doc).unwrap();
    let placement = template(&project, "main", "roll").unwrap();
    let inserts: Vec<_> = placement
        .operations
        .iter()
        .map(|op| {
            let Operation::ClipInsert {
                clip,
                mode: EditMode::Place,
                ..
            } = op
            else {
                panic!("Drop can only add clips")
            };
            clip
        })
        .collect();
    assert_eq!(inserts.len(), 2);
    assert_eq!((inserts[0].start, inserts[0].length), (0, 240));
    assert_eq!((inserts[1].start, inserts[1].length), (24_000, 480_000));
    assert_eq!(inserts[0].link_group, inserts[1].link_group);
    // A template is never a license to overwrite an occupied interval.
    let mut check = ovp_domain::ProjectReducer::new(project.clone(), "main").unwrap();
    let error = check.submit(&placement, "human", false, None).unwrap_err();
    assert_eq!(error.code, ErrorCode::Overlap);
    assert_eq!(check.project, project);
    let tx = transaction(&project, "main", "roll").unwrap();
    let mut reducer = ovp_domain::ProjectReducer::new(project, "main").unwrap();
    reducer.submit(&tx, "human", false, None).unwrap();
    let clips = &reducer.project.sequences["main"].clips;
    let added = |lane: &str| {
        clips
            .values()
            .find(|c| c.link_group.is_some() && c.track_id == lane)
            .unwrap()
    };
    let (v, a) = (added("v1"), added("a1"));
    assert_eq!(v.link_group, a.link_group);
    assert_eq!((v.start, v.length), (168, 240));
    assert_eq!((a.start, a.length), (v.start * 2002 + 24000, 480000));
    assert_eq!(a.source_in, WireRational { n: 1, d: 2 });
}
