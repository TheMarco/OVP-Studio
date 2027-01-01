//! Navigation targets are compiled into Studio. Neither the question nor the
//! model can generate commands, URLs, view selectors or editing operations.
use crate::search::Editor;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Debug, Clone, Copy)]
pub struct Destination {
    /// A short answer may show just one part of a longer guide. Keep
    /// its original position so "next" can continue past the excerpt.
    pub lesson: Option<&'static str>,
    pub offset: usize,
    pub start: usize,
    pub control: &'static str,
    pub panel: &'static str,
    pub label: &'static str,
    pub instruction: &'static str,
    pub steps: &'static [Step],
}

impl Destination {
    pub(crate) fn begin_at(&mut self, control: &str) {
        self.begin_where(|step| step.control == control)
    }

    pub(crate) fn begin_where(&mut self, choose: impl Fn(&Step) -> bool) {
        if let Some((index, step)) = self.steps.iter().enumerate().find(|(_, step)| choose(step)) {
            self.start = index;
            self.panel = &step.panel;
            self.instruction = &step.instruction;
        }
    }
}

#[derive(Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Step {
    #[serde(skip_deserializing, skip_serializing_if = "Vec::is_empty")]
    pub terms: Vec<&'static crate::glossary::Definition>,
    #[serde(default)]
    pub control: String,
    #[serde(default)]
    pub panel: String,
    pub label: String,
    pub instruction: String,
    pub detail: String,
    #[serde(default)]
    pub recovery: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<PlaybackChecks>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub need: String,
    #[serde(skip_serializing)]
    pub(crate) editor: Option<Editor>,
}

