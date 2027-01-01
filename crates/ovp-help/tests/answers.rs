use ovp_help::{request, Question};
use serde_json::{json, Value};

fn ask(text: &str, context: Value) -> Value {
    request(&json!({"action":"ask","question":{"text":text,"context":context}}).to_string())
        .unwrap()
}

#[test]
fn answers_cite_the_right_section_and_include_the_control() {
    for editor in ["mac", "portable"] {
        check_answer_controls(editor);
    }
}

fn check_answer_controls(editor: &str) {
    let mut misses = vec![];
    for line in include_str!("answers.tsv").lines() {
        let mut fields = line.split('\t');
        let (target, want, text) = (
            fields.next().unwrap(),
            fields.next().unwrap(),
            fields.next().unwrap(),
        );
        let q: Question = serde_json::from_value(json!({
            "text":text, "context":{"editor":editor}
        }))
        .unwrap();
        let a = ovp_help::ask(q).unwrap();
        assert_eq!(a.mode, "guide", "{text}");
        let source = a.source.unwrap();
        assert!(a
            .excerpts
            .iter()
            .all(|p| source.passages.iter().any(|s| s == p)));
        if source.id != target
            || !a
                .excerpts
                .iter()
                .copied()
                .chain(a.scopes.iter().map(|scope| scope.instructions))
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
                .contains(&want.to_lowercase())
        {
            misses.push((
                text,
                target,
                want,
                source.id.as_str(),
                a.excerpts[0].chars().take(60).collect::<String>(),
            ));
        }
    }
    assert!(misses.is_empty(), "{editor}: {misses:?}");
}

