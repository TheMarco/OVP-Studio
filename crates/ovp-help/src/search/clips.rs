//! Some questions use the same nouns for opposite results. Where a
//! direction depends on parsing multiple clauses, offer named outcomes.

use super::{before_without, has};

fn is_output(raw: &[String]) -> bool {
    has(
        raw,
        &[
            "export",
            "exported",
            "exporting",
            "render",
            "rendered",
            "rendering",
            "playback",
        ],
    ) || raw.iter().enumerate().any(|(i, w)| {
        // A movie playing *while recording* describes how the take
        // was made. Playback after the loss still warrants a sound check.
        matches!(w.as_str(), "play" | "plays" | "played" | "playing")
            && !raw[..i]
                .iter()
                .rposition(|s| matches!(s.as_str(), "recorded" | "recording"))
                .is_some_and(|start| {
                    let clause = &raw[start + 1..i];
                    has(clause, &["while", "as"])
                        && !has(
                            clause,
                            &["but", "and", "when", "whenever", "now", "then", "after"],
                        )
                        && has(&raw[i + 1..], &["missing", "gone", "disappeared"])
                })
    }) || raw.windows(2).any(|w| {
        matches!(w[0].as_str(), "finished" | "final")
            && matches!(
                w[1].as_str(),
                "video" | "movie" | "film" | "file" | "mix" | "output" | "mp4"
            )
    })
}

// Diagnose what is missing, before a matching noun sends the reader
// back to the recording instructions. Prefer no override for other objects.
pub(super) fn recording_issue(raw: &[String]) -> Option<&'static str> {
    if !has(raw, &["recording", "voiceover", "narration", "recorded"])
        || !has(raw, &["missing", "gone", "silent", "disappeared"])
    {
        return None;
    }
    let output = is_output(raw);
    let words: Vec<_> = raw
        .iter()
        .map(String::as_str)
        .filter(|w| !matches!(*w, "is" | "has" | "are" | "the" | "my"))
        .collect();
    for pair in words.windows(2) {
        match pair {
            ["missing", "captions" | "subtitles" | "caption" | "subtitle"]
            | ["captions" | "subtitles" | "caption" | "subtitle", "missing" | "gone" | "disappeared"] =>
            {
                return Some("add-subtitles");
            }
            _ => {}
        }
    }
    if output
        && words.windows(2).any(|pair| {
            matches!(
                pair,
                [
                    "narration" | "voiceover" | "recording",
                    "missing" | "gone" | "silent" | "disappeared"
                ]
            )
        })
        && !has(raw, &["picture", "footage", "image", "sync"])
    {
        return Some("silent-playback");
    }
    None
}

// "I recorded a voiceover and now I can't find the recording" needs
// recovery steps. Look at the object of the problem, not every noun in
// the question. A missing *picture* after recording is a different issue.
pub(super) fn missing_take(raw: &[String]) -> bool {
    if !has(raw, &["recorded", "voiceover", "narration"]) || is_output(raw) || has(raw, &["sync"]) {
        return false;
    }
    // Keep the adjective and its object together. “Missing captions”
    // isn't a missing take, even when the narration is mentioned first.
    let words: Vec<_> = raw
        .iter()
        .map(String::as_str)
        .filter(|w| !matches!(*w, "is" | "has" | "the" | "my"))
        .collect();
    let object = |w: &str| matches!(w, "recording" | "take" | "voiceover" | "narration");
    let complete = |rest: &[&str]| {
        matches!(
            rest,
            [] | ["i" | "now" | "anywhere" | "anymore" | "again" | "after", ..]
                | [
                    "in" | "from",
                    "project" | "folder" | "bin" | "media" | "timeline" | "pool",
                    ..
                ]
        )
    };
    (0..words.len()).any(|i| match &words[i..] {
        [noun, "missing" | "gone" | "disappeared", rest @ ..] if object(noun) => complete(rest),
        ["lost" | "missing", noun, rest @ ..]
        | ["cant" | "cannot" | "t" | "not", "find", noun, rest @ ..] => {
            object(noun) && complete(rest)
        }
        _ => false,
    })
}

