use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::memory::{MemorySettings, NoteState, Proposed, Recalled};

use super::{propose, recall, save_settings, settings};
use crate::notes::tests::{Kept, shown, texts, told};
use crate::notes::{Store, add, approve, page};

fn settle(store: &mut Kept, ask_first: bool, this_project_only: bool) {
    save_settings(
        store,
        &MemorySettings {
            ask_first,
            this_project_only,
        },
    )
    .expect("saved");
}

fn suggested(store: &mut Kept, everywhere: bool, text: &str) -> Result<Proposed, Refusal> {
    propose(store, "p1", "Codex: fix the build", everywhere, text)
}

fn found(store: &Kept, project: &str, query: &str) -> Vec<String> {
    let Recalled { notes, .. } = recall(store, project, query).expect("searched");
    notes
}

fn code<T: core::fmt::Debug>(done: Result<T, Refusal>) -> String {
    match done {
        Err(Refusal::Rejected { code }) => code,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_suggestion_waits_and_reaches_no_agent_until_the_owner_saves_it() {
    let mut store = Kept::default();
    let kept = suggested(&mut store, false, "Run make check").expect("kept");
    assert!(kept.waiting && !kept.everywhere);
    let note = shown(&store, Some("p1")).notes.remove(0);
    assert_eq!(note.state, NoteState::Waiting);
    assert_eq!(note.project.as_deref(), Some("p1"));
    assert_eq!(note.from.as_deref(), Some("Codex: fix the build"));
    assert_eq!(told(&store, "p1"), None);
    assert!(found(&store, "p1", "").is_empty());
    approve(&mut store, &note.id, None).expect("saved");
    assert_eq!(told(&store, "p1").as_deref(), Some("- Run make check"));
    assert_eq!(found(&store, "p1", "MAKE run"), ["Run make check"]);
    assert_eq!(shown(&store, Some("p1")).notes[0].from, note.from);
}

#[test]
fn both_settings_decide_whether_it_waits_and_where_it_goes() {
    for (ask_first, this_project_only, everywhere) in [
        (true, true, true),
        (true, false, true),
        (false, true, true),
        (false, false, true),
        (false, false, false),
    ] {
        let mut store = Kept::default();
        settle(&mut store, ask_first, this_project_only);
        let kept = suggested(&mut store, everywhere, "one").expect("kept");
        let goes_everywhere = everywhere && !this_project_only;
        assert_eq!(
            (kept.waiting, kept.everywhere),
            (ask_first, goes_everywhere)
        );
        let note = shown(&store, None).notes.remove(0);
        assert_eq!(note.project.is_none(), goes_everywhere);
        assert_eq!(told(&store, "p1").is_some(), !ask_first);
        assert_eq!(told(&store, "p2").is_some(), !ask_first && goes_everywhere);
    }
}

#[test]
fn missing_or_unreadable_settings_are_the_careful_ones() {
    let mut store = Kept::default();
    let careful = MemorySettings {
        ask_first: true,
        this_project_only: true,
    };
    assert_eq!(settings(&store).expect("read"), careful);
    store
        .put("settings", b"{\"ask_first\":false".to_vec())
        .expect("put");
    assert_eq!(settings(&store).expect("read"), careful);
}

#[test]
fn recall_gives_the_approved_notes_of_the_project_and_of_every_project() {
    let mut store = Kept::default();
    add(&mut store, Some("p2".into()), "theirs tmux").expect("kept");
    add(&mut store, None, "everywhere tmux").expect("kept");
    add(&mut store, Some("p1".into()), "ours tmux").expect("kept");
    add(&mut store, Some("p1".into()), "ours other").expect("kept");
    suggested(&mut store, false, "waiting tmux").expect("kept");
    assert_eq!(
        found(&store, "p1", "tmux"),
        ["ours tmux", "everywhere tmux"]
    );
    assert_eq!(found(&store, "p2", ""), ["theirs tmux", "everywhere tmux"]);
    assert_eq!(
        code(recall(&store, "p1", "a\u{202e}b")),
        "memory_note_hidden"
    );
    assert_eq!(
        code(recall(&store, "p1", &"a".repeat(101))),
        "memory_search_long"
    );
}

#[test]
fn recall_is_bounded_and_says_how_many_it_left_out() {
    let mut store = Kept::default();
    for n in 0..30 {
        add(&mut store, Some("p1".into()), &format!("note {n}")).expect("kept");
    }
    let got = recall(&store, "p1", "").expect("searched");
    assert_eq!((got.notes.len(), got.left_out), (24, 6));
}

#[test]
fn a_suggestion_follows_the_rules_of_a_note() {
    let mut store = Kept::default();
    assert_eq!(code(suggested(&mut store, false, " ")), "memory_note_blank");
    assert_eq!(
        code(suggested(&mut store, false, &"a".repeat(2001))),
        "memory_note_too_long"
    );
    assert_eq!(
        code(suggested(&mut store, false, "a\u{200b}b")),
        "memory_note_hidden"
    );
    suggested(&mut store, false, "same").expect("kept");
    let again = suggested(&mut store, false, "same").expect("answered as kept");
    assert!(again.waiting);
    assert_eq!(shown(&store, None).notes.len(), 1);
}

#[test]
fn the_name_of_the_agent_is_plain_and_short() {
    let mut store = Kept::default();
    let named = format!("Codex:\u{202e} two\nlines {}", "x".repeat(200));
    propose(&mut store, "p1", &named, false, "one").expect("kept");
    let from = shown(&store, None).notes.remove(0).from.expect("named");
    assert!(from.starts_with("Codex: two lines x"), "{from}");
    assert_eq!(from.chars().count(), 80);
}

#[test]
fn agents_cannot_fill_the_list() {
    let mut store = Kept::default();
    for n in 0..64 {
        suggested(&mut store, false, &format!("n{n}")).expect("kept");
    }
    assert_eq!(
        code(suggested(&mut store, false, "one more")),
        "memory_waiting_full"
    );
    add(&mut store, Some("p1".into()), "the owner still has room").expect("kept");

    let mut store = Kept::default();
    settle(&mut store, false, true);
    for n in 0..150 {
        suggested(&mut store, false, &format!("n{n}")).expect("kept");
    }
    assert_eq!(
        code(suggested(&mut store, false, "one more")),
        "memory_full"
    );
    add(&mut store, Some("p1".into()), "the owner still has room").expect("kept");
}

#[test]
fn a_note_stored_before_agents_had_names_still_reads() {
    let mut store = Kept::default();
    let old = br#"{"project":null,"text":"kept before","waiting":false}"#;
    store
        .put("note.0000000000000001", old.to_vec())
        .expect("put");
    let read = page(&store, None, None, None).expect("read");
    assert_eq!(texts(&read.notes), ["kept before"]);
    assert_eq!(read.notes[0].from, None);
}
