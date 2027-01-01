//! Some questions use the same nouns for opposite results. Where a
//! direction depends on parsing multiple clauses, offer named outcomes.

use super::{before_without, has};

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