pub(super) fn streams(terms: &[String], raw: &[String]) -> Option<&'static str> {
    let has_term = |set: &[&str]| has(terms, set);
    let sound = has_term(&["sound", "audio", "voice", "music"]);
    let picture = has_term(&["picture", "video", "film"]);
    // Only take precedence over ordinary search when every remaining
    // subject and verb describes which stream is wanted.
    const STREAM_WORDS: &[&str] = &[
        "video", "picture", "film", "sound", "audio", "voice", "music", "mute", "remove", "hide",
        "disable", "leave", "keep", "lose", "losing", "without", "not", "don't", "original",
        "both", "off", "turn", "cut", "see", "hear", "all", "any", "other", "own",
    ];
    if !(sound || picture)
        || !terms.iter().all(|w| STREAM_WORDS.contains(&w.as_str()))
        || has(raw, &["why", "when", "make", "create"])
    {
        return None;
    }
    if has_term(&["cut"])
        && raw.iter().enumerate().any(|(i, w)| {
            w == "to"
                && raw[i + 1..]
                    .iter()
                    .find(|w| !matches!(w.as_str(), "the" | "my" | "a"))
                    .is_some_and(|w| matches!(w.as_str(), "music" | "song" | "soundtrack" | "beat"))
        })
    {
        return None;
    }
    if has_term(&["mute"])
        && !has_term(&[
            "keep", "leave", "without", "not", "don't", "no", "only", "hide",
        ])
    {
        return Some("mute");
    }
    // Keep the ordinary playback ambiguity check ("with no sound") in
    // answer.rs. Don't infer a stream from "video sound" or a negation.
    if has(raw, &["no"])
        || raw.windows(2).any(|p| p == ["t", "want"])
            && has(raw, &["just", "only"])
            && has_term(&["remove"])
    {
        return None;
    }
    if picture && has_term(&["hide", "disable"]) && !sound {
        return Some("hide-picture");
    }
    let one_part = has(raw, &["only", "just"])
        && (has_term(&["keep", "remove"]) || sound && picture && has(raw, &["want", "need"]));
    (one_part
        || picture
            && sound
            && has_term(&[
                "keep", "leave", "remove", "hide", "disable", "cut", "mute", "lose", "without",
                "off",
            ]))
    .then_some("linked-sound")
}

// An ordinal such as "second clip" isn't a duration. Always separate
// a request about one whole clip from a request about time inside it.
pub(super) fn part_of_shot(terms: &[String], raw: &[String]) -> Option<&'static str> {
    let (action, _) = before_without(terms);
    let has_action = |set: &[&str]| has(action, set);
    let duration = has_action(&["minute", "second"]) || has(raw, &["frames"]);
    const EDGE: &[&str] = &[
        "first",
        "last",
        "beginning",
        "start",
        "opening",
        "end",
        "ending",
        "middle",
    ];
    if !duration
        || !has_action(EDGE)
        || has_action(&[
            "caption",
            "cue",
            "track",
            "title",
            "text",
            "audio",
            "sound",
            "music",
            "voice",
            "silence",
            "pause",
            "hold",
            "freeze",
            "effect",
            "mask",
            "fade",
            "transition",
            "speed",
            "loop",
            "model",
            "undo",
        ])
    {
        return None;
    }
    if has_action(&[
        "remove", "cut", "trim", "lop", "lose", "chop", "skip", "shorten",
    ]) {
        return Some("trim-choices");
    }
    // A bare range can start with its duration or its position. An
    // intervening action, e.g. "blurred for", is not a quantity.
    const UNITS: &[&str] = &[
        "second", "minute", "frame", "clip", "movie", "video", "shot", "timeline", "film",
    ];
    const QUANTITY: &[&str] = &[
        "few", "couple", "several", "half", "quarter", "dozen", "some", "hundred", "thousand",
    ];
    const SMALL: &[&str] = &[
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ];
    const TEENS: &[&str] = &[
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: &[&str] = &[
        "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    let range_only = has(raw, &["only", "just"])
        && has(raw, &["need", "want"])
        && !has(raw, &["make", "create"])
        && action.iter().all(|w| {
            w.parse::<u32>().is_ok()
                || [EDGE, UNITS, QUANTITY, SMALL, TEENS, TENS]
                    .iter()
                    .any(|v| v.contains(&w.as_str()))
        });
    (has_action(&["keep", "save", "export", "send", "share", "render"]) || range_only)
        .then_some("range-export")
}

#[cfg(test)]
mod tests {
    use super::missing_take;

    #[test]
    fn identify_what_was_lost() {
        let lost = |text: &str| missing_take(&crate::search::literal(text));
        for text in [
            "I recorded my voice and can't find the recording",
            "lost my voiceover",
            "my narration is missing",
        ] {
            assert!(lost(text), "{text}");
        }
        for text in [
            "my voiceover has lost audio sync",
            "my voiceover is missing captions",
            "my narration is missing from the exported video",
            "my narration is missing in the finished video",
            "my voiceover is missing when I play the video",
            "I recorded a voiceover but the picture is missing",
            "I can't find the voiceover button",
            "Where is the missing voiceover panel?",
        ] {
            assert!(!lost(text), "{text}");
        }
    }
}
