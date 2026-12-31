use super::*;

fn runtime(root: &Path) -> Runtime {
    Runtime {
        root: root.join("Help test"),
        helper: std::env::current_exe().unwrap(),
        current: Mutex::new(None),
    }
}

#[test]
fn terms_pinned_and_denied_before_any_file_or_network_access() {
    let temp = tempfile::tempdir().unwrap();
    let local = runtime(temp.path());
    let model = local.info().model;
    assert_eq!(model.license_sha256, hex::encode(Sha256::digest(LICENSE)));
    assert!(model
        .url
        .starts_with("https://huggingface.co/LiquidAI/LFM3-1.7B-GGUF/resolve/"));
    assert!(model.url.ends_with(&format!("/{}", model.file)));
    assert_eq!(model.sha256.len(), 64);
    assert_eq!(model.bytes, 1_099_627_808);
    assert!(local.install("").unwrap_err().contains("accept"));
    assert!(local.install("old terms").unwrap_err().contains("accept"));
    assert!(!local.root.exists());
}

#[test]
fn verifies_length_and_content_and_refuses_damaged_install_before_launch() {
    let temp = tempfile::tempdir().unwrap();
    let local = runtime(temp.path());
    let dir = local.folder();
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join(&manifest().file);
    fs::write(&file, b"abc").unwrap();
    let hash = hex::encode(Sha256::digest(b"abc"));
    local
        .run("verify", |job| {
            verify(job, &file, 3, &hash)?;
            assert_eq!(verify(job, &file, 4, &hash).unwrap_err(), INVALID);
            fs::write(&file, b"abd").unwrap();
            assert_eq!(verify(job, &file, 3, &hash).unwrap_err(), INVALID);
            Ok(())
        })
        .unwrap();
    assert_eq!(
        local.complete("system", "question", 2).unwrap_err(),
        INVALID
    );
    fs::write(dir.join("model.json"), MANIFEST).unwrap();
    fs::write(dir.join(TERMS_FILE), LICENSE).unwrap();
    assert_eq!(
        local.complete("system", "question", 2).unwrap_err(),
        INVALID
    );
    local.remove().unwrap();
    assert!(!dir.exists());
}

#[test]
fn preserves_other_files_and_serializes_install_removal_and_inference() {
    let temp = tempfile::tempdir().unwrap();
    let local = runtime(temp.path());
    let other = runtime(temp.path());
    let sidecar = local.folder().join("other.txt");
    fs::create_dir_all(local.folder()).unwrap();
    fs::write(&sidecar, "private").unwrap();
    local
        .run("verify", |job| {
            assert_eq!(local.status().work.unwrap().stage, "verify");
            assert_eq!(local.remove().unwrap_err(), BUSY);
            assert_eq!(other.remove().unwrap_err(), BUSY);
            local.cancel();
            assert_eq!(job.report("verify", 1).unwrap_err(), CANCELLED);
            Ok(())
        })
        .unwrap();
    assert!(local.status().work.is_none());
    let dir = local.folder();
    fs::write(dir.join(PART), "aborted").unwrap();
    fs::write(dir.join(".DS_Store"), "Finder data").unwrap();
    assert!(local.status().incomplete);
    local.remove().unwrap();
    assert!(!local.status().incomplete);
    assert!(!local.status().installed);
    assert!(dir.join(".DS_Store").exists());
    assert_eq!(fs::read_to_string(sidecar).unwrap(), "private");
}

#[cfg(unix)]
#[test]
fn cancellation_reaps_a_blocked_child_and_refuses_a_linked_model_folder() {
    let temp = tempfile::tempdir().unwrap();
    let local = runtime(temp.path());
    let unrelated = temp.path().join(TERMS_FILE);
    fs::write(&unrelated, "private").unwrap();
    fs::create_dir_all(&local.root).unwrap();
    std::os::unix::fs::symlink(temp.path(), local.folder()).unwrap();
    assert!(local.remove().is_err());
    assert!(unrelated.exists());
    local
        .run("download", |job| {
            let mut child = command(Path::new("/bin/sleep")).arg("30").spawn().unwrap();
            local.cancel();
            assert_eq!(
                wait(job, &mut child, Some(Duration::from_secs(1)), "timeout").unwrap_err(),
                CANCELLED
            );
            assert!(child.try_wait().unwrap().is_some());
            Ok(())
        })
        .unwrap();
}

#[test]
#[ignore = "one-time real 1.10 GB download; read Liquid's license and set OVP_TEST_LFM_LICENSE to its SHA-256"]
fn approved_download_answer_and_remove() {
    let temp = tempfile::tempdir().unwrap();
    let mut local = runtime(temp.path());
    local.helper = PathBuf::from(std::env::var_os("OVP_TEST_HELPER").unwrap());
    let terms = std::env::var("OVP_TEST_LFM_LICENSE").unwrap();
    assert!(!local.status().installed);
    fs::create_dir_all(local.folder()).unwrap();
    fs::write(local.folder().join(".DS_Store"), "Finder data").unwrap();
    fs::write(local.folder().join(PART), "interrupted download").unwrap();
    local.install(&terms).unwrap();
    assert!(!local.status().incomplete);
    assert!(local.status().installed);
    let reply = local.complete("Answer the multiple-choice question using just the letter of the best answer.",
        "How do I keep my trim but undo the agent’s sound?\nA. Preview Revert mix in History.\nB. Export a movie.\nAnswer:", 2).unwrap();
    assert_eq!(reply, "A");
    local.remove().unwrap();
    assert!(!local.status().installed);
}

#[test]
#[ignore = "offline evaluation with an existing, separately licensed OVP_TEST_GGUF and OVP_TEST_HELPER"]
fn real_model_guide_answers() {
    let root = tempfile::tempdir().unwrap();
    let mut local = runtime(root.path());
    local.helper = PathBuf::from(std::env::var_os("OVP_TEST_HELPER").unwrap());
    fs::create_dir_all(local.folder()).unwrap();
    let file = local.folder().join(&manifest().file);
    let gguf = PathBuf::from(std::env::var_os("OVP_TEST_GGUF").unwrap());
    if fs::hard_link(&gguf, &file).is_err() {
        fs::copy(gguf, file).unwrap();
    }
    fs::write(local.folder().join(TERMS_FILE), LICENSE).unwrap();
    fs::write(local.folder().join("model.json"), MANIFEST).unwrap();
    let mut failures = vec![];
    let mut total = 0;
    for line in include_str!("../../tests/answers.tsv").lines() {
        let mut fields = line.split('\t');
        let (target, want, text) = (
            fields.next().unwrap(),
            fields.next().unwrap(),
            fields.next().unwrap(),
        );
        let question =
            serde_json::from_value(serde_json::json!({"text":text,"useModel":true})).unwrap();
        let a = crate::answer::respond(question, Some(Ok(&local))).unwrap();
        total += 1;
        let expected_mode = if target == "agent-recovery" {
            "guide"
        } else {
            "local"
        };
        if a.mode != expected_mode
            || a.source.unwrap().id != target
            || !a
                .excerpts
                .iter()
                .copied()
                .chain(a.scopes.iter().map(|scope| scope.instructions))
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
                .contains(&want.to_lowercase())
        {
            failures.push((text, target, want, a.mode, a.notice));
        }
    }
    eprintln!(
        "{} of {total} model-enabled answer checks passed",
        total - failures.len()
    );
    assert!(failures.is_empty(), "{failures:?}");
}
