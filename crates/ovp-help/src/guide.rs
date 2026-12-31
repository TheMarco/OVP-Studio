//! Navigation targets are compiled into Studio. Neither the question nor the
//! model can generate commands, URLs, view selectors or editing operations.
use crate::search::Editor;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Debug, Clone, Copy)]
pub struct Destination {
    pub start: usize,
    pub control: &'static str,
    pub panel: &'static str,
    pub label: &'static str,
    pub instruction: &'static str,
    pub steps: &'static [Step],
}

impl Destination {
    pub(crate) fn begin_at(&mut self, control: &str) {
        if let Some((index, step)) = self
            .steps
            .iter()
            .enumerate()
            .find(|(_, s)| s.control == control)
        {
            self.start = index;
            self.panel = &step.panel;
            self.instruction = &step.instruction;
        }
    }
}

#[derive(Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Step {
    #[serde(default)]
    pub control: String,
    #[serde(default)]
    pub panel: String,
    pub label: String,
    pub instruction: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub need: String,
    #[serde(skip_serializing)]
    pub(crate) editor: Option<Editor>,
}

pub(crate) fn target(
    topic: &str,
    editor: Editor,
    terms: &[String],
    text: &str,
) -> Option<Destination> {
    let asks_about = |names: &[&str]| terms.iter().any(|t| names.contains(&t.as_str()));
    // “Yellow tint” describes the picture, not the Tint control.
    let asks_for_temp = asks_about(&[
        "temp",
        "temperature",
        "blue",
        "yellow",
        "orange",
        "warm",
        "warmer",
        "warmth",
        "cool",
        "cooler",
    ]);
    let saturation = asks_about(&["saturation", "desaturate", "monochrome"])
        || (asks_about(&["black"]) && asks_about(&["white"]));
    if matches!(topic, "color" | "white-balance") {
        let mut tour = crate::lessons::find("color", editor)?;
        let all = tour.steps;
        let wheels = asks_about(&[
            "wheel",
            "lift",
            "gamma",
            "gain",
            "shadow",
            "midtone",
            "highlight",
        ]);
        let (label, steps) = match topic {
            "white-balance"
                if asks_about(&["tint", "green", "pink", "magenta"]) && !asks_for_temp =>
            {
                ("Tint", &all[1..2])
            }
            "white-balance" => ("White balance", &all[..2]),
            _ if saturation && !asks_about(&["contrast"]) => ("Saturation", &all[2..3]),
            _ if asks_about(&["contrast"]) && !saturation => ("Contrast", &all[3..4]),
            _ if wheels => {
                if editor == Editor::Mac {
                    tour.control = "grade-wheels";
                }
                let start = if asks_about(&["lift", "shadow"]) {
                    4
                } else if asks_about(&["gamma", "midtone"]) {
                    5
                } else if asks_about(&["gain", "highlight"]) {
                    6
                } else {
                    4
                };
                (
                    if editor == Editor::Mac {
                        "Color wheels"
                    } else {
                        "Lift, gamma and gain"
                    },
                    &all[start..],
                )
            }
            _ => (tour.label, all),
        };
        return Some(Destination {
            label,
            instruction: &steps[0].instruction,
            steps,
            ..tour
        });
    }
    if topic == "keys"
        && (!asks_about(&["blade", "split", "scissor", "cut"])
            || asks_about(&["remap", "binding", "change", "magnetic", "snapping", "snap"]))
    {
        return None;
    }
    let topic = if topic == "captions" {
        "add-subtitles"
    } else {
        topic
    };
    if let Some(mut lesson) = crate::lessons::find(topic, editor) {
        let focus = match topic {
            "markers"
                if (asks_about(&["export", "publish"])
                    || (asks_about(&["save"]) && asks_about(&["list", "times", "file"])))
                    && asks_about(&["chapter", "chapters"]) =>
            {
                "notes-chapters"
            }
            "markers" if asks_about(&["resolve", "reopen", "search", "find"]) => "marker-search",
            "review-files" if asks_about(&["import", "receive", "returned"]) => "notes-revision",
            "cue-edit" => crate::search::cue_focus(text, terms),
            "add-subtitles"
                if asks_about(&["hide", "visible", "show", "burn"])
                    && !asks_about(&["import", "add"]) =>
            {
                "cue-visible"
            }
            "add-subtitles" if asks_about(&["export", "sidecar"]) => "cue-export",
            "templates"
                if asks_about(&[
                    "font",
                    "lettering",
                    "typeface",
                    "color",
                    "size",
                    "bigger",
                    "larger",
                    "smaller",
                ]) =>
            {
                "motion-font"
            }
            "templates"
                if asks_about(&["wording", "typo", "rewrite", "update"])
                    || (asks_about(&["edit", "change", "correct"])
                        && asks_about(&["text", "title", "word", "words"])) =>
            {
                "motion-edit"
            }
            "layers"
                if asks_about(&["badge", "arrow", "graphic", "pointer", "shape", "particle"]) =>
            {
                "motion-graphic"
            }
            "skill" if asks_about(&["review", "qc", "quality", "check", "finding"]) => {
                "motion-check"
            }
            "tracking"
                if asks_about(&[
                    "screen",
                    "phone",
                    "monitor",
                    "replacement",
                    "replace",
                    "corner",
                ]) =>
            {
                "vision-screen"
            }
            "tracking" if asks_about(&["imported", "existing", "external"]) => "vision-map",
            "adjustments" if asks_about(&["blend", "blending", "compositing"]) => {
                "motion:motion.blend:mode"
            }
            "beats"
                if asks_about(&[
                    "link", "react", "glow", "pulse", "kick", "bass", "rms", "respond",
                ]) =>
            {
                "motion-link"
            }
            "trim-tools" if asks_about(&["gap", "hole", "space"]) && !asks_about(&["ripple"]) => {
                "close-gap"
            }
            "trim-tools" if asks_about(&["slip"]) => "edit-slip",
            "trim-tools" if asks_about(&["roll"]) => "edit-roll",
            "trim-tools" if asks_about(&["slide"]) => "edit-slide",
            "stabilize"
                if asks_about(&["optical", "flow", "interpolation", "blend", "retimed"]) =>
            {
                lesson.control = "retime";
                lesson.label = "Retimed frames";
                "retime"
            }
            // Use an explicit action to skip the introduction. Direction
            // words alone can also refer to part of the picture being zoomed.
            "transform"
                if !asks_about(&[
                    "resize", "scale", "zoom", "enlarge", "shrink", "bigger", "larger", "smaller",
                    "size",
                ]) =>
            {
                if asks_about(&[
                    "rotate",
                    "rotation",
                    "tilted",
                    "sideways",
                    "straighten",
                    "horizon",
                    "upside",
                    "upright",
                    "crooked",
                    "turn",
                ]) {
                    "fx:core.transform:rotation"
                } else if terms.iter().any(|s| crate::search::is_movement(s)) {
                    if !asks_about(&["left", "right", "horizontal"])
                        && asks_about(&[
                            "upward", "down", "top", "bottom", "higher", "lower", "portrait",
                        ])
                    {
                        "fx:core.transform:y"
                    } else {
                        "fx:core.transform:x"
                    }
                } else {
                    return Some(lesson);
                }
            }
            "reverse-freeze" if asks_about(&["reverse", "backward", "backwards"]) => "reverse",
            _ => return Some(lesson),
        };
        lesson.begin_at(focus);
        return Some(lesson);
    }
    let (control, panel, label, instruction) = match topic {
        "mov" | "presets" | "range-export" => (
            "export", "Toolbar", "Export",
            "Open Export to choose a preset and check the range before saving.",
        ),
        "review" if asks_about(&["connect", "connection", "pair", "pairing", "reconnect", "mcp", "permission", "access", "disconnect"]) => (
            "connect", "Toolbar", "Connect Agent",
            "Open Connect Agent to review connections and access. Pair only an agent you trust.",
        ),
        "still-frame" => (
            "still",
            "Tools",
            "Still PNG",
            "Pause on the frame you want. Choose Still PNG… to pick a filename.",
        ),
        "close-color" if editor == Editor::Mac => (
            "edit-mode", "Toolbar", "Back to Edit",
            "Click Edit at the top left to hide Color and keep your adjustments. The Close button on the panel does the same thing.",
        ),
        _ => return None,
    };
    Some(Destination {
        control,
        panel,
        label,
        instruction,
        start: 0,
        steps: &[],
    })
}
