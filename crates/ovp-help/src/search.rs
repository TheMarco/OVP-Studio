//! Offline, field-weighted retrieval over the actual manual. Grouping by
//! anchor keeps ordered instructions intact and gives each result a real link.
mod clips;

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

#[derive(Serialize, Deserialize, Debug)]
pub struct Topic {
    pub id: String,
    pub title: String,
    pub chapter: String,
    pub passages: Vec<String>,
    #[serde(default, skip_serializing)]
    pub(crate) editors: Vec<Option<Editor>>,
}

#[derive(Clone, Copy, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Editor {
    Mac,
    Portable,
}

impl Default for Editor {
    fn default() -> Self {
        if cfg!(target_os = "macos") {
            Self::Mac
        } else {
            Self::Portable
        }
    }
}

struct Entry {
    topic: Topic,
    heading: Vec<String>,
    names: Vec<Vec<String>>,
    exact: HashSet<String>,
    phrases: Vec<Vec<String>>,
    paragraphs: Vec<Vec<String>>,
    counts: HashMap<String, usize>,
    length: usize,
}

struct Index {
    entries: Vec<Entry>,
    idf: HashMap<String, f32>,
    mean: f32,
}

static INDEX: LazyLock<Index> = LazyLock::new(|| {
    let mut names = HashMap::new();
    for line in include_str!("../guide/terms.txt")
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let mut groups = line.split('|');
        let id = groups.next().unwrap();
        assert!(names
            .insert(
                id,
                groups
                    .map(|s| (words(s), literal(s)))
                    .filter(|(p, _)| !p.is_empty())
                    .collect::<Vec<_>>()
            )
            .is_none());
    }
    let topics: Vec<Topic> = serde_json::from_str(include_str!("../guide/manual.json")).unwrap();
    let mut freq: HashMap<String, f32> = HashMap::new();
    let mut total = 0;
    let entries = topics
        .into_iter()
        .map(|topic| {
            let heading = words(&topic.title);
            let paragraphs: Vec<_> = topic.passages.iter().map(|p| words(p)).collect();
            let names = names.remove(topic.id.as_str()).unwrap_or_default();
            let exact = names
                .iter()
                .filter(|(n, raw)| raw.len() == 1 && n.len() == 1)
                .map(|(n, _)| n[0].clone())
                .collect();
            let phrases = names
                .iter()
                .filter(|(n, raw)| n.len() == 1 && raw.len() > 1)
                .map(|(_, raw)| raw.clone())
                .collect();
            let names: Vec<_> = names.into_iter().map(|(n, _)| n).collect();
            let mut counts = HashMap::new();
            for w in paragraphs.iter().flatten() {
                *counts.entry(w.clone()).or_default() += 1;
            }
            let length = counts.values().sum();
            total += length;
            let unique: HashSet<_> = counts
                .keys()
                .chain(heading.iter())
                .chain(names.iter().flatten())
                .collect();
            for w in unique {
                *freq.entry(w.clone()).or_default() += 1.;
            }
            Entry {
                topic,
                heading,
                names,
                exact,
                phrases,
                paragraphs,
                counts,
                length,
            }
        })
        .collect::<Vec<_>>();
    assert!(
        names.is_empty(),
        "Each help synonym needs a real manual anchor"
    );
    let n = entries.len() as f32;
    let idf = freq
        .into_iter()
        .map(|(term, df)| (term, (1. + (n - df + 0.5) / (df + 0.5)).ln().max(0.45)))
        .collect();
    Index {
        entries,
        idf,
        mean: total as f32 / n,
    }
});

pub(crate) fn topic(id: &str) -> Option<&'static Topic> {
    INDEX
        .entries
        .iter()
        .map(|entry| &entry.topic)
        .find(|topic| topic.id == id)
}

