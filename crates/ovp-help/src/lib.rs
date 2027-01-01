//! Read-only Studio help. No reducer, project file or MCP dependency.
mod answer;
mod follow_up;
mod glossary;
mod guide;
mod lessons;
pub mod model;
pub mod search;

pub use answer::{ask, ask_with, Answer, Question, Selector};
pub use guide::Destination;
use serde::Deserialize;
use serde_json::{json, Value};

/// Both editors use the same restricted protocol. No paths, raw prompts,
/// arbitrary commands, URLs, or project data are accepted as parameters.
#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Request {
    Info { editor: Option<search::Editor> },
    Status,
    Install { license_sha256: String },
    Remove,
    Cancel,
    Ask { question: Question },
}

pub fn request(input: &str) -> Result<Value, String> {
    if input.len() > 16_384 {
        return Err("Try a shorter question.".into());
    }
    let req: Request = serde_json::from_str(input).map_err(|_| "Invalid help request.")?;
    match req {
        Request::Info { editor } => {
            let mut info = json!(model::local()?.info());
            info["lessons"] = lessons::catalog(editor.unwrap_or_default());
            info["glossary"] = glossary::catalog();
            return Ok(info);
        }
        Request::Status => return Ok(json!(model::local()?.status())),
        Request::Cancel => cancel(),
        Request::Install { license_sha256 } => model::local()?.install(&license_sha256)?,
        Request::Remove => model::local()?.remove()?,
        Request::Ask { question } => {
            return Ok(json!(ask(question)?));
        }
    }
    Ok(Value::Null)
}

/// Called on application shutdown as well as an explicit user cancellation.
pub fn cancel() {
    if let Ok(runtime) = model::local() {
        runtime.cancel();
    }
}
