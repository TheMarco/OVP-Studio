//! The native editor owns the enrolled Hub connection. The stdio process
//! serves static schemas and never receives a Hub credential or an inbox path.
use super::*;
use std::{
    ffi::{c_char, CStr, CString},
    sync::OnceLock,
};

pub type Call = unsafe extern "C" fn(*const c_char) -> *mut c_char;
pub type Free = unsafe extern "C" fn(*mut c_char);
pub type Intake = unsafe extern "C" fn(*const c_char, *const c_char) -> bool;
struct Sdk {
    call: Call,
    free: Free,
    intake: Intake,
}
static SDK: OnceLock<Sdk> = OnceLock::new();

/// # Safety
/// Supply the process-lifetime SDK functions from the enrolled editor executable.
pub unsafe fn install(call: Call, free: Free, intake: Intake) {
    let _ = SDK.set(Sdk { call, free, intake });
}
pub(super) fn tools() -> Vec<Value> {
    let mut tools: Vec<Value> = serde_json::from_str(include_str!("hub-tools.json")).unwrap();
    for tool in &mut tools {
        let schema = &mut tool["inputSchema"];
        for key in ["projectId", "branchId"] {
            schema["properties"][key] = json!({"type":"string","minLength":1,"maxLength":80});
            schema["required"].as_array_mut().unwrap().push(json!(key));
        }
        if tool["name"] == "hub_import_result" {
            tool["description"]=json!("Import a verified Hub result into the same project and cut. Trusted and Autonomous imports start automatically. Supervised imports wait for review. Poll media_import_status using the returned requestId. Reinspect before editing.");
        }
    }
    tools
}

fn error(message: &str) -> OvpError {
    OvpError::new(ErrorCode::InvalidInput, message)
}
fn invoke(req: &Value) -> OvpResult<Value> {
    let sdk = SDK
        .get()
        .ok_or_else(|| error("Open a suite build with Neural Hub agent support."))?;
    let input = CString::new(req.to_string()).map_err(|_| error("Invalid Hub request."))?;
    let raw = unsafe { (sdk.call)(input.as_ptr()) };
    if raw.is_null() {
        return Err(error("Neural Hub is unavailable."));
    }
    let value = unsafe { serde_json::from_slice::<Value>(CStr::from_ptr(raw).to_bytes()) };
    unsafe { (sdk.free)(raw) };
    let v = value.map_err(|_| error("Invalid Hub reply."))?;
    if let Some(code) = v["error"].as_str().filter(|_| v.get("state").is_none()) {
        let reason = match code {
            "SCHEMA_CHANGED" => "Tool unavailable or changed. Refresh hub_list_tools.",
            "CONFLICT" => "The requestId was already used with different inputs or on another cut.",
            "RESULT_NOT_READY" => "Check hub_job_status and wait for ready.",
            "MANAGER_REQUIRED" => "Open Neural Hub and check Connections.",
            "POLICY_DENIED" | "GRANT_REQUIRED" => {
                "Check this cut, job and editor permissions in Neural Hub."
            }
            "OFFLINE" => "Neural Hub is offline.",
            "INVALID_PARAMS" => "Check the tool schema and supplied arguments.",
            "ALREADY_RECEIVED" => "This job has already been received. Check media_list.",
            _ => "Check the Neural Hub connection and the request in Activity.",
        };
        return Err(error(reason));
    }
    Ok(v)
}
pub(super) fn intake(offer: &str, transaction: Option<&str>) -> bool {
    let (Some(sdk), Ok(handle)) = (SDK.get(), CString::new(offer)) else {
        return false;
    };
    let receipt = transaction.map(CString::new).transpose();
    let Ok(receipt) = receipt else { return false };
    unsafe {
        (sdk.intake)(
            handle.as_ptr(),
            receipt.as_ref().map_or(std::ptr::null(), |r| r.as_ptr()),
        )
    }
}

impl ProjectAccess {
    pub(super) fn hub_tool(
        self: &Arc<Self>,
        host: &ipc::DesktopHost,
        client: &Client,
        pairing: &str,
        grant: &Grant,
        req: &Value,
    ) -> Option<Value> {
        let params = &req["params"];
        let name = params["name"].as_str()?;
        if !name.starts_with("hub_") || !tools().iter().any(|v| v["name"] == name) {
            return None;
        }
        let outcome = (|| -> OvpResult<Value> {
            let mut args = params["arguments"].clone();
            let fields = args
                .as_object_mut()
                .ok_or_else(|| error("Supply projectId and branchId."))?;
            let project = fields.remove("projectId").unwrap_or_default();
            let cut = fields.remove("branchId").unwrap_or_default();
            let branch = cut.as_str().ok_or_else(|| error("Select a cut."))?;
            let current = host.session.agent_for_request(&grant.token)?;
            if params["_meta"].get("io.ovp/grantToken").is_some()
                || project != current.project_id
                || current.desktop_client.as_deref() != Some(&client.binding)
                || !host.permits_cut(branch)
            {
                return Err(error("Check the paired project and cut."));
            }
            current.check(&current.project_id, Some("main"), Capability::Stage)?;
            let activity = host.session.import_activity(&current, branch)?;
            let context = json!([project, branch, pairing]).to_string();
            let response = invoke(&json!({"name":name,"arguments":args,"context":context}))?;
            host.session.check_import(&current, &activity)?;
            host.session.paired_client(pairing, Some(&client.binding))?;
            if !host.permits_cut(branch) {
                return Err(error("The selected cut changed."));
            }
            if name != "hub_import_result" {
                return Ok(response);
            }
            // Only a provider result returned by the SDK can enter this path.
            let handle = response["id"]
                .as_str()
                .filter(|id| args["jobId"].as_str() == Some(*id))
                .ok_or_else(|| error("Incorrect result."))?;
            let file = response["path"]
                .as_str()
                .ok_or_else(|| error("The result is not media."))?;
            if !matches!(
                response["output"]["kind"].as_str(),
                Some("audio.wav.v1" | "image.png.v1" | "video.mp4.v1")
            ) || !intake(handle, None)
            {
                return Err(error("The Hub offer is expired or could not be verified."));
            }
            let mut import = req.clone();
            import["params"]["name"] = json!("media_import");
            import["params"]["arguments"] =
                json!({"projectId":project,"branchId":branch,"files":[file]});
            let queued = self
                .media_tool(
                    host,
                    client,
                    pairing,
                    grant,
                    &import,
                    Some(handle.to_owned()),
                )
                .ok_or_else(|| error("Could not queue the Hub import."))?;
            if queued["result"]["isError"] == true {
                return Err(error(
                    "Could not queue the Hub import. Check pending imports and cut access.",
                ));
            }
            Ok(queued["result"]["structuredContent"].clone())
        })();
        Some(tool_reply(req, outcome))
    }
}
