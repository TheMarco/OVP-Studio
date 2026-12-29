//! P4 SUITE-001: OVP Ecosystem Suite crate — Audacity Studio & NeuralChroma `handoff.schema.json`
//! round-trip bridge, budgeted `job-intent.schema.json` ledger, OpenColorIO `.ocio` config resolver,
//! and sandboxed `plugin.schema.json` out-of-process effect worker host.

pub mod handoff;
pub mod jobs;
pub mod media_import;
pub mod ocio;
pub mod plugin_host;
pub mod portrait;

pub use handoff::{
    build_handoff_return_transaction, export_audacity_stem_handoff,
    export_neuralchroma_plate_handoff, validate_handoff, HandoffExportResult, HandoffImportPlan,
    HandoffManifest, HandoffPayload,
};
pub use jobs::{
    validate_job_intent, JobCurrency, JobEgress, JobInputRef, JobIntent, JobLedger, JobRecord,
    JobState,
};
pub use ocio::{OcioColorspaceInfo, OcioConfig, OcioViewEntry};
pub use plugin_host::{
    execute_process_effect_plugin, load_verified_plugin, validate_plugin_manifest,
    PluginControlSpec, PluginEntry, PluginKind, PluginManifest, PluginPermission, PluginRuntime,
    VerifiedPlugin,
};

#[cfg(test)]
mod tests {
    use super::*;
    use ovp_format::{parse_dto, Project, SCHEMA_VERSION};
    use ovp_plan::SceneRenderer;
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::PathBuf;
    use tempfile::TempDir;

