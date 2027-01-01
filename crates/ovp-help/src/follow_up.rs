//! Resolve short follow-ups against the precise place in a built-in guide.
//! The client sends an identifier and a position, never text from the UI.
//! An explicit question about another feature still goes to manual search.
use crate::{
    answer::Answer,
    lessons,
    search::{self, Editor},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum State {
    // The answer is open, but the user hasn't gone to the control.
    Reading,
    Guiding,
    // The editor is displaying a prerequisite instead of the instruction.
    Blocked,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Place {
    lesson: String,
    index: usize,
    state: State,
}

impl Place {
    pub(crate) fn audio_context(&self, editor: Editor) -> Option<bool> {
        let guide = lessons::find(&self.lesson, editor)?;
        let step = guide.steps.get(self.index)?;
        match (
            step.panel.as_str(),
            step.need.as_str(),
            self.lesson.as_str(),
        ) {
            ("Color", _, _) | (_, _, "color" | "color-match") => Some(false),
            (_, "audio", _) | (_, _, "mix" | "stems" | "mute") => Some(true),
            _ => None,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct StepReply {
    pub title: String,
    pub button: &'static str,
    pub waiting: bool,
}

use neural_help::{intent, Intent};

fn location(panel: &str, editor: Editor) -> &'static str {
    match (panel, editor) {
        ("Color", Editor::Mac) => "Look just below the timeline in the Color panel. The outline points to the part to use.",
        ("Color", Editor::Portable) => "Look in the Inspector on the right for the color.grade effect. Follow the outline there.",
        ("Timeline", _) => "Look below the preview. The rows of strips are the timeline. The numbers above them are the time ruler.",
        ("Toolbar", _) => "Check the highlighted control in the editor. If the step uses a separate window, open it first and continue there.",
        ("Captions", Editor::Mac) => "Look on the left for CC. The guide opens that tab and points to the control.",
        ("Source", _) => "Open the recording in Source to work with the original. This viewer has its own time ruler.",
        ("History" | "Cuts", Editor::Mac) | ("Media" | "Tools" | "Script" | "Effects" | "Captions", _) =>
            "Look at the highlighted part of the left panel. The guide opens the tab for this step.",
        _ => "Look at the highlighted part of the right panel. The guide opens the tab for this step.",
    }
}

pub(crate) fn respond(text: &str, place: &Place, editor: Editor) -> Option<Answer> {
    let intent = intent(text)?;
    let mut guide = lessons::find(&place.lesson, editor)?;
    let source = search::topic(&place.lesson)?;
    let total = guide.steps.len();
    if place.index >= total {
        return None;
    }
    let mut index = place.index;
    let waiting =
        matches!(place.state, State::Blocked) && !matches!(intent, Intent::Back | Intent::Start);
    let mut hint = None;
    match intent {
        Intent::Next if matches!(place.state, State::Reading) => {
            hint = Some("Start here. Choose Show me to see the control while you work.");
        }
        Intent::Next if !waiting => {
            if index + 1 == total {
                hint = Some("That’s the last step. Check the result before finishing. You can revisit any step from the numbered menu.");
            } else {
                index += 1;
                hint = Some(
                    "When you’re ready, try this next. Opening the step doesn’t make an edit.",
                );
            }
        }
        Intent::Back => {
            if index == 0 {
                hint = Some(
                    "This is the first step. Moving through the guide leaves your edits alone.",
                );
            } else {
                index -= 1;
                hint = Some("Here’s the previous instruction. This won’t undo your edit.");
            }
        }
        Intent::Start => {
            index = 0;
            hint = Some("This restarts the instructions. It keeps all your edits.");
        }
        Intent::Repeat => hint = Some("You can go straight back to this step."),
        _ => {}
    }
    let step = guide.steps.get(index)?;
    guide.start = index;
    guide.instruction = &step.instruction;
    guide.panel = &step.panel;
    let mut lines = vec![];
    if waiting {
        hint = Some(
            "Follow Get ready first. The guide will show the step when its control is available.",
        );
        if intent == Intent::Explain {
            lines.push(step.detail.as_str())
        }
    } else if intent == Intent::Trouble {
        hint = Some(
            "Check this before repeating the edit. Show me will take you back to the same step.",
        );
        lines.push(step.recovery.as_str());
    } else if intent == Intent::Explain {
        lines.extend([step.detail.as_str(), step.instruction.as_str()]);
    } else {
        if intent == Intent::Locate {
            lines.push(location(&step.panel, editor));
        }
        lines.push(&step.instruction);
    }
    Some(Answer {
        selection: None,
        definition: None,
        step_reply: Some(StepReply {
            title: format!("Step {} of {total} · {}", index + 1, step.label),
            button: if waiting {
                "Show me how to get ready"
            } else {
                "Show me this step"
            },
            waiting,
        }),
        source: Some(source),
        mode: "guide",
        destinations: vec![guide],
        panel: Some(&step.panel),
        hint,
        excerpts: lines,
        passage_ids: vec![],
        highlight: None,
        related: vec![],
        scopes: vec![],
        notice: None,
    })
}
