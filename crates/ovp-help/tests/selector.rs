use ovp_help::{ask, ask_with, Question};
use serde_json::json;

#[test]
fn a_choice_is_bound_to_the_original_manual_and_cannot_redirect_help() {
    let mut chosen = 0;
    for editor in ["mac", "portable"] {
        for text in [
            "How do I move the play head?",
            "How do I do color grading?",
            "How do I do my first video?",
            "How can I import files?",
            "My voice is too quiet.",
        ] {
            let q: Question = serde_json::from_value(
                json!({"text":text, "context":{"editor":editor,"projectOpen":true}}),
            )
            .unwrap();
            let original = ask(q.clone()).unwrap();
            let mut called = false;
            let answer = ask_with(
                q.clone(),
                Some(&mut |input| {
                    called = true;
                    let wire = json!(input);
                    assert_eq!(wire.as_object().unwrap().len(), 2);
                    assert_eq!(wire["question"], text);
                    assert!(wire["candidates"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|s| original.source.unwrap().passages.iter().any(|p| p == s)));
                    Ok(input.count() - 1)
                }),
            )
            .unwrap();
            assert_eq!(original.excerpts, answer.excerpts);
            assert_eq!(called, original.excerpts.len() > 1, "{text}");
            if called {
                chosen += 1;
                assert_eq!(answer.mode, "local");
                assert_eq!(answer.highlight, Some(answer.excerpts.len() - 1));
            } else {
                assert_eq!(answer.mode, "guide");
            }
            if text == "How do I move the play head?" {
                assert!(answer.excerpts.join(" ").contains("row of time numbers"));
            }
            assert_eq!(json!(answer.destinations), json!(original.destinations));
            assert_eq!(answer.source.unwrap().id, original.source.unwrap().id);
            let invalid = ask_with(q, Some(&mut |_| Ok(usize::MAX))).unwrap();
            assert_eq!(invalid.mode, "guide");
            assert_eq!(invalid.excerpts, original.excerpts);
        }
    }
    assert!(chosen >= 2);
}

#[test]
fn the_selector_never_chooses_what_to_undo_or_invents_an_answer() {
    for text in [
        "Undo all the work the agent just did",
        "Who invented basketball?",
    ] {
        let q: Question = serde_json::from_value(json!({"text":text})).unwrap();
        let reply = ask_with(q, Some(&mut |_| panic!("unexpected selection for {text}"))).unwrap();
        assert!(reply
            .source
            .is_none_or(|source| source.id == "agent-recovery"));
    }
}

#[test]
fn the_manual_is_identical_before_and_after_opt_in() {
    for line in include_str!("answers.tsv").lines() {
        let text = line.split('\t').nth(2).unwrap();
        let read = |enabled| {
            ovp_help::request(
                &json!({"action":"ask","question":{"text":text,"useModel":enabled}}).to_string(),
            )
            .unwrap()
        };
        let offline = read(false);
        let mut opted = read(true);
        if let Some(selection) = opted.as_object_mut().unwrap().remove("selection") {
            assert_eq!(
                selection,
                json!({"question":text, "candidates":offline["excerpts"]})
            );
            assert!(selection["candidates"].as_array().unwrap().len() > 1);
            assert_ne!(offline["source"]["id"], "agent-recovery");
        }
        assert_eq!(offline, opted);
    }
    for action in ["install", "status", "remove", "cancel"] {
        assert!(ovp_help::request(&json!({"action":action}).to_string()).is_err());
    }
}