/// A paused viewer can choose a more useful line locally. No sequence,
/// recording, position or diagnostic result is needed by the answer engine.
#[derive(Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct PlaybackChecks {
    empty: String,
    gap: String,
    muted: String,
    disabled: String,
    ready: String,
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
            "circle",
            "wheel",
            "lift",
            "gamma",
            "gain",
            "shadow",
            "midtone",
            "highlight",
            "blown",
            "overexposed",
        ]);
        let (label, range) = match topic {
            "white-balance"
                if asks_about(&["tint", "green", "pink", "magenta"]) && !asks_for_temp =>
            {
                ("Tint", 1..2)
            }
            "white-balance" => ("White balance", 0..2),
            _ if saturation && !asks_about(&["contrast"]) => ("Saturation", 2..3),
            _ if asks_about(&["contrast", "washed", "flat"]) && !saturation => ("Contrast", 3..4),
            _ if wheels => {
                if editor == Editor::Mac {
                    tour.control = "grade-wheels";
                }
                let start = if asks_about(&["lift", "shadow"]) {
                    4
                } else if asks_about(&["gamma", "midtone"]) {
                    5
                } else if asks_about(&["gain", "highlight", "blown", "overexposed"]) {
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
                    start..all.len(),
                )
            }
            _ => (tour.label, 0..all.len()),
        };
        let steps = &all[range.clone()];
        return Some(Destination {
            label,
            offset: range.start,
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
    // Keep informational questions separate from navigation. In
    // particular, a question about what agents see needs no permission UI.
    if matches!(topic, "review" | "agent-first-cut")
        && (asks_about(&["proposal", "proposals", "approve", "reject"])
            || (asks_about(&["open", "find", "where"]) && asks_about(&["review"])))
        && !asks_about(&["connect", "permission", "access", "try", "demo", "practice"])
    {
        let mut guide = crate::lessons::find("agent-first-cut", editor)?;
        guide.begin_where(|s| s.label == "Inspect the suggestion");
        guide.label = "Review a proposal";
        return Some(guide);
    }
    if topic == "review" {
        // A stopped connection, permission prompts, a task and a grant
        // are different problems. Never teach Revoke just for "stop".
        let access = asks_about(&["access", "permission", "connection"]);
        let setup = asks_about(&[
            "ask",
            "asking",
            "prompt",
            "request",
            "reconnect",
            "restore",
            "fix",
        ]);
        // Distinguish "stop work but keep access" from "stop
        // access but keep work", including when the clauses are reversed.
        let preserve = !setup
            && terms.iter().enumerate().any(|(i, term)| {
                matches!(term.as_str(), "keep" | "without")
                    && terms[i + 1..].iter().find_map(|word| match word.as_str() {
                        "access" | "permission" | "connection" => Some(true),
                        "task" | "work" | "edit" | "change" | "stop" | "pause" | "cancel" => {
                            Some(false)
                        }
                        _ => None,
                    }) == Some(true)
            });
        let remove = asks_about(&["disconnect", "revoke", "kick", "unpair", "remove"]);
        let stop_grant = access && asks_about(&["stop", "cancel", "end", "block"]) && !setup;
        if !preserve
            && (stop_grant
                || (remove && (access || !asks_about(&["edit", "work", "change", "clip", "mix"]))))
        {
            let mut guide = crate::lessons::find("review", editor)?;
            guide.begin_at("pair-access");
            return Some(guide);
        }
        let control = asks_about(&["pause", "resume", "cancel", "stop"])
            || (asks_about(&["end"]) && (preserve || asks_about(&["task", "work"])));
        if (control
            || asks_about(&[
                "reservation",
                "reserved",
                "dashed",
                "pending",
                "targets",
                "preview",
            ]))
            && (preserve || (!access && !asks_about(&["connect"])))
        {
            if asks_about(&["see", "happen", "happens", "disappear"]) {
                return None;
            }
            let mut guide = crate::lessons::find("agent-same-cut", editor)?;
            if control {
                guide.begin_where(|s| s.label == "Pause or end work");
            } else {
                guide.begin_at("agent-live");
            }
            guide.label = "Live task controls";
            return Some(guide);
        }
        if !asks_about(&[
            "connect",
            "connection",
            "pair",
            "pairing",
            "reconnect",
            "mcp",
            "permission",
            "access",
            "install",
            "reinstall",
            "supervised",
            "trusted",
            "autonomous",
            "allow",
            "setup",
            "set",
            "copy",
            "original",
            "draft",
        ]) {
            return None;
        }
    }
    let topic = if topic == "captions" {
        "add-subtitles"
    } else {
        topic
    };
    // Project import is a separate operation from exporting an edit.
    if topic == "interchange" && crate::search::importing_timeline(text, terms) {
        return None;
    }
    if topic == "demo" && asks_about(&["keep", "save", "backup", "collect"]) {
        return crate::lessons::find("collect", editor);
    }
    if topic == "handoff" {
        let mut guide = crate::lessons::find(topic, editor)?;
        if asks_about(&["import", "return", "back"]) {
            guide.begin_where(|s| s.label == "Bring back your work");
        } else if asks_about(&["audacity", "audio", "sound", "wav"]) {
            guide.begin_where(|s| s.label == "For sound");
        }
        return Some(guide);
    }
    if matches!(topic, "mp4" | "mov" | "range-export") {
        if crate::search::partial_movie(text, terms) {
            return crate::lessons::find("range-export", editor);
        } else if topic == "range-export" {
            return crate::lessons::find("mp4", editor);
        }
    }
    if let Some(mut lesson) = crate::lessons::find(topic, editor) {
        let focus = match topic {
            "playhead" if asks_about(&["frame"]) => "step-frame",
            "playhead"
                if asks_about(&["play", "watch", "playback", "pause"])
                    && !asks_about(&["playhead", "ruler"]) =>
            {
                "play"
            }
            "undo" if asks_about(&["redo"]) && !asks_about(&["undo"]) => "redo",
            "silent-playback"
                if asks_about(&["speaker", "headphone", "device", "output"])
                    && !asks_about(&["hear", "no", "silent", "nothing"]) =>
            {
                lesson.begin_where(|s| s.label == "Check the speakers");
                return Some(lesson);
            }
            "black-gap"
                if asks_about(&["after", "end", "ends", "ending", "last"])
                    && !asks_about(&["between"]) =>
            {
                "import"
            }
            "mute" if asks_about(&["track", "row"]) && !asks_about(&["clip"]) => "mixer",
            "silent-playback" if asks_about(&["unmute"]) && asks_about(&["track", "row"]) => {
                "mixer"
            }
            "silent-playback" if asks_about(&["unmute", "enable"]) => "clip-enable",
            "save-project"
                if asks_about(&["open", "reopen", "restore", "recover", "find", "backup"]) =>
            {
                "project-open"
            }
            "settings"
                if asks_about(&["fps", "framerate", "rate", "conform"])
                    && !asks_about(&["size", "resolution", "width", "height"]) =>
            {
                "format-rate"
            }
            "settings" if asks_about(&["swap", "width", "height"]) => "format-canvas",
            "alternate" if asks_about(&["compare", "merge", "difference", "combine"]) => {
                "cut-alternates"
            }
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
            "queue" if asks_about(&["failed", "retry", "interrupted", "restart", "resume"]) => {
                "delivery-jobs"
            }
            "queue"
                if asks_about(&["wav", "audio", "sound", "stem"])
                    && !asks_about(&["movie", "video"]) =>
            {
                "delivery-audio"
            }
            "reverse-freeze" if asks_about(&["reverse", "backward", "backwards"]) => "reverse",
            _ => return Some(lesson),
        };
        lesson.begin_at(focus);
        return Some(lesson);
    }
    let (control, panel, label, instruction) = match topic {
        "close-color" if editor == Editor::Mac => (
            "edit-mode", "Toolbar", "Back to Edit",
            "Click Edit at the top left to hide Color and keep your adjustments. The Close button on the panel does the same thing.",
        ),
        _ => return None,
    };
    Some(Destination {
        lesson: None,
        offset: 0,
        control,
        panel,
        label,
        instruction,
        start: 0,
        steps: &[],
    })
}
