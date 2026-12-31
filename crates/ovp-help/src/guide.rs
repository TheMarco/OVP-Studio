//! Navigation targets are compiled into Studio. Neither the question nor the
//! model can generate commands, URLs, view selectors or editing operations.
use crate::search::Editor;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Debug, Clone, Copy)]
pub struct Destination {
    pub control: &'static str,
    pub panel: &'static str,
    pub label: &'static str,
    pub instruction: &'static str,
    pub steps: &'static [Step],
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

pub(crate) fn target(topic: &str, editor: Editor, terms: &[String]) -> Option<Destination> {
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
    if let Some(lesson) = crate::lessons::find(topic, editor) {
        return Some(lesson);
    }
    let (control, panel, label, instruction) = match topic {
        "media-layout" | "place-media" if editor == Editor::Mac => (
            "media", "Media", "Media Pool",
            "Choose Grid, List or Details. Drag a thumbnail or name to empty space on the timeline. Use + to append.",
        ),
        "media-layout" | "place-media" => (
            "media", "Media", "Media Bin",
            "Search by name, bin or tag. Choose Source to set a range, or append the whole asset.",
        ),
        "import-files" | "add-music" => (
            "import", "Toolbar", "Import media",
            "Choose Import and select your files. You can add them to the timeline later.",
        ),
        "mp4" | "mov" | "presets" | "range-export" => (
            "export", "Toolbar", "Export",
            "Open Export to choose a preset and check the range before saving.",
        ),
        "keys" if asks_about(&["blade", "split", "scissor", "cut"]) => (
            "split", "Toolbar", "Split",
            "Select a clip. Move the playhead inside it and check the linked audio before choosing Split.",
        ),
        "review" if asks_about(&["connect", "connection", "pair", "pairing", "reconnect", "mcp", "permission", "access", "disconnect"]) => (
            "connect", "Toolbar", "Connect Agent",
            "Open Connect Agent to review connections and access. Pair only an agent you trust.",
        ),
        "proxies" => (
            "proxies", "Tools", "Batch proxies",
            "Select the takes you want to work with, then choose Queue selected.",
        ),
        "dynamic-loudness" => (
            "level", "Tools", "Dynamic loudness",
            "Select the audio clip you want to level. Set the target loudness and maximum gain.",
        ),
        "music-fit" => (
            "remix", "Tools", "Fit music to length",
            "Select an unlinked music clip at normal speed. Set the duration and choose Check fit.",
        ),
        "clean" => (
            "clean", "Tools", "Voice cleanup",
            "Select an audio clip and park inside it. Compare Original and Clean before saving a WAV.",
        ),
        "ducking" => (
            "reference", "Tools", "Ducking",
            "Select the music clip on the timeline. Choose the overlapping voice clip as the reference.",
        ),
        "sync" => (
            "reference", "Tools", "Audio sync",
            "Select the audio clip you want to move. Choose the recording that should stay in place as the reference.",
        ),
        "stabilize" if asks_about(&["optical", "flow", "interpolation", "blend", "retimed"]) => (
            "retime", "Tools", "Retimed frames",
            "Select a video clip with a speed change. Choose Sample, Blend or Optical flow to control frame interpolation.",
        ),
        "scenes" => (
            "scenes", "Tools", "Scene detection",
            "Select the video clip and set detection sensitivity. Review the proposed cuts before applying them.",
        ),
        "stabilize" => (
            "stabilize", "Tools", "Stabilization",
            "Select a video clip and adjust the strength. Higher settings may crop more of the picture.",
        ),
        "markers" => (
            "marker", "Tools", "Markers",
            "Move the playhead to the frame you want to mark. Enter a name and choose the marker kind.",
        ),
        "templates" | "copy-keys" | "custom-easing" => (
            "titles", "Tools", "Titles and animation",
            "Choose a title template, or select a timeline clip to work with its animation keys.",
        ),
        "review-files" => (
            "notes", "Tools", "Share review notes",
            "Export notes for a reviewer or import notes as timeline markers. Check the revision before importing.",
        ),
        "beat-edit" | "angles" => (
            "beats", "Tools", "Beat edit and camera angles",
            "Choose the takes you want to use and check the timing before applying an edit.",
        ),
        "transitions" | "media-transitions" => (
            "transitions", "Tools", "Transitions",
            "Select the outgoing picture clip. Check that the next clip touches it on the same track, then choose a transition.",
        ),
        "portrait" => (
            "portrait", "Tools", "Portrait cut",
            "Review your framing options before creating a vertical alternate cut.",
        ),
        "background-preview" => (
            "preview", "Tools", "Background preview",
            "Mark In and Out on the timeline. Review the range before rendering previews.",
        ),
        "add-subtitles" | "practice-captions" => (
            "captions", "Captions", "Import captions",
            "Choose Import to pick a timed subtitle file such as SRT or WebVTT.",
        ),
        "motion" | "layers" | "afterglow" => (
            "motion", "Motion", "Motion",
            "Use the Motion panel to work with titles, graphics and animation.",
        ),
        "manage-effects" => (
            "effects", "Inspector", "Clip effects",
            "Select a clip. Look for its effects in the Inspector.",
        ),
        "transform" | "crop" | "speed" => (
            "effects", "Inspector", "Video effects",
            "Select the picture clip. Use the existing effect if present, or add it from this section.",
        ),
        "volume" => (
            "effects", "Inspector", "Clip volume",
            "Select an audio clip. Use audio.gain in the Inspector to adjust the level.",
        ),
        "still-frame" => (
            "still",
            "Tools",
            "Still PNG",
            "Pause on the frame you want. Choose Still PNG… to pick a filename.",
        ),
        "voiceover" | "missing-take" => (
            "voiceover",
            "Tools",
            "Voiceover",
            "Move the playhead to your start frame. Recording starts only when you press Record.",
        ),
        "close-color" if editor == Editor::Mac => (
            "edit-mode", "Toolbar", "Back to Edit",
            "Click Edit at the top left to hide Color and keep your adjustments. The Close button on the panel does the same thing.",
        ),
        "exposure" => (
            "effects",
            "Inspector",
            "Exposure",
            "Select the video clip. Look for the stops control in color.exposure.",
        ),
        "color-match" | "masks" => (
            "compare",
            "Tools",
            "Compare shots and draw a mask",
            "Park on a reference frame and pin it, or grab the current frame to start a mask.",
        ),
        _ => return None,
    };
    Some(Destination {
        control,
        panel,
        label,
        instruction,
        steps: &[],
    })
}
