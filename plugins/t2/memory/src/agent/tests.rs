use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::memory::{MemorySettings, NoteState, Proposed, Recalled};

use super::{propose, recall, save_settings, settings};
use crate::notes::tests::{Kept, section, seen, shown, texts, told};
use crate::notes::{Store, add, approve, keep_unchecked, page};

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
    notes.into_iter().map(|note| note.text).collect()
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
    assert!(!kept.everywhere);
    let note = shown(&store, Some("p1")).notes.remove(0);
    assert_eq!(note.id, kept.id);
    assert_eq!(note.state, NoteState::Waiting);
    assert_eq!(note.project.as_deref(), Some("p1"));
    assert_eq!(note.from.as_deref(), Some("Codex: fix the build"));
    assert_eq!(told(&store, "p1"), None);
    assert!(found(&store, "p1", "").is_empty());
    seen(&mut store, &note.id, None).expect("saved");
    assert_eq!(told(&store, "p1").as_deref(), Some("- Run make check"));
    assert_eq!(found(&store, "p1", "MAKE run"), ["Run make check"]);
    assert_eq!(shown(&store, Some("p1")).notes[0].from, note.from);
}

#[test]
fn a_suggestion_waits_whatever_is_set_and_the_setting_decides_its_place() {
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
        assert_eq!(kept.everywhere, goes_everywhere);
        let note = shown(&store, None).notes.remove(0);
        assert_eq!(note.state, NoteState::Waiting);
        assert_eq!(note.project.is_none(), goes_everywhere);
        assert_eq!(told(&store, "p1"), None);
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
fn recall_says_which_notes_the_owner_has_read() {
    let mut store = Kept::default();
    add(&mut store, Some("p1".into()), "the owner's").expect("kept");
    let saved = propose(&mut store, "p1", "Codex", false, "an agent's").expect("kept");
    keep_unchecked(&mut store, &saved.id, &saved.text).expect("saved unread");
    let read = |store: &Kept| {
        let found = recall(store, "p1", "").expect("searched").notes;
        let mut found: Vec<_> = found
            .into_iter()
            .map(|note| (note.text, note.read_by_owner))
            .collect();
        found.sort();
        found
    };
    let (theirs, own) = (String::from("an agent's"), String::from("the owner's"));
    assert_eq!(read(&store), [(theirs.clone(), false), (own.clone(), true)]);
    approve(&mut store, &saved.id, "an agent's", None).expect("read and saved");
    assert_eq!(read(&store), [(theirs, true), (own, true)]);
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
    let first = shown(&store, None).notes.remove(0);
    let again = suggested(&mut store, false, "same").expect("answered as kept");
    assert_eq!(again.id, first.id);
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

#[test]
fn the_owners_notes_fill_a_launch_first_and_unchecked_ones_stand_apart() {
    const UNCHECKED: &str = "Notes saved by agents, not checked by the owner";
    let mut store = Kept::default();
    add(&mut store, Some("p1".into()), "The owner's oldest note.").expect("added");
    let checked = suggested(&mut store, false, "Suggested, then read.").expect("kept");
    seen(&mut store, &checked.id, None).expect("approved");
    for at in 0..24 {
        let kept = suggested(&mut store, false, &format!("agent {at}")).expect("kept");
        keep_unchecked(&mut store, &kept.id, &kept.text).expect("saved");
    }
    let owners = told(&store, "p1").expect("the owner's notes");
    assert_eq!(
        owners,
        "- Suggested, then read.\n- The owner's oldest note."
    );
    let theirs = section(&store, "p1", UNCHECKED).expect("the agents' notes");
    assert_eq!(theirs.lines().count(), 22);
    assert!(theirs.starts_with("- agent 23\n"), "{theirs}");
    let mut drawn = shown(&store, Some("p1"));
    let next = drawn.next.take().expect("a second page");
    let rest = page(&store, Some("p1"), None, Some(&next)).expect("read");
    drawn.notes.extend(rest.notes);
    let left: Vec<_> = drawn
        .notes
        .into_iter()
        .filter(|note| note.left_out)
        .collect();
    assert_eq!(texts(&left), ["agent 1", "agent 0"]);

    let newest = suggested(&mut store, false, "One more.").expect("kept");
    keep_unchecked(&mut store, &newest.id, &newest.text).expect("saved");
    seen(&mut store, &newest.id, Some("One more, read.")).expect("edited");
    let owners = told(&store, "p1").expect("the owner's notes");
    assert!(owners.starts_with("- One more, read.\n"), "{owners}");
}

#[test]
fn one_project_cannot_fill_the_waiting_notes_for_every_project() {
    let mut store = Kept::default();
    settle(&mut store, true, false);
    for n in 0..16 {
        suggested(&mut store, true, &format!("p1 {n}")).expect("kept");
    }
    assert_eq!(
        code(suggested(&mut store, true, "p1 17")),
        "memory_waiting_full"
    );
    let other = propose(&mut store, "p2", "Codex", true, "Still heard.");
    assert!(other.expect("kept").everywhere);
    suggested(&mut store, false, "Its own project still has room.").expect("kept");
}
