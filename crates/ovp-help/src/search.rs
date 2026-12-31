//! Offline, field-weighted retrieval over the actual manual. Grouping by
//! anchor keeps ordered instructions intact and gives each result a real link.
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

#[derive(Serialize, Deserialize, Debug)]
pub struct Topic {
    pub id: String,
    pub title: String,
    pub chapter: String,
    pub passages: Vec<String>,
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

fn literal(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect()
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
            ["get", "rid", "of", ..] => ("remove", 3),
            ["take" | "taking", "out", ..] => ("remove", 2),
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
                "ai" | "assistant" | "agents" | "bot" => "agent",
                "timeline" | "timelines" => "timeline",
                "narrating" | "narration" => "narrate",
                "entire" => "whole",
                "cutting" | "editing" => "edit",
                "colour" | "colours" | "colors" => "color",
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
                "trimming" | "trimmed" => "trim",
                "cuts" => "cut",
                "copying" | "copied" => "copy",
                "paste" | "pasting" => "paste",
                "keyframes" => "keyframe",
                "added" | "adding" => "add",
                "finding" | "locate" => "find",
                "syncing" | "synchronize" | "synchronise" => "sync",
                "vertical" | "portrait" => "portrait",
                "fps" => "framerate",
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
                    && !matches!(w, "windows" | "lufs" | "aftereffects" | "prores") =>
                {
                    &w[..w.len() - 1]
                }
                _ => w,
            };
            Some(w.to_owned())
        })
        .collect()
}

fn phrase(text: &[String], pattern: &[String]) -> bool {
    !pattern.is_empty() && text.windows(pattern.len()).any(|part| part == pattern)
}

/// Correct only unambiguous one-character typos in longer terms. This leaves
/// short names such as MCC and SCC distinct.
fn near(a: &str, b: &str) -> bool {
    let (a, b) = if a.len() <= b.len() {
        (a.as_bytes(), b.as_bytes())
    } else {
        (b.as_bytes(), a.as_bytes())
    };
    if b.len() - a.len() > 1 || !a.is_ascii() || !b.is_ascii() {
        return false;
    }
    let i = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    if i == a.len() {
        return true;
    }
    if a.len() != b.len() {
        return a[i..] == b[i + 1..];
    }
    a[i + 1..] == b[i + 1..]
        || (i + 1 < a.len() && a[i] == b[i + 1] && a[i + 1] == b[i] && a[i + 2..] == b[i + 2..])
}

#[derive(Debug)]
pub struct Hit {
    pub topic: &'static Topic,
    pub focus: usize,
    pub(crate) continuation: bool,
    score: f32,
}

/// Return an empty list when there is insufficient support. The previous
/// anchor can supply context for an elliptical follow-up, never new evidence.
pub fn search(question: &str, previous: Option<&str>) -> Vec<Hit> {
    if question.len() > 2048 || question.trim().is_empty() {
        return vec![];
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
    query.truncate(40);
    // In recovery questions a client name identifies the author of the
    // change. Searching for the client itself would favour setup instructions.
    if query
        .iter()
        .any(|w| matches!(w.as_str(), "undo" | "revert" | "rollback"))
    {
        for term in &mut query {
            if matches!(term.as_str(), "codex" | "claude" | "cursor") {
                *term = "agent".into();
            }
        }
    }
    for w in &mut query {
        if !idx.idf.contains_key(w) && w.len() >= 5 {
            let mut candidates = idx.idf.keys().filter(|other| near(w, other));
            if let (Some(word), None) = (candidates.next(), candidates.next()) {
                *w = word.clone();
            }
        }
    }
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
    let mut seen = HashSet::new();
    let weights: Vec<_> = query
        .iter()
        .filter(|w| seen.insert(*w))
        .map(|w| (w, idx.idf.get(w).copied().unwrap_or(2.3)))
        .collect();
    let max: f32 = weights.iter().map(|(_, idf)| idf).sum();
    let raw = literal(question);
    let mut hits = vec![];
    for e in &idx.entries {
        let same = keep_previous && previous == Some(&e.topic.id);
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
                score += weight
                    * (2.2 * tf / (tf + 1.2 * norm)
                        + if title { 1.25 } else { 0. }
                        + if alias { 1.35 } else { 0. });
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
        if !(same && navigation)
            && (coverage < 1.3
                || (coverage < max * 0.46
                    && matched < 2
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
