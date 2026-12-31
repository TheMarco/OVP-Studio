//! One definition for the manual, direct questions and the words in a step.
//! Only an exact term can interrupt an ordinary editing question.
use crate::search::Editor;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    pub term: String,
    pub meaning: String,
    pub example: String,
    #[serde(default, skip_serializing)]
    aliases: Vec<String>,
    // Restrict matching within instructions for words with ordinary meanings.
    #[serde(skip_serializing)]
    inline: Option<Vec<String>>,
    #[serde(skip_serializing)]
    pub(crate) topic: String,
    #[serde(skip_serializing)]
    lesson: Option<String>,
    #[serde(skip_serializing)]
    control: Option<String>,
}

impl Definition {
    pub(crate) fn destination(&'static self, editor: Editor) -> Option<crate::Destination> {
        let mut guide = crate::lessons::find(self.lesson.as_ref().unwrap_or(&self.topic), editor)?;
        if let Some(control) = self.control.as_deref() {
            guide.begin_at(control);
        }
        // Several graphs share a single panel. Match the actual graph.
        if self.topic == "color-scopes" {
            guide.begin_where(|s| s.label.starts_with(&self.term));
        }
        Some(guide)
    }

    fn names(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.term).chain(&self.aliases)
    }
}

static TERMS: LazyLock<Vec<Definition>> = LazyLock::new(|| {
    let mut entries: Vec<Definition> =
        serde_json::from_str(include_str!("../guide/glossary.json")).expect("invalid glossary");
    entries.sort_by_cached_key(|e| e.term.to_lowercase());
    entries
});

pub(crate) fn catalog() -> serde_json::Value {
    serde_json::Value::Array(
        TERMS
            .iter()
            .map(|entry| {
                serde_json::json!({
                    "term":entry.term, "aliases":entry.aliases
                })
            })
            .collect(),
    )
}

fn normalize(text: &str) -> String {
    text.to_lowercase()
        .replace(['\'', '’'], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

static NAMES: LazyLock<HashMap<String, &'static Definition>> = LazyLock::new(|| {
    TERMS
        .iter()
        .flat_map(|d| d.names().map(move |name| (normalize(name), d)))
        .collect()
});

// Resolve an unqualified “gain” locally. A named term such as “picture
// gain” or a glossary selection always takes precedence over the selection.
pub(crate) fn contextual_question(text: &str, audio: bool) -> &str {
    if audio && term_query(text).as_deref() == Some("gain") {
        "Explain audio gain"
    } else {
        text
    }
}

pub(crate) fn lookup(text: &str) -> Option<&'static Definition> {
    NAMES.get(&term_query(text)?).copied()
}

fn term_query(text: &str) -> Option<String> {
    let clean = normalize(text);
    let mut q = clean.as_str();
    for polite in ["please ", "can you ", "could you ", "please "] {
        q = q.strip_prefix(polite).unwrap_or(q);
    }
    let mut explicit = false;
    for prefix in [
        "what do you mean by ",
        "what is meant by ",
        "what is the meaning of ",
        "what does the word ",
        "what does the term ",
        "what is ",
        "whats ",
        "what are ",
        "what does ",
        "what do ",
        "explain ",
        "define ",
        "meaning of ",
        "the meaning of ",
    ] {
        if let Some(rest) = q.strip_prefix(prefix) {
            q = rest;
            explicit = true;
            break;
        }
    }
    for suffix in [
        " please",
        " in studio",
        " in editing",
        " in video editing",
        " in simple terms",
        " mean",
        " stand for",
        " meaning",
    ] {
        if let Some(rest) = q.strip_suffix(suffix) {
            q = rest;
            explicit |= matches!(suffix, " mean" | " stand for" | " meaning");
        }
    }
    for article in ["a ", "an ", "the "] {
        q = q.strip_prefix(article).unwrap_or(q);
    }
    // A bare unit or acronym is often the entire question. Keep action words
    // like “import” or “export” on the regular, context-aware help path.
    (explicit
        || matches!(
            q,
            "lufs"
                | "db"
                | "dbtp"
                | "fps"
                | "vfr"
                | "rgb"
                | "lut"
                | "mcp"
                | "srt"
                | "hdr"
                | "luma"
                | "luts"
                | "sdr"
                | "vtt"
                | "webvtt"
                | "khz"
                | "hz"
                | "h264"
                | "h 264"
                | "otio"
                | "aaf"
                | "edl"
                | "fcpxml"
                | "mp4"
                | "mov"
                | "wav"
                | "llm"
                | "mbps"
                | "gain"
        ))
    .then(|| q.to_owned())
}