fn literal(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(crate) fn is_movement(word: &str) -> bool {
    matches!(word, "move" | "position" | "reposition" | "shift" | "align")
}

pub(crate) fn words(text: &str) -> Vec<String> {
    let lower = text.to_lowercase().replace('é', "e").replace('’', "'");
    let parts: Vec<_> = lower
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .map(|p| p.trim_matches('\''))
        .filter(|p| !p.is_empty())
        .collect();
    let mut remaining = parts.as_slice();
    let mut normalized = Vec::new();
    while !remaining.is_empty() {
        let (word, skip) = match remaining {
            ["where", "did", "i" | "we", "use", ..] | ["where", "have", "i" | "we", "used", ..] => {
                ("usage", 4)
            }
            ["get", "rid", "of", ..] => ("remove", 3),
            ["throw" | "throwing", "away", ..] => ("remove", 2),
            ["ai", "agent" | "agents", ..] => ("agent", 2),
            ["edit" | "editing", "access" | "permission" | "permissions" | "connection" | "pairing", ..] => {
                (remaining[1], 2)
            }
            ["not" | "isn't" | "wasn't" | "aren't", "loud", "enough", ..] => ("quiet", 3),
            ["roll", "back", ..] => ("rollback", 2),
            ["play", "back", ..] => ("playback", 2),
            ["tell" | "ask", "you", ..] => ("instruct", 2),
            ["take" | "taking", "out", ..] => ("remove", 2),
            ["right", "side" | "way", "up", ..] => ("upright", 3),
            ["on", "its", "side", ..] => ("sideways", 3),
            // Normalize the movement verb before interpreting "up". Keep
            // that direction in "shift the picture up" but drop "speed up".
            ["shifting" | "shifted", ..] => ("shift", 1),
            ["repositioning" | "repositioned", ..] => ("reposition", 1),
            ["aligning" | "aligned", ..] => ("align", 1),
            ["moving" | "moved", ..] => ("move", 1),
            ["positioning" | "positioned", ..] => ("position", 1),
            ["up", ..] if normalized.iter().any(|&s| is_movement(s)) => ("upward", 1),
            ["real", "time", ..] => ("realtime", 2),
            ["back", "out", ..]
                if !normalized.iter().any(|&s| {
                    matches!(
                        s,
                        "zoom"
                            | "zooming"
                            | "zoomed"
                            | "pull"
                            | "pulling"
                            | "pulled"
                            | "fade"
                            | "fading"
                            | "faded"
                            | "pan"
                            | "panning"
                            | "panned"
                    )
                }) =>
            {
                ("undo", 2)
            }
            _ => (remaining[0], 1),
        };
        normalized.push(word);
        remaining = &remaining[skip..];
    }
    normalized
        .into_iter()
        .filter_map(|w| {
            let w = w.strip_suffix("'s").unwrap_or(w);
            // Remove conversational filler before scoring. Keep single-letter
            // shortcuts, file formats and numbers such as 9:16.
            let w = match w {
                "" | "i" | "a" | "the" | "me" | "you" | "we" | "my" | "its" | "our" | "your"
                | "this" | "it" | "that" | "an" | "by" | "and" | "do" | "does" | "did" | "how"
                | "can" | "is" | "are" | "was" | "would" | "could" | "should" | "there"
                | "will" | "at" | "for" | "on" | "in" | "of" | "to" | "or" | "as" | "from"
                | "into" | "with" | "out" | "but" | "about" | "what" | "what's" | "why"
                | "where" | "which" | "when" | "then" | "get" | "want" | "please" | "studio"
                | "ovp" | "just" | "only" | "have" | "i'm" | "i'd" | "i've" | "using" | "use"
                | "need" | "help" | "tell" | "make" | "some" | "like" | "way" | "if" | "while"
                | "also" | "still" | "so" | "too" | "able" | "be" | "any" | "up" | "than"
                | "via" | "someone" | "few" | "each" | "together" | "several" | "go" | "has"
                | "here" | "something" => return None,
                "assistant" | "agents" | "bot" => "agent",
                "timeline" | "timelines" => "timeline",
                "narrating" | "narration" => "narrate",
                "entire" => "whole",
                "cutting" | "editing" => "edit",
                "colour" | "colours" | "colors" => "color",
                "changing" | "changed" => "change",
                "movies" => "movie",
                "playing" | "plays" => "play",
                "stuttering" | "stuttered" => "stutter",
                "grading" | "graded" => "grade",
                "proxies" => "proxy",
                "renaming" => "renamed",
                "recorded" => "record",
                "transferring" => "transfer",
                "drafts" => "draft",
                "rushes" => "media",
                "macos" | "macbook" => "mac",
                "ubuntu" => "linux",
                "footage" | "videos" => "video",
                "wavs" => "wav",
                "restarting" | "restarted" => "restart",
                "microphones" | "mic" => "microphone",
                "song" | "songs" | "soundtrack" => "music",
                "speaking" | "talks" | "speaks" | "talking" => "speech",
                "grey" | "gray" | "greyed" | "grayed" => "disabled",
                "rotating" | "rotated" => "rotate",
                "tilt" | "tilting" => "tilted",
                "turning" | "turned" => "turn",
                "straightening" | "straightened" => "straighten",
                "zooming" | "zoomed" => "zoom",
                "resizing" | "resized" => "resize",
                "scaling" | "scaled" => "scale",
                "enlarging" | "enlarged" => "enlarge",
                "shrinking" | "shrunk" => "shrink",
                "trimming" | "trimmed" => "trim",
                "cuts" => "cut",
                "copying" | "copied" => "copy",
                "paste" | "pasting" => "paste",
                "keyframes" => "keyframe",
                "added" | "adding" => "add",
                "deleted" | "deleting" => "remove",
                "automatically" => "automatic",
                "downloading" => "download",
                "dependencies" => "dependency",
                "failing" | "fails" | "failure" => "failed",
                "hanging" | "hangs" | "hung" => "hang",
                "installing" | "installation" => "install",
                "conversation" | "conversations" => "chat",
                "finding" | "locate" => "find",
                "syncing" | "synchronize" | "synchronise" => "sync",
                "vertical" | "portrait" => "portrait",
                "sec" | "secs" | "second" | "seconds" => "second",
                "min" | "mins" | "minutes" => "minute",
                unit if ["s", "sec", "secs"].iter().any(|suffix| {
                    unit.strip_suffix(suffix)
                        .is_some_and(|n| n.parse::<u32>().is_ok())
                }) =>
                {
                    "second"
                }
                "fps" => "framerate",
                rate if rate
                    .strip_suffix("fps")
                    .is_some_and(|n| n.parse::<u32>().is_ok()) =>
                {
                    "framerate"
                }
                "undoing" | "undone" => "undo",
                "discarding" | "discard" => "remove",
                "hole" | "holes" => "gap",
                "runtime" | "length" => "duration",
                "subtitles" | "subtitle" | "captions" => "caption",
                "quieter" | "softer" | "reduce" | "lowering" => "lower",
                "delete" | "remove" | "removing" => "remove",
                "animation" | "animated" | "animate" => "animation",
                w if w.len() > 4
                    && w.ends_with('s')
                    && !w.ends_with("ss")
                    && !w.ends_with("us")
                    && !matches!(
                        w,
                        "windows" | "lufs" | "aftereffects" | "prores" | "sideways"
                    ) =>
                {
                    &w[..w.len() - 1]
                }
                _ => w,
            };
            Some(w.to_owned())
        })
        .collect()
}

use neural_help::{near, phrase, term_score};

#[derive(Debug)]
pub struct Hit {
    pub topic: &'static Topic,
    pub focus: usize,
    pub(crate) continuation: bool,
    score: f32,
}

fn has(terms: &[String], options: &[&str]) -> bool {
    terms.iter().any(|term| options.contains(&term.as_str()))
}

fn before_without(terms: &[String]) -> (&[String], &[String]) {
    match terms.iter().position(|w| w == "without") {
        Some(at) if at > 0 => (&terms[..at], &terms[at + 1..]),
        _ => (terms, &[]),
    }
}

// Use the original words here. In a keyword index "remove AI from chat"
// has exactly the same words as "remove AI chat".
fn has_chat_object(raw: &[String]) -> bool {
    let Some(verb) = raw.iter().position(|w| {
        matches!(
            w.as_str(),
            "remove" | "clear" | "erase" | "delete" | "forget"
        )
    }) else {
        return false;
    };
    // Keep modifiers on a noun, and stop at the next clause. "from the
    // chat" and "but keep chat history" describe a different object.
    let object = raw[verb + 1..].iter().take_while(|w| {
        !matches!(
            w.as_str(),
            "but"
                | "without"
                | "and"
                | "from"
                | "in"
                | "for"
                | "inside"
                | "on"
                | "within"
                | "instead"
                | "keep"
        )
    });
    let mut object = object.peekable();
    while let Some(word) = object.next() {
        match word.as_str() {
            // Possessives split at the apostrophe in literal().
            "model" | "llm" if object.peek().is_some_and(|s| *s == "s") => continue,
            "history" | "chat" | "chats" | "messages" | "conversation" | "conversations" => {
                return true;
            }
            "model" | "llm" | "download" | "installation" | "partial" => return false,
            _ => (),
        }
    }
    false
}

// An editing agent can delete work. The local model can itself be
// deleted, but it never edits the timeline. Keep the word order here:
// "restore what the AI model deleted" and "restore the AI model I
// deleted" are identical after removing stop words.
fn refers_to_model(action: &[String], raw: &[String]) -> bool {
    const OBJECTS: &[&str] = &[
        "model",
        "llm",
        "lfm3",
        "download",
        "install",
        "reinstall",
        "chat",
    ];
    if !has(action, OBJECTS) {
        return false;
    }
    if raw.windows(2).enumerate().any(|(i, pair)| {
        // "has just deleted" names the model as actor. A pronoun or passive
        // verb ("I deleted", "was deleted") makes the model the object.
        let actor = matches!(pair[0].as_str(), "model" | "llm" | "ai")
            && raw[i + 1..]
                .iter()
                .map(String::as_str)
                .find(|w| !matches!(*w, "has" | "had" | "just" | "already") && !w.ends_with("ly"))
                .is_some_and(|w| {
                    matches!(
                        w,
                        "deleted" | "removed" | "changed" | "trimmed" | "edited" | "did" | "made"
                    )
                });
        actor
            || matches!(
                pair[0].as_str(),
                "restore" | "recover" | "reinstate" | "undo" | "revert" | "back" | "get" | "bring"
            ) && matches!(
                pair[1].as_str(),
                "what" | "whatever" | "everything" | "something" | "anything"
            )
    }) {
        return false;
    }
    let verb = action.iter().position(|s| {
        matches!(
            s.as_str(),
            "recover" | "restore" | "reinstate" | "undo" | "revert" | "rollback"
        )
    });
    let Some(verb) = verb else { return true };
    // "I removed the model. How do I restore it?" has no trailing noun.
    if verb + 1 == action.len() {
        return true;
    }
    let adjectives = [
        "ai",
        "local",
        "offline",
        "optional",
        "small",
        "language",
        "device",
        "ask",
        "back",
        "last",
        "failed",
        "deleted",
        "remove",
        "removed",
        "previous",
        "interrupted",
        "stuck",
        "stopped",
        "missing",
        "lost",
        "uninstalled",
        "accidentally",
    ];
    action[verb + 1..]
        .iter()
        .find(|s| !adjectives.contains(&s.as_str()))
        .is_some_and(|s| OBJECTS.contains(&s.as_str()))
}

fn wants_model_back(raw: &[String]) -> bool {
    // "get the model back" and "get my disk space back" have opposite
    // meanings. Ignore articles, but require an explicit object or "it".
    raw.iter().enumerate().any(|(i, word)| {
        if !matches!(word.as_str(), "get" | "bring" | "have") {
            return false;
        }
        let mut tail = raw[i + 1..].iter().map(String::as_str).filter(|w| {
            !matches!(
                *w,
                "the"
                    | "my"
                    | "local"
                    | "ai"
                    | "help"
                    | "optional"
                    | "i"
                    | "deleted"
                    | "removed"
                    | "uninstalled"
                    | "accidentally"
                    | "just"
                    | "previously"
                    | "old"
            )
        });
        let object = |word| matches!(word, Some("it" | "model" | "llm" | "lfm3"));
        let first = tail.next();
        let second = tail.next();
        (first == Some("back") && object(second)) || (object(first) && second == Some("back"))
    })
}

enum CaptionConversion {
    Export,
    Transcribe,
}

/// Preserve direction and small words like “make” and “into” that are
/// intentionally discarded by the general-purpose search index.
fn caption_conversion(raw: &[String]) -> Option<CaptionConversion> {
    let i = raw.iter().position(|s| s == "into")?;
    let (from, to) = raw.split_at(i);
    if !has(from, &["turn", "convert", "turning", "make"]) {
        return None;
    }
    let captions = &["subtitle", "subtitles", "captions", "caption"];
    if has(from, captions) {
        has(to, &["file", "srt", "vtt", "ttml", "mcc", "scc", "sidecar"])
            .then_some(CaptionConversion::Export)
    } else {
        (has(
            from,
            &[
                "interview",
                "recording",
                "speech",
                "audio",
                "dialogue",
                "voice",
                "video",
            ],
        ) && (has(to, captions) || has(to, &["transcript"])))
        .then_some(CaptionConversion::Transcribe)
    }
}

/// Route the guide and the manual excerpt to the same caption control.
pub(crate) fn cue_focus(text: &str, terms: &[String]) -> &'static str {
    let has = |names: &[&str]| terms.iter().any(|w| names.contains(&w.as_str()));
    // “Late after import” describes timing. “Typo in a translation”
    // describes text. Neither is an instruction to import another track.
    let words = has(&["word", "words", "text"]);
    let raw = literal(text);
    // Read the unit next to “off”. “Turn into” and “switch” can be
    // unrelated to timing, and “the second” can mean another track.
    let offset = raw.windows(2).enumerate().any(|(i, w)| {
        let before = i.checked_sub(1).and_then(|n| raw.get(n));
        let after = raw.get(i + 2);
        match (w[0].as_str(), w[1].as_str()) {
            ("off", "by") => {
                let quantity = raw.iter().skip(i + 2).take(5).any(|s| {
                    matches!(
                        s.as_str(),
                        "frame"
                            | "frames"
                            | "second"
                            | "seconds"
                            | "ms"
                            | "milliseconds"
                            | "minute"
                            | "minutes"
                            | "hour"
                            | "hours"
                    ) || s.chars().next().is_some_and(|c| c.is_ascii_digit())
                });
                let approximate = raw.get(i + 2..).is_some_and(|tail| {
                    tail.iter().take(3).any(|s| {
                        matches!(
                            s.as_str(),
                            "bit"
                                | "lot"
                                | "little"
                                | "few"
                                | "much"
                                | "fraction"
                                | "amount"
                                | "half"
                        )
                    })
                });
                quantity
                    || approximate
                    || (!has(&["turn", "switch", "disable", "hide"])
                        && after.is_none_or(|s| s != "default"))
            }
            ("second" | "frame", "off") => before.is_none_or(|s| s != "the"),
            ("seconds" | "frames" | "ms" | "milliseconds", "off") => true,
            _ => false,
        }
    });
    // Text comes before timing in this walkthrough. A combined correction
    // must not jump past the misspelled words.
    let timing = offset || has(&["timing", "delay", "early", "late", "sync", "offset"]);
    if timing && has(&["typo", "spelling", "wording"]) {
        "cue-text"
    } else if timing {
        "cue-time"
    } else if has(&[
        "style",
        "highlight",
        "highlighting",
        "center",
        "font",
        "size",
        "bigger",
        "larger",
        "smaller",
        "color",
    ]) {
        "cue-style"
    } else if has(&["spelling", "typo", "wording"])
        || (words && has(&["correct", "fix", "change", "edit", "replace"]))
    {
        "cue-text"
    } else if has(&["split", "merge", "join"]) {
        "cue-split"
    } else if has(&["hide", "disable", "visible", "show", "off"]) {
        "cue-visible"
    } else if matches!(caption_conversion(&raw), Some(CaptionConversion::Export))
        || has(&["export", "sidecar"])
        || (has(&["convert", "save"]) && has(&["file", "srt", "vtt", "ttml", "mcc", "scc"]))
    {
        "cue-export"
    } else if words {
        "cue-text"
    } else if has(&[
        "language",
        "ttml",
        "label",
        "translation",
        "import",
        "scc",
        "mcc",
    ]) {
        "cue-language"
    } else if has(&["start", "end"]) {
        "cue-time"
    } else if has(&["turn", "switch", "remove"]) {
        "cue-visible"
    } else {
        "cue-track"
    }
}

