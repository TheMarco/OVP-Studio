//! Read-only Studio help. No reducer, project file or MCP dependency.
mod answer;
mod follow_up;
mod glossary;
mod guide;
mod lessons;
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
    Ask { question: Question },
}

pub fn request(input: &str) -> Result<Value, String> {
    if input.len() > 16_384 {
        return Err("Try a shorter question.".into());
    }
    let req: Request = serde_json::from_str(input).map_err(|_| "Invalid help request.")?;
    match req {
        Request::Info { editor } => Ok(json!({
            "lessons": lessons::catalog(editor.unwrap_or_default()),
            "glossary": glossary::catalog(),
        })),
        Request::Ask { question } => Ok(json!(ask(question)?)),
    }
}
