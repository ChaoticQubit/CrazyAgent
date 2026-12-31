use super::*;
use crate::tool_cache::{project_folder, set_aside_agents};
use std::cell::Cell;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::PathBuf;

const PROJECT: &str = "/a/project";
const AGENT: (&str, u64) = ("a1", 7);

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
            move_out(&self.runtime(), PROJECT, AGENT, NARROW, home),
            Ok(())
        );
    }

    fn back(&self, allowed: bool, name: &str) -> (Got, PathBuf) {
        let home = self.home(name);
        let got = move_in(&self.runtime(), PROJECT, AGENT, &home, |note| {
            assert_eq!(note, NARROW);
            if allowed {
                Verdict::Take
            } else {
                Verdict::Clear
            }
        });
        (got, home)
    }

    fn shelf(&self) -> PathBuf {
        project_folder(&self.runtime(), PROJECT).join(shelf("a1", 7))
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

fn take(_: &str) -> Verdict {
    Verdict::Take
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
    let got = move_in(&runtime, PROJECT, ("a2", 7), &other, take);
    assert_eq!(got, Ok(None));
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
    let got = move_in(&root.runtime(), PROJECT, AGENT, &home, take);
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
            move_out(&root.runtime(), PROJECT, AGENT, NARROW, &first)
        });
        let (got, home) = root.back(false, "second");
        assert_eq!((got, held(&home)), (Ok(None), (false, false)), "{rename}");

        let root = Root::new();
        root.out(&root.filled("first"));
        let second = root.home("second");
        cut_at(rename, || {
            move_in(&root.runtime(), PROJECT, AGENT, &second, take)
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

/// One shelf of an agent whose note cannot be read empties them all.
#[test]
fn a_note_that_cannot_be_read_gives_no_caches() {
    let root = Root::new();
    root.out(&root.filled("first"));
    fs::create_dir(root.shelf().with_file_name(shelf("a1", 8))).unwrap();
    unclear(&root, "another account's without a note");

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
    let moved = move_out(&root.runtime(), PROJECT, AGENT, &note, &first);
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
        assert_eq!(move_out(&runtime, project, AGENT, NARROW, &home), Ok(()));
    }
    let shut = project_folder(&runtime, "/b/project");
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        set_aside_strays(&runtime, &[]),
        Err("tool_cache_folder_refused")
    );
    assert!(root.shelves().is_empty());
    assert!(shut.join(shelf("a1", 7)).is_dir());
}

#[test]
fn a_shelf_goes_with_its_agent_and_a_stray_one_at_the_next_start() {
    let root = Root::new();
    let runtime = root.runtime();
    for agent in ["a1", "a2", "a3"] {
        for account in [7, 8] {
            let home = root.filled(&format!("{agent}-{account}"));
            let moved = move_out(&runtime, PROJECT, (agent, account), NARROW, &home);
            assert_eq!(moved, Ok(()));
        }
    }
    let both = |agent| [shelf(agent, 7), shelf(agent, 8)];
    assert_eq!(set_aside_agents(&runtime, PROJECT, &["a1"]), Ok(()));
    let mut left = [both("a2"), both("a3")].concat();
    left.sort();
    assert_eq!(root.shelves(), left);
    assert_eq!(set_aside_strays(&runtime, &["a3"]), Ok(()));
    assert_eq!(root.shelves(), both("a3"));
}

/// A run gets its own account's shelf before another's, one left waits, and a run's end replaces
/// only the shelf of its account.
#[test]
fn each_account_has_a_shelf_and_a_run_takes_its_own_first() {
    let root = Root::new();
    let runtime = root.runtime();
    let out = |account: u64, name: &str| {
        let home = root.filled(name);
        let note = account.to_string();
        let moved = move_out(&runtime, PROJECT, ("a1", account), &note, &home);
        assert_eq!(moved, Ok(()));
    };
    let into = |account, name: &str, judge: fn(&str) -> Verdict| {
        let home = root.home(name);
        let got = move_in(&runtime, PROJECT, ("a1", account), &home, judge);
        let note = got.expect("clear");
        assert_eq!(held(&home), (note.is_some(), note.is_some()), "{name}");
        note
    };
    for (account, name) in [(7, "one"), (8, "two"), (8, "two again")] {
        out(account, name);
    }
    assert_eq!(root.shelves(), [shelf("a1", 7), shelf("a1", 8)]);
    assert_eq!(into(8, "own", take).as_deref(), Some("8"));
    assert_eq!(root.shelves(), [shelf("a1", 7)]);
    assert_eq!(into(8, "left", |_| Verdict::Leave), None);
    assert_eq!(root.shelves(), [shelf("a1", 7)]);
    assert_eq!(into(8, "another's", take).as_deref(), Some("7"));
    out(7, "three");
    out(8, "four");
    assert_eq!(into(9, "cleared", |_| Verdict::Clear), None);
    assert!(root.shelves().is_empty());
}
