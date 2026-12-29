//! Pure OVP v4 domain engine: validation, 34-operation atomic reducer,
//! RFC 6901 patch diffing, and 5-intent editorial compiler.

pub mod conform;
pub mod diff;
pub mod intent;
pub mod motion;
pub mod reducer;
pub mod routing;
pub mod semantic;
pub mod shader;
pub mod subtitles;
pub mod validate;

pub use diff::{changed_paths, json_equal, json_patches, read_pointer, write_pointer, PatchEntry};
pub use intent::{compile_intent, CompiledChange, CompiledIntent};
pub use reducer::{apply_operation, validate_transaction_header, ProjectReducer};
pub use validate::{
    builtin_param_keys, clip_end, clip_handle, eval_param, param_spec, parse_param_value,
    sample_curve, sequence_duration, track_rate, validate_project, validate_project_with_plugins,
};

#[cfg(test)]
mod tests {
    use super::*;
    use ovp_format::*;
    use ovp_time::{Rational, WireRational};
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    #[test]
    fn sample_curve_preserves_hold_and_incoming_keys() {
        let keys: Vec<_> = (0..2048)
            .map(|i| Keyframe {
                at: 10 * i,
                value: i as f64,
                generated: false,
                to_next: if i % 2 == 0 {
                    Interpolation::Hold
                } else {
                    Interpolation::Linear
                },
            })
            .collect();
        assert_eq!(sample_curve(&keys, -1), (0.0, Interpolation::Hold));
        assert_eq!(sample_curve(&keys, 10009), (1000.0, Interpolation::Hold));
        assert_eq!(sample_curve(&keys, 10010), (1001.0, Interpolation::Linear));
        assert_eq!(sample_curve(&keys, 10015), (1001.5, Interpolation::Linear));
        assert_eq!(sample_curve(&keys, 20471), (2047.0, Interpolation::Hold));
    }

