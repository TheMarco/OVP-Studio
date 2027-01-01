use ovp_help::{ask, ask_with, Question};
use serde_json::json;

#[test]
fn a_choice_is_bound_to_the_original_manual_and_cannot_redirect_help() {
    for editor in ["mac", "portable"] {
        for text in [
            "How do I do color grading?",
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
            assert!(called);
            assert_eq!(answer.mode, "local");
            assert_eq!(json!(answer.destinations), json!(original.destinations));
            assert_eq!(answer.source.unwrap().id, original.source.unwrap().id);
            let invalid = ask_with(q, Some(&mut |_| Ok(usize::MAX))).unwrap();
            assert_eq!(invalid.mode, "guide");
            assert_eq!(invalid.excerpts, original.excerpts);
        }
    }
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