#[test]
fn recovery_never_assumes_scope_even_with_an_installed_model() {
    for q in [
        "Undo just Claude’s mix",
        "Can you help me undo the AI's edit?",
        "How do I undo the edits the AI model made?",
        "How do I restore the edit Claude made before I revoked access?",
        "How do I restore the captions the AI model removed?",
        "How do I restore what the AI model deleted?",
        "How do I get what the AI model deleted back?",
        "The AI model deleted everything. How do I restore it?",
        "The AI model has deleted everything. How do I restore it?",
        "The AI model accidentally deleted my clip. How do I restore it?",
        "How do I bring back the shot Claude deleted?",
        "How do I bring the shot Claude deleted back?",
        "How do I get the shot Claude deleted back?",
        "How do I recover a clip the agent deleted?",
        "How do I take back Claude's last edit?",
        "Undo Cluade's last edit.",
        "Can I get back the clip that Claude removed?",
        "How do I undo the last edit Claude made?",
        "Undo the last change the agent made",
        "Undo my assistant’s last edit",
        "How can I roll back Codex’s edit?",
        "Undo the agent's mix but keep everything else",
        "Undo the agent's entire audio mix",
        "Undo the agent's sound changes, including fades.",
        "Restore my audio from before the agent's mix",
        "Undo the agent's picture trim, not the audio",
        "Undo the trim but don't remove the music",
        "The agent's mix is good, but undo its trim.",
        "Undo the agent’s picture trim but keep its audio mix.",
        "Undo everything the agent did, including the audio",
        "Keep my video cuts but take out the audio work my agent did",
        "I don't like the agent's mix, undo it",
        "Don't touch the picture, undo the agent's audio mix",
        "Without changing my cuts, undo the agent's mix",
        "Undo everything the agent did to the audio",
        "Keep my picture edits but restore the audio from before the agent's mix",
    ] {
        let a = request(
            &json!({"action":"ask","question":{"text":q,"useModel":true,
            "context":{"projectOpen":true,"taskActive":true}}})
            .to_string(),
        )
        .unwrap();
        assert_eq!(a["panel"], "History", "{q} {}", a["source"]["id"]);
        assert_eq!(a["mode"], "guide");
        assert!(a["highlight"].is_null() && a["notice"].is_null());
        assert!(a["hint"].as_str().unwrap().contains("active task"));
        let base = a["excerpts"].to_string();
        assert!(base.contains("preview before confirming"));
        for action in [
            "Revert mix",
            "Revert task",
            "Restore checkpoint",
            "individual picture revision",
        ] {
            assert!(!base.contains(action));
        }
        let choices = a["scopes"].as_array().unwrap();
        assert_eq!(choices.len(), 6);
        for (label, expected, warning) in [
            ("Keep picture", "Revert mix", "combines picture"),
            ("Keep the sound", "individual picture revision", "cancel it"),
            ("Undo one", "Undo last agent edit", "one change"),
            ("Undo an entire", "Revert task", "picture and sound"),
            ("Compare without", "Compare task", "other people"),
            (
                "Restore the whole",
                "Restore checkpoint",
                "everyone’s later changes",
            ),
        ] {
            let c = choices
                .iter()
                .find(|c| c["label"].as_str().unwrap().starts_with(label))
                .unwrap();
            let body = c["instructions"].as_str().unwrap();
            assert!(body.contains(expected) && body.contains(warning));
            assert!(a["source"]["passages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p.as_str().unwrap().ends_with(body)));
            for control in [
                "Revert mix",
                "Revert task",
                "Restore checkpoint",
                "individual picture revision",
            ] {
                assert_eq!(body.contains(control), expected == control);
            }
        }
    }
}

#[test]
fn context_only_adds_applicable_hints_and_never_leaks_into_the_manual() {
    let q = "How can I duck my music under speech?";
    let base = ask(q, json!({}));
    assert!(base["panel"].is_null());
    let audio = ask(
        q,
        json!({"projectOpen":true,"selection":"audio","locked":true}),
    );
    assert_eq!(audio["source"], base["source"]);
    assert_eq!(audio["panel"], "Tools");
    assert!(audio["hint"].as_str().unwrap().contains("locked"));
    let picture = ask(q, json!({"projectOpen":true,"selection":"picture"}));
    assert!(picture["hint"].as_str().unwrap().contains("audio"));
    let no_match = ask("What is the capital of Peru?", json!({"projectOpen":true}));
    assert_eq!(no_match["mode"], "unknown");
    assert!(no_match["panel"].is_null());
    assert_eq!(no_match["excerpts"], json!([]));
}

#[test]
fn fixed_api_rejects_unknown_fields_and_unsafe_requests() {
    for req in [
        json!({"action":"commit"}),
        json!({"action":"install","licenseSha256":"no","url":"file:///no"}),
        json!({"action":"ask","question":{"text":"question","context":{"projectPath":"private"}}}),
        json!({"action":"ask","question":{"text":"oops\0extra"}}),
        json!({"action":"ask","question":{"text":"n".repeat(2050)}}),
        json!({"action":"ask","question":{"text":"  "}}),
    ] {
        assert!(request(&req.to_string()).is_err(), "{req}");
    }
}

#[test]
fn answers_include_scope_and_safety_information() {
    let mut failures = vec![];
    for (q, required, excluded) in [
        (
            "How do I export stems for the final mix?",
            vec!["Stem WAV"],
            vec![],
        ),
        (
            "Export just the music mix",
            vec!["Music and effects WAV"],
            vec![],
        ),
        (
            "How do I stop the agent touching my original?",
            vec!["Use Pause", "Trusted", "Original Cut"],
            vec![],
        ),
        (
            "What's the difference between ripple and close gap?",
            vec!["ripple trim", "Close gap before"],
            vec![],
        ),
        (
            "How do I collect my project and media?",
            vec!["Including history shares every cut", "private drafts"],
            vec![],
        ),
        (
            "How do I recover my project?",
            vec!["pending portable save"],
            vec![],
        ),
        (
            "What can a Trusted agent do without asking?",
            vec!["selected folder", "shader installation", "Exports folder"],
            vec![],
        ),
        (
            "How do I connect Codex?",
            vec![
                "Connect Agent",
                "selected folder",
                "shader installation",
                "Exports folder",
            ],
            vec![],
        ),
        (
            "How do I upgrade Studio on Windows?",
            vec![
                "Back up important projects",
                "Update every computer",
                "extract the whole ZIP",
            ],
            vec![],
        ),
        (
            "What is the keyboard shortcut for match frame?",
            vec!["F to match"],
            vec![],
        ),
        (
            "What's the shortcut to duplicate?",
            vec!["Command-D"],
            vec![],
        ),
        (
            "What's the difference between slip and slide?",
            vec!["Slip changes", "Slide moves"],
            vec![],
        ),
        (
            "Difference between ripple and roll",
            vec!["ripple trim", "Roll moves"],
            vec![],
        ),
        (
            "Can I export the full mix as a single WAV?",
            vec!["full mix for everything"],
            vec!["Track WAV isolates"],
        ),
    ] {
        let result = ask(q, json!({}));
        let excerpts = result["excerpts"].to_string();
        if !required.iter().all(|p| excerpts.contains(p))
            || excluded.iter().any(|p| excerpts.contains(p))
        {
            failures.push((
                q,
                result["source"]["id"].clone(),
                excerpts.chars().take(55).collect::<String>(),
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn a_platform_followup_preserves_the_exact_action_in_a_multi_tool_section() {
    for initial in [
        "How do I ripple trim a shot?",
        "How can I get rid of the gap before a selected clip?",
    ] {
        let first = ask(initial, json!({}));
        for on in ["Where is that on Windows?", "What about on Mac?"] {
            let q = json!({"action":"ask","question":{"text":on,"previousTopic":first["source"]["id"],
                  "previousPassages":first["passageIds"],"useModel":true}});
            let reply = request(&q.to_string()).unwrap();
            assert_eq!(reply["excerpts"], first["excerpts"]);
            assert!(reply["notice"].is_null());
        }
    }
    let malicious = json!({"action":"ask","question":{"text":"What about Mac?","previousTopic":"agent-recovery","previousPassages":[1,2,3,4]}});
    let reply = request(&malicious.to_string()).unwrap();
    assert!(!reply["excerpts"].to_string().contains("Revert mix"));
}

#[test]
fn editor_specific_instructions_follow_the_question_and_only_open_local_controls() {
    for (editor, local, other, follow) in [
        ("mac", "above the wheels", "+ Add", "And on Windows?"),
        (
            "portable",
            "+ Add",
            "above the wheels",
            "What about on Mac?",
        ),
    ] {
        let context = json!({"projectOpen":true, "selection":"picture", "editor":editor});
        let a = ask("how do I do color grading?", context.clone());
        assert_eq!(a["destinations"][0]["control"], "color");
        let shown = a["excerpts"].to_string();
        assert!(shown.contains(local) && !shown.contains(other), "{shown}");
        assert!(a["source"]["passages"].to_string().contains(other));
        let b = request(
            &json!({"action":"ask","question":{"text":follow,"context":context,
            "previousTopic":"color","previousPassages":a["passageIds"]}})
            .to_string(),
        )
        .unwrap();
        let next = b["excerpts"].to_string();
        assert!(next.contains(other) && !next.contains(local), "{next}");
        assert_eq!(b["destinations"], json!([]));
        assert!(b["panel"].is_null());
    }
}

#[test]
fn show_me_targets_follow_the_question_and_require_an_open_project() {
    for (control, panel, question) in [
        (
            "media",
            "Media",
            "How can I see a compact grid in the media pool?",
        ),
        ("import", "Toolbar", "How do I import files?"),
        ("export", "Toolbar", "How do I export an MP4?"),
        ("motion", "Motion", "How do I use the motion panel?"),
        ("split", "Toolbar", "How do I split a clip?"),
        ("connect", "Toolbar", "How do I connect Claude?"),
        ("still", "Tools", "How can I export one single frame?"),
        ("level", "Tools", "Where is dynamic loudness?"),
        (
            "reference",
            "Tools",
            "How can I duck my music under speech?",
        ),
        ("retime", "Tools", "How do I turn on optical flow?"),
        ("stabilize", "Tools", "How do I stabilize a clip?"),
        ("transitions", "Tools", "How do I add a transition?"),
        ("preview", "Tools", "How do I render a background preview?"),
        ("captions", "Captions", "How do I add subtitles?"),
        ("effects", "Inspector", "How do I add effects to a clip?"),
    ] {
        for editor in ["mac", "portable"] {
            let answer = ask(question, json!({"editor":editor,"projectOpen":true}));
            let link = &answer["destinations"][0];
            assert_eq!(link["control"], control, "{editor}: {question}");
            let panel = if editor == "portable" && control == "split" {
                "Timeline"
            } else {
                panel
            };
            assert_eq!(link["panel"], panel);
            assert_eq!(answer["panel"], panel);
            if control == "media" {
                assert_eq!(
                    link["instruction"].as_str().unwrap().contains("Grid"),
                    editor == "mac"
                );
            }
            let closed = ask(question, json!({"editor":editor}));
            assert!(closed["panel"].is_null());
            assert_eq!(closed["destinations"], json!([]));
        }
    }
    let snap = ask("How do I turn off snapping?", json!({"projectOpen":true}));
    assert_eq!(snap["destinations"][0]["control"], "snap");
    let pause = ask(
        "What do agents see when I pause them?",
        json!({"projectOpen":true}),
    );
    assert_eq!(pause["destinations"], json!([]));
}

#[test]
fn beginner_color_guide_names_controls_in_order_and_closes_without_resetting() {
    for editor in ["mac", "portable"] {
        let c = json!({"projectOpen":true,"editor":editor,"selection":"picture"});
        let grade = ask("how do I do color grading?", c.clone());
        let steps = grade["destinations"][0]["steps"].as_array().unwrap();
        let targets: Vec<_> = steps
            .iter()
            .map(|s| s["control"].as_str().unwrap())
            .collect();
        assert_eq!(
            &targets[..7],
            [
                "grade-temp",
                "grade-tint",
                "grade-saturation",
                "grade-contrast",
                "grade-lift",
                "grade-gamma",
                "grade-gain"
            ]
        );
        assert_eq!(targets.len(), 9);
        assert_eq!(
            targets[8],
            if editor == "mac" {
                "grade-close"
            } else {
                "color"
            }
        );
        assert!(steps
            .iter()
            .all(|s| s["detail"].as_str().unwrap().len() > 35));
        assert!(steps[0]["instruction"]
            .as_str()
            .unwrap()
            .contains("Too blue? Move Temp a little right"));
        assert!(steps[1]["instruction"]
            .as_str()
            .unwrap()
            .contains("green, move Tint right"));
        let balance = ask(
            r#"as a video beginner I don't know what to do now. "start with white balance"? What / where ?"#,
            c.clone(),
        );
        assert_eq!(balance["destinations"][0]["steps"], json!(&steps[..2]));
        for wording in [
            "How do I remove a yellow tint?",
            "Why does my video have a blue tint?",
        ] {
            assert_eq!(
                ask(wording, c.clone())["destinations"][0]["steps"],
                json!(&steps[..2]),
                "{wording}"
            );
        }
        let bw = ask("How do I make my shot black and white?", c.clone());
        assert_eq!(bw["destinations"][0]["steps"], json!(&steps[2..3]));
        if editor == "mac" {
            let lift = ask(
                "How do I use the color wheels to lift black shadows?",
                c.clone(),
            );
            assert_eq!(lift["destinations"][0]["control"], "grade-wheels");
        }
        let tint = ask("what does tint do?", c.clone());
        assert_eq!(tint["destinations"][0]["steps"], json!(&steps[1..2]));
        let close = ask(
            "Also how do I even get rid of that color grade panel at the bottom?",
            c.clone(),
        );
        if editor == "mac" {
            assert_eq!(close["destinations"][0]["control"], "edit-mode");
            assert_eq!(close["panel"], "Toolbar");
        } else {
            assert_eq!(close["destinations"], json!([]));
        }
        let outside = ask("What is white balance?", json!({"editor":editor}));
        assert_eq!(outside["destinations"], json!([]));
    }
}

#[test]
fn turning_a_shot_and_moving_it_to_one_side_point_to_different_controls() {
    for (text, control) in [
        ("How do I position video on the right side?", "x"),
        ("I'm shifting my video to one side", "x"),
        ("I'm repositioning the picture up", "y"),
        ("My phone video is on its side", "rotation"),
        ("I need help rotating my video to the right", "rotation"),
        ("My video is rotated to the left", "rotation"),
        ("My phone video isn't right side up", "rotation"),
        ("My video is not the right way up", "rotation"),
        ("How do I move my video to the top right?", "x"),
        ("How do I move the picture higher?", "y"),
        ("How do I move the picture up?", "y"),
        ("Can I turn this shot the right way around?", "rotation"),
    ] {
        for editor in ["mac", "portable"] {
            let a = ask(text, json!({"projectOpen":true,"editor":editor}));
            let d = &a["destinations"][0];
            let index = d["start"].as_u64().expect(text) as usize;
            assert_eq!(
                d["steps"][index]["control"],
                format!("fx:core.transform:{control}"),
                "{text}"
            );
        }
    }
}

#[test]
fn loading_a_design_and_blending_do_not_require_creating_the_wrong_layer() {
    for (text, control, need) in [
        ("How do I load a saved title?", "template-load", None),
        (
            "How do I save a title so I can reuse it?",
            "template-file",
            Some("picture"),
        ),
        (
            "Can I save this layer to reuse later?",
            "template-file",
            Some("picture"),
        ),
        ("Can I reuse a title preset?", "template-load", None),
        (
            "I want to reuse this title later. How do I save it?",
            "template-file",
            Some("picture"),
        ),
        (
            "How do I reuse a title after saving it?",
            "template-load",
            None,
        ),
        (
            "Where do I save a title preset?",
            "template-file",
            Some("picture"),
        ),
        (
            "How do I change the blend mode?",
            "motion:motion.blend:mode",
            Some("picture"),
        ),
    ] {
        for editor in ["mac", "portable"] {
            let a = ask(text, json!({"projectOpen": true,"editor":editor}));
            let d = &a["destinations"][0];
            let step = &d["steps"][d["start"].as_u64().expect(text) as usize];
            assert_eq!(step["control"], control, "{text}");
            assert_eq!(step["need"].as_str(), need, "{text}");
        }
    }
}

#[test]
fn guide_offers_both_directions_if_the_question_mentions_both() {
    for (text, first) in [
        ("How do I reuse a title after I save it?", "template-load"),
        ("After I save a title, how do I load it?", "template-load"),
        ("How do I create a title preset?", "template-file"),
        ("How do I use a template to make a title?", "template-load"),
        (
            "How do I use a title preset after I save it?",
            "template-load",
        ),
        ("How do I use this title to make a preset?", "template-file"),
        ("How do I use a title template?", "template-load"),
        ("How do I create a title template?", "template-file"),
        ("How do I make a title from a preset?", "template-load"),
        (
            "How do I create a title using a saved preset?",
            "template-load",
        ),
        ("How do I make a preset from this title?", "template-file"),
        ("Where do I use a title preset?", "template-load"),
        (
            "I want to load this title in another project. How do I save it?",
            "template-file",
        ),
    ] {
        for editor in ["mac", "portable"] {
            let a = ask(text, json!({"projectOpen":true,"editor":editor}));
            let targets = a["destinations"].as_array().expect(text);
            assert_eq!(targets.len(), 2, "{text} {}", a["source"]["id"]);
            assert_eq!(targets[0]["control"], first, "{text}");
            assert_ne!(targets[0]["control"], targets[1]["control"]);
            for d in targets {
                let step = &d["steps"][d["start"].as_u64().expect(text) as usize];
                assert_eq!(step["control"], d["control"], "{text}");
                assert_eq!(
                    step["need"].as_str(),
                    if d["control"] == "template-load" {
                        None
                    } else {
                        Some("picture")
                    }
                );
            }
        }
    }
}

#[test]
fn zooming_into_an_area_keeps_the_size_walkthrough() {
    for text in [
        "How do I enlarge the right side of my picture?",
        "Can I enlarge one side of the picture?",
        "I'm zooming in on the right side of the picture",
    ] {
        for editor in ["mac", "portable"] {
            let a = ask(text, json!({"projectOpen":true,"editor":editor}));
            assert_eq!(a["source"]["id"], "transform", "{text}");
            assert_eq!(a["destinations"][0]["start"], 0, "{text}");
        }
    }
}

#[test]
fn first_walkthrough_picks_up_at_the_right_control() {
    for (media, clips, start, control) in [
        (false, false, 0, "import"),
        (true, false, 1, "append"),
        (true, true, 2, "ruler"),
    ] {
        for editor in ["mac", "portable"] {
            let a = ask(
                "I'm lost",
                json!({"editor":editor,"projectOpen":true, "hasMedia":media,"hasClips":clips}),
            );
            let d = &a["destinations"][0];
            assert_eq!(d["start"], start);
            let steps = d["steps"].as_array().unwrap();
            assert_eq!(steps[start]["control"], control);
            assert_eq!(d["panel"], steps[start]["panel"]);
            assert_eq!(d["instruction"], steps[start]["instruction"]);
            assert_eq!(steps[0]["control"], "import");
            assert_eq!(steps.last().unwrap()["control"], "delivery-render");
        }
    }
    let home = ask("I have no idea where to start", json!({}));
    assert!(home["hint"].as_str().unwrap().contains("Open Demo"));
    assert_eq!(home["destinations"], json!([]));
}

#[test]
fn every_catalog_card_leads_to_its_own_complete_tour() {
    let mut failures = vec![];
    for editor in ["mac", "portable"] {
        let info = request(&json!({"action":"info","editor":editor}).to_string()).unwrap();
        let cards = info["lessons"].as_array().unwrap();
        let mut ids = std::collections::HashSet::new();
        assert!(!cards.is_empty());
        for card in cards {
            let id = card["id"].as_str().unwrap();
            assert!(ids.insert(id));
            let text = card["question"].as_str().unwrap();
            let a = ask(text, json!({"editor":editor, "projectOpen":true}));
            let d = &a["destinations"][0];
            if a["source"]["id"] != id
                || d["label"] != card["label"]
                || d["steps"].as_array().map(Vec::len)
                    != Some(card["count"].as_u64().unwrap() as usize)
            {
                failures.push(format!(
                    "{editor} {id} {text} -> {} {}",
                    a["source"]["id"], d["label"]
                ));
                continue;
            }
            for s in d["steps"].as_array().unwrap() {
                for field in ["control", "panel", "label", "instruction", "detail"] {
                    assert!(
                        !s[field].as_str().unwrap().trim().is_empty(),
                        "{id} {field}"
                    );
                }
                assert!(
                    matches!(
                        s["need"].as_str(),
                        None | Some("media" | "timeline" | "audio" | "picture" | "clip")
                    ),
                    "{id} {s}"
                );
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn guide_matches_real_trim_controls_on_both_editors() {
    for q in [
        "I’m lost",
        "How do I shorten a clip?",
        "How do I ripple trim a shot?",
    ] {
        for editor in ["mac", "portable"] {
            let a = ask(q, json!({"editor":editor,"projectOpen":true}));
            let d = &a["destinations"][0];
            let trim = d["steps"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["label"] == "Trim the end")
                .unwrap();
            if editor == "portable" {
                assert_eq!(trim["control"], "trim-tail");
                assert!(trim["instruction"]
                    .as_str()
                    .unwrap()
                    .contains("Trim Tail -12f"));
            } else {
                assert_eq!(trim["control"], "timeline");
                assert!(trim["instruction"].as_str().unwrap().contains("right edge"));
            }
        }
    }
    for (question, control) in [
        ("How do I slip a clip?", "edit-slip"),
        ("How do I roll a cut?", "edit-roll"),
        ("How do I slide a clip?", "edit-slide"),
        ("How do I close a gap?", "close-gap"),
    ] {
        let a = ask(question, json!({"projectOpen":true}));
        let d = &a["destinations"][0];
        let start = d["start"].as_u64().unwrap() as usize;
        assert_eq!(d["steps"][start]["control"], control, "{question}");
    }
}

#[test]
fn source_guides_distinguish_the_timeline_and_media_pool() {
    for editor in ["mac", "portable"] {
        let context = json!({"editor":editor, "projectOpen":true});
        let line = ask(
            "How do I find a spoken line in a recording?",
            context.clone(),
        );
        let steps = line["destinations"][0]["steps"].as_array().unwrap();
        assert_eq!(steps[0]["control"], "ruler");
        assert_eq!(steps[0]["panel"], "Timeline");
        assert_eq!(steps.last().unwrap()["control"], "source-place");
        let favorites = ask("How do I organize my clips into bins?", context);
        let steps = favorites["destinations"][0]["steps"].as_array().unwrap();
        let last = &steps[steps.len() - 3..];
        assert_eq!(last[0]["panel"], "Source");
        assert_eq!(last[1]["panel"], "Media");
        assert_eq!(last[1]["control"], "media-filter");
        assert_eq!(last[2]["panel"], "Source");
        assert_eq!(last[2]["control"], "source-favorite");
    }
}

#[test]
fn competing_sounds_offer_real_controls_without_guessing_which_to_lower() {
    for line in include_str!("questions.tsv").lines() {
        let Some(question) = line.strip_prefix("audio-balance\t") else {
            continue;
        };
        for editor in ["mac", "portable"] {
            let a = ask(question, json!({"editor":editor,"projectOpen":true}));
            assert_eq!(a["source"]["id"], "audio-balance", "{question}");
            let choices = a["destinations"].as_array().unwrap();
            assert_eq!(choices.len(), 3);
            for (i, key) in ["effects", "mixer", "reference"].iter().enumerate() {
                assert_eq!(choices[i]["control"], *key);
                assert!(choices[i]["steps"].as_array().unwrap().len() > 1);
            }
            assert!(a["excerpts"].to_string().contains("separate sound strips"));
            assert_eq!(
                ask(question, json!({"editor":editor}))["destinations"],
                json!([])
            );
        }
    }
}

#[test]
fn guide_starts_on_the_control_for_editing_existing_titles() {
    for (text, control, panel) in [
        (
            "How do I change the words in a title?",
            "motion-edit",
            "Motion",
        ),
        ("How do I change the font size?", "motion-font", "Motion"),
        ("How do I change the title color?", "motion-font", "Motion"),
        ("How do I change the text size?", "motion-font", "Motion"),
        ("How can I make the text smaller?", "motion-font", "Motion"),
        ("How do I put words on the screen?", "titles", "Tools"),
    ] {
        for editor in ["mac", "portable"] {
            let a = ask(text, json!({"projectOpen":true,"editor":editor}));
            let d = &a["destinations"][0];
            assert_eq!(d["panel"], panel, "{text} {}", a["source"]["id"]);
            assert_eq!(a["panel"], d["panel"]);
            assert_eq!(
                d["steps"][d["start"].as_u64().unwrap() as usize]["control"],
                control
            );
        }
    }
}

#[test]
fn vision_setup_does_not_require_importing_footage() {
    for editor in ["mac", "portable"] {
        let a = ask(
            "How do I install Vision?",
            json!({"projectOpen":true, "editor":editor, "hasMedia":false, "hasClips":false}),
        );
        let steps = a["destinations"][0]["steps"].as_array().unwrap();
        let install = steps
            .iter()
            .position(|s| {
                s["instruction"]
                    .as_str()
                    .unwrap()
                    .contains("setup_vision.py")
            })
            .unwrap();
        for step in &steps[..=install] {
            assert_eq!(step["control"], "vision-setup");
            assert!(step.get("need").is_none());
        }
        assert_eq!(steps[install + 1]["need"], "picture");
    }
}

#[test]
fn fixing_subtitles_does_not_suggest_removing_time_from_the_film() {
    for (question, control, excerpt) in [
        (
            "My captions are off by a lot after I switch the frame rate",
            "cue-time",
            "subtract",
        ),
        (
            "When I turn my captions into an SRT file, they are off by a bit",
            "cue-time",
            "subtract",
        ),
        (
            "How do I turn captions off by language?",
            "cue-visible",
            "Hide track",
        ),
        (
            "Can viewers turn captions off by themselves?",
            "cue-visible",
            "Hide track",
        ),
        (
            "When I turn my captions into an SRT file, they are off by two seconds",
            "cue-time",
            "subtract",
        ),
        (
            "When I turn my captions into an SRT file, they are two seconds off",
            "cue-time",
            "subtract",
        ),
        (
            "My captions are two seconds off after I switch the frame rate",
            "cue-time",
            "subtract",
        ),
        (
            "How do I turn off the caption highlight?",
            "cue-style",
            "Choose Classic",
        ),
        (
            "How do I turn captions off by default?",
            "cue-visible",
            "Hide track",
        ),
        (
            "I have two caption tracks. How do I turn the second off?",
            "cue-visible",
            "Hide track",
        ),
        ("My captions are two seconds off", "cue-time", "subtract"),
        ("My subtitles are ten frames off", "cue-time", "subtract"),
        ("My captions are one second off", "cue-time", "subtract"),
        (
            "How do I hide the second caption track?",
            "cue-visible",
            "Hide track",
        ),
        (
            "Fix a typo in the second caption",
            "cue-text",
            "Apply correction",
        ),
        (
            "How do I make my captions into an SRT file?",
            "cue-export",
            "TTML",
        ),
        (
            "How do I make my captions into a TTML file?",
            "cue-export",
            "TTML",
        ),
        (
            "How do I fix captions that are off by two seconds?",
            "cue-time",
            "subtract",
        ),
        (
            "How do I correct subtitle text before export?",
            "cue-text",
            "Apply correction",
        ),
        ("Export captions as text", "cue-export", "TTML"),
        (
            "How do I turn the captions in my video into a subtitle file?",
            "cue-export",
            "TTML",
        ),
        (
            "Fix a typo in my caption translation",
            "cue-text",
            "Apply correction",
        ),
        ("My subtitles are late after import", "cue-time", "subtract"),
        (
            "My subtitles are late in the export",
            "cue-time",
            "subtract",
        ),
        ("Remove captions", "cue-visible", "Hide track"),
        ("How do I turn off subtitles?", "cue-visible", "Hide track"),
        (
            "I want to change a caption's words",
            "cue-text",
            "Apply correction",
        ),
        ("My subtitles are late", "cue-time", "subtract"),
        (
            "My captions are out of sync",
            "cue-time",
            "Enter whole frames",
        ),
        ("I need to export TTML", "cue-export", "TTML"),
    ] {
        for editor in ["mac", "portable"] {
            let a = ask(question, json!({"editor":editor,"projectOpen":true}));
            let d = &a["destinations"][0];
            assert_eq!(a["source"]["id"], "cue-edit", "{question}");
            assert!(
                a["excerpts"].to_string().contains(excerpt),
                "{question} {}",
                a["excerpts"]
            );
            assert_eq!(
                d["steps"][d["start"].as_u64().unwrap() as usize]["control"],
                control,
                "{question}"
            );
            if control == "cue-visible" {
                let step = &d["steps"][d["start"].as_u64().unwrap() as usize];
                assert!(step["instruction"]
                    .as_str()
                    .unwrap()
                    .contains("Click Hide track"));
                assert!(step["instruction"]
                    .as_str()
                    .unwrap()
                    .contains("Click Show track"));
            }
            assert!(!d["steps"].to_string().contains("cue-remove"));
        }
    }
}

#[test]
fn saving_a_chapter_marker_and_exporting_its_time_are_distinct() {
    for (text, control) in [
        ("How do I save a chapter marker?", "ruler"),
        ("How do I export chapter times?", "notes-chapters"),
    ] {
        let a = ask(text, json!({"projectOpen":true}));
        let d = &a["destinations"][0];
        assert_eq!(
            d["steps"][d["start"].as_u64().unwrap() as usize]["control"],
            control,
            "{text}"
        );
    }
}

#[test]
fn ambiguous_caption_offset_offers_both_controls_without_an_edit() {
    for text in [
        "My subtitles are off",
        "Subtitles are two seconds off",
        "Turn subtitles off",
    ] {
        let a = ask(text, json!({"projectOpen":true}));
        let d = a["destinations"].as_array().unwrap();
        assert_eq!(d.len(), 2, "{text} {}", a["source"]["id"]);
        for key in ["cue-time", "cue-visible"] {
            let target = d.iter().find(|t| t["control"] == key).unwrap();
            assert_eq!(
                target["steps"][target["start"].as_u64().unwrap() as usize]["control"],
                key
            );
        }
    }
}

#[test]
fn agent_guides_separate_live_tasks_permissions_and_recovery() {
    for (text, panel, control) in [
        ("How do I pause an agent?", "Toolbar", "agent-live"),
        (
            "How do I revoke an agent's access?",
            "Toolbar",
            "pair-access",
        ),
        (
            "How do I disconnect an agent from my project?",
            "Toolbar",
            "pair-access",
        ),
        ("How do I undo an agent edit?", "History", "history"),
        ("How do I approve a proposal?", "Agent Review", "review"),
    ] {
        for editor in ["mac", "portable"] {
            let a = ask(text, json!({"editor":editor,"projectOpen":true}));
            let d = &a["destinations"][0];
            assert_eq!(d["panel"], panel, "{text} {}", a["source"]["id"]);
            assert_eq!(
                d["steps"][d["start"].as_u64().unwrap() as usize]["control"],
                control,
                "{text}"
            );
            if panel == "History" {
                assert_eq!(a["scopes"].as_array().unwrap().len(), 6);
                assert!(!d["steps"].to_string().contains("Revert mix"));
            }
        }
    }
}

#[test]
fn existing_proposals_and_live_tasks_skip_the_demo_prompt() {
    for (question, step) in [
        ("How do I set up an agent?", "Check the project"),
        (
            "How do I approve a pending proposal?",
            "Inspect the suggestion",
        ),
        ("How do I cancel a proposal?", "Inspect the suggestion"),
        ("How do I approve a proposal?", "Inspect the suggestion"),
        ("How do I open Agent Review?", "Inspect the suggestion"),
        ("How do I pause an agent?", "Pause or end work"),
        ("How do I stop the AI from editing?", "Pause or end work"),
        ("How can I remove an agent?", "Check or end access"),
        (
            "How do I end an agent's task but keep its access?",
            "Pause or end work",
        ),
        ("How do I end Claude's task?", "Pause or end work"),
        ("How do I end an agent’s access?", "Check or end access"),
        (
            "How do I stop an agent's task but keep its edit access?",
            "Pause or end work",
        ),
        (
            "How do I pause an agent without stopping its access?",
            "Pause or end work",
        ),
        (
            "How do I keep the agent's edits but stop its access?",
            "Check or end access",
        ),
        (
            "How do I revoke an agent's access but keep its work?",
            "Check or end access",
        ),
        (
            "How do I stop an agent's access without losing my work?",
            "Check or end access",
        ),
        (
            "How do I stop Claude asking for permission?",
            "Check the project",
        ),
        (
            "How do I reconnect if my agent connection stops?",
            "Check the project",
        ),
        (
            "How do I stop an agent's task but keep its access?",
            "Pause or end work",
        ),
        (
            "How do I pause an agent without revoking access?",
            "Pause or end work",
        ),
        ("How do I stop an agent's access?", "Check or end access"),
        (
            "How do I revoke an agent's permission to edit?",
            "Check or end access",
        ),
        ("How do I let Claude edit only a copy?", "Check the project"),
    ] {
        for editor in ["mac", "portable"] {
            let a = ask(
                question,
                json!({"editor":editor,"projectOpen":true,"onOriginal":true}),
            );
            let d = &a["destinations"][0];
            assert_eq!(
                d["steps"][d["start"].as_u64().unwrap_or_default() as usize]["label"],
                step,
                "{question} {}",
                a["source"]["id"]
            );
        }
    }
    for editor in ["mac", "portable"] {
        let a = ask(
            "What should I ask my agent?",
            json!({"editor":editor,"projectOpen":true,"onOriginal":false}),
        );
        for i in 0..3 {
            assert_eq!(a["destinations"][0]["steps"][i]["panel"], "Toolbar");
        }
    }
}

#[test]
fn delivery_opens_the_right_step_before_any_file_dialog() {
    for editor in ["mac", "portable"] {
        for (q, control) in [
            ("How do I save a section as MP4?", "mark-in"),
            ("How do I export all my clips as one video?", "export"),
            ("How do I save the video made of all my clips?", "export"),
            (
                "How do I export my timeline to Premiere Pro?",
                "interchange-format",
            ),
            (
                "How do I open my timeline in Resolve?",
                "interchange-format",
            ),
            ("Can I export just part of the movie as a MOV?", "mark-in"),
            ("How do I export a single clip?", "mark-in"),
            ("How do I export just one of my clips?", "mark-in"),
            (
                "How do I export a single clip with all its effects?",
                "mark-in",
            ),
            ("How do I export the whole clip?", "mark-in"),
            ("How do I make a backup I can restore later?", "current-cut"),
            (
                "How do I back up my project so I can open it on another computer?",
                "current-cut",
            ),
            ("How do I export the entire movie?", "export"),
            ("How do I queue a WAV?", "delivery-audio"),
            ("How do I send this to Final Cut?", "interchange-format"),
            ("How do I send a project with all its media?", "current-cut"),
        ] {
            let a = ask(
                q,
                json!({"editor":editor, "projectOpen":true, "hasClips":true}),
            );
            let d = &a["destinations"][0];
            if control == "export" {
                assert!(
                    !d["steps"].to_string().contains("delivery-range"),
                    "Whole export must not require marks"
                );
            }
            if control == "interchange-format" {
                assert!(a["excerpts"].to_string().contains("Preview losses"));
            }
            assert_eq!(
                d["steps"][d["start"].as_u64().unwrap_or_default() as usize]["control"],
                control,
                "{q} {}",
                a["source"]["id"]
            );
        }
        for q in [
            "How do I import a Premiere Pro project?",
            "How do I open a Premiere project in Studio?",
            "How do I bring my Premiere project into Studio?",
        ] {
            let import = ask(q, json!({"editor":editor, "projectOpen":true}));
            assert_eq!(import["source"]["id"], "interchange", "{q}");
            assert_eq!(
                import["destinations"],
                json!([]),
                "{q} must not suggest export"
            );
            assert!(import["excerpts"]
                .to_string()
                .contains("Import Premiere Pro"));
        }
    }
}

#[test]
fn trouble_with_playback_never_opens_a_guide_to_silencing_sound() {
    for editor in ["mac", "portable"] {
        for (q, control) in [
            ("I can’t hear anything", "check-sound"),
            ("I hear the music but can’t see my video", "check-picture"),
            (
                "I can see the picture but can’t hear anything",
                "check-sound",
            ),
            ("How can I mute a clip?", "clip-enable"),
            ("How do I make this clip have no sound?", "clip-enable"),
            ("I want this track muted", "clip-enable"),
            ("How do I add a black screen between clips?", "timeline"),
            ("How do I add a black screen after this clip?", "timeline"),
            (
                "How do I put a black screen between two still images?",
                "timeline",
            ),
        ] {
            let a = ask(q, json!({"editor":editor,"projectOpen":true}));
            let d = &a["destinations"][0];
            assert_eq!(d["control"], control, "{q} {}", a["source"]["id"]);
            if control == "timeline" {
                assert_eq!(
                    d["steps"][d["start"].as_u64().unwrap() as usize]["control"],
                    if q.contains("after") {
                        "import"
                    } else {
                        "timeline"
                    },
                    "{q}"
                );
            }
            if q == "I want this track muted" {
                assert_eq!(
                    d["steps"][d["start"].as_u64().unwrap() as usize]["control"],
                    "mixer"
                );
            }
            if control.starts_with("check-") {
                for check in ["ready", "disabled", "muted", "gap", "empty"] {
                    assert!(d["steps"][0]["checks"][check]
                        .as_str()
                        .is_some_and(|s| !s.is_empty() && s.chars().count() < 170));
                }
            }
        }
    }
}

#[test]
fn a_choice_of_outcomes_precedes_any_conflicting_playback_advice() {
    for editor in ["mac", "portable"] {
        let info = request(&json!({"action":"info","editor":editor}).to_string()).unwrap();
        for (id, choices, questions) in [
            (
                "sound-choices",
                &["silent-playback", "mute", "add-music", "keep-sound"][..],
                &[
                    "When I add music there is no sound",
                    "Make this clip silent but keep the picture",
                    "I don't want to change the audio",
                    "I want to add music to a silent clip",
                    "I need this track muted",
                    "How can I play my video with no sound?",
                    "How to play my video with no sound?",
                    "I’m not sure how to play my video with no sound",
                    "Is there a way to play my video with no sound?",
                    "I’d like this track muted",
                    "How do I make it so I can't hear the original audio?",
                ][..],
            ),
            (
                "picture-choices",
                &["missing-picture", "black-gap", "templates"][..],
                &[
                    "Make the black screen go away",
                    "When I add a title the screen is black",
                    "When I add a title the video goes black",
                    "I want to add white text on a black screen",
                    "Put black between shots",
                    "I need a black screen between clips",
                    "How do I end on black?",
                    "I’m not sure how to end my video on a black screen",
                    "I do not know how to end my video on black",
                    "I dont know how to end my video on black",
                    "Is there a way to end my video on a black screen?",
                    "What's the best way to end my video on black?",
                    "I'm trying to end my video on black",
                    "Can my video end on a black screen?",
                    "At the end of my video, can I end on a black screen?",
                    "How do I end my video on a black screen?",
                    "I’d like a black screen between clips",
                    "How do I cut to a black screen between clips?",
                    "How do I turn the screen black between clips?",
                ][..],
            ),
        ] {
            for q in questions {
                let a = ask(q, json!({"editor":editor,"projectOpen":true}));
                assert_eq!(a["source"]["id"], id, "{q}");
                assert_eq!(a["excerpts"], a["source"]["passages"]);
                assert!(a["hint"].is_null() && a["panel"].is_null());
                let buttons = a["destinations"].as_array().unwrap();
                assert_eq!(buttons.len(), choices.len(), "{q}");
                let keys: std::collections::HashSet<_> = buttons
                    .iter()
                    .map(|d| d["control"].as_str().unwrap())
                    .collect();
                assert_eq!(keys.len(), choices.len(), "{q}");
                if q.split_whitespace().any(|word| word == "end") {
                    let ending = buttons
                        .iter()
                        .find(|d| d["label"] == "Add a black ending")
                        .unwrap();
                    assert_eq!(
                        ending["steps"][ending["start"].as_u64().unwrap() as usize]["control"],
                        "import"
                    );
                }
                for expected in choices {
                    let lesson = info["lessons"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|card| card["id"] == *expected)
                        .unwrap();
                    assert!(
                        buttons.iter().any(|d| d["label"] == lesson["label"]
                            || *expected == "black-gap" && d["label"] == "Add a black ending"),
                        "{q} {expected}"
                    );
                }
                let closed = ask(q, json!({"editor":editor}));
                assert!(closed["destinations"].as_array().unwrap().is_empty());
                assert_eq!(closed["related"].as_array().unwrap().len(), choices.len());
                for (i, choice) in choices.iter().enumerate() {
                    assert_eq!(closed["related"][i]["id"], *choice);
                }
            }
        }
    }
}

#[test]
fn unambiguous_edits_keep_their_direct_instructions() {
    for (text, id) in [
        ("I want to add music", "add-music"),
        ("How do I add music with no gap?", "add-music"),
        ("My video is silent", "silent-playback"),
        ("Why do I end up with a black screen?", "missing-picture"),
        (
            "Why do I end up with black between clips?",
            "missing-picture",
        ),
        ("At the end the screen is black", "missing-picture"),
        (
            "At the end of my video the screen goes black",
            "missing-picture",
        ),
        (
            "My video is silent when I try to play it",
            "silent-playback",
        ),
        (
            "There is no sound when I try to play my video",
            "silent-playback",
        ),
        ("End of my video is black", "missing-picture"),
        ("My video is silent when I play it", "silent-playback"),
        ("The screen is black at the end", "missing-picture"),
        (
            "Why is there black at the end of my video?",
            "missing-picture",
        ),
        (
            "Why is the screen black when I play my video?",
            "missing-picture",
        ),
        ("Why is my video silent when I play it?", "silent-playback"),
        ("How do I fix a black screen?", "missing-picture"),
        ("Why is there black between my clips?", "missing-picture"),
        (
            "How do I put a title on black and white footage?",
            "templates",
        ),
        ("How do I add a black title?", "templates"),
        ("How do I change the title color to black?", "templates"),
        ("I want to mute this clip.", "mute"),
        ("I can't hear anything", "silent-playback"),
    ] {
        for open in [true, false] {
            let a = ask(text, json!({"projectOpen":open}));
            assert_eq!(a["source"]["id"], id, "{text}");
            assert_eq!(a["destinations"].as_array().unwrap().len(), open as usize);
            assert!(!a["excerpts"].as_array().unwrap().is_empty());
        }
    }
}

#[test]
fn ordinary_words_distinguish_which_part_of_a_shot_to_keep() {
    for editor in ["mac", "portable"] {
        let ctx = json!({"editor":editor,"projectOpen":true});
        for (question, lesson, first) in [
            (
                "Can I keep only the first ten seconds?",
                "range-export",
                "mark-in",
            ),
            ("Cut off the first 10 seconds", "trim-start", "ruler"),
            ("Remove the last 10 seconds", "shorten", "ruler"),
            (
                "I only need the last 3s of my clip",
                "range-export",
                "mark-in",
            ),
            (
                "How do I remove 3 seconds from the middle?",
                "cut-middle",
                "ruler",
            ),
            ("Remove the first clip", "remove-clip", "timeline"),
            ("Can I inch forward a frame?", "playhead", "step-frame"),
            ("How do I stop it playing?", "playhead", "play"),
            (
                "Can I save this one frame as a photo?",
                "still-frame",
                "still",
            ),
        ] {
            let a = ask(question, ctx.clone());
            let d = a["destinations"]
                .as_array()
                .unwrap()
                .iter()
                .find(|d| d["lesson"] == lesson)
                .unwrap_or_else(|| panic!("{editor} {question} {:?}", a["source"]["id"]));
            assert_eq!(
                d["lesson"], lesson,
                "{editor} {question} {:?}",
                a["source"]["id"]
            );
            let step = &d["steps"][d["start"].as_u64().unwrap() as usize];
            assert_eq!(step["control"], first, "{editor} {question}");
        }
        for question in [
            "Keep the sound but delete the picture",
            "Remove the video without deleting the audio",
            "Keep the picture but delete the sound",
            "Get rid of the sound and keep the video",
            "Keep the video and don't remove the sound",
            "Can I keep only the picture?",
            "Keep the video, sound off",
            "I don't want the audio. Remove it and keep the video",
            "Keep the video without the sound, just mute it",
            "I only want the audio from this video",
        ] {
            let a = ask(question, ctx.clone());
            assert_eq!(a["source"]["id"], "linked-sound", "{editor} {question}");
            let links = a["destinations"].as_array().unwrap();
            assert_eq!(links.len(), 4, "{editor} {question}");
            for (id, need) in [("mute", "audio"), ("hide-picture", "picture")] {
                let d = links.iter().find(|d| d["lesson"] == id).unwrap();
                let change = d["steps"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|s| s["control"] == "clip-enable")
                    .unwrap();
                assert_eq!(change["need"], need, "{editor} {question}");
                assert!(change["instruction"].as_str().unwrap().contains("Disabled"));
            }
        }
        for question in [
            "Trim my clip to remove the first 10 seconds",
            "Cut from 10 seconds to the end",
            "Remove everything except the first 10 seconds of the second clip",
            "Remove the first 10 seconds of the second clip",
            "Delete the end of the second clip",
        ] {
            let a = ask(question, ctx.clone());
            assert_eq!(a["source"]["id"], "trim-choices", "{editor} {question}");
            let ids = a["destinations"]
                .as_array()
                .unwrap()
                .iter()
                .map(|d| d["lesson"].as_str().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(
                ids,
                [
                    "range-export",
                    "trim-start",
                    "shorten",
                    "cut-middle",
                    "remove-clip"
                ]
            );
        }
        let q = ask("Where do my files go?", ctx);
        let actions = q["destinations"].as_array().unwrap();
        assert_eq!(actions.len(), 4);
        let keys = actions
            .iter()
            .map(|d| d["control"].as_str().unwrap())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(keys.len(), 4, "{editor} {keys:?}");
    }
}

#[test]
fn combined_requests_keep_the_first_needed_step() {
    for editor in ["mac", "portable"] {
        let question = |text: &str| {
            ovp_help::request(
                &serde_json::json!({"action":"ask","question":{"text":text,
         "context":{"editor":editor,"projectOpen":true,"hasMedia":true,"hasClips":true}}})
                .to_string(),
            )
            .unwrap()
        };
        let a = question(
            "The first few seconds are just me walking away from the camera. How do I lose them?",
        );
        assert_eq!(a["destinations"][0]["lesson"], "trim-start");
        assert_eq!(a["destinations"].as_array().unwrap().len(), 5);
        for text in [
            "One of my subtitles has a typo and pops up too late",
            "One of my subtitles has a typo and is two seconds off.",
        ] {
            let b = question(text);
            let d = &b["destinations"][0];
            assert_eq!(
                d["steps"][d["start"].as_u64().unwrap() as usize]["control"],
                "cue-text",
                "{text}"
            );
        }
        let c = question("Why is my voiceover missing captions?");
        assert!(c["hint"].as_str().unwrap().contains("automatically"));
        let back = question(
            "I filmed in front of a bright green sheet and want a beach behind me instead",
        );
        assert_eq!(back["destinations"][0]["steps"][0]["control"], "media");
    }
}
