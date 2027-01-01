//! Local, hand-authored procedures. The optional model can choose a manual
//! passage. It cannot supply a step, control name, menu action or edit.
use crate::guide::{Destination, Step};
use crate::search::Editor;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::LazyLock;

// The same control can appear in several workflows. Author the fallback
// once, and resolve it only after editor-specific controls have been applied.
static RECOVERY: LazyLock<std::collections::BTreeMap<String, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../guide/recovery.json")).expect("invalid built-in tips")
});

const BOOKS: &[&str] = &[
    include_str!("../guide/lessons/first.json"),
    include_str!("../guide/lessons/media.json"),
    include_str!("../guide/lessons/cuts.json"),
    include_str!("../guide/lessons/sound.json"),
    include_str!("../guide/lessons/color.json"),
    include_str!("../guide/lessons/picture.json"),
    include_str!("../guide/lessons/animation.json"),
    include_str!("../guide/lessons/motion.json"),
    include_str!("../guide/lessons/advanced.json"),
    include_str!("../guide/lessons/dialogue.json"),
    include_str!("../guide/lessons/agents.json"),
    include_str!("../guide/lessons/delivery.json"),
    include_str!("../guide/lessons/project.json"),
    include_str!("../guide/lessons/playback.json"),
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Book {
    group: String,
    lessons: Vec<Lesson>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lesson {
    id: String,
    label: String,
    question: String,
    control: String,
    panel: String,
    editor: Option<Editor>,
    steps: Vec<Step>,
}

fn books(editor: Editor) -> Vec<Book> {
    BOOKS
        .iter()
        .map(|source| {
            let mut book: Book = serde_json::from_str(source).expect("invalid built-in lesson");
            book.lessons
                .retain(|lesson| lesson.editor.is_none_or(|target| target == editor));
            for lesson in &mut book.lessons {
                lesson
                    .steps
                    .retain(|step| step.editor.is_none_or(|target| target == editor));
                assert!(!lesson.steps.is_empty(), "empty lesson {}", lesson.id);
                for step in &mut lesson.steps {
                    step.terms = crate::glossary::words(step);
                    if step.control.is_empty() {
                        step.control.clone_from(&lesson.control);
                    }
                    if step.recovery.is_empty() {
                        if let Some(tip) = RECOVERY.get(&step.control) {
                            step.recovery.clone_from(tip);
                        }
                    }
                    if step.panel.is_empty() {
                        step.panel.clone_from(&lesson.panel);
                    }
                }
            }
            book
        })
        .collect()
}

fn library(editor: Editor) -> &'static [Book] {
    static MAC: LazyLock<Vec<Book>> = LazyLock::new(|| books(Editor::Mac));
    static PORTABLE: LazyLock<Vec<Book>> = LazyLock::new(|| books(Editor::Portable));
    match editor {
        Editor::Mac => &MAC,
        Editor::Portable => &PORTABLE,
    }
}

pub(crate) fn catalog(editor: Editor) -> Value {
    let mut cards = Vec::new();
    for book in library(editor) {
        for lesson in &book.lessons {
            cards.push(
                json!({"id":lesson.id, "group":book.group, "label":lesson.label,
                              "question":lesson.question, "count":lesson.steps.len()}),
            );
        }
    }
    Value::Array(cards)
}

fn by_id(id: &str, editor: Editor) -> Option<&'static Lesson> {
    library(editor)
        .iter()
        .flat_map(|b| &b.lessons)
        .find(|s| s.id == id)
}

pub(crate) fn is_prompt(id: &str, editor: Editor, text: &str) -> bool {
    by_id(id, editor).is_some_and(|lesson| lesson.question == text)
}

pub(crate) fn find(id: &str, editor: Editor) -> Option<Destination> {
    let lesson = by_id(id, editor)?;
    Some(Destination {
        lesson: Some(&lesson.id),
        offset: 0,
        start: 0,
        control: &lesson.control,
        label: &lesson.label,
        panel: &lesson.steps[0].panel,
        instruction: &lesson.steps[0].instruction,
        steps: &lesson.steps,
    })
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    #[test]
    fn every_live_control_has_a_tip_in_both_editions_and_none_are_orphaned() {
        let mut seen = std::collections::BTreeSet::new();
        for editor in [Editor::Mac, Editor::Portable] {
            for book in library(editor) {
                for lesson in &book.lessons {
                    for step in &lesson.steps {
                        assert!(!step.recovery.trim().is_empty(), "{}", step.control);
                        seen.insert(&step.control);
                    }
                }
            }
        }
        for key in RECOVERY.keys() {
            assert!(seen.contains(key), "unused recovery tip {key}");
        }
    }
}
