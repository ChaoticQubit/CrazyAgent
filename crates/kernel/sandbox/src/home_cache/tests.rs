use super::*;
use crate::tool_cache::{project_folder, set_aside_agents};
use std::cell::Cell;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::PathBuf;

const PROJECT: &str = "/a/project";

thread_local! {
    static CUT: Cell<usize> = const { Cell::new(0) };
}

/// Stops the thread at the chosen rename, as a host that dies there, with no cleanup run.
pub(super) fn cut_point() {
    CUT.with(|left| match left.get() {
        0 => {}
        1 => {
            left.set(0);
            panic!("cut");
        }
        more => left.set(more - 1),
    });
}

fn cut_at<T>(rename: usize, act: impl FnOnce() -> T) {
    CUT.with(|left| left.set(rename));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(act));
    assert!(ran.is_err(), "nothing was cut at rename {rename}");
}

struct Root {
    temp: tempfile::TempDir,
}

impl Root {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("run")).unwrap();
        Self { temp }
    }

    fn runtime(&self) -> PathBuf {
        self.temp.path().join("run")
    }

    /// A new home, as each run gets.
    fn home(&self, name: &str) -> PathBuf {
        let home = self.temp.path().join(name);
        fs::create_dir(&home).unwrap();
        home
    }

    fn filled(&self, name: &str) -> PathBuf {
        let home = self.home(name);
        write(&home.join(".cache/uv/wheel"), "wheel");
        write(&home.join(".npm/_cacache/index"), "index");
        write(&home.join(".npm/_npx/program"), "program");
        home
    }

    fn out(&self, home: &Path) {
        assert_eq!(
            move_out(&self.runtime(), PROJECT, "a1", NARROW, home),
            Ok(())
        );
    }

    fn back(&self, allowed: bool, name: &str) -> (Got, PathBuf) {
        let home = self.home(name);
        let got = move_in(&self.runtime(), PROJECT, "a1", &home, |note| {
            assert_eq!(note, NARROW);
            allowed
        });
        (got, home)
    }

    fn shelf(&self) -> PathBuf {
        project_folder(&self.runtime(), PROJECT).join(shelf("a1"))
    }

    fn shelves(&self) -> Vec<String> {
        let folder = project_folder(&self.runtime(), PROJECT);
        let Ok(listed) = fs::read_dir(folder) else {
            return Vec::new();
        };
        let mut found: Vec<String> = listed
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.starts_with(SHELF))
            .collect();
        found.sort();
        found
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn held(home: &Path) -> (bool, bool) {
    (
        home.join(".cache/uv/wheel").is_file(),
        home.join(".npm/_cacache/index").is_file(),
    )
}

const NARROW: &str = "what the narrowest runs had";