// Keep the literal noun here. "One video from all my clips" has the
// same stemmed words as "one video clip" but needs the entire timeline.
pub(crate) fn partial_movie(text: &str, terms: &[String]) -> bool {
    let raw = literal(text);
    part_requested(terms, &raw)
}

fn part_requested(terms: &[String], raw: &[String]) -> bool {
    if has(
        terms,
        &[
            "range",
            "part",
            "portion",
            "section",
            "segment",
            "excerpt",
            "selection",
            "selected",
            "mark",
            "marked",
            "between",
        ],
    ) || has(
        terms,
        &[
            "first",
            "last",
            "beginning",
            "ending",
            "end",
            "opening",
            "start",
            "middle",
        ],
    ) && (has(terms, &["second", "minute"]) || has(raw, &["frames"]))
    {
        return true;
    }
    // One clip might be the entire source clip. An "all" elsewhere
    // ("all its effects") does not make that a full timeline export.
    if has(raw, &["clip"]) && !has(raw, &["clips"]) {
        return true;
    }
    raw.windows(2).any(|pair| pair == ["one", "of"]) && has(raw, &["clips"])
}

pub(crate) fn importing_timeline(text: &str, terms: &[String]) -> bool {
    if has(terms, &["import", "prproj"]) {
        return true;
    }
    let raw = literal(text);
    // Identify where the edit is going. The app name alone is not a
    // direction, and words such as "in" are dropped from the search index.
    for pair in raw.windows(2).rev() {
        if matches!(pair[0].as_str(), "in" | "to" | "into" | "with") {
            match pair[1].as_str() {
                "studio" | "ovp" | "here" => return true,
                "premiere" | "resolve" | "davinci" | "final" | "fcp" | "adobe" => return false,
                _ => (),
            }
        }
    }
    !has(terms, &["export", "send", "transfer"]) && has(terms, &["open", "premiere", "bring"])
}

