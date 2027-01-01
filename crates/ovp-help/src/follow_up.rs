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

#[derive(PartialEq, Debug)]
enum Intent {
    Explain,
    Locate,
    Repeat,
    Next,
    Back,
    Start,
}

// Deliberately match the whole utterance. “Where is it?” can use our
// bookmark. “Where is the Export button?” needs its own answer, as does
// “Undo the last step”. Never guess an action from the word “next” alone.
fn intent(text: &str) -> Option<Intent> {
    let normalized = text
        .to_lowercase()
        .replace(['\'', '’'], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut words = normalized.as_str();
    for prefix in [
        "ok ",
        "okay ",
        "and ",
        "then ",
        "so ",
        "please ",
        "can you ",
        "could you ",
        "please ",
    ] {
        words = words.strip_prefix(prefix).unwrap_or(words);
    }
    words = words.strip_suffix(" please").unwrap_or(words);
    Some(match words {
        "why"
        | "why this"
        | "why this step"
        | "why do this"
        | "why do i do this"
        | "why am i doing this"
        | "why do i need to do this"
        | "why does this matter"
        | "what does this mean"
        | "what does it mean"
        | "what does that mean"
        | "what is that"
        | "whats that"
        | "what is this"
        | "whats this"
        | "what does it do"
        | "what does this do"
        | "what does that do"
        | "what should i see"
        | "what should i look for"
        | "what am i looking for"
        | "what do you mean"
        | "explain"
        | "explain it"
        | "explain this"
        | "explain that"
        | "explain this step"
        | "explain more"
        | "tell me more"
        | "more detail"
        | "more details"
        | "explain it like im five"
        | "explain like im 5"
        | "in simpler words"
        | "in plain english"
        | "i dont understand"
        | "i dont get it"
        | "im confused"
        | "how do i know if it worked" => Intent::Explain,
        "where"
        | "where is it"
        | "wheres it"
        | "where is that"
        | "wheres that"
        | "where is this"
        | "where do i find it"
        | "where do i find that"
        | "where do i click"
        | "what do i click"
        | "what should i click"
        | "which button"
        | "where exactly"
        | "show me where"
        | "where do i look"
        | "i cant see it"
        | "i cant find it"
        | "i cant find that"
        | "i dont see that"
        | "i dont see it"
        | "its not there"
        | "its missing"
        | "its greyed out"
        | "its grayed out"
        | "its disabled"
        | "im stuck"
        | "im lost"
        | "help im stuck"
        | "it didnt work"
        | "that didnt work"
        | "nothing happened" => Intent::Locate,
        "try again" | "show me" | "show me again" | "repeat" | "repeat that"
        | "repeat this step" | "say that again" | "one step at a time" | "step by step"
        | "walk me through it" | "how do i do that" | "how do i do this" | "resume"
        | "resume guide" | "resume the guide" | "where was i" | "what step am i on" => {
            Intent::Repeat
        }
        "next"
        | "next step"
        | "what next"
        | "whats next"
        | "what is next"
        | "whats the next step"
        | "what is the next step"
        | "what comes next"
        | "what now"
        | "now what"
        | "what then"
        | "what do i do now"
        | "what do i do next"
        | "what should i do now"
        | "what should i do next"
        | "what do i click next"
        | "im ready"
        | "done whats next"
        | "i did that"
        | "i did it"
        | "i clicked it"
        | "i did that now what"
        | "i did that whats next"
        | "continue"
        | "go on" => Intent::Next,
        "back"
        | "go back"
        | "previous"
        | "previous step"
        | "go back a step"
        | "go back one step"
        | "what was the last step" => Intent::Back,
        "start over"
        | "start again"
        | "first step"
        | "restart guide"
        | "restart the guide"
        | "from the beginning"
        | "show me from the start" => Intent::Start,
        _ => return None,
    })
}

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
    } else if intent == Intent::Explain {
        lines.extend([step.detail.as_str(), step.instruction.as_str()]);
    } else {
        if intent == Intent::Locate {
            lines.push(location(&step.panel, editor));
        }
        lines.push(&step.instruction);
    }
    Some(Answer {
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