    fn kit_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4")
    }

    // A faded clip with a second microphone live at the same time. Bouncing
    // the whole mix, or applying faders twice, must change the comparison.
    fn add_handoff_audio(proj: &mut Project, root: &std::path::Path) -> ovp_audio::AudioBuffer48k {
        use ovp_format::{ClipFades, ClipSource, Track, TrackKind, TrackMix};
        let mut raw = ovp_audio::AudioBuffer48k::silence(120_000);
        for i in 0..raw.len() {
            raw.left[i] = ((i % 67) as f32 - 29.) / 128.;
            raw.right[i] = ((i % 47) as f32 - 15.) / 128.;
        }
        let uri = "media/mic.wav";
        ovp_audio::write_wav_f32(root.join(uri), &raw).unwrap();
        proj.assets.insert(
            "mic".into(),
            ovp_media::probe_media_asset(root.join(uri), uri, None)
                .unwrap()
                .asset,
        );
        let seq = proj.sequences.get_mut("main").unwrap();
        seq.clips.get_mut("opening").unwrap().link_group = Some("sync".into());
        for id in ["voice", "bed"] {
            seq.track_order.push(id.into());
            seq.tracks.insert(
                id.into(),
                Track {
                    name: id.into(),
                    kind: TrackKind::Audio,
                    enabled: true,
                    locked: false,
                    mix: Some(TrackMix {
                        gain_db: -4.,
                        pan: 0.25,
                    }),
                    extensions: None,
                },
            );
            let mut clip = seq.clips["opening"].clone();
            clip.track_id = id.into();
            clip.name = id.into();
            // The clip is at timeline zero but has a half-second of source
            // preroll. The returned clip must begin at the same sample.
            clip.start = 0;
            clip.length = 48_000;
            clip.source_in = ovp_time::WireRational::from_reduced(1, 2);
            clip.source = ClipSource::Asset {
                asset_id: "mic".into(),
                stream_id: "sound".into(),
            };
            clip.fades = Some(ClipFades {
                head: Some(180),
                tail: Some(240),
            });
            if id == "bed" {
                clip.link_group = None;
            }
            seq.clips.insert(id.into(), clip);
        }
        raw
    }

    fn handoff_fixture() -> (TempDir, Project) {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path();
        let fixture = kit_root().join("fixture");
        let project: Project =
            parse_dto(&fs::read_to_string(fixture.join("project.json")).unwrap()).unwrap();
        fs::create_dir(dir.join("media")).unwrap();
        fs::copy(
            fixture.join("media/numbered.mov"),
            dir.join("media/numbered.mov"),
        )
        .unwrap();
        (tmp, project)
    }

    #[test]
    fn plate_changes_only_the_requested_frame_and_checks_returned_pixels() {
        let (tmp, project) = handoff_fixture();
        let dir = tmp.path();
        let mut renderer = SceneRenderer::new(true).unwrap();
        let export = export_neuralchroma_plate_handoff(
            &project,
            dir,
            &mut renderer,
            "main",
            "main",
            "opening",
            14,
            "touch",
        )
        .unwrap();
        let manifest = std::path::Path::new(&export.manifest_path);
        let input = dir.join("returned.png");
        let plan = || build_handoff_return_transaction(&project, dir, manifest, &input);
        fs::write(&input, b"bad png").unwrap();
        assert!(plan().is_err());
        ovp_plan::write_png_rgba(&input, 1, 1, &[1, 2, 3, 255]).unwrap();
        assert!(plan().is_err());
        assert_eq!(fs::read_dir(dir.join("media/handoffs")).unwrap().count(), 0);
        let seq = &project.sequences["main"];
        let pixels = [255, 0, 0, 255].repeat((seq.width * seq.height) as usize);
        ovp_plan::write_srgb_png(&input, seq.width as u32, seq.height as u32, &pixels).unwrap();
        let edit = plan().unwrap();
        let mut editor = ovp_domain::ProjectReducer::new(project.clone(), "main").unwrap();
        editor
            .submit(&edit.transaction, "human", false, None)
            .unwrap();
        assert_eq!(
            seq.clips["opening"],
            editor.project.sequences["main"].clips["opening"]
        );
        for frame in [13, 14, 15, 143] {
            let mut render = |p| {
                renderer
                    .render_frame_rgba(p, "main", frame, dir, true, None)
                    .unwrap()
                    .0
            };
            let original = render(&project);
            let actual = render(&editor.project);
            if frame == 14 {
                assert!(original != actual);
                assert!(actual
                    .chunks_exact(4)
                    .all(|px| px[0] >= 253 && px[1] <= 2 && px[2] <= 2 && px[3] == 255));
            } else {
                assert!(original == actual, "a retouch changed frame {frame}");
            }
        }
    }

    #[test]
    fn one_frame_movie_handoff_can_be_shorter_than_one_timeline_frame() {
        let (tmp, project) = handoff_fixture();
        let dir = tmp.path();
        let mut renderer = SceneRenderer::new(true).unwrap();
        let export = export_neuralchroma_plate_handoff(
            &project,
            dir,
            &mut renderer,
            "main",
            "main",
            "opening",
            14,
            "patch",
        )
        .unwrap();
        let movie = dir.join("one frame.mov");
        assert!(ovp_media::media_tool("ffmpeg")
            .args(["-v", "error", "-framerate", "60", "-i"])
            .arg(&export.payload_path)
            .args([
                "-frames:v",
                "1",
                "-c:v",
                "prores_ks",
                "-pix_fmt",
                "yuv422p10le"
            ])
            .arg(&movie)
            .status()
            .unwrap()
            .success());
        let plan = build_handoff_return_transaction(
            &project,
            dir,
            std::path::Path::new(&export.manifest_path),
            &movie,
        )
        .unwrap();
        let mut editor = ovp_domain::ProjectReducer::new(project, "main").unwrap();
        editor
            .submit(&plan.transaction, "human", false, None)
            .unwrap();
        let patch = editor.project.sequences["main"]
            .clips
            .values()
            .find(|c| c.track_id.starts_with("retouch_"))
            .unwrap();
        assert_eq!((patch.start, patch.length), (14, 1));
        renderer
            .render_frame_rgba(&editor.project, "main", 14, dir, true, None)
            .unwrap();
    }

    #[test]
    fn handoff_rejects_a_forged_manifest_or_changed_target_and_preserves_color() {
        let (tmp, proj) = handoff_fixture();
        let proj_work = tmp.path().to_owned();
        let mut renderer = SceneRenderer::new(true).unwrap();
        assert!(export_neuralchroma_plate_handoff(
            &proj,
            &proj_work,
            &mut renderer,
            "main",
            "main",
            "opening",
            0,
            "../escape"
        )
        .is_err());
        assert!(!proj_work.join("escape").exists());
        let plate_exp = export_neuralchroma_plate_handoff(
            &proj,
            &proj_work,
            &mut renderer,
            "main",
            "main",
            "opening",
            0,
            "req_nc_01",
        )
        .unwrap();
        assert!(PathBuf::from(&plate_exp.payload_path).exists());
        assert!(PathBuf::from(&plate_exp.manifest_path).exists());

        let mut forged = plate_exp.manifest.clone();
        forged.input_hash = "a".repeat(64);
        let forged_path = tmp.path().join("modified.json");
        fs::write(&forged_path, serde_json::to_vec(&forged).unwrap()).unwrap();
        assert!(build_handoff_return_transaction(
            &proj,
            &proj_work,
            &forged_path,
            &PathBuf::from(&plate_exp.payload_path)
        )
        .is_err());
        assert!(!proj_work.join("media/handoffs").exists());
        let ret_plan = build_handoff_return_transaction(
            &proj,
            &proj_work,
            &PathBuf::from(&plate_exp.manifest_path),
            &PathBuf::from(&plate_exp.payload_path),
        )
        .unwrap();
        let mut editor = ovp_domain::ProjectReducer::new(proj.clone(), "main").unwrap();
        editor
            .submit(&ret_plan.transaction, "human", false, None)
            .unwrap();
        let mut render = |p| {
            renderer
                .render_frame_rgba(p, "main", 0, &proj_work, true, None)
                .unwrap()
                .0
        };
        let original = render(&proj);
        let returned = render(&editor.project);
        assert_eq!(original.len(), returned.len());
        let worst = original
            .iter()
            .zip(&returned)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(
            worst <= 2,
            "an unchanged sRGB plate shifted by {worst} code values"
        );
        let mut later = proj.clone();
        later.revision += 1;
        later.name.push_str(" renamed");
        let retry = |project: &ovp_format::Project| {
            build_handoff_return_transaction(
                project,
                &proj_work,
                std::path::Path::new(&plate_exp.manifest_path),
                std::path::Path::new(&plate_exp.payload_path),
            )
        };
        assert_eq!(
            retry(&later).unwrap().transaction.base_revision,
            later.revision
        );
        later
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap()
            .length -= 1;
        assert!(retry(&later).is_err());
    }

    #[test]
    fn audio_handoff_is_dry_and_keeps_the_original_mix() {
        let (tmp, mut proj) = handoff_fixture();
        let proj_work = tmp.path().to_owned();
        let mut renderer = SceneRenderer::new(true).unwrap();
        assert!(export_audacity_stem_handoff(
            &proj,
            &proj_work,
            &mut renderer,
            "main",
            "main",
            "opening",
            "no_linked_sound",
            0,
            0
        )
        .is_err());
        let raw = add_handoff_audio(&mut proj, &proj_work);
        let with_handles = export_audacity_stem_handoff(
            &proj,
            &proj_work,
            &mut renderer,
            "main",
            "main",
            "opening",
            "via_video",
            30_000,
            30_000,
        )
        .unwrap();
        assert_eq!(with_handles.manifest.clip_id, "voice");
        assert!(matches!(
            with_handles.manifest.payload,
            HandoffPayload::Audio {
                first_sample: 0,
                pre_roll_samples: 24_000,
                post_roll_samples: 30_000,
                ..
            }
        ));
        let dry = ovp_media::decode_audio_48k(&with_handles.payload_path, 0).unwrap();
        assert!(dry.left == raw.left[..102_000]);
        assert!(dry.right == raw.right[..102_000]);
        let clean = build_handoff_return_transaction(
            &proj,
            &proj_work,
            PathBuf::from(&with_handles.manifest_path).as_path(),
            PathBuf::from(&with_handles.payload_path).as_path(),
        )
        .unwrap();
        let mut editor = ovp_domain::ProjectReducer::new(proj.clone(), "main").unwrap();
        editor
            .submit(&clean.transaction, "human", false, None)
            .unwrap();
        let mix = |p: &Project| {
            ovp_media::mix_sequence_from_files(p, "main", 0, 48_000, &proj_work)
                .unwrap()
                .0
        };
        let before = mix(&proj);
        let after = mix(&editor.project);
        assert!(before.left == after.left);
        assert!(before.right == after.right);
        let mut fast = proj.clone();
        fast.sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("voice")
            .unwrap()
            .speed
            .n = 2;
        assert!(export_audacity_stem_handoff(
            &fast,
            &proj_work,
            &mut renderer,
            "main",
            "main",
            "voice",
            "retimed",
            0,
            0
        )
        .is_err());
    }

    #[test]
    fn audio_handoff_pads_short_takes_and_preserves_each_edit() {
        let (tmp, mut proj) = handoff_fixture();
        let proj_work = tmp.path().to_owned();
        let mut renderer = SceneRenderer::new(true).unwrap();
        add_handoff_audio(&mut proj, &proj_work);
        let stem = export_audacity_stem_handoff(
            &proj,
            &proj_work,
            &mut renderer,
            "main",
            "main",
            "voice",
            "req_audio_01",
            0,
            0,
        )
        .unwrap();
        let short = ovp_media::decode_audio_48k_window(&stem.payload_path, 0, 0, 1024).unwrap();
        let manifest = std::path::Path::new(&stem.manifest_path);
        let mut bad = short.clone();
        bad.right[999] = f32::NAN;
        let path = proj_work.join("invalid.wav");
        ovp_audio::write_wav_f32(&path, &bad).unwrap();
        assert_eq!(
            build_handoff_return_transaction(&proj, &proj_work, manifest, &path)
                .unwrap_err()
                .code,
            ovp_format::ErrorCode::InvalidInput
        );
        let path = proj_work.join("mono.wav");
        assert!(ovp_media::media_tool("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&stem.payload_path)
            .args(["-ac", "1"])
            .arg(&path)
            .status()
            .unwrap()
            .success());
        assert_eq!(
            build_handoff_return_transaction(&proj, &proj_work, manifest, &path)
                .unwrap_err()
                .code,
            ovp_format::ErrorCode::StreamType
        );
        assert_eq!(
            fs::read_dir(proj_work.join("media/handoffs"))
                .unwrap()
                .count(),
            0
        );
        ovp_audio::write_wav_f32(&stem.payload_path, &short).unwrap();
        let stem_plan = build_handoff_return_transaction(
            &proj,
            &proj_work,
            std::path::Path::new(&stem.manifest_path),
            std::path::Path::new(&stem.payload_path),
        )
        .unwrap();
        assert!(stem_plan.trimmed_samples.unwrap() > 1024);
        let staged_path = |plan: &HandoffImportPlan| match &plan.transaction.operations[0] {
            ovp_format::Operation::AssetAdd { asset, .. } => proj_work.join(&asset.uri),
            _ => panic!("missing returned media"),
        };
        let first_path = staged_path(&stem_plan);
        let returned = ovp_media::decode_audio_48k(&first_path, 0).unwrap();
        assert_eq!(returned.len() as i64, stem_plan.trimmed_samples.unwrap());
        assert!(returned.left[1024..].iter().all(|&x| x == 0.));

        let import = || {
            build_handoff_return_transaction(
                &proj,
                &proj_work,
                std::path::Path::new(&stem.manifest_path),
                std::path::Path::new(&stem.payload_path),
            )
            .unwrap()
        };
        assert_eq!(import().transaction, stem_plan.transaction);
        let mut edited = short.clone();
        edited.left[0] = if short.left[0] > 0. { -0.25 } else { 0.25 };
        ovp_audio::write_wav_f32(&stem.payload_path, &edited).unwrap();
        let revised = import();
        assert_ne!(revised.new_asset_id, stem_plan.new_asset_id);
        assert_ne!(
            revised.transaction.transaction_id,
            stem_plan.transaction.transaction_id
        );
        assert!(ovp_format::is_valid_id(&revised.transaction.transaction_id));
        assert!(ovp_format::is_valid_id(&revised.new_asset_id));
        assert_eq!(revised.transaction, import().transaction);
        let second_path = staged_path(&revised);
        assert_ne!(first_path, second_path);
        assert!(ovp_media::decode_audio_48k(&first_path, 0).unwrap().left == returned.left);
        assert_ne!(
            ovp_media::decode_audio_48k(&second_path, 0).unwrap().left[0],
            returned.left[0]
        );
    }

    #[test]
    fn jobs_and_ocio_end_to_end() {
        let tmp = TempDir::new().unwrap();
        let proj_work = tmp.path().join("work_proj");
        fs::create_dir_all(&proj_work).unwrap();
        // Budgeted Job Ledger: idempotency prevents double spend & remote egress gate enforced
        let mut ledger = JobLedger::open(&proj_work, 1_000_000).unwrap();
        let remote_intent = JobIntent {
            provider_id: "neuralchroma".into(),
            action: "plate.relight".into(),
            inputs: vec![],
            settings: BTreeMap::new(),
            revision: 0,
            max_cost_micros: 500_000,
            currency: JobCurrency::USD,
            egress: JobEgress::Remote,
        };
        assert_eq!(
            ledger
                .submit(remote_intent.clone(), 250_000)
                .unwrap_err()
                .code,
            ovp_format::ErrorCode::PermissionDenied
        );
        ledger.set_policy(1_000_000, true).unwrap();
        let (rec1, dup1) = ledger.submit(remote_intent.clone(), 250_000).unwrap();
        assert!(!dup1);
        let (rec2, dup2) = ledger.submit(remote_intent, 250_000).unwrap();
        assert!(dup2);
        assert_eq!(rec1.job_id, rec2.job_id);
        assert!(ledger.complete(&rec1.job_id, 200_000, None).is_err());
        ledger
            .approve(
                &rec1.job_id,
                &rec1.idempotency_key,
                250_000,
                chrono::Utc::now().timestamp() + 120,
            )
            .unwrap();
        ledger.start(&rec1.job_id).unwrap();
        ledger
            .complete(&rec1.job_id, 200_000, Some("media/relit.png".into()))
            .unwrap();
        assert_eq!(ledger.total_spent_micros(), 200_000);

        // OpenColorIO .ocio config loader + SHA-256 verification + 3D LUT resolution
        let ocio_dir = tmp.path().join("ocio_cfg");
        fs::create_dir_all(ocio_dir.join("luts")).unwrap();
        fs::write(
            ocio_dir.join("luts/view.cube"),
            "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n",
        )
        .unwrap();
        let ocio_file = ocio_dir.join("config.ocio");
        fs::write(
            &ocio_file,
            "ocio_profile_version: 2\nsearch_path: luts\nroles:\n  scene_linear: Linear Rec.709\ndisplays:\n  Rec709:\n    - !<View> {name: Studio SDR, colorspace: OutRec709}\ncolorspaces:\n  - !<ColorSpace>\n    name: OutRec709\n    from_reference: !<FileTransform> {src: view.cube}\n",
        )
        .unwrap();
        let cfg = OcioConfig::load(&ocio_file, None).unwrap();
        let lut = cfg
            .resolve_view_lut("Rec709", "Studio SDR")
            .unwrap()
            .unwrap();
        assert_eq!(lut.size, 2);
    }

    // The process sandbox is supported only on macOS and Linux. Linux runners
    // must enable unprivileged namespaces to run the sandbox fixture.
    #[cfg(target_os = "macos")]
    #[test]
    fn native_worker_roundtrip() {
        let tmp = TempDir::new().unwrap();
        let plug_dir = tmp.path().join("plug_invert");
        fs::create_dir_all(&plug_dir).unwrap();
        let manifest = PluginManifest {
            api_version: SCHEMA_VERSION.into(),
            id: "studio.invert.alpha".into(),
            version: "1.0.0".into(),
            name: "RGB Invert".into(),
            license: "MIT".into(),
            kind: PluginKind::Effect,
            permissions: vec![PluginPermission::FrameRead, PluginPermission::FrameWrite],
            entry: PluginEntry {
                runtime: PluginRuntime::Process,
                component: "worker".into(),
            },
            controls: BTreeMap::new(),
        };
        fs::write(
            plug_dir.join("plugin.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
        let worker_path = plug_dir.join("worker");
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/test_worker.c");
        assert!(std::process::Command::new("cc")
            .arg(source)
            .arg("-o")
            .arg(&worker_path)
            .status()
            .unwrap()
            .success());
        let verified = load_verified_plugin(&plug_dir, None).unwrap();
        let out = execute_process_effect_plugin(
            &verified,
            2,
            1,
            &[10, 20, 30, 255, 255, 0, 128, 255],
            &BTreeMap::new(),
            5000,
        )
        .unwrap();
        assert_eq!(out, vec![245, 235, 225, 255, 0, 255, 127, 255]);
    }
}