fn backup_topic(raw: &[String]) -> &'static str {
    for (i, word) in raw.iter().enumerate() {
        match word.as_str() {
            "restore" | "open" | "reopen" | "find" | "recover" => return "save-project",
            "make" | "create" | "copy" | "collect" | "backup" => break,
            "back" if raw.get(i + 1).is_some_and(|w| w == "up") => break,
            _ => (),
        }
    }
    "collect"
}

// “I don't know how to” negates knowing, not the operation after it.
// Both the result ordering and the button choices use the same clause.
fn after_how_to<'a>(words: &'a [&'a str]) -> &'a [&'a str] {
    let from = words
        .windows(2)
        .rposition(|p| p == ["how", "to"])
        .map_or(0, |i| i + 2);
    &words[from..]
}

// "At the end" and "when I try to play" describe playback. Only
// treat these words as requests when a command or question uses the verb.
pub(crate) fn requests_verb(words: &[&str], verb: &str) -> bool {
    words
        .iter()
        .enumerate()
        .filter(|(_, w)| **w == verb)
        .any(|(i, _)| {
            let before = after_how_to(&words[..i]);
            if matches!(words.get(i + 1), Some(&"of" | &"up"))
                || before.iter().any(|w| {
                    matches!(
                        *w,
                        "why"
                            | "fix"
                            | "troubleshoot"
                            | "not"
                            | "dont"
                            | "avoid"
                            | "stop"
                            | "prevent"
                    )
                })
            {
                return false;
            }
            matches!(
                before,
                [] | [.., "please"]
                    | [.., "way" | "possible", "to"]
                    | [
                        ..,
                        "do" | "can" | "should" | "would" | "could",
                        "i" | "we" | "you"
                    ]
            ) || verb == "end"
                && matches!(
                    before,
                    [.., "trying", "to"]
                        | [
                            ..,
                            "can" | "should" | "would" | "could",
                            "my" | "the" | "our",
                            "video" | "movie" | "project"
                        ]
                )
        })
}

// For ambiguous playback requests this only orders buttons in the
// answer. A reader can always choose the opposite result without being
// told to move a picture or silence a track.
fn playback_topic(terms: &[String], raw: &[String], competing: bool) -> Option<&'static str> {
    let contains = |words: &[&str]| has(terms, words);
    if contains(&[
        "caption",
        "fade",
        "transition",
        "border",
        "bar",
        "edge",
        "crop",
        "wipe",
        "color",
        "mask",
        "voiceover",
    ]) {
        return None;
    }
    let missing = |verb: &str| {
        raw.windows(2).any(|p| {
            matches!(
                p[0].as_str(),
                "t" | "cannot" | "not" | "never" | "cant" | "dont"
            ) && p[1] == verb
        }) || raw.windows(3).any(|p| {
            matches!(p[0].as_str(), "t" | "cannot" | "cant" | "dont")
                && matches!(p[1].as_str(), "i" | "we" | "you")
                && p[2] == verb
        })
    };
    let words = raw.iter().map(String::as_str).collect::<Vec<_>>();
    let words = after_how_to(&words);
    let negated = words
        .windows(2)
        .position(|p| matches!(p[0], "t" | "not" | "dont") && p[1] == "want")
        .map(|i| &words[i + 2..]);
    let asks_for = |before: &[&str], verbs: &[&str]| {
        let Some(verb) = before.iter().rposition(|w| verbs.contains(w)) else {
            return false;
        };
        negated.is_none()
            && !before[..verb].iter().any(|w| {
                matches!(
                    *w,
                    "why"
                        | "when"
                        | "after"
                        | "since"
                        | "if"
                        | "once"
                        | "whenever"
                        | "not"
                        | "dont"
                        | "t"
                        | "stop"
                        | "avoid"
                        | "prevent"
                        | "without"
                )
            })
            && !before[verb + 1..].iter().any(|w| {
                matches!(
                    *w,
                    "is" | "are"
                        | "was"
                        | "has"
                        | "there"
                        | "from"
                        | "hear"
                        | "fix"
                        | "see"
                        | "disappear"
                        | "became"
                        | "went"
                )
            })
    };
    if let Some(i) = words.iter().position(|w| matches!(*w, "black" | "blank")) {
        if contains(&["title", "text"])
            && asks_for(
                &words[..i],
                &["add", "put", "create", "make", "insert", "want"],
            )
        {
            return Some("templates");
        }
        if matches!(
            &words[i..],
            ["black", "and", "white", ..] | ["black", "white", ..]
        ) {
            return Some("color");
        }
        if (asks_for(
            &words[..i],
            &[
                "add", "insert", "make", "put", "leave", "create", "want", "need", "turn", "place",
                "like", "cut",
            ],
        ) || requests_verb(&words[..i], "end"))
            && contains(&["screen", "gap", "space", "pause", "between", "end"])
            && !has(
                raw,
                &[
                    "away",
                    "remove",
                    "disappear",
                    "close",
                    "export",
                    "white",
                    "stop",
                    "prevent",
                ],
            )
        {
            return Some("black-gap");
        }
        if contains(&[
            "screen", "viewer", "monitor", "playback", "preview", "between", "video", "picture",
        ]) {
            return Some("missing-picture");
        }
    }
    if contains(&["missing", "disappeared"])
        && contains(&["video", "picture"])
        && !contains(&["file", "recording", "asset", "audio", "track", "folder"])
        || missing("see") && contains(&["video", "picture", "screen", "hear"])
        || raw.windows(2).any(|p| p == ["no", "picture"])
    {
        return Some("missing-picture");
    }
    if competing {
        return None;
    }
    if let Some(rest) = negated {
        if let ["to", "lose" | "change" | "affect" | "remove" | "delete" | "mute" | "touch", object @ ..] =
            rest
        {
            let first = object
                .iter()
                .find(|w| !matches!(**w, "my" | "the" | "this" | "original" | "any" | "its"));
            match first.copied() {
                Some("sound" | "audio" | "voice" | "music") => return Some("keep-sound"),
                Some("video" | "picture" | "clip") if contains(&["sound", "audio"]) => {
                    return Some("mute")
                }
                _ => (),
            }
        }
        if matches!(
            rest,
            ["any" | "the" | "this", "sound" | "audio", ..]
                | ["sound" | "audio", ..]
                | ["to", "hear", ..]
        ) && !has(
            raw,
            &[
                "muted", "silent", "missing", "removed", "lost", "off", "gone", "disabled", "lose",
                "change", "stop",
            ],
        ) && !rest
            .windows(2)
            .any(|p| matches!(p[0], "sound" | "audio") && p[1] == "to")
        {
            return Some("mute");
        }
    }
    if let Some(i) = words.iter().enumerate().find_map(|(i, w)| {
        (matches!(*w, "muted" | "silent") || matches!(&words[i..], ["no", "sound" | "audio", ..]))
            .then_some(i)
    }) {
        let before = &words[..i];
        if matches!(
            before,
            [.., "to" | "on"] | [.., "to" | "on", "a" | "the" | "my" | "this"]
        ) && asks_for(before, &["add", "import", "put"])
            && contains(&["music", "sound", "audio", "song"])
        {
            return Some("add-music");
        }
        if asks_for(before, &["want", "make", "leave", "keep", "need", "like"])
            && !has(
                raw,
                &[
                    "away", "again", "restore", "unmute", "enable", "hear", "export", "stop",
                    "prevent",
                ],
            )
        {
            return Some("mute");
        }
        return Some("silent-playback");
    }
    if (contains(&["unmute"])
        || missing("hear")
        || contains(&["missing", "disappeared"]) && contains(&["audio", "sound"]))
        && !contains(&["without", "silence", "remove", "mute"])
    {
        return Some("silent-playback");
    }
    None
}

