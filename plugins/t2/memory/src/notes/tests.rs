use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::memory::{Note, NotePage, NoteState};
use sdk::launch::{Asked, Role};

use super::{Store, add, approve, keep, page, place, remove};
use crate::launch::given;

#[derive(Default)]
pub(crate) struct Kept(pub(crate) BTreeMap<String, Vec<u8>>);

impl Store for Kept {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Refusal> {
        Ok(self.0.get(key).cloned())
    }

    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal> {
        self.0.insert(key.into(), value);
        Ok(())
    }

    fn remove(&mut self, key: &str) -> Result<(), Refusal> {
        self.0.remove(key);
        Ok(())
    }

    fn keys(&self) -> Result<Vec<String>, Refusal> {
        Ok(self.0.keys().cloned().collect())
    }
}

pub(crate) fn told(store: &Kept, project: &str) -> Option<String> {
    section(store, project, "Notes from the owner")
}

/// The words of one titled section a launch of a project is given.
pub(crate) fn section(store: &Kept, project: &str, title: &str) -> Option<String> {
    let asked = Asked {
        project,
        harness: "claude",
        role: Role::Agent,
    };
    let bundle = given(store, &asked).expect("given");
    assert!(bundle.servers.is_empty() && bundle.sections.len() <= 2);
    let found = bundle.sections.into_iter().find(|one| one.title == title);
    found.map(|one| one.text)
}

pub(crate) fn shown(store: &Kept, project: Option<&str>) -> NotePage {
    page(store, project, None, None).expect("read")
}

fn id_of(store: &Kept, text: &str) -> String {
    let mut after = None;
    loop {
        let read = page(store, None, None, after.as_deref()).expect("read");
        if let Some(note) = read.notes.iter().find(|note| note.text == text) {
            return note.id.clone();
        }
        after = Some(read.next.expect("the note is stored"));
    }
}

fn code(done: Result<(), Refusal>) -> String {
    match done {
        Err(Refusal::Rejected { code }) => code,
        other => panic!("{other:?}"),
    }
}

/// Approves a note as an owner who was shown its stored words.
pub(crate) fn seen(store: &mut Kept, id: &str, typed: Option<&str>) -> Result<(), Refusal> {
    let every = page(store, None, None, None).expect("read").notes;
    let shown = every
        .iter()
        .find(|note| note.id == id)
        .map(|note| note.text.clone());
    approve(store, id, &shown.unwrap_or_else(|| "gone".into()), typed)
}

pub(crate) fn texts(notes: &[Note]) -> Vec<&str> {
    notes.iter().map(|note| note.text.as_str()).collect()
}

#[test]
fn a_waiting_note_is_in_no_launch_until_it_is_approved() {
    let mut store = Kept::default();
    assert_eq!(told(&store, "p1"), None);
    keep(
        &mut store,
        Some("p1".into()),
        "Use pnpm.",
        NoteState::Waiting,
        None,
    )
    .expect("kept");
    assert_eq!(told(&store, "p1"), None);
    assert_eq!(shown(&store, Some("p1")).notes[0].state, NoteState::Waiting);

    let id = id_of(&store, "Use pnpm.");
    seen(&mut store, &id, None).expect("approved");
    assert_eq!(told(&store, "p1").as_deref(), Some("- Use pnpm."));
}

#[test]
fn project_notes_come_first_and_the_words_are_the_owners() {
    let mut store = Kept::default();
    add(&mut store, None, "Reply briefly.").expect("added");
    add(
        &mut store,
        Some("p1".into()),
        "Tests:\r\nmake check\n\n## not a heading\n",
    )
    .expect("added");
    add(&mut store, Some("p2".into()), "Other project.").expect("added");
    assert_eq!(
        told(&store, "p1").as_deref(),
        Some("- Tests:\n  make check\n\n  ## not a heading\n- Reply briefly.")
    );
    assert_eq!(told(&store, "p3").as_deref(), Some("- Reply briefly."));
}

#[test]
fn a_launch_holds_24_notes_and_the_page_says_which_are_left_out() {
    let mut store = Kept::default();
    add(&mut store, None, "app").expect("added");
    for at in 0..24 {
        add(&mut store, Some("p1".into()), &format!("note {at}")).expect("added");
    }
    let text = told(&store, "p1").expect("told");
    assert_eq!(text.lines().count(), 24);
    assert!(text.starts_with("- note 23\n"));
    assert!(!text.contains("- app"));
    let read = shown(&store, Some("p1"));
    assert_eq!(read.left_out, 1);
    assert_eq!(shown(&store, None).left_out, 0);
}

#[test]
fn a_launch_holds_12_kb_and_a_smaller_note_still_fits() {
    let mut store = Kept::default();
    add(&mut store, None, "tiny").expect("added");
    let big = |at: usize, len: usize| format!("{at}{}", "x".repeat(len - 1));
    for at in 0..6 {
        add(&mut store, Some("p1".into()), &big(at, 2000)).expect("added");
    }
    add(&mut store, Some("p1".into()), &big(6, 268)).expect("added");
    let exact = told(&store, "p1").expect("told");
    assert_eq!(exact.len(), 12_288);
    assert_eq!(shown(&store, Some("p1")).left_out, 1);

    let last = id_of(&store, &big(6, 268));
    seen(&mut store, &last, Some(&big(6, 269))).expect("longer by one");
    assert!(told(&store, "p1").expect("told").len() < 12_288);
    let longer = id_of(&store, &big(6, 269));
    seen(&mut store, &longer, Some(&big(6, 261))).expect("shorter");
    let room = told(&store, "p1").expect("told");
    assert!(room.ends_with("\n- tiny"));
    assert!(room.len() <= 12_288);

    add(&mut store, Some("p1".into()), &big(7, 2000)).expect("added");
    let over = told(&store, "p1").expect("told");
    assert!(over.len() <= 12_288);
    let read = shown(&store, Some("p1"));
    assert!(read.left_out >= 1);
    let marked = read.notes.iter().filter(|note| note.left_out).count();
    assert_eq!(marked, usize::try_from(read.left_out).expect("small"));
}

