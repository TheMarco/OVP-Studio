//! Navigation targets are compiled into Studio. Neither the question nor the
//! model can generate commands, URLs, view selectors or editing operations.
use crate::search::Editor;
use serde::Serialize;

#[derive(Serialize, Debug, Clone, Copy)]
pub struct Destination {
    pub control: &'static str,
    pub panel: &'static str,
    pub label: &'static str,
    pub instruction: &'static str,
}

pub(crate) fn links(topic: &str, open: bool, editor: Editor) -> Vec<Destination> {
    if !open {
        return vec![];
    }
    let (control, panel, label, instruction) = match topic {
        "voiceover" | "missing-take" => (
            "voiceover",
            "Tools",
            "Voiceover",
            "Move the playhead to your start frame. Recording starts only when you press Record.",
        ),
        "color" => (
            "color",
            "Color",
            "Color grading",
            "Select a video clip and move the playhead over it. Start with white balance.",
        ),
        "color-lut" if editor == Editor::Mac => (
            "color",
            "Color",
            "3D LUT",
            "Select a video clip. Choose Load .cube LUT… or click the current LUT filename.",
        ),
        "color-scopes" if editor == Editor::Mac => (
            "color",
            "Color",
            "Video scopes",
            "Choose Luma, RGB Parade or Vectorscope on the right of the Color panel.",
        ),
        "exposure" => (
            "inspector",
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
        _ => return vec![],
    };
    vec![Destination {
        control,
        panel,
        label,
        instruction,
    }]
}