/// Disambiguate workflows whose words overlap. An editing agent and
/// optional help inference have separate permissions and setup.
fn workflow(terms: &[String], raw: &[String]) -> Option<&'static str> {
    let contains = |options: &[&str]| has(terms, options);
    if contains(&["agent", "codex", "claude", "cursor"])
        && contains(&["remove", "revoke", "disconnect", "kick", "unpair"])
        && !contains(&[
            "undo", "edit", "work", "change", "clip", "mix", "task", "shot", "audio", "sound",
            "music", "cut", "effect", "marker", "track", "caption", "title", "word", "passage",
            "dialogue", "trim", "revision",
        ])
    {
        return Some("review");
    }
    if contains(&["ai"])
        && !contains(&["model", "llm", "chat", "help"])
        && contains(&["pause", "stop"])
        && contains(&["edit", "change", "task"])
    {
        return Some("review");
    }
    if contains(&["agent", "codex", "claude", "cursor"]) {
        if contains(&["working", "work", "editing", "edit"])
            && has(raw, &["while", "alongside", "simultaneously", "together"])
            && !contains(&[
                "draft",
                "alternate",
                "access",
                "permission",
                "pause",
                "resume",
                "stop",
                "prevent",
                "cancel",
                "original",
                "protect",
                "lock",
                "disconnect",
            ])
        {
            return Some("agent-same-cut");
        }
        if contains(&["end", "cancel", "resume"]) && contains(&["task"]) {
            return Some("review");
        }
        if contains(&[
            "pause",
            "stop",
            "enable",
            "connect",
            "connection",
            "reconnect",
            "access",
            "disconnect",
            "pair",
            "permission",
            "trusted",
            "supervised",
            "autonomous",
        ]) {
            return Some("review");
        }
        if contains(&["agent"])
            && (has(raw, &["required", "need"])
                || (contains(&["edit"]) && has(raw, &["without", "have"])))
            && !contains(&[
                "keep", "remove", "change", "touching", "access", "protect", "original", "draft",
            ])
        {
            return Some("ai-options");
        }
        return None;
    }
    if contains(&["vision", "dependency", "tracking", "depth"]) {
        return None;
    }
    // Resolve the main action, not an action the user wants to avoid:
    // "stop downloading without losing my project" is a cancellation.
    let (action, avoid) = before_without(terms);
    let asks_to = |words: &[&str]| has(action, words);
    // Clearing chat history and clearing a partial download have different
    // controls. Resolve the object of "clear" before interpreting "AI".
    if (asks_to(&["chat"]) || (asks_to(&["history", "message"]) && has(raw, &["help", "ask"])))
        && has_chat_object(raw)
    {
        return Some("help-privacy");
    }
    let model = contains(&["model", "llm", "lfm3"])
        || (contains(&["ai"])
            && (has(raw, &["help", "chat", "ask", "local"]) || asks_to(&["download", "install"])));
    if !model {
        if clips::missing_take(raw) {
            return Some("missing-take");
        }
        if let Some(action) = caption_conversion(raw) {
            return Some(match action {
                CaptionConversion::Export => "cue-edit",
                CaptionConversion::Transcribe => "transcribe",
            });
        }
        // Caption corrections keep the recording. Extracting time from
        // the movie requires a request about the spoken passage itself.
        if contains(&["caption", "cue", "cues"])
            && !has(
                action,
                &[
                    "spoken",
                    "speech",
                    "sentence",
                    "passage",
                    "dialogue",
                    "voice",
                    "audio",
                    "sound",
                    "automatic",
                    "transcribe",
                ],
            )
            && (asks_to(&[
                "remove", "hide", "disable", "correct", "change", "fix", "replace", "edit", "typo",
                "spelling", "sync", "late", "early",
            ]) || (asks_to(&["turn", "switch"]) && has(raw, &["on", "off"])))
        {
            return Some("cue-edit");
        }
        // A watchable file, an editable copy and a single frame sent
        // out for retouching are different kinds of "sharing".
        if contains(&["backup"])
            || raw.windows(2).any(|pair| pair == ["back", "up"]) && contains(&["project"])
        {
            return Some(backup_topic(raw));
        }
        if contains(&["neuralchroma", "audacity", "handoff"])
            && contains(&["frame", "clip", "picture", "send", "return", "suite"])
        {
            return Some("handoff");
        }
        let movie = contains(&["video", "movie", "film", "mp4"]);
        let export = contains(&["save", "export", "send", "share"])
            || contains(&["render"])
                && !contains(&[
                    "preview",
                    "playback",
                    "advance",
                    "background",
                    "busy",
                    "smooth",
                    "lag",
                ]);
        if !contains(&[
            "caption", "subtitle", "wav", "audio", "music", "track", "sound", "stem", "agent",
            "frame", "picture", "image", "project", "template", "preset", "queue", "premiere",
            "aaf", "edl", "otio", "fcpxml",
        ]) {
            if export
                && (movie || contains(&["clip", "range", "timeline", "section"]))
                && part_requested(terms, raw)
            {
                return Some("range-export");
            }
            if contains(&["email", "attachment"]) && (movie || contains(&["file", "small", "size"]))
            {
                return Some("presets");
            }
            if movie
                && !contains(&["mov", "prores", "quicktime"])
                && contains(&["send", "share"])
                && !contains(&[
                    "editor", "computer", "edit", "editing", "laptop", "project", "library",
                    "final", "resolve", "transfer", "timeline", "media",
                ])
            {
                return Some("mp4");
            }
        }
        // Offer a choice of scopes for two competing sources. A single
        // recording with alternating loud and quiet passages needs leveling.
        if contains(&["music"])
            && contains(&["lower", "louder", "quiet", "loud"])
            && terms.iter().all(|w| {
                matches!(
                    w.as_str(),
                    "music" | "volume" | "lower" | "louder" | "quiet" | "loud" | "background"
                )
            })
        {
            return Some("volume");
        }
        let competing =
            contains(&["music"]) && contains(&["voice", "speech", "dialogue", "narrate"]);
        if !competing
            && contains(&["music"])
            && contains(&["hear", "audible"])
            && has(raw, &["over", "above"])
        {
            return Some("audio-balance");
        }
        // A time span can qualify an effect. It isn't by itself a
        // reason to prefer the export-range chapter to that effect.
        if contains(&["brighter", "brighten", "darker", "darken"])
            && contains(&["second", "minute"])
            && !export
            && !contains(&["theme", "appearance", "mode"])
        {
            return Some("exposure");
        }
        if contains(&["bright", "dark", "blown", "overexposed", "underexposed"])
            && !contains(&[
                "theme",
                "mode",
                "appearance",
                "light",
                "color",
                "grade",
                "shadow",
                "highlight",
                "black",
            ])
            && (contains(&["see", "face", "sun", "sky", "picture", "image"]) || has(raw, &["too"]))
        {
            return Some("exposure");
        }
        let uneven = contains(&["loud"]) && contains(&["quiet", "soft", "whisper"]);
        let comparison = has(raw, &["than", "compared", "relative", "versus", "vs"])
            && contains(&[
                "loud", "louder", "quiet", "soft", "lower", "volume", "level",
            ]);
        if (competing && (uneven || comparison || contains(&["balance"])))
            || (contains(&["balance"]) && contains(&["two"]) && contains(&["sound"]))
        {
            return Some("audio-balance");
        }
        if uneven
            && has(
                raw,
                &[
                    "then",
                    "sometimes",
                    "alternates",
                    "parts",
                    "sections",
                    "lines",
                    "changes",
                    "goes",
                    "between",
                    "moment",
                ],
            )
        {
            return Some("dynamic-loudness");
        }
        if contains(&["hiss", "hum", "rumble"]) && contains(&["hear", "noise", "speaker", "remove"])
        {
            return Some("clean");
        }
        return playback_topic(terms, raw, competing);
    }
    let setup = asks_to(&[
        "download",
        "install",
        "reinstall",
        "enable",
        "activate",
        "setup",
    ]);
    if setup && asks_to(&["stop"]) && (has(raw, &["why"]) || asks_to(&["keep"])) {
        return Some("model-trouble");
    }
    if asks_to(&["cancel", "uninstall", "disable", "off", "stop"])
        || (asks_to(&["clear"]) && asks_to(&["download", "model", "llm", "lfm3"]))
        || (setup && asks_to(&["undo", "revert", "rollback"]))
    {
        return Some("remove-model");
    }
    if setup
        && asks_to(&[
            "fail",
            "failed",
            "retry",
            "resume",
            "hang",
            "stopped",
            "error",
            "stuck",
            "won't",
            "can't",
            "cannot",
            "doesn't",
            "didn't",
            "isn't",
            "not",
            "unable",
            "interrupted",
            "blocked",
        ])
    {
        return Some("model-trouble");
    }
    if asks_to(&["restore", "recover", "reinstall"]) || wants_model_back(raw) {
        return Some("local-help");
    }
    if asks_to(&["remove"]) {
        return Some("remove-model");
    }
    // Reusing a previous installation is a setup question even when
    // the user explicitly wants to avoid downloading the model twice.
    if asks_to(&["model", "lfm3", "llm"])
        && asks_to(&["copy", "reuse", "transfer", "old", "existing", "already"])
        && has(avoid, &["download", "downloading", "redownload"])
        && !asks_to(&["manual", "delete", "clear"])
    {
        return Some("local-help");
    }
    if has(
        avoid,
        &["download", "install", "setup", "model", "llm", "lfm3"],
    ) {
        return Some(if asks_to(&["manual"]) {
            "help-answers"
        } else {
            "why-model"
        });
    }
    if setup {
        if has(raw, &["why", "should", "need", "worth"]) {
            return Some("why-model");
        }
        if !contains(&[
            "free",
            "license",
            "cost",
            "storage",
            "size",
            "space",
            "commercial",
        ]) {
            return Some("local-help");
        }
    }
    None
}