    fn kit_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4")
    }

    fn base_project() -> Project {
        parse_dto(&std::fs::read_to_string(kit_root().join("fixture/project.json")).unwrap())
            .unwrap()
    }

    fn load_tx(rel: &str) -> Transaction {
        parse_dto(&std::fs::read_to_string(kit_root().join(rel)).unwrap()).unwrap()
    }

    fn tx(id: &str, rev: i64, ops: Vec<Operation>) -> Transaction {
        Transaction {
            api_version: SCHEMA_VERSION.into(),
            project_id: "film".into(),
            branch_id: "main".into(),
            base_revision: rev,
            transaction_id: id.into(),
            description: "test edit".into(),
            operations: ops,
        }
    }

    #[test]
    fn malformed_track_order_is_rejected_before_insertion() {
        let base = base_project();
        let mut sequence = base.sequences["main"].clone();
        let track = sequence.tracks.values().next().unwrap().clone();
        sequence.track_order.clear();
        let batch = tx(
            "bad_order",
            0,
            vec![
                Operation::SequenceAdd {
                    sequence_id: "second".into(),
                    sequence,
                },
                Operation::TrackAdd {
                    sequence_id: "second".into(),
                    track_id: "new".into(),
                    track,
                    index: 1,
                },
            ],
        );
        let mut reducer = ProjectReducer::new(base.clone(), "main").unwrap();
        assert_eq!(
            reducer
                .submit(&batch, "human", false, None)
                .unwrap_err()
                .code,
            ErrorCode::InvalidOrder
        );
        assert_eq!(reducer.project, base);
    }

    #[test]
    fn sequence_settings_respects_marks_locks_and_transaction_version() {
        let mut base = base_project();
        base.schema_version = V5_SCHEMA_VERSION.into();
        let seq = base.sequences.get_mut("main").unwrap();
        seq.clips.clear();
        seq.markers.clear();
        seq.transitions.clear();
        let mut edit = tx(
            "settings",
            0,
            vec![Operation::SequenceSettings {
                sequence_id: "main".into(),
                fps: WireRational::new(25, 1).unwrap(),
                width: None,
                height: None,
            }],
        );
        let apply = |p: &Project, t: &Transaction| {
            ProjectReducer::reduce_snapshot(p, "main", t, "human", false, None)
        };
        assert_eq!(
            apply(&base, &edit).unwrap_err().code,
            ErrorCode::SchemaInvalid
        );
        edit.api_version = V5_SCHEMA_VERSION.into();
        let updated = apply(&base, &edit).unwrap().0;
        assert_eq!(
            updated.sequences["main"].width,
            base.sequences["main"].width
        );
        assert_eq!(updated.sequences["main"].fps.n, 25);
        let mut locked = base.clone();
        locked
            .sequences
            .get_mut("main")
            .unwrap()
            .tracks
            .get_mut("v1")
            .unwrap()
            .locked = true;
        assert_eq!(
            apply(&locked, &edit).unwrap_err().code,
            ErrorCode::TrackLocked
        );
        let mut marked = base.clone();
        marked.sequences.get_mut("main").unwrap().markers.insert(
            "cue".into(),
            Marker {
                label: "Cue".into(),
                kind: MarkerKind::Note,
                frame: 12,
                length: 1,
            },
        );
        assert_eq!(apply(&marked, &edit).unwrap_err().code, ErrorCode::InUse);
        let mut partial = edit.clone();
        if let Operation::SequenceSettings { width, .. } = &mut partial.operations[0] {
            *width = Some(1920);
        }
        assert_eq!(
            apply(&base, &partial).unwrap_err().code,
            ErrorCode::SchemaInvalid
        );
        base.schema_version = SCHEMA_VERSION.into();
        assert_eq!(
            apply(&base, &edit).unwrap_err().code,
            ErrorCode::UnsupportedFeature
        );
    }

    #[test]
    fn schema_limits_count_characters_and_malformed_batches_fail_first() {
        let mut base = base_project();
        base.name = "é".repeat(4096);
        validate_project(&base).unwrap();
        let mut invalid = base.clone();
        invalid
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap()
            .name = "a".repeat(4097);
        assert_eq!(
            validate_project(&invalid).unwrap_err().code,
            ErrorCode::SchemaInvalid
        );
        let mut op = serde_json::json!({"op":"clip.link","clipId":"opening","sequenceId":"main"});
        assert!(serde_json::from_value::<Operation>(op.clone()).is_err());
        op["linkGroup"] = serde_json::Value::Null;
        assert!(serde_json::from_value::<Operation>(op).is_ok());
        let bad = tx(
            "schema_first",
            99,
            vec![Operation::ClipRename {
                sequence_id: "main".into(),
                clip_id: "missing".into(),
                name: "x".repeat(4097),
            }],
        );
        let mut reducer = ProjectReducer::new(base, "main").unwrap();
        assert_eq!(
            reducer.submit(&bad, "human", false, None).unwrap_err().code,
            ErrorCode::SchemaInvalid
        );
    }

    #[test]
    fn rehearsal_sequence_digests_match_python_oracle_exactly() {
        let reh: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(kit_root().join("evidence/rehearsal.json")).unwrap(),
        )
        .unwrap();

        let mut model = ProjectReducer::new(base_project(), "main").unwrap();
        let trim = load_tx("fixture/trim.json");
        let r1 = model.submit(&trim, "assistant", false, None).unwrap();
        assert_eq!(
            r1.result_digest,
            reh["firstApproval"]["receipt"]["resultDigest"]
                .as_str()
                .unwrap()
        );
        assert_eq!(r1.paths, vec!["/sequences/main/clips/opening/length"]);

        let extend = load_tx("fixture/extend.json");
        let r2 = model.submit(&extend, "human", false, None).unwrap();
        assert_eq!(
            r2.result_digest,
            reh["laterEdit"]["resultDigest"].as_str().unwrap()
        );

        let mut grade = load_tx("examples/grade.json");
        grade.base_revision = 2;
        let r3 = model.submit(&grade, "assistant", false, None).unwrap();
        assert_eq!(
            r3.result_digest,
            reh["secondApproval"]["receipt"]["resultDigest"]
                .as_str()
                .unwrap()
        );
    }

    #[test]
    fn non_destructive_curves_head_ripple_at_zero_and_crop() {
        let mut m = ProjectReducer::new(base_project(), "main").unwrap();
        m.submit(&load_tx("fixture/trim.json"), "human", false, None)
            .unwrap();
        m.submit(&load_tx("examples/grade.json"), "human", false, None)
            .unwrap();
        m.submit(
            &tx(
                "sp",
                2,
                vec![Operation::ClipSplit {
                    sequence_id: "main".into(),
                    clip_id: "opening".into(),
                    at: 48,
                    right_id: "second".into(),
                }],
            ),
            "human",
            false,
            None,
        )
        .unwrap();
        // Pull 10 frames of unused head handle at frame 0 in ripple mode!
        m.submit(
            &tx(
                "hr",
                3,
                vec![Operation::ClipTrim {
                    sequence_id: "main".into(),
                    clip_id: "opening".into(),
                    edge: EditEdge::Head,
                    to: None,
                    delta: Some(-10),
                    mode: EditMode::Ripple,
                }],
            ),
            "human",
            false,
            None,
        )
        .unwrap();
        let s = &m.project.sequences["main"];
        assert_eq!(s.clips["opening"].start, 0);
        assert_eq!(s.clips["opening"].length, 58);
        assert_eq!(s.clips["second"].start, 58);
        let keys = &s.clips["opening"].effects["light"].params["stops"]["keys"];
        assert_eq!(keys[0]["at"], 10);
        assert_eq!(keys[1]["at"], 58);

        // Place mode cannot move start below 0
        let err = m
            .submit(
                &tx(
                    "bad_place",
                    4,
                    vec![Operation::ClipTrim {
                        sequence_id: "main".into(),
                        clip_id: "opening".into(),
                        edge: EditEdge::Head,
                        to: None,
                        delta: Some(-1),
                        mode: EditMode::Place,
                    }],
                ),
                "human",
                false,
                None,
            )
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::NumberRange);

        // Core crop rejects overlapping animated left+right >= 1
        let bad_crop = Effect {
            effect_type: "core.crop".into(),
            version: "1.0.0".into(),
            enabled: true,
            params: BTreeMap::from([
                (
                    "left".into(),
                    serde_json::json!({"keys": [{"at": 0, "value": 0.2, "toNext": "linear"}, {"at": 20, "value": 0.7, "toNext": "hold"}]}),
                ),
                ("right".into(), serde_json::json!(0.35)),
                ("top".into(), serde_json::json!(0.0)),
                ("bottom".into(), serde_json::json!(0.0)),
            ]),
            package_hash: None,
        };
        let err = m
            .submit(
                &tx(
                    "bad_crop",
                    4,
                    vec![Operation::EffectPut {
                        sequence_id: "main".into(),
                        clip_id: "opening".into(),
                        effect_id: "c1".into(),
                        effect: bad_crop,
                        index: 1,
                    }],
                ),
                "human",
                false,
                None,
            )
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidCurve);
    }

    #[test]
    fn sequence_time_10000_clips_bounded_receipt() {
        measure_large_edit();
    }

    #[test]
    #[ignore = "timing gate runs separately, without parallel compilers or tests"]
    fn sequence_time_10000_clips_performance() {
        let elapsed_ms = measure_large_edit();
        assert!(
            elapsed_ms < 5000,
            "10k clip sequence.time took {elapsed_ms} ms"
        );
    }

    fn measure_large_edit() -> u128 {
        let mut p = base_project();
        let s = p.sequences.get_mut("main").unwrap();
        let src = s.clips.remove("opening").unwrap();
        let v2 = s.tracks["v1"].clone();
        s.tracks.insert("v2".into(), v2);
        s.track_order.push("v2".into());
        for i in 0..10_000_i64 {
            let mut c = src.clone();
            c.length = 1;
            c.track_id = if i % 2 == 0 { "v1".into() } else { "v2".into() };
            c.start = i / 2;
            s.clips.insert(format!("shot{i}"), c);
        }
        let mut m = ProjectReducer::new(p, "main").unwrap();
        let start = std::time::Instant::now();
        let rc = m
            .submit(
                &tx(
                    "rm0",
                    0,
                    vec![Operation::SequenceTime {
                        sequence_id: "main".into(),
                        mode: TimeMode::Remove,
                        at_frame: 0,
                        frame_count: 1,
                    }],
                ),
                "human",
                false,
                None,
            )
            .unwrap();
        let elapsed_ms = start.elapsed().as_millis();
        assert_eq!(m.project.sequences["main"].clips.len(), 9998);
        assert_eq!(rc.path_count, Some(10_000));
        assert_eq!(rc.paths.len(), 128);
        elapsed_ms
    }

    fn linked_interview() -> Project {
        let mut p = base_project();
        let s = p.sequences.get_mut("main").unwrap();
        s.fps = WireRational::from_reduced(30000, 1001);
        s.tracks.insert(
            "a".into(),
            Track {
                name: "A".into(),
                kind: TrackKind::Audio,
                locked: false,
                enabled: true,
                mix: Some(TrackMix {
                    gain_db: 0.0,
                    pan: 0.0,
                }),
                extensions: None,
            },
        );
        s.track_order.push("a".into());
        p.assets.get_mut("roll").unwrap().streams.insert(
            "a".into(),
            Stream::Audio {
                index: 1,
                time_base: WireRational::from_reduced(1, 48000),
                duration: WireRational::from_reduced(1001, 100),
                sample_rate: 48000,
                channels: 2,
                layout: "stereo".into(),
                start_offset: None,
                sample_count: Some(480_480),
            },
        );
        let s = p.sequences.get_mut("main").unwrap();
        let c = s.clips.get_mut("opening").unwrap();
        c.link_group = Some("g".into());
        c.length = 10;
        let mut line = c.clone();
        line.track_id = "a".into();
        line.source = ClipSource::Asset {
            asset_id: "roll".into(),
            stream_id: "a".into(),
        };
        line.length = 16016;
        s.clips.insert("line".into(), line);
        p
    }

    #[test]
    fn timeline_batches_reject_locked_malformed_and_nested_edits_atomically() {
        let mut p = linked_interview();
        let mut picture = p.sequences["main"].clips["opening"].clone();
        let mut sound = p.sequences["main"].clips["line"].clone();
        picture.start = 10;
        sound.start = 16016;
        let place = TimelineEdit::Place {
            clip_id: "more_pic".into(),
            clip: Box::new(picture),
        };
        let audio = TimelineEdit::Place {
            clip_id: "more_snd".into(),
            clip: Box::new(sound),
        };
        let lift = |id: &str| TimelineEdit::Lift { clip_id: id.into() };
        let batch = |entries| Operation::SequenceEditMany {
            sequence_id: "main".into(),
            entries,
        };
        let mut plan = tx("batch", 0, vec![batch(vec![place.clone(), audio.clone()])]);
        assert!(validate_transaction_header(&plan).is_err());
        assert_eq!(
            apply_operation(&mut p, &plan.operations[0])
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedFeature
        );
        p.schema_version = V5_SCHEMA_VERSION.into();
        plan.api_version = V5_SCHEMA_VERSION.into();
        validate_transaction_header(&plan).unwrap();
        p.sequences
            .get_mut("main")
            .unwrap()
            .tracks
            .get_mut("a")
            .unwrap()
            .locked = true;
        let mut reducer = ProjectReducer::new(p.clone(), "main").unwrap();
        for (entries, expected) in [
            (vec![place.clone(), audio], ErrorCode::TrackLocked),
            (vec![lift("opening"), lift("line")], ErrorCode::TrackLocked),
            (vec![place.clone(), place], ErrorCode::IdReuse),
            (vec![lift("opening"), lift("opening")], ErrorCode::NotFound),
            (vec![], ErrorCode::SchemaInvalid),
            (vec![lift("opening"); 501], ErrorCode::SchemaInvalid),
        ] {
            plan.operations = vec![batch(entries)];
            assert_eq!(
                reducer
                    .submit(&plan, "human", false, None)
                    .unwrap_err()
                    .code,
                expected
            );
            assert_eq!(reducer.project, p);
        }
        plan.operations = vec![batch(vec![lift("opening")])];
        let mut raw = serde_json::to_value(plan).unwrap();
        for invalid in [
            serde_json::json!({"op":"sequence.editMany","sequenceId":"main","entries":[]}),
            serde_json::json!({"op":"track.lock","trackId":"a","locked":false}),
            serde_json::json!({"op":"clip.lift","clipId":"line","sequenceId":"other"}),
            serde_json::json!({"op":"clip.lift","clipId":"opening","mode":"ripple"}),
        ] {
            raw["operations"][0]["entries"][0] = invalid;
            assert!(reducer::validate_transaction_value(&raw).is_err());
            assert!(serde_json::from_value::<Transaction>(raw.clone()).is_err());
        }
    }

    #[test]
    fn linked_split_at_mic_change_preserves_each_side_and_avoids_existing_groups() {
        let mut p = linked_interview();
        let clips = &mut p.sequences.get_mut("main").unwrap().clips;
        for clip in clips.values_mut() {
            clip.link_group = Some("split_cut".into());
        }
        let mut second = clips["line"].clone();
        second.start = 1601; // frame one at 30000/1001
        second.length -= second.start;
        clips.get_mut("line").unwrap().length = second.start;
        clips.insert("newmic".into(), second);
        let split = compile_intent(
            &p,
            "cut",
            &EditorialIntent::SplitLinked {
                sequence_id: "main".into(),
                clip_id: "opening".into(),
                at_frame: 1,
                right_ids: BTreeMap::from([("opening".into(), "next".into())]),
            },
            "main",
        )
        .unwrap();
        let mut m = ProjectReducer::new(p, "main").unwrap();
        m.submit(&split.transaction, "human", false, None).unwrap();
        let clips = &m.project.sequences["main"].clips;
        assert_eq!(clips["line"].link_group, clips["opening"].link_group);
        assert_ne!(clips["newmic"].link_group, clips["line"].link_group);
        assert_eq!(clips["newmic"].link_group, clips["next"].link_group);
        assert_eq!(clips["newmic"].start, 1601);
        let lift = compile_intent(
            &m.project,
            "lift",
            &EditorialIntent::RemoveLinked {
                sequence_id: "main".into(),
                clip_id: "next".into(),
                mode: RemoveMode::Lift,
            },
            "main",
        )
        .unwrap();
        m.submit(&lift.transaction, "human", false, None).unwrap();
        let kept = &m.project.sequences["main"].clips;
        assert_eq!(kept.len(), 2);
        assert_eq!(kept["opening"].length, 1);
        assert_eq!(kept["line"].length, 1601);
    }

    #[test]
    fn all_five_intents_compile_and_commit_cleanly() {
        let p = linked_interview();

        // 1. trim.linked (deltaFrames at frame 0)
        let c1 = compile_intent(
            &p,
            "i1",
            &EditorialIntent::TrimLinked {
                sequence_id: "main".into(),
                clip_id: "opening".into(),
                edge: EditEdge::Head,
                to_frame: None,
                delta_frames: Some(-2),
                mode: Some(EditMode::Ripple),
            },
            "main",
        )
        .unwrap();
        assert_eq!(c1.preview.status, ReceiptStatus::Valid);

        // 2. move.linked
        let c2 = compile_intent(
            &p,
            "i2",
            &EditorialIntent::MoveLinked {
                sequence_id: "main".into(),
                clip_id: "opening".into(),
                to_start_frame: 5,
                target_track_id: None,
            },
            "main",
        )
        .unwrap();
        assert_eq!(c2.changes[0].after, 8008);
        assert_eq!(c2.changes[1].after, 5);

        // 3. split.linked -> commit
        let mut m = ProjectReducer::new(p, "main").unwrap();
        let c3 = compile_intent(
            &m.project,
            "i3",
            &EditorialIntent::SplitLinked {
                sequence_id: "main".into(),
                clip_id: "opening".into(),
                at_frame: 5,
                right_ids: BTreeMap::from([
                    ("opening".into(), "opening_r".into()),
                    ("line".into(), "line_r".into()),
                ]),
            },
            "main",
        )
        .unwrap();
        m.submit(&c3.transaction, "human", false, None).unwrap();
        assert_eq!(m.project.sequences["main"].clips["line_r"].start, 8008);

        let clips = &m.project.sequences["main"].clips;
        assert_eq!(clips["opening"].link_group.as_deref(), Some("g"));
        assert_eq!(clips["line"].link_group, clips["opening"].link_group);
        assert_ne!(clips["opening_r"].link_group, clips["opening"].link_group);
        assert!(clips["opening_r"].link_group.is_some());
        assert_eq!(clips["line_r"].link_group, clips["opening_r"].link_group);

        // 4. Roll directly after the split, without manual relinking.
        let c4 = compile_intent(
            &m.project,
            "i4",
            &EditorialIntent::RollCut {
                sequence_id: "main".into(),
                left_clip_id: "opening".into(),
                right_clip_id: "opening_r".into(),
                to_frame: 7,
                include_linked: Some(true),
            },
            "main",
        )
        .unwrap();
        m.submit(&c4.transaction, "human", false, None).unwrap();
        assert_eq!(m.project.sequences["main"].clips["line"].length, 11211);

        // 5. remove.linked (ripple)
        let c5 = compile_intent(
            &m.project,
            "i5",
            &EditorialIntent::RemoveLinked {
                sequence_id: "main".into(),
                clip_id: "opening".into(),
                mode: RemoveMode::Ripple,
            },
            "main",
        )
        .unwrap();
        m.submit(&c5.transaction, "human", false, None).unwrap();
        assert_eq!(m.project.sequences["main"].clips["opening_r"].start, 0);
        assert_eq!(m.project.sequences["main"].clips["line_r"].start, 0);
        assert_eq!(Rational::new(1, 1), Ok(Rational::ONE));
    }
}