#[test]
fn hidden_blank_and_long_notes_are_refused_and_a_stored_one_never_stops_a_launch() {
    let mut store = Kept::default();
    for hidden in [
        "a\u{202e}b",
        "a\u{200b}b",
        "a\u{e000}b",
        "a\u{1b}[31mb",
        "\u{fe0f}",
        "a\rb",
    ] {
        assert_eq!(code(add(&mut store, None, hidden)), "memory_note_hidden");
    }
    assert_eq!(code(add(&mut store, None, " \n ")), "memory_note_blank");
    let long = "x".repeat(2001);
    assert_eq!(code(add(&mut store, None, &long)), "memory_note_too_long");
    add(&mut store, None, &"x".repeat(2000)).expect("the most");
    add(&mut store, None, "a\tb").expect("a tab stays");

    store.0.insert(
        "note.0000000000000099".into(),
        "{\"project\":null,\"text\":\"a\u{202e}b\",\"waiting\":false}".into(),
    );
    assert!(!told(&store, "p1").expect("told").contains('\u{202e}'));
}

#[test]
fn a_note_is_changed_moved_and_deleted_without_a_second_copy() {
    let mut store = Kept::default();
    add(&mut store, Some("p1".into()), "Use pnpm.").expect("added");
    assert_eq!(
        code(add(&mut store, Some("p1".into()), "Use pnpm.")),
        "memory_duplicate"
    );
    let id = id_of(&store, "Use pnpm.");
    seen(&mut store, &id, Some("Use bun.")).expect("changed");
    place(&mut store, &id, None).expect("everywhere");
    assert_eq!(told(&store, "p2").as_deref(), Some("- Use bun."));
    place(&mut store, &id, Some("p2".into())).expect("one project");
    assert_eq!(told(&store, "p1"), None);
    remove(&mut store, &id).expect("deleted");
    assert_eq!(told(&store, "p2"), None);
    assert!(
        !store
            .0
            .values()
            .any(|value| String::from_utf8_lossy(value).contains("bun"))
    );
    assert_eq!(code(remove(&mut store, &id)), "memory_note_missing");
    assert_eq!(
        code(approve(&mut store, &id, "gone", None)),
        "memory_note_missing"
    );
    assert_eq!(code(place(&mut store, "next", None)), "memory_note_missing");

    add(&mut store, None, "again").expect("added");
    assert_ne!(id_of(&store, "again"), id, "an id is never given twice");
}

#[test]
fn one_place_holds_200_notes() {
    let mut store = Kept::default();
    for at in 0..200 {
        add(&mut store, None, &at.to_string()).expect("added");
    }
    assert_eq!(code(add(&mut store, None, "one more")), "memory_full");
    add(&mut store, Some("p1".into()), "one more").expect("another place");
    let id = id_of(&store, "one more");
    assert_eq!(code(place(&mut store, &id, None)), "memory_full");
    assert_eq!(
        code(add(&mut store, Some(String::new()), "x")),
        "memory_project_invalid"
    );
}

#[test]
fn the_page_reads_in_pages_waiting_first_and_searches() {
    let mut store = Kept::default();
    for at in 0..25 {
        add(&mut store, None, &format!("App {at}")).expect("added");
    }
    add(&mut store, Some("p1".into()), "Mine").expect("added");
    add(&mut store, Some("p2".into()), "Theirs").expect("added");
    keep(&mut store, None, "Waits", NoteState::Waiting, None).expect("kept");

    let first = shown(&store, Some("p1"));
    assert_eq!(texts(&first.notes)[..3], ["Waits", "Mine", "App 24"]);
    assert_eq!(first.notes.len(), 20);
    let rest = page(&store, Some("p1"), None, first.next.as_deref()).expect("read");
    assert_eq!(rest.notes.len(), 7);
    assert_eq!(rest.next, None);
    assert!(!texts(&rest.notes).contains(&"Theirs"));

    let found = page(&store, None, Some("  THEIR "), None).expect("read");
    assert_eq!(texts(&found.notes), vec!["Theirs"]);
    let long = "x".repeat(101);
    assert!(page(&store, None, Some(&long), None).is_err());
}

#[test]
fn a_note_that_changed_since_it_was_shown_is_not_approved() {
    let mut store = Kept::default();
    keep(&mut store, None, "as shown", NoteState::Waiting, None).expect("kept");
    let id = id_of(&store, "as shown");
    seen(&mut store, &id, Some("changed meanwhile")).expect("changed");
    keep(&mut store, None, "waits", NoteState::Waiting, None).expect("kept");
    let waiting = id_of(&store, "waits");
    for typed in [None, Some("mine")] {
        let stale = approve(&mut store, &waiting, "what was shown", typed);
        assert_eq!(code(stale), "memory_note_changed");
    }
    let note = shown(&store, None).notes.remove(0);
    assert_eq!(
        (note.text.as_str(), note.state),
        ("waits", NoteState::Waiting)
    );
}

#[test]
fn the_format_controls_of_egyptian_writing_are_hidden_characters() {
    let mut store = Kept::default();
    for hidden in ['\u{13430}', '\u{13439}', '\u{1343f}'] {
        let done = add(&mut store, Some("p1".into()), &format!("a{hidden}b"));
        assert_eq!(code(done), "memory_note_hidden", "{hidden:?}");
        assert!(sdk::hidden_text(&hidden.to_string()), "{hidden:?}");
    }
}