// Very short questions lose their subject if the search index discards
// pronouns. Compare the entire sentence before stemming. An introduction
// followed by a specific task should still bring up the task.
fn general_question(raw: &[String], previous: Option<&str>) -> Option<&'static str> {
    let words = raw
        .iter()
        .map(String::as_str)
        .filter(|w| !["please", "really", "actually", "currently", "just", "even"].contains(w))
        .collect::<Vec<_>>();
    let words = match words.as_slice() {
        ["can" | "could" | "will", "you", ..] => &words[1..],
        _ => words.as_slice(),
    };
    match words {
        ["you", "see" | "read" | "watch" | "access", "my" | "the" | "this", "screen" | "project" | "video" | "timeline" | "footage" | "movie" | "files"]
        | ["you", "see" | "know" | "watch", "what", "i", "m" | "am", "doing" | "editing"]
        | ["you", "see" | "know", "what", "i", "m" | "am", "working", "on"]
        | ["what", "do" | "can", "you", "see" | "know" | "read"] => return Some("help-privacy"),
        ["you", "do" | "make" | "edit", "it" | "that" | "this", "for", "me"]
        | ["you", "edit", "for", "me"] => return Some("talk-to-studio"),
        ["how" | "where", "do" | "can", "i", "watch" | "play", "it" | "this" | "that"]
        | ["how", "do", "i", "play" | "watch"] => return Some("playhead"),
        ["where", "do" | "did", "my" | "the", "files", "go"]
        | ["where", "are", "my" | "the", "files"] => return Some("file-choices"),
        _ => {}
    }
    let next = words.join(" ");
    if previous.is_none()
        && matches!(
            next.as_str(),
            "help me"
                | "walk me through it"
                | "what s next"
                | "what next"
                | "what do i do next"
                | "what do i do now"
                | "now what"
        )
    {
        return Some("quick-start");
    }
    let subject = words
        .iter()
        .copied()
        .filter(|w| {
            ![
                "i", "ve", "m", "am", "a", "the", "an", "you", "can", "could", "will", "do",
                "have", "this", "my", "to", "me", "here", "so", "help", "before", "now",
            ]
            .contains(w)
        })
        .collect::<Vec<_>>()
        .join(" ");
    matches!(
        subject.as_str(),
        "no idea what"
            | "no idea where start"
            | "not know what"
            | "don t know what"
            | "don t know where start"
            | "lost"
            | "clueless"
            | "new"
            | "where start"
            | "how start"
            | "where begin"
            | "what first"
            | "get started"
            | "want make video"
            | "want make movie"
            | "how make video"
            | "how make movie"
            | "make video"
            | "make movie"
            | "never edited video"
            | "never edited anything"
            | "never edited anything in life"
            | "show around"
            | "teach"
            | "give tour"
            | "what looking at"
            | "walk through step by step"
            | "take through step by step"
            | "guide step by step"
            | "opened app what"
            | "downloaded studio lost"
            | "opened studio lost"
            | "installed studio lost"
            | "opened program what"
            | "opened studio what"
            | "installed studio what"
            | "don t know anything about making video"
            | "know nothing about video editing"
            | "know nothing about editing"
            | "teach editing"
            | "teach video editing"
    )
    .then_some("quick-start")
}

fn direct(id: &str) -> Vec<Hit> {
    topic(id)
        .map(|topic| Hit {
            topic,
            focus: 0,
            continuation: false,
            score: 1.0,
        })
        .into_iter()
        .collect()
}

