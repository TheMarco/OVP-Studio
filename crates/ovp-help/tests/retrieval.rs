use ovp_help::search::search;
#[test]
fn manual_questions_find_the_right_real_section() {
    let mut total = 0;
    let mut best = 0;
    let mut top3 = 0;
    for line in include_str!("questions.tsv").lines() {
        let (expected, q) = line.split_once('\t').unwrap();
        let found = search(q, None);
        let ids: Vec<_> = found.iter().map(|h| h.topic.id.as_str()).collect();
        let rank = ids
            .iter()
            .position(|id| expected.split(',').any(|x| x == *id));
        if rank == Some(0) {
            best += 1;
        } else {
            eprintln!("{rank:?} {expected}: {q} -> {ids:?}");
        }
        if rank.is_some() {
            top3 += 1;
        }
        total += 1;
    }
    eprintln!("top1 {best}/{total} top3 {top3}/{total}");
    assert!(best * 100 >= total * 92 && top3 == total);
}

#[test]
fn no_match_is_better_than_guessing_a_menu() {
    let mut misses = Vec::new();
    for q in include_str!("unanswered.txt").lines() {
        let hits = search(q, None);
        if let Some(h) = hits.first() {
            misses.push((q, h.topic.id.as_str(), &h.topic.passages[h.focus]));
        }
    }
    assert!(misses.is_empty(), "{misses:?}");
    assert!(search("   ", None).is_empty());
    assert!(search(&"repeat ".repeat(400), Some("voiceover")).is_empty());
}

#[test]
fn follow_ups_and_typos_still_link_to_manual_topics() {
    for (q, last, id) in [
        ("What does that look like?", Some("captions"), "captions"),
        ("How does that work?", Some("voiceover"), "voiceover"),
        ("Is there a dark mode?", Some("relink"), "appearance"),
        ("Where is that on Windows?", Some("voiceover"), "voiceover"),
        ("What about on Mac?", Some("import-files"), "import-files"),
        ("What's next?", Some("ducking"), "ducking"),
        ("How do I export a WAV stem?", Some("voiceover"), "stems"),
        ("How can I do a ripplle trim?", None, "trim-tools"),
        ("How do I use keyfrmaes?", None, "keyframe"),
        ("How can I copy and paste keyfrmaes?", None, "copy-keys"),
    ] {
        let hits = search(q, last);
        assert_eq!(hits.first().map(|h| h.topic.id.as_str()), Some(id), "{q}");
        let h = &hits[0];
        assert!(h.focus < h.topic.passages.len());
        assert!(!h.topic.chapter.is_empty());
    }
    for unrelated in ["Can it brew espresso?", "What time is it?"] {
        let hits = search(unrelated, Some("relink"));
        assert!(
            hits.is_empty(),
            "{unrelated} {:?}",
            hits.iter().map(|h| h.topic.id.as_str()).collect::<Vec<_>>()
        );
    }
    assert!(search("What's next?", Some("file:///invalid")).is_empty());
}

#[test]
fn conversational_filler_does_not_choose_an_unrelated_edit() {
    for question in [
        "I just want to blur the first 10 seconds",
        "I just want the first ten seconds brighter",
        "I just want the first clip blurred for ten seconds",
        "I only want the last shot blurred for two seconds",
        "I only want to brighten the last minute",
        "I just want to add music",
        "I only need to adjust the video speed",
    ] {
        let results = search(question, None);
        assert!(
            !results.first().is_some_and(|h| matches!(
                h.topic.id.as_str(),
                "linked-sound" | "range-export" | "hide-picture" | "mute"
            )),
            "{question}"
        );
    }
}