type Spoil = (&'static str, fn(&Path));
type Got = Result<Option<String>, &'static str>;

fn narrow() -> Got {
    Ok(Some(NARROW.to_owned()))
}

fn shelf(agent: &str) -> String {
    format!("{}{KEPT}", prefix(agent))
}

#[test]
fn a_run_gets_the_caches_and_their_note_only_when_the_caller_allows_it() {
    for allowed in [true, false] {
        let root = Root::new();
        root.out(&root.filled("first"));
        let (got, home) = root.back(allowed, "second");
        assert_eq!(got, if allowed { narrow() } else { Ok(None) });
        assert_eq!(held(&home), (allowed, allowed));
        assert!(!home.join(NOTE).exists());
        assert!(root.shelves().is_empty());
    }
}

#[test]
fn only_the_two_caches_move_and_another_agent_gets_none() {
    let root = Root::new();
    let first = root.filled("first");
    root.out(&first);
    assert!(first.join(".npm/_npx/program").is_file());
    assert!(!first.join(".cache").exists() && !first.join(".npm/_cacache").exists());
    let other = root.home("other");
    let runtime = root.runtime();
    assert_eq!(move_in(&runtime, PROJECT, "a2", &other, |_| true), Ok(None));
    assert_eq!(held(&other), (false, false));
    let (_, home) = root.back(true, "second");
    assert!(!home.join(".npm/_npx").exists());
}

#[test]
fn a_linked_cache_or_parent_moves_nothing() {
    for planted in [".cache", ".npm", ".npm/_cacache"] {
        let root = Root::new();
        let outside = root.filled("outside");
        let home = root.home("first");
        if planted == ".npm/_cacache" {
            fs::create_dir(home.join(".npm")).unwrap();
        }
        symlink(outside.join(planted), home.join(planted)).unwrap();
        root.out(&home);
        assert!(root.shelves().is_empty(), "{planted}");
        assert_eq!(held(&outside), (true, true), "{planted}");
    }
}

#[test]
fn a_link_in_the_new_homes_npm_folder_gets_no_cache_and_keeps_none() {
    let root = Root::new();
    root.out(&root.filled("first"));
    let outside = root.home("outside");
    let home = root.home("second");
    symlink(&outside, home.join(".npm")).unwrap();
    let got = move_in(&root.runtime(), PROJECT, "a1", &home, |_| true);
    assert_eq!(got, Err(UNMOVED));
    assert!(!home.join(".cache").exists() && !outside.join("_cacache").exists());
    assert!(root.shelves().is_empty());
}

#[test]
fn a_shut_cache_folder_is_carried() {
    let root = Root::new();
    let first = root.filled("first");
    fs::set_permissions(first.join(".cache"), fs::Permissions::from_mode(0o500)).unwrap();
    root.out(&first);
    let (got, home) = root.back(true, "second");
    assert_eq!(got, narrow());
    assert_eq!(held(&home), (true, true));
}

/// A host that dies after any rename leaves the shelf with its note, or nothing.
#[test]
fn a_cut_after_each_rename_ends_in_a_right_note_or_empty_caches() {
    for rename in [1, 2] {
        let root = Root::new();
        let first = root.filled("first");
        cut_at(rename, || {
            move_out(&root.runtime(), PROJECT, "a1", NARROW, &first)
        });
        let (got, home) = root.back(false, "second");
        assert_eq!((got, held(&home)), (Ok(None), (false, false)), "{rename}");

        let root = Root::new();
        root.out(&root.filled("first"));
        let second = root.home("second");
        cut_at(rename, || {
            move_in(&root.runtime(), PROJECT, "a1", &second, |_| true)
        });
        let (got, home) = root.back(false, "third");
        assert_eq!((got, held(&home)), (Ok(None), (false, false)), "{rename}");
    }
}

fn unclear(root: &Root, what: &str) {
    let (got, home) = root.back(true, "second");
    assert_eq!(got, Err(UNCLEAR), "{what}");
    assert_eq!(held(&home), (false, false), "{what}");
    assert!(root.shelves().is_empty(), "{what}");
}

#[test]
fn two_shelves_or_a_note_that_cannot_be_read_give_no_caches() {
    let root = Root::new();
    root.out(&root.filled("first"));
    fs::create_dir(root.shelf().with_file_name(format!("{}wide", prefix("a1")))).unwrap();
    unclear(&root, "two shelves");

    let spoils: [Spoil; 4] = [
        ("no note", |note| fs::remove_file(note).unwrap()),
        ("a link", |note| {
            fs::remove_file(note).unwrap();
            fs::write(note.with_file_name("other"), NARROW).unwrap();
            symlink("other", note).unwrap();
        }),
        ("not text", |note| fs::write(note, [0xff, 0xfe]).unwrap()),
        ("too long", |note| {
            fs::write(note, "x".repeat(NOTE_BYTES_MAX + 1)).unwrap();
        }),
    ];
    for (what, spoil) in spoils {
        let root = Root::new();
        root.out(&root.filled("first"));
        spoil(&root.shelf().join(NOTE));
        unclear(&root, what);
    }
}

#[test]
fn a_note_too_long_to_read_back_is_not_written() {
    let root = Root::new();
    let note = "x".repeat(NOTE_BYTES_MAX + 1);
    let first = root.filled("first");
    let moved = move_out(&root.runtime(), PROJECT, "a1", &note, &first);
    assert_eq!(moved, Err("home_cache_note_too_long"));
    assert!(root.shelves().is_empty());
}

/// A project folder that cannot be opened keeps its shelves, says so, and stops no other.
#[test]
fn a_stray_that_cannot_be_reached_is_reported() {
    let root = Root::new();
    let runtime = root.runtime();
    for (project, name) in [(PROJECT, "one"), ("/b/project", "two")] {
        let home = root.filled(name);
        assert_eq!(move_out(&runtime, project, "a1", NARROW, &home), Ok(()));
    }
    let shut = project_folder(&runtime, "/b/project");
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        set_aside_strays(&runtime, &[]),
        Err("tool_cache_folder_refused")
    );
    assert!(root.shelves().is_empty());
    assert!(shut.join(shelf("a1")).is_dir());
}

#[test]
fn a_shelf_goes_with_its_agent_and_a_stray_one_at_the_next_start() {
    let root = Root::new();
    let runtime = root.runtime();
    for (agent, name) in [("a1", "one"), ("a2", "two"), ("a3", "three")] {
        let home = root.filled(name);
        assert_eq!(move_out(&runtime, PROJECT, agent, NARROW, &home), Ok(()));
    }
    assert_eq!(set_aside_agents(&runtime, PROJECT, &["a1"]), Ok(()));
    let mut left = [shelf("a2"), shelf("a3")];
    left.sort();
    assert_eq!(root.shelves(), left);
    assert_eq!(set_aside_strays(&runtime, &["a3"]), Ok(()));
    assert_eq!(root.shelves(), [shelf("a3")]);
}