/// Return an empty list when there is insufficient support. The previous
/// anchor can supply context for an elliptical follow-up, never new evidence.
pub fn search(question: &str, previous: Option<&str>) -> Vec<Hit> {
    if question.len() > 2048 || question.trim().is_empty() {
        return vec![];
    }
    if let Some(entry) = crate::glossary::lookup(question) {
        return direct(&entry.topic);
    }
    // A release number also occurs in troubleshooting and installation
    // instructions. Resolve a change-log request against the section title.
    let version = question
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .map(|part| part.trim_matches('.'))
        .find(|part| part.split('.').count() == 3 && !part.contains(".."));
    if let Some(version) = version {
        let lower = question.to_lowercase();
        if ["what changed", "what's new", "what’s new", "release notes"]
            .iter()
            .any(|q| lower.contains(q))
        {
            for id in ["whats-new", "collaboration-release"] {
                if topic(id).is_some_and(|t| {
                    t.title
                        .split(|c: char| !c.is_ascii_digit() && c != '.')
                        .any(|part| part.trim_matches('.') == version)
                }) {
                    return direct(id);
                }
            }
        }
    }
    // The manual cannot identify a user's projects, clips, or people.
    let lower = question.trim().to_lowercase();
    if [
        "what is", "what's", "what’s", "who is", "who's", "who’s", "what was",
    ]
    .iter()
    .any(|s| lower.starts_with(s))
        && lower
            .split(|c: char| !c.is_alphanumeric())
            .any(|s| matches!(s, "named" | "called" | "name"))
    {
        return vec![];
    }
    let idx = &*INDEX;
    let mut query = words(question);
    let raw = literal(question);
    // Preparing a vertical copy and posting to a service are separate tasks.
    // Don't substitute a framing lesson for a missing publishing integration.
    if has(&raw, &["tiktok", "instagram", "youtube", "vimeo"])
        && has(
            &raw,
            &[
                "upload",
                "uploading",
                "publish",
                "publishing",
                "post",
                "posting",
            ],
        )
    {
        let vertical = has(
            &raw,
            &[
                "vertical",
                "vertically",
                "portrait",
                "tall",
                "reel",
                "reels",
                "shorts",
            ],
        ) || has(&raw, &["short"]) && has(&raw, &["youtube"]);
        let settings = has(
            &raw,
            &[
                "settings",
                "format",
                "resolution",
                "quality",
                "preset",
                "size",
                "codec",
                "bitrate",
                "dimensions",
                "fps",
                "presets",
                "formats",
                "codecs",
                "bit",
                "width",
                "height",
            ],
        );
        let file = settings
            || has(
                &raw,
                &[
                    "save",
                    "export",
                    "exporting",
                    "prepare",
                    "make",
                    "encode",
                    "render",
                ],
            );
        if !file
            && (has(&raw, &["directly", "direct", "studio", "app"])
                || (!vertical && has(&raw, &["upload", "uploading", "publish", "publishing"])))
        {
            return vec![];
        }
        if vertical {
            query.extend(words("portrait vertical video"));
        } else if file {
            if settings {
                query.extend(words("delivery format quality preset"));
            } else {
                query.extend(words("export mp4"));
            }
        }
    }
    if has(&raw, &["turn", "compress", "squeeze", "speed", "timelapse"])
        && has(&raw, &["into", "to"])
        && raw
            .iter()
            .filter(|w| {
                matches!(
                    w.as_str(),
                    "minute" | "minutes" | "second" | "seconds" | "hour" | "hours"
                )
            })
            .count()
            >= 2
        && !has(
            &raw,
            &["song", "music", "audio", "agent", "summary", "summarize"],
        )
    {
        query.extend(words("time warp speed"));
    }
    if let Some(id) = general_question(&raw, previous) {
        return direct(id);
    }
    let plain = raw.join(" ");
    let plain = plain.strip_prefix("please ").unwrap_or(&plain);
    // Otherwise the only indexed word here is "audio" or "sound".
    if matches!(
        plain,
        "where did my audio go"
            | "where did my sound go"
            | "where did the sound go"
            | "where did the audio go"
    ) {
        query.push("missing".to_owned());
    }
    // Bare requests for help contain only conversational filler after
    // normalization. They describe the help panel itself.
    if query.is_empty() && raw.iter().any(|word| word == "help") {
        query = words("ask a question");
    }
    for w in &mut query {
        if !idx.idf.contains_key(w) && w.len() >= 5 {
            let mut candidates = idx.idf.keys().filter(|other| near(w, other));
            if let (Some(word), None) = (candidates.next(), candidates.next()) {
                *w = word.clone();
            }
        }
    }
    // Never route a request to undo an agent's work to personal Undo.
    // Check the author before truncating long questions. "AI" can also
    // refer to the local model outside of edit recovery.
    let (action, _) = before_without(&query);
    let undo = has(action, &["undo", "revert", "rollback"]);
    // The first object distinguishes "restore access to edit a clip" from
    // "restore the clip I edited before losing access".
    let first = |names: &[&str]| {
        action
            .iter()
            .position(|s| names.contains(&s.as_str()))
            .unwrap_or(action.len())
    };
    let edit = first(&[
        "edit",
        "change",
        "work",
        "task",
        "run",
        "clip",
        "shot",
        "mix",
        "trim",
        "cut",
        "revision",
        "checkpoint",
        "grade",
        "track",
        "picture",
        "sound",
        "video",
        "audio",
        "deletion",
        "project",
        "title",
        "caption",
        "music",
        "effect",
        "marker",
        "transition",
    ]);
    let access = first(&["connection", "access", "permission", "pairing", "reconnect"]);
    let service = access < action.len();
    let back = raw.iter().enumerate().any(|(i, w)| {
        w == "back"
            && i > 0
            && raw[i - 1] != "play"
            && !raw.get(i + 1).is_some_and(|next| next == "to")
            && has(&raw[..i], &["take", "bring", "get", "want"])
    });
    let recovery = undo
        || (edit <= access && (back || has(action, &["recover", "restore", "reinstate"])))
        || (has(&query, &["reverse"]) && has(&query, &["change", "edit", "work", "task"]));
    let local_model = edit == action.len()
        && (!undo || has(action, &["download", "install", "reinstall"]))
        && refers_to_model(action, &raw);
    let named_agent = has(&query, &["codex", "claude", "cursor", "agent"]);
    let agent_author = named_agent || (!local_model && has(&query, &["ai"]));
    let agent_recovery = recovery && agent_author;
    if agent_recovery {
        // Give the safety topic a stable match even with a paraphrased
        // recovery verb or an author at the end of a long question.
        query.retain(|word| {
            !matches!(
                word.as_str(),
                "agent" | "undo" | "claude" | "codex" | "cursor" | "ai"
            )
        });
        query.splice(0..0, ["undo".into(), "agent".into()]);
    }
    query.truncate(40);
    let keep_previous = previous.is_some() && is_follow_up(question, &query);
    let navigation = query.iter().all(|w| {
        matches!(
            w.as_str(),
            "windows" | "mac" | "linux" | "next" | "else" | "instead" | "look" | "work"
        )
    });
    // A format request with an unrecognised initialism is unsafe to answer
    // from the verb alone. Emphasis or hardware names in other questions
    // do not invalidate an otherwise useful answer.
    if query.iter().any(|w| {
        matches!(
            w.as_str(),
            "import" | "export" | "render" | "open" | "support" | "format" | "codec"
        )
    }) && question
        .replace('’', "'")
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .map(|word| word.trim_matches('\''))
        .any(|word| {
            (3..=10).contains(&word.len())
                && word.chars().any(|c| c.is_ascii_uppercase())
                && !word.contains('\'')
                && !matches!(word, "SSD" | "HDD" | "USB" | "NAS")
                && word == word.to_uppercase()
                && words(word)
                    .first()
                    .is_some_and(|s| !idx.idf.contains_key(s))
        })
    {
        return vec![];
    }
    if matches!(query.as_slice(), [verb] if verb == "export") {
        return direct("range-export");
    }
    if !agent_author && !keep_previous {
        if let Some(id) = clips::recording_issue(&raw)
            .or_else(|| clips::part_of_shot(&query, &raw))
            .or_else(|| clips::streams(&query, &raw))
        {
            return direct(id);
        }
    }
    let preferred = if agent_recovery {
        Some("agent-recovery")
    } else {
        workflow(&query, &raw)
    };
    let mut seen = HashSet::new();
    let weights: Vec<_> = query
        .iter()
        .filter(|w| seen.insert(*w))
        .map(|w| (w, idx.idf.get(w).copied().unwrap_or(2.3)))
        .collect();
    let max: f32 = weights.iter().map(|(_, idf)| idf).sum();
    let mut hits = vec![];
    // A whole-clip deletion is unsafe advice for a request about just
    // the sound, a gap or an effect, even if "remove" and "clip" match.
    let sound_clip = raw.windows(2).any(|pair| {
        matches!(pair[0].as_str(), "audio" | "music" | "sound" | "voice")
            && matches!(pair[1].as_str(), "clip" | "clips")
    });
    // "Remove a gap without deleting the clip" and "delete a clip
    // without leaving a gap" have the same words but opposite targets.
    let (object, _) = before_without(&query);
    let gap_is_target = has(object, &["gap", "space"])
        || (has(&query, &["gap", "space"]) && !has(object, &["clip", "shot"]));
    let partial_removal = has(
        &query,
        &[
            "background",
            "caption",
            "effect",
            "noise",
            "silence",
            "transition",
            "fade",
            "mask",
        ],
    ) || (!sound_clip && has(&query, &["audio", "sound", "voice", "music"]))
        || gap_is_target;
    let about_help = has(&raw, &["video", "clip", "movie", "files"])
        && has(&raw, &["internet", "online"])
        || has(
            &raw,
            &[
                "help",
                "question",
                "questions",
                "conversation",
                "conversations",
                "chat",
                "chats",
                "ask",
                "asked",
                "data",
                "privacy",
                "footage",
                "lfm3",
                "model",
            ],
        );
    for e in &idx.entries {
        let same = keep_previous && previous == Some(&e.topic.id);
        if !(same && navigation)
            && match e.topic.id.as_str() {
                "remove-clip" => partial_removal,
                "passage" => {
                    has(&query, &["caption", "cue", "cues"])
                        && !has(
                            object,
                            &[
                                "passage", "sentence", "spoken", "dialogue", "speech", "audio",
                                "sound", "voice", "extract",
                            ],
                        )
                }
                "undo" => agent_author,
                "ai-options" => agent_recovery,
                "agent-recovery" => {
                    (local_model && !named_agent)
                        || (!agent_recovery && (service || has(&query, &["playback"])))
                }
                "trim-choices" | "hide-picture" => true, // Only an explicit request to keep sound or hide picture.
                "audio-balance" => preferred != Some("audio-balance"),
                "help-privacy" => !about_help,
                // A file manager or a disk is not evidence of an LFM request.
                // Also recognize the wording on Hub controls without a model name.
                "remove-model" => {
                    preferred != Some("remove-model")
                        && !has(&raw, &["lfm3", "llm", "model"])
                        && !(!named_agent
                            && has(&raw, &["revoke"])
                            && has(&raw, &["editor", "editors"]))
                        && !raw.windows(2).any(|p| {
                            matches!(p[0].as_str(), "shared" | "studio") && p[1] == "copy"
                                || p[0] == "all" && p[1] == "editors"
                        })
                        && !(has(&raw, &["download"])
                            && has(&raw, &["cancel", "stop", "clear", "undo"]))
                        && !(has(&raw, &["ai"]) && has(&raw, &["help", "chat", "local", "ask"]))
                }

                _ => false,
            }
        {
            continue;
        }
        let norm = 0.35 + 0.65 * e.length as f32 / idx.mean;
        let mut score = 0.;
        let mut coverage = 0.;
        let mut topic_words = 0;
        let mut matched_words = 0;
        // Saturating term frequency (BM25) for prose, weighted separately
        // from the heading, controlled vocabulary and exact phrase matches.
        for &(term, weight) in &weights {
            let tf = e.counts.get(term).copied().unwrap_or(0) as f32;
            let title = e.heading.contains(term);
            let alias = e.names.iter().any(|group| group.contains(term));
            if tf != 0. || title || alias {
                coverage += weight;
                matched_words += 1;
                if title || alias {
                    topic_words += 1;
                }
                score += weight * term_score(tf, norm, title, alias);
            }
        }
        let matched = e
            .names
            .iter()
            .chain([&e.heading])
            .filter(|tag| phrase(&query, tag))
            .map(|tag| tag.len())
            .max()
            .unwrap_or(0);
        let exact_name = query.iter().any(|term| e.exact.contains(term))
            || e.phrases.iter().any(|name| phrase(&raw, name));
        if !(same && navigation)
            && weights.len() == 1
            && matched < 2
            && !exact_name
            && !e.heading.contains(weights[0].0)
        {
            continue;
        }
        // An editing concept can include intervening words ("restart one
        // failed export") or appear in reverse order ("quiet, then loud").
        let concept = e
            .names
            .iter()
            .filter(|tag| {
                tag.len() >= 2 && tag.iter().all(|w| query.contains(w)) && tag[0] != tag[1]
            })
            .map(Vec::len)
            .max()
            .unwrap_or_default();
        if concept >= 2 {
            score += 4. * concept as f32;
        }
        if matched > 1 {
            score += 4.0 * matched as f32;
        }
        if exact_name {
            score += 6.;
        }
        if same {
            score += if query.len() <= 2 { 18. } else { 6. };
        }
        // A coincidence in the body text is a poor reason to suggest a
        // workflow. Require a named concept or multiple supporting words.
        if !(same && navigation) && matched_words == 1 && weights.len() > 1 && !exact_name {
            continue;
        }
        if !(same && navigation) && topic_words == 0 && (matched_words < 2 || coverage < max * 0.75)
        {
            continue;
        }
        // An exact multi-word name can repeat one common word, as in
        // "picture in picture". Its distinct-word IDF alone is misleading.
        if !(same && navigation)
            && matched < 2
            && (coverage < 1.3
                || (coverage < max * 0.46
                    && concept < 2
                    && !(exact_name && coverage >= max * 0.25)))
        {
            continue;
        }
        let mut best = 0.;
        let mut focus = 0;
        for (i, para) in e.paragraphs.iter().enumerate() {
            let mut part = weights
                .iter()
                .filter(|(word, _)| para.contains(word))
                .map(|(_, idf)| idf)
                .sum::<f32>();
            for pair in query.windows(2) {
                if phrase(para, pair) {
                    part += 2.;
                }
            }
            part /= 1.0 + para.len() as f32 / 300.;
            if part > best {
                best = part;
                focus = i;
            }
        }
        score += 0.7 * best;
        hits.push(Hit {
            topic: &e.topic,
            continuation: same && navigation,
            focus,
            score,
        });
    }
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    // Break ambiguity only among valid matches, before pruning related
    // sections. A weak or missing match never becomes a fabricated answer.
    if let Some(id) = preferred {
        if let Some(i) = hits.iter().position(|h| h.topic.id == id) {
            hits[..=i].rotate_right(1);
        }
    }
    if let Some(first) = hits.first() {
        let cutoff = (first.score * 0.5).max(2.0);
        hits.retain(|h| h.score >= cutoff);
    }
    hits.truncate(3);
    hits
}

fn is_follow_up(question: &str, query: &[String]) -> bool {
    let lower = question.trim().to_lowercase();
    if query.len() > 6 {
        return false;
    }
    lower.split(|c: char| !c.is_alphanumeric()).any(|w| {
        matches!(
            w,
            "that" | "this" | "those" | "it" | "there" | "instead" | "then" | "next" | "else"
        )
    }) || [
        "what about",
        "and on",
        "and if",
        "why",
        "can i also",
        "on windows",
        "on mac",
        "on linux",
        "on ubuntu",
    ]
    .iter()
    .any(|p| lower.starts_with(p))
}
