//! P4 SUITE-001: OVP Ecosystem Suite crate — Audacity Studio & NeuralChroma `handoff.schema.json`
//! round-trip bridge, budgeted `job-intent.schema.json` ledger, OpenColorIO `.ocio` config resolver,
//! and sandboxed `plugin.schema.json` out-of-process effect worker host.

pub mod handoff;
pub mod jobs;
pub mod media_import;
pub mod ocio;
pub mod plugin_host;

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

    #[test]
    fn p4_handoff_jobs_and_ocio_end_to_end() {
        let tmp = TempDir::new().unwrap();
        let fixture_dir = kit_root().join("fixture");
        let proj: Project =
            parse_dto(&fs::read_to_string(fixture_dir.join("project.json")).unwrap()).unwrap();

        // 1. NeuralChroma plate handoff export & verified derived-provenance return transaction
        let mut renderer = SceneRenderer::new(true).unwrap();
        let proj_work = tmp.path().join("work_proj");
        fs::create_dir_all(proj_work.join("media")).unwrap();
        fs::copy(
            fixture_dir.join("media/numbered.mov"),
            proj_work.join("media/numbered.mov"),
        )
        .unwrap();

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
        assert_eq!(ret_plan.transaction.operations.len(), 2);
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
        let stem = export_audacity_stem_handoff(
            &proj,
            &proj_work,
            &mut renderer,
            "main",
            "main",
            "opening",
            "req_audio_01",
            0,
            0,
        )
        .unwrap();
        let short = ovp_media::decode_audio_48k_window(&stem.payload_path, 0, 0, 1024).unwrap();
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
        assert_eq!(
            ovp_media::decode_audio_48k(&first_path, 0).unwrap().left,
            returned.left
        );
        assert_ne!(
            ovp_media::decode_audio_48k(&second_path, 0).unwrap().left[0],
            returned.left[0]
        );

        // 2. Budgeted Job Ledger: idempotency prevents double spend & remote egress gate enforced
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

        // 3. OpenColorIO .ocio config loader + SHA-256 verification + 3D LUT resolution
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
