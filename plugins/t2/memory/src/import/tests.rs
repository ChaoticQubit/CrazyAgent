use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::memory::{Imported, NoteState};

use super::{Folder, import, preview};
use crate::notes::tests::{Kept, shown, texts};
use crate::notes::{add, page};

#[derive(Default)]
struct Picked(BTreeMap<String, Vec<u8>>);

impl Picked {
    fn holding(files: &[(&str, &[u8])]) -> Self {
        let files = files
            .iter()
            .map(|(path, data)| ((*path).into(), data.to_vec()));
        Self(files.collect())
    }
}

impl Folder for Picked {
    fn files(&self) -> Result<Vec<(String, u64)>, Refusal> {
        let sized = |(path, data): (&String, &Vec<u8>)| (path.clone(), data.len() as u64);
        Ok(self.0.iter().map(sized).collect())
    }

    fn bytes(&self, path: &str) -> Result<Vec<u8>, Refusal> {
        Ok(self.0[path].clone())
    }
}

fn names(found: &Imported) -> Vec<&str> {
    found.notes.iter().map(|one| one.name.as_str()).collect()
}

fn left(found: &Imported) -> Vec<(&str, &str)> {
    found
        .left_out
        .iter()
        .map(|one| (one.name.as_str(), one.why.as_str()))
        .collect()
}

#[test]
fn a_file_over_the_limit_is_named_and_never_cut() {
    let long = "a".repeat(2001);
    let exact = format!("\u{feff}{}\r\n\n", "b".repeat(2000));
    let huge = "c".repeat(100_000);
    let folder = Picked::holding(&[
        ("long.md", long.as_bytes()),
        ("exact.md", exact.as_bytes()),
        ("huge.MD", huge.as_bytes()),
    ]);
    let mut store = Kept::default();
    let done = import(&mut store, "p1", &folder).expect("imported");
    assert_eq!(names(&done), ["exact.md"]);
    assert_eq!(
        left(&done),
        [("huge.MD", "too_long"), ("long.md", "too_long")]
    );
    assert_eq!(texts(&shown(&store, Some("p1")).notes), ["b".repeat(2000)]);
}

#[test]
fn only_readable_visible_markdown_becomes_a_note() {
    let folder = Picked::holding(&[
        (".secret.md", b"hidden file"),
        (".git/notes.md", b"hidden folder"),
        ("deep/.cache/x.md", b"hidden folder below"),
        ("picture.png", b"not markdown"),
        ("keys.txt", b"not markdown either"),
        ("binary.md", &[0xff, 0xfe, 0x00]),
        ("blank.markdown", b" \n\n"),
        ("sneaky.md", "a\u{202e}b".as_bytes()),
        ("deep/fine.md", b"Keep it short.\n"),
    ]);
    let mut store = Kept::default();
    let done = import(&mut store, "p1", &folder).expect("imported");
    assert_eq!(names(&done), ["deep/fine.md"]);
    assert_eq!(
        left(&done),
        [
            ("binary.md", "not_text"),
            ("blank.markdown", "blank"),
            ("sneaky.md", "hidden")
        ]
    );
    let note = shown(&store, None).notes.remove(0);
    assert_eq!(note.state, NoteState::Approved);
    assert_eq!((note.project.as_deref(), note.from), (Some("p1"), None));
}

#[test]
fn the_same_note_is_added_once_and_the_preview_says_what_will_be_saved() {
    let mut store = Kept::default();
    add(&mut store, Some("p1".into()), "had it").expect("kept");
    add(&mut store, Some("p2".into()), "new here").expect("kept");
    let folder = Picked::holding(&[
        ("a.md", b"new here"),
        ("b.md", b"new here\n"),
        ("c.md", b"had it"),
    ]);
    let before = store.0.clone();
    let seen = preview(&store, "p1", &folder).expect("previewed");
    assert_eq!(store.0, before);
    assert_eq!(names(&seen), ["a.md"]);
    assert_eq!(left(&seen), [("b.md", "duplicate"), ("c.md", "duplicate")]);
    assert_eq!(import(&mut store, "p1", &folder).expect("imported"), seen);
    let again = import(&mut store, "p1", &folder).expect("imported");
    assert!(again.notes.is_empty());
    assert_eq!(shown(&store, Some("p1")).notes.len(), 2);
}

#[test]
fn a_full_project_takes_what_fits_and_names_the_rest() {
    let mut store = Kept::default();
    for n in 0..199 {
        add(&mut store, Some("p1".into()), &format!("n{n}")).expect("kept");
    }
    let folder = Picked::holding(&[("a.md", b"one"), ("b.md", b"two")]);
    let done = import(&mut store, "p1", &folder).expect("imported");
    assert_eq!(names(&done), ["a.md"]);
    assert_eq!(left(&done), [("b.md", "full")]);
    let newest = page(&store, Some("p1"), Some("one"), None).expect("read");
    assert_eq!(texts(&newest.notes), ["one"]);
}
