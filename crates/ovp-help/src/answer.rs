//! Extractive RAG. The optional model picks a passage within one retrieved
//! manual section. Only the application's own text ever reaches a reader.
use crate::search::{search, words, Editor, Topic};
use neural_help::Selection as Passages;
use serde::{Deserialize, Serialize};

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Question {
    text: String,
    step: Option<crate::follow_up::Place>,
    previous_topic: Option<String>,
    #[serde(default)]
    previous_passages: Vec<usize>,
    #[serde(default)]
    pub(crate) use_model: bool,
    #[serde(default)]
    context: Context,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
struct Context {
    editor: Editor,
    project_open: bool,
    has_media: bool,
    has_clips: bool,
    selection: Selection,
    locked: bool,
    on_original: bool,
    task_active: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Selection {
    #[default]
    None,
    Picture,
    Audio,
    Other,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
    pub label: &'static str,
    pub instructions: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    /// When requested, only these manual excerpts can be highlighted. The
    /// editor presents the whole answer before connecting to Neural Hub.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<Passages>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub definition: Option<&'static crate::glossary::Definition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_reply: Option<crate::follow_up::StepReply>,
    pub destinations: Vec<crate::Destination>,
    pub scopes: Vec<Scope>,
    pub passage_ids: Vec<usize>,
    pub mode: &'static str,
    pub source: Option<&'static Topic>,
    pub excerpts: Vec<&'static str>,
    // When several steps must be kept together, emphasize the one that
    // most directly answers the question without reordering the procedure.
    pub highlight: Option<usize>,
    pub related: Vec<&'static Topic>,
    pub hint: Option<&'static str>,
    pub panel: Option<&'static str>,
    pub notice: Option<String>,
}

pub fn ask(question: Question) -> Result<Answer, String> {
    ask_with(question, None)
}

/// A selector can only pick an entry within a single visible manual section.
/// Editing, navigation, workflow and the manual fallback remain in Studio.
pub type Selector<'a> = dyn FnMut(&Passages) -> Result<usize, String> + 'a;
pub fn ask_with(question: Question, selector: Option<&mut Selector<'_>>) -> Result<Answer, String> {
    let text = question.text.trim();
    if !neural_help::valid_question(&question.text) {
        return Err("Enter a short question about editing in Studio.".into());
    }
    if question.context.project_open {
        if let Some(place) = &question.step {
            if let Some(reply) = crate::follow_up::respond(text, place, question.context.editor) {
                return Ok(reply);
            }
        }
    }
    let audio = question
        .step
        .as_ref()
        .filter(|_| question.context.project_open)
        .and_then(|step| step.audio_context(question.context.editor))
        .unwrap_or(question.context.selection == Selection::Audio);
    let text = crate::glossary::contextual_question(text, audio);
    let hits = search(text, question.previous_topic.as_deref());
    let Some(first) = hits.first() else {
        return Ok(Answer {
            selection: None, definition: None, step_reply: None, mode: "unknown", destinations: vec![], passage_ids: vec![], scopes: vec![], source: None, highlight: None, excerpts: vec![], related: vec![], panel: None, hint: None,
            notice: Some("I couldn’t find that in the Studio manual. Try describing what you see or what you want to change, like “My voice is too quiet.”".into())
        });
    };
    let topic = first.topic;
    let definition = crate::glossary::lookup(text);
    // A platform question can ask about an editor other than the one
    // running here. Show its instructions but never navigate the wrong UI.
    let native = question.context.editor;
    let terms = words(text);
    let mac = terms.iter().any(|w| w == "mac");
    let portable = terms.iter().any(|w| w == "windows" || w == "linux");
    let requested = match (mac, portable) {
        (true, false) => Some(Editor::Mac),
        (false, true) => Some(Editor::Portable),
        (true, true) => None,
        _ => Some(native),
    };
    let can_navigate = requested == Some(native);
    if can_navigate {
        if let Some(answer) = playback_choices(topic, text, &question.context) {
            return Ok(answer);
        }
    }
    let visible: Vec<_> = (0..topic.passages.len())
        .filter(
            |&i| match (topic.editors.get(i).copied().flatten(), requested) {
                (Some(editor), Some(target)) => editor == target,
                _ => true,
            },
        )
        .collect();
    let focus = if visible.contains(&first.focus) {
        first.focus
    } else {
        visible[0]
    };
    let mut notice = None;
    let mut mode = "guide";
    // This choice is never made by a search score, language parser or model.
    let recovery = topic.id == "agent-recovery";
    let scopes = if recovery {
        topic.passages.iter().filter_map(|p| scope(p)).collect()
    } else {
        vec![]
    };
    // Platform-only follow-ups refer to the same procedure. Reuse just the
    // prior passage numbers. No transcript is stored or sent to inference.
    let prior = &question.previous_passages;
    let replay = first.continuation
        && topic.editors.is_empty()
        && !recovery
        && !prior.is_empty()
        && prior.windows(2).all(|pair| pair[0] < pair[1])
        && prior.iter().all(|i| *i < topic.passages.len());
    let mut target = can_navigate
        .then(|| match definition {
            Some(term) => term.destination(native),
            None => crate::guide::target(&topic.id, native, &terms, text),
        })
        .flatten();
    // Begin at the next useful step and leave earlier steps reachable.
    // Only presence flags cross the boundary, never media or filenames.
    if let Some(lesson) = &mut target {
        if topic.id == "quick-start" {
            let start = if question.context.has_clips {
                "ruler"
            } else if question.context.has_media {
                "append"
            } else {
                "import"
            };
            lesson.begin_at(start);
        }
    }
    let mut destinations = Vec::new();
    let (hint, panel) = if !can_navigate {
        (None, None)
    } else if let Some(lesson) =
        target.filter(|_| topic.id == "templates" && question.context.project_open)
    {
        // Saving and loading have opposite prerequisites. Offer both actions
        // for preset requests, with the direct question listed first.
        for (control, label) in template_actions(text) {
            let mut option = lesson;
            option.begin_at(control);
            option.label = label;
            option.control = control;
            destinations.push(option);
        }
        if destinations.is_empty() {
            destinations.push(lesson);
        }
        let hint = if destinations.len() > 1 {
            Some("Save layer makes a file from the selected title, graphic or still. Load layer places a preset you already have at the red line.")
        } else {
            None
        };
        (hint, Some(destinations[0].panel))
    } else if let Some(lesson) = target.filter(|lesson| {
        topic.id == "cue-edit"
            && question.context.project_open
            && terms.iter().any(|w| w == "off")
            && matches!(
                lesson.steps[lesson.start].control.as_str(),
                "cue-time" | "cue-visible"
            )
    }) {
        // “My subtitles are off” can mean out of sync or invisible.
        // Let the user choose directly instead of trusting keyword order.
        let mut choices = [
            ("cue-time", "Adjust subtitle timing"),
            ("cue-visible", "Show or hide subtitles"),
        ];
        if lesson.steps[lesson.start].control == "cue-visible" {
            choices.reverse();
        }
        for (control, label) in choices {
            let mut d = lesson;
            d.begin_at(control);
            d.control = control;
            d.label = label;
            destinations.push(d);
        }
        (Some("If the words appear too early or late, adjust timing. If they disappeared or you want a clean picture, check track visibility."), Some("Captions"))
    } else if topic.id == "trim-choices"
        || topic.id == "linked-sound"
            && definition.is_none()
            && !crate::lessons::is_prompt("linked-sound", native, text)
            && !terms
                .iter()
                .any(|t| matches!(t.as_str(), "detach" | "unlink" | "separate" | "split"))
    {
        // Never choose which part to discard on the strength of a keyword.
        // Distinct keys also identify separate lessons that start on the ruler.
        let options: &[(&str, &str)] = if topic.id == "trim-choices" {
            &[
                ("range-export", "Keep a section in a new file"),
                ("trim-start", "Remove the beginning"),
                ("shorten", "Remove the end"),
                ("cut-middle", "Remove the middle"),
                ("remove-clip", "Remove a whole clip"),
            ]
        } else {
            &[
                ("mute", "Keep the picture, mute sound"),
                ("hide-picture", "Keep sound, hide the picture"),
                ("keep-sound", "Protect the original sound"),
                ("linked-sound", "Edit each part separately"),
            ]
        };
        if question.context.project_open {
            for &(id, label) in options {
                if let Some(mut d) = crate::lessons::find(id, native) {
                    d.label = label;
                    d.control = id;
                    destinations.push(d);
                }
            }
        }
        if topic.id == "trim-choices"
            && terms
                .iter()
                .any(|w| matches!(w.as_str(), "beginning" | "first" | "opening" | "start"))
        {
            // If the user names a section and then asks to discard it, put
            // the matching guide first. Choosing a guide never edits the cut.
            let names_first = terms
                .iter()
                .position(|w| matches!(w.as_str(), "first" | "beginning" | "opening" | "start"));
            let remove = terms.iter().position(|w| {
                matches!(
                    w.as_str(),
                    "lose" | "cut" | "remove" | "trim" | "chop" | "skip"
                )
            });
            if remove > names_first
                && !terms.iter().any(|w| {
                    matches!(
                        w.as_str(),
                        "except" | "keep" | "before" | "after" | "only" | "last" | "end"
                    )
                })
            {
                if let Some(i) = destinations
                    .iter()
                    .position(|d| d.lesson == Some("trim-start"))
                {
                    destinations[..=i].rotate_right(1);
                }
            }
            (Some("Choose Remove the beginning to start the shot later. Check the linked sound and any gap left behind. Keep a section in a new file exports a copy without changing the cut."), None)
        } else {
            (None, None)
        }
    } else if topic.id == "file-choices" {
        if question.context.project_open {
            for (id, label) in [
                ("import-files", "Import a recording"),
                ("media-layout", "Find imported files"),
                ("save-project", "My editable project"),
                ("mp4", "Make a movie file"),
            ] {
                if let Some(mut tour) = crate::lessons::find(id, native) {
                    tour.label = label;
                    destinations.push(tour);
                }
            }
        }
        (None, None)
    } else if topic.id == "audio-balance" {
        if question.context.project_open {
            for (id, label) in [
                ("volume", "One sound clip"),
                ("mix", "A whole track"),
                ("ducking", "Dip music during speech"),
            ] {
                if let Some(mut tour) = crate::lessons::find(id, native) {
                    tour.label = label;
                    destinations.push(tour);
                }
            }
            (
                Some("On one sound strip, both sounds change together. On separate strips, choose what to change."),
                None,
            )
        } else {
            (
                Some("Open your project to follow any of these three guides."),
                None,
            )
        }
    } else {
        destinations.extend(target.filter(|_| question.context.project_open));
        guidance(topic.id.as_str(), &question.context, target)
    };
    let excerpts = if !topic.editors.is_empty() {
        visible
            .iter()
            .map(|&i| topic.passages[i].as_str())
            .collect()
    } else if replay {
        prior.iter().map(|i| topic.passages[*i].as_str()).collect()
    } else {
        passages(topic, text, focus)
    };
    let passage_ids = topic
        .passages
        .iter()
        .enumerate()
        .filter_map(|(i, p)| excerpts.contains(&p.as_str()).then_some(i))
        .collect();
    let hint = if topic.id == "add-subtitles"
        && terms.iter().any(|s| {
            matches!(
                s.as_str(),
                "voiceover" | "narration" | "missing" | "recording"
            )
        }) {
        Some("Recording a voice does not add captions automatically. First check whether an existing caption track is hidden. If there is none, make a timed SRT or WebVTT with a transcription tool and import it into Captions.")
    } else {
        hint
    };
    let mut highlight = (excerpts.len() > 1 && !recovery && !replay)
        .then(|| excerpts.iter().position(|p| p == &topic.passages[focus]))
        .flatten();
    // Narrow to the instructions on screen first. Even a valid but poor
    // selection can never displace a prerequisite, warning or control.
    let mut selection = None;
    if !recovery
        && !first.continuation
        && excerpts.len() > 1
        && (question.use_model || selector.is_some())
    {
        if let Ok(input) = Passages::new(
            question.text.trim().into(),
            excerpts.iter().map(|p| (*p).to_owned()).collect(),
        ) {
            if let Some(choose) = selector {
                if let Some(index) = choose(&input).ok().and_then(|i| input.choice(i)) {
                    mode = "local";
                    highlight = Some(index);
                } else {
                    notice = Some("Showing the manual match.".into());
                }
            } else {
                selection = Some(input);
            }
        }
    }
    Ok(Answer {
        selection,
        definition,
        step_reply: None,
        mode,
        destinations,
        scopes,
        passage_ids,
        source: Some(topic),
        excerpts,
        highlight,
        related: hits.iter().skip(1).map(|h| h.topic).collect(),
        hint,
        panel,
        notice,
    })
}

// “I add a clip and there's no sound” and “I want to add a clip
// with no sound” overlap almost completely. Pair the possible outcomes
// with explicit, read-only guide links. Never start either edit on a guess.
fn playback_choices(primary: &'static Topic, text: &str, c: &Context) -> Option<Answer> {
    let lower = text.to_lowercase();
    let words: Vec<_> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let negated = words
        .windows(2)
        .any(|p| matches!(p[0], "t" | "not" | "dont") && p[1] == "want");
    let has = |set: &[&str]| words.iter().any(|w| set.contains(w));
    let requested =
        crate::search::requests_verb(&words, "end") || crate::search::requests_verb(&words, "play");
    let editing = !has(&["why", "fix", "troubleshoot"])
        && (requested
            || has(&[
                "add", "insert", "create", "make", "keep", "put", "want", "leave", "remove",
                "delete", "change", "import", "need", "turn", "show", "place", "get", "have",
                "set", "use", "include", "give", "display", "start", "cut", "like",
            ]));
    const SOUND: &[&str] = &["silent-playback", "mute", "add-music", "keep-sound"];
    const PICTURE: &[&str] = &["missing-picture", "black-gap", "templates"];
    let id = primary.id.as_str();
    // Bind ambiguous adjectives to the object. “No gap” is not
    // “no sound”, and black lettering isn't a black screen.
    let no_sound = words
        .windows(2)
        .any(|p| matches!(p, ["no", "audio" | "sound"]));
    let monochrome = words.windows(3).any(|p| p == ["black", "and", "white"])
        || words.windows(2).any(|p| p == ["black", "white"]);
    let black_screen = !monochrome
        && (words.windows(2).any(|p| {
            matches!(
                p,
                ["black" | "blank", "screen" | "background"] | ["on" | "over", "black"]
            )
        }) || words.windows(3).any(|p| {
            matches!(
                p,
                [
                    "screen" | "video" | "picture" | "preview",
                    "is" | "goes" | "went" | "turns" | "turned",
                    "black" | "blank"
                ]
            )
        }));
    let (section, choices) = if id == "sound-choices"
        || SOUND.contains(&id)
            && (negated
                || editing
                    && !has(&["unmute"])
                    && (no_sound || has(&["silent", "muted", "hear", "missing"])))
    {
        ("sound-choices", SOUND)
    } else if id == "picture-choices"
        || PICTURE.contains(&id)
            && editing
            && (if id == "templates" {
                black_screen
            } else {
                has(&["black", "blank"])
            })
    {
        ("picture-choices", PICTURE)
    } else {
        return None;
    };
    // A named Guide card already states the intended result.
    if crate::lessons::is_prompt(id, c.editor, text) {
        return None;
    }
    let source = crate::search::topic(section)?;
    let mut destinations = vec![];
    let mut related = vec![];
    if !c.project_open {
        // The text-only welcome screen can expand the original instructions
        // for each outcome without offering unavailable navigation.
        related.extend(choices.iter().filter_map(|id| crate::search::topic(id)));
    } else {
        for id in choices {
            let mut guide = crate::lessons::find(id, c.editor)?;
            if *id == "mute" && has(&["track", "tracks", "row"]) && !has(&["clip", "clips"]) {
                guide.begin_at("mixer");
            }
            if *id == "black-gap"
                && has(&["after", "end", "last", "ends", "ending"])
                && !has(&["between"])
            {
                guide.begin_at("import");
                guide.label = "Add a black ending";
            }
            if primary.id == *id {
                destinations.insert(0, guide)
            } else {
                destinations.push(guide)
            }
        }
    }
    Some(Answer {
        selection: None,
        definition: None,
        step_reply: None,
        mode: "guide",
        destinations,
        source: Some(source),
        scopes: vec![],
        excerpts: source.passages.iter().map(String::as_str).collect(),
        passage_ids: (0..source.passages.len()).collect(),
        related,
        hint: None,
        panel: None,
        notice: None,
        highlight: None,
    })
}

fn template_actions(text: &str) -> Vec<(&'static str, &'static str)> {
    let lower = text.to_lowercase();
    let words: Vec<_> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let start = words
        .iter()
        .rposition(|w| matches!(*w, "how" | "where"))
        .unwrap_or_default();
    let save = ("template-file", "Save a layer preset");
    let load = ("template-load", "Use a saved preset");
    let clause = &words[start..];
    let noun = |w: &&str| matches!(*w, "preset" | "presets" | "template" | "templates");
    let preset = words.iter().any(noun);
    let from_preset = clause.iter().position(noun).is_some_and(|n| {
        clause[..n].iter().rev().find_map(|w| match *w {
            "from" | "using" | "with" | "use" => Some(true),
            "create" | "make" | "build" | "save" => Some(false),
            _ => None,
        }) == Some(true)
    });
    let requested = words[start..]
        .iter()
        .chain(&words[..start])
        .find_map(|word| match *word {
            "save" | "saving" => Some(save),
            "load" | "loading" | "import" | "reuse" | "reusing" => Some(load),
            "use" | "using" | "create" | "make" | "build" if from_preset => Some(load),
            "create" | "make" | "build" | "export" if preset => Some(save),
            _ => None,
        });
    // A button explicitly names each direction. Even a bare “title preset”
    // never forces the user through the wrong prerequisites.
    match requested {
        Some(choice) if choice == save => vec![save, load],
        Some(_) => vec![load, save],
        None if preset || words.contains(&"saved") => vec![load, save],
        None => vec![],
    }
}

/// Selecting a rollback scope requires the reader's explicit choice.
fn scope(line: &'static str) -> Option<Scope> {
    line.split_once(" — ").map(|(label, instructions)| Scope {
        label,
        instructions,
    })
}

fn passages(topic: &'static Topic, text: &str, focus: usize) -> Vec<&'static str> {
    let terms = words(text);
    let has = |group: &[&str]| terms.iter().any(|w| group.contains(&w.as_str()));
    let all: Vec<_> = topic.passages.iter().map(String::as_str).collect();
    let with = |markers: &[&str]| {
        all.iter()
            .copied()
            .filter(|p| markers.iter().any(|m| p.contains(m)))
            .collect::<Vec<_>>()
    };
    // Keep procedures and their warnings intact. Split only sections
    // that cover several independent actions.
    let chosen = match topic.id.as_str() {
        "help-privacy" => return all,
        "remove-model"
            if has(&[
                "old",
                "older",
                "previous",
                "legacy",
                "duplicate",
                "original",
                "copies",
            ]) =>
        {
            return all
        }
        "remove-model" => with(&["turn off", "To recover disk space"]),
        "file-choices" => topic.passages.iter().map(String::as_str).collect(),
        "cue-edit" => match crate::search::cue_focus(text, &terms) {
            "cue-visible" => with(&["To remove captions from the picture"]),
            "cue-time" | "cue-split" => with(&["Enter whole frames"]),
            "cue-style" => with(&["Choose Classic"]),
            "cue-export" => with(&["For delivery you can also"]),
            "cue-language" if has(&["scc", "mcc", "ttml"]) => {
                with(&["For delivery you can also", "For SCC and MCC"])
            }
            "cue-language" => with(&["Set Language and Label"]),
            _ => with(&["A cue is one subtitle", "Enter whole frames"]),
        },
        "agent-recovery" => all.iter().copied().filter(|p| scope(p).is_none()).collect(),
        "review"
            if has(&["proposal", "proposals", "reject", "approve"])
                && !has(&["permission", "access", "connect"]) =>
        {
            with(&["For an explicit proposal"])
        }
        "review"
            if has(&[
                "pause",
                "resume",
                "cancel",
                "stop",
                "end",
                "disconnect",
                "remove",
                "revoke",
                "kick",
                "block",
                "unpair",
            ]) =>
        {
            let mut relevant = vec!["Use Pause", "Use Connect Agent to check"];
            if has(&[
                "original",
                "touching",
                "protect",
                "permission",
                "trusted",
                "autonomous",
                "supervised",
            ]) {
                relevant.extend(["For a first reel", "Both Trusted and Autonomous"]);
            }
            with(&relevant)
        }
        "review" if has(&["reinstall", "moved", "broke"]) => with(&["Reinstall"]),
        "review"
            if has(&[
                "connect",
                "connection",
                "reconnect",
                "enable",
                "setup",
                "set",
                "copy",
                "install",
                "pair",
                "trusted",
                "draft",
                "original",
                "protect",
                "touching",
                "supervised",
                "autonomous",
                "permission",
            ]) || all[focus].starts_with(|c: char| c.is_ascii_digit()) =>
        // Always describe the full permissions before the user grants access.
        {
            all.iter()
                .copied()
                .filter(|p| {
                    p.starts_with(|c: char| c.is_ascii_digit())
                        || p.contains("For a first reel")
                        || p.contains("Both Trusted and Autonomous")
                })
                .collect()
        }
        "review" => vec![all[focus]],
        "keys" if has(&["remap", "binding", "change", "customize"]) => {
            with(&["To change a letter"])
        }
        "keys" if has(&["split", "blade", "cut", "scissor"]) => {
            with(&["Press B", "To cut a video in half"])
        }
        "keys" => with(&["Press B", "To change a letter"]),
        "trim-tools" => {
            let mut markers = vec![];
            if has(&["slip"]) || (has(&["replace"]) && has(&["frame", "duration"])) {
                markers.push("Slip changes");
            }
            if has(&["roll", "point"]) {
                markers.push("Roll moves");
            }
            if has(&["slide"]) {
                markers.push("Slide moves");
            }
            if has(&["ripple"]) || (has(&["trim"]) && has(&["gap"])) {
                markers.push("ripple trim");
            }
            if has(&["gap", "space"]) && (has(&["close"]) || !has(&["ripple", "trim"])) {
                markers.push("Close gap before");
            }
            if markers.is_empty() {
                vec![all[focus]]
            } else {
                if markers
                    .iter()
                    .any(|p| !p.contains("ripple") && !p.contains("gap"))
                {
                    markers.push("In Tools, select a clip");
                }
                with(&markers)
            }
        }
        "background-preview"
            if has(&[
                "clear", "remove", "storage", "space", "full", "limit", "capacity", "many", "keep",
            ]) =>
        {
            with(&["Clear previews", "Clear all project previews"])
        }
        "background-preview"
            if !has(&["stale", "resolution", "pause", "cancel", "size", "range"]) =>
        {
            with(&["Render preview", all[focus]])
        }
        "interchange" if crate::search::importing_timeline(text, &terms) => {
            with(&["Timeline Interchange", "Import Premiere Pro"])
        }
        "interchange" => with(&[
            "Check interchange",
            "FCPXML carries",
            "OTIO substitutes",
            "EDL lists",
            "AAF has separate",
            "Timeline Interchange",
            "Editorial interchange",
        ]),
        "stems"
            if has(&["whole", "full", "mix"])
                && !has(&["bus", "track", "effect", "stem", "music", "dialogue"]) =>
        {
            with(&["full mix for everything", "Stems start"])
        }
        "stems"
            if has(&["track", "single", "one"])
                && !has(&[
                    "mix", "whole", "full", "effect", "bus", "parent", "stem", "music", "dialogue",
                ]) =>
        {
            with(&["Track WAV", "Stems start"])
        }
        _ if all.iter().any(|p| p.starts_with("1. ")) => return all,
        _ if all.len() <= 2
            || matches!(
                topic.id.as_str(),
                "dynamic-loudness"
                    | "audio-balance"
                    | "install"
                    | "voiceover"
                    | "media-transitions"
                    | "queue"
                    | "relink"
                    | "upgrade"
                    | "collect"
                    | "restore"
                    | "stems"
            ) =>
        {
            return all
        }
        _ => vec![all[focus]],
    };
    if chosen.is_empty() {
        return all;
    }
    chosen
}

fn guidance(
    id: &str,
    c: &Context,
    target: Option<crate::Destination>,
) -> (Option<&'static str>, Option<&'static str>) {
    if !c.project_open {
        if id == "quick-start" {
            return (Some("On Recent Projects, choose New Project for your own footage or Open Demo to practice. Ask for your first video inside the project for a guided tour."), None);
        }
        let hint = target
            .is_some()
            .then_some("Open a project and ask again to see this control in the editor.");
        return (hint, None);
    }
    let panel = if let Some(destination) = target {
        destination.panel
    } else {
        match id {
            "agent-recovery" | "restore-revision" => "History",
            "review" | "agent-same-cut" | "alternate" | "cuts" | "agent-first-cut" => "Cuts",
            "relink" | "clip-usage" | "favorites" => "Media",
            "cue-edit" | "captions" | "passage" => "Captions",
            "trim-tools" | "interchange" => "Tools",
            _ => return (None, None),
        }
    };
    let audio = matches!(
        id,
        "dynamic-loudness" | "music-fit" | "ducking" | "clean" | "sync" | "volume"
    );
    let picture = matches!(
        id,
        "transitions"
            | "media-transitions"
            | "masks"
            | "stabilize"
            | "scenes"
            | "transform"
            | "speed"
            | "crop"
            | "color"
            | "white-balance"
            | "exposure"
            | "color-match"
    );
    let hint =
        if (audio || picture || id == "trim-tools") && c.locked && c.selection != Selection::None {
            Some("The selected track is locked. Check the lock before editing this clip.")
        } else if audio && c.selection != Selection::Audio {
            Some("Select an audio clip on the timeline first.")
        } else if picture && c.selection != Selection::Picture {
            Some("Select a picture clip on the timeline first.")
        } else if matches!(id, "agent-same-cut" | "review" | "agent-recovery") && c.task_active {
            Some("An agent has an active task on this cut. Check its progress above the viewer.")
        } else if id == "agent-same-cut" && !c.on_original {
            Some("You’re viewing an alternate cut. The walkthrough starts on Original.")
        } else {
            None
        };
    (hint, Some(panel))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_model_cannot_supply_text_or_choose_a_nonexistent_passage() {
        let input = Passages::new("How?".into(), vec!["Step".into()]).unwrap();
        assert_eq!(input.decode("A"), Some(0));
        for s in [
            "B",
            "",
            "a",
            "AB",
            "A\n",
            "A. click Delete",
            "<think>",
            "X",
            "🧑",
        ] {
            assert_eq!(input.decode(s), None);
        }
    }
}
