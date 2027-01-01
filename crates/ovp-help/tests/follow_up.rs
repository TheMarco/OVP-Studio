use ovp_help::request;
use serde_json::{json, Value};

fn follow(editor: &str, lesson: &str, index: usize, state: &str, text: &str) -> Value {
    request(&json!({"action":"ask","question":{
        "text":text,"previousTopic":lesson, "step":{"lesson":lesson,"index":index,"state":state},
        "context":{"editor":editor,"projectOpen":true}
    }}).to_string()).unwrap()
}

#[test]
fn a_short_answer_can_continue_into_the_full_guide() {
    for editor in ["mac", "portable"] {
        let initial=request(&json!({"action":"ask","question":{
            "text":"How do I change the contrast?", "context":{"editor":editor,"projectOpen":true}
        }}).to_string()).unwrap();
        let brief = &initial["destinations"][0];
        assert_eq!(brief["lesson"], "color");
        assert_eq!(brief["offset"], 3);
        assert_eq!(brief["steps"].as_array().unwrap().len(), 1);
        for (question, expected, state) in [
            ("I did that. What's next?", 4, "guiding"),
            ("What should I do next?", 3, "reading"),
            ("OK, now what?", 3, "blocked"),
            ("Why this step?", 3, "guiding"),
            ("I can’t find it.", 3, "guiding"),
            ("What does that mean?", 3, "guiding"),
            ("Could you go back one step please?", 2, "guiding"),
            ("Start over", 0, "guiding"),
        ] {
            let answer = follow(editor, "color", 3, state, question);
            let d = &answer["destinations"][0];
            assert_eq!(d["start"], expected, "{question}");
            assert_eq!(d["steps"].as_array().unwrap().len(), 9);
            assert_eq!(d["panel"], d["steps"][expected]["panel"]);
            assert_eq!(d["instruction"], d["steps"][expected]["instruction"]);
            assert_eq!(answer["stepReply"]["waiting"], state == "blocked");
            assert_eq!(answer["source"]["id"], "color");
            assert_eq!(answer["mode"], "guide");
            if question == "Why this step?" {
                assert_eq!(answer["excerpts"][0], d["steps"][3]["detail"]);
            }
        }
    }
}

#[test]
fn the_current_step_does_not_hijack_another_question() {
    for line in include_str!("questions.tsv")
        .lines()
        .filter(|line| !line.starts_with('#'))
    {
        let Some((_, q)) = line.split_once('\t') else {
            continue;
        };
        let answer = follow("mac", "color", 1, "guiding", q);
        // The same vague request starts the beginner lesson from an
        // empty chat and refers to the current step inside a guide.
        if matches!(q, "I'm lost" | "What do I do now?" | "What's next?") {
            assert!(answer["stepReply"].is_object(), "{q}");
        } else {
            assert!(answer["stepReply"].is_null(), "{q}");
        }
    }
    for (q, id) in [
        ("How do I undo this edit?", "undo"),
        ("Where is Export?", "range-export"),
        ("What is a playhead?", "playhead"),
    ] {
        let answer = follow("mac", "color", 1, "guiding", q);
        assert_eq!(answer["source"]["id"], id, "{q}");
        if q == "Where is Export?" {
            assert_eq!(answer["destinations"][0]["lesson"], "mp4");
        }
    }
    for (lesson, index) in [("imaginary", 0), ("color", usize::MAX)] {
        let a = follow("mac", lesson, index, "guiding", "What next?");
        assert!(a["stepReply"].is_null());
    }
    let closed = request(
        &json!({"action":"ask","question":{
            "text":"Next", "step":{"lesson":"color","index":0,"state":"guiding"}
        }})
        .to_string(),
    )
    .unwrap();
    assert!(closed["stepReply"].is_null() && closed["destinations"].as_array().unwrap().is_empty());
}

#[test]
fn every_guide_can_explain_its_last_step_and_stops_there() {
    for editor in ["mac", "portable"] {
        let info = request(&json!({"action":"info","editor":editor}).to_string()).unwrap();
        for guide in info["lessons"].as_array().unwrap() {
            let id = guide["id"].as_str().unwrap();
            let index = guide["count"].as_u64().unwrap() as usize - 1;
            let a = follow(editor, id, index, "guiding", "Next");
            assert_eq!(a["destinations"][0]["start"], index, "{editor} {id}");
            assert!(a["hint"].as_str().unwrap().contains("last step"), "{id}");
            let a = follow(editor, id, index, "guiding", "Explain that");
            assert_eq!(
                a["excerpts"][0],
                a["destinations"][0]["steps"][index]["detail"]
            );
            assert_eq!(a["source"]["id"], id);
        }
    }
}

#[test]
fn trouble_offers_a_check_for_this_control_and_respects_preparation() {
    for editor in ["mac", "portable"] {
        let a = follow(editor, "color", 3, "guiding", "That didn’t work");
        let d = &a["destinations"][0];
        assert_eq!(d["start"], 3);
        let tip = &d["steps"][3]["recovery"];
        assert!(tip.as_str().unwrap().contains("Contrast"));
        assert_eq!(&a["excerpts"][0], tip);
        assert!(a["selection"].is_null());
        let blocked = follow(editor, "color", 3, "blocked", "I can’t click it");
        assert_eq!(blocked["stepReply"]["waiting"], true);
        assert_eq!(blocked["destinations"][0]["start"], 3);
        assert_eq!(blocked["excerpts"], json!([]));
    }
}
