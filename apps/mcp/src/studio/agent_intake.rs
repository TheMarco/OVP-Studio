//! Cross-repository acceptance check. The disposable test receiver supplies
//! the real SDK C callbacks without linking Hub into standalone OVP builds.
use super::*;
use std::{
    ffi::{c_char, CStr, CString},
    io::Write,
    process::{Command, Stdio},
};

fn receiver(data: &[u8]) -> Option<Vec<u8>> {
    let mut child = Command::new(std::env::var_os("NEURAL_HUB_TEST_RECEIVER")?)
        .arg("mcp-test")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(data).ok()?;
    let output = child.wait_with_output().ok()?;
    output.status.success().then_some(output.stdout)
}
unsafe extern "C" fn call(raw: *const c_char) -> *mut c_char {
    receiver(CStr::from_ptr(raw).to_bytes())
        .and_then(|bytes| CString::new(bytes).ok())
        .map_or(std::ptr::null_mut(), CString::into_raw)
}
unsafe extern "C" fn free(raw: *mut c_char) {
    drop(CString::from_raw(raw))
}
unsafe extern "C" fn intake(id: *const c_char, receipt: *const c_char) -> bool {
    let body = json!({"validate":CStr::from_ptr(id).to_string_lossy(),
        "receipt":(!receipt.is_null()).then(||CStr::from_ptr(receipt).to_string_lossy())});
    receiver(body.to_string().as_bytes()).as_deref() == Some(b"true\n")
}

#[test]
#[ignore = "Run from Neural Hub with scripts/check-intake-macos.sh --ovp OVP_ROOT"]
fn hub_agent_to_review_movie() {
    assert!(std::env::var_os("NEURAL_HUB_DEV_ROOT").is_some());
    assert!(std::env::var_os("NEURAL_HUB_TEST_RECEIVER").is_some());
    unsafe { hub::install(call, free, intake) };
    let s = Studio::new(AccessMode::Trusted);
    assert_eq!(
        s.call("project_inspect", json!({}))["access"]["mode"],
        "trusted"
    );
    let created = s.call(
        "branch_create",
        json!({"projectId":"film","branchId":"rough","fromBranchId":"main"}),
    );
    assert_eq!(created["branchId"], "rough", "{created}");
    s.host.set_original_access(false, Some("rough"));
    let invoke = |name: &str, mut args: Value| {
        args["projectId"] = json!("film");
        args["branchId"] = json!("rough");
        s.call(name, args)
    };
    let mut providers = Value::Null;
    for _ in 0..60 {
        providers = invoke("hub_list_providers", json!({}));
        if providers["providers"][0]["providerId"].is_string() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(
        providers["providers"][0]["providerId"].is_string(),
        "{providers}"
    );
    let tools = invoke(
        "hub_list_tools",
        json!({"providerId":providers["providers"][0]["providerId"]}),
    );
    let tool = &tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["kind"] == "video.mp4.v1")
        .unwrap()["toolId"];
    let schema = invoke("hub_get_tool_schema", json!({"toolId":tool}));
    assert!(
        schema["inputSchema"]["properties"]["prompt"].is_object(),
        "{schema}"
    );
    let item = json!({"toolId":tool,"arguments":{"prompt":"withdraw this proposal"}});
    let plan = invoke(
        "hub_prepare_plan",
        json!({"requestId":uuid::Uuid::new_v4().to_string(),"items":[item,item]}),
    );
    let drafts = plan["jobs"].as_array().unwrap();
    assert_eq!(drafts.len(), 2);
    for row in drafts {
        let cancelled = invoke("hub_cancel_job", json!({"jobId":row["jobId"]}));
        assert_eq!(cancelled["state"], "cancelled");
    }
    let run = invoke(
        "hub_execute_tool",
        json!({"toolId":tool,"requestId":uuid::Uuid::new_v4().to_string(),"arguments":{"prompt":"offline test"}}),
    );
    assert_eq!(run["state"], "awaitingApproval", "{run}");
    let job = json!({"jobId":run["jobId"]});
    let recent = invoke("hub_list_jobs", json!({}));
    assert!(recent["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| { row["jobId"] == run["jobId"] && row["step"] == "generate" }));
    for _ in 0..120 {
        if invoke("hub_job_status", job.clone())["state"] == "ready" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let queued = invoke("hub_import_result", job.clone());
    assert_eq!(queued["status"], "importing", "{queued}");
    assert!(!queued.to_string().contains("inboxes"));
    assert!(
        s.project.requests().is_empty(),
        "a verified result must not prompt again"
    );
    let id = queued["requestId"].as_str().unwrap();
    let result = s.call("media_import_status", json!({"requestId":id}));
    assert_eq!(result["status"], "complete", "{result}");
    assert_eq!(result["hubAcknowledged"], true, "{result}");
    assert_eq!(invoke("hub_job_status", job)["state"], "received");
    let mut edit = s.edit(&result["assets"][0]["assetId"], "rough", 1);
    // The fixture is a single-frame MP4. The example clip starts one second in.
    let clip = &mut edit["transaction"]["operations"][0]["clip"];
    clip["sourceIn"] = json!({"n":0,"d":1});
    clip["length"] = json!(1);
    let committed = s.call("project_commit", edit);
    assert_eq!(committed["revision"], 2, "{committed}");
    let export = s.call(
        "export_start",
        json!({"projectId":"film","branchId":"rough","revision":2,"preset":"review-720"}),
    );
    assert_eq!(export["status"], "rendering", "{export}");
    let mut movie = export.clone();
    for _ in 0..10 {
        movie = s.call("export_status", json!({"jobId":export["jobId"]}));
        if movie["status"] != "rendering" {
            break;
        }
    }
    assert_eq!(movie["status"], "complete", "{movie}");
    assert_eq!(movie["verifiedDecodedFrames"], 1, "{movie}");
    assert!(Path::new(movie["outputPath"].as_str().unwrap()).is_file());
    s.host.set_automatic_access(true);
    assert_eq!(s.call("media_list", json!({}))["total"], 0);
}