// Prefer terms from the label, then the instruction, then the explanation.
// Match whole words so "gain" never appears for "again".
type Inline = (&'static Definition, Vec<String>);
static INLINE: LazyLock<Vec<Inline>> = LazyLock::new(|| {
    TERMS
        .iter()
        .map(|entry| {
            let names = entry
                .inline
                .as_ref()
                .map(|v| v.iter().collect::<Vec<_>>())
                .unwrap_or_else(|| entry.names().collect());
            (
                entry,
                names
                    .into_iter()
                    .map(|s| format!(" {} ", normalize(s)))
                    .collect(),
            )
        })
        .collect()
});

pub(crate) fn words(step: &crate::guide::Step) -> Vec<&'static Definition> {
    let text = format!(
        " {} ",
        normalize(&format!(
            "{} | {} | {}",
            step.label, step.instruction, step.detail
        ))
    );
    let mut hits: Vec<_> = INLINE
        .iter()
        .filter_map(|(d, names)| {
            let first = names.iter().filter_map(|name| text.find(name)).min()?;
            Some((first, *d))
        })
        .collect();
    hits.sort_by_key(|(index, _)| *index);
    hits.into_iter().take(4).map(|(_, d)| d).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_has_one_meaning_and_a_real_manual_source() {
        let mut names = std::collections::HashMap::new();
        let mut errors = Vec::new();
        for term in TERMS.iter() {
            assert!(!term.term.is_empty() && !term.meaning.is_empty() && !term.example.is_empty());
            if crate::search::topic(&term.topic).is_none() {
                errors.push(format!("No source for {}", term.term));
            }
            for name in term.names() {
                if let Some(other) = names.insert(normalize(name), &term.term) {
                    if *other != term.term {
                        errors.push(format!("Alias {name} shared by {other} and {}", term.term));
                    }
                }
                let question = format!("Explain “{name}”");
                if lookup(&question).map(|t| &t.term) != Some(&term.term) {
                    errors.push(format!("Missed {question}"));
                }
            }
            for editor in [Editor::Mac, Editor::Portable] {
                let Some(dest) = term.destination(editor) else {
                    if term.lesson.is_some() && term.destination(Editor::Mac).is_none() {
                        errors.push(format!("Missing lesson {}", term.term));
                    }
                    continue;
                };
                if let Some(control) = &term.control {
                    if dest.steps[dest.start].control != *control {
                        errors.push(format!("{editor:?} {} missing {control}", term.term));
                    }
                }
            }
        }
        assert!(errors.is_empty(), "{}", errors.join("\n"));
    }

    #[test]
    fn distinguish_picture_and_sound_gain() {
        for (text, selection, lesson, term) in [
            ("What is gain?", "audio", None, "Audio gain"),
            ("Could you please define gain?", "audio", None, "Audio gain"),
            ("What is gain?", "picture", None, "Gain (color)"),
            ("What is gain?", "audio", Some("color"), "Gain (color)"),
            (
                "What is gain?",
                "picture",
                Some("dynamic-loudness"),
                "Audio gain",
            ),
            ("Explain “Gain (color)”", "audio", None, "Gain (color)"),
            ("What does Max gain mean?", "picture", None, "Max gain"),
        ] {
            let a = crate::request(&serde_json::json!({
                "action":"ask","question":{"text":text,"context":{"projectOpen":true, "editor":"mac","selection":selection},
                "step":lesson.map(|l|serde_json::json!({"lesson":l,"index":0,"state":"guiding"}))}
            }).to_string()).unwrap();
            assert_eq!(
                a["definition"]["term"], term,
                "{text} {selection} {lesson:?}"
            );
        }
    }

    #[test]
    fn explain_a_term_without_hijacking_actions() {
        let ask = |text: &str| {
            crate::request(&serde_json::json!({
            "action":"ask","question":{"text":text,"context":{"editor":"mac","projectOpen":true}}
        }).to_string()).unwrap()
        };
        for q in [
            "LUFS",
            "What does LUFS mean?",
            "What does LUFS stand for?",
            "Could you explain LUFS in simple terms?",
            "Can you please explain LUFS?",
            "Please could you define LUFS?",
            "What do you mean by LUFS?",
        ] {
            let a = ask(q);
            let d = &a["destinations"][0];
            assert_eq!(a["definition"]["term"], "LUFS", "{q}");
            assert_eq!(a["source"]["id"], "dynamic-loudness");
            let step = &d["steps"][d["start"].as_u64().unwrap() as usize];
            assert_eq!(step["control"], "level");
            assert!(step["terms"].as_array().unwrap().contains(&a["definition"]));
        }
        for q in [
            "Import please",
            "How do I use a proxy?",
            "Set gamma to 2",
            "What is my project named?",
            "What’s the difference between a slip and a slide?",
        ] {
            assert!(ask(q).get("definition").is_none(), "{q}");
        }
    }
}
