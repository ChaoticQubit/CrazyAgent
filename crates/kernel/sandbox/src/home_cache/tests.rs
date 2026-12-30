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

    fn out(&self, label: Label, home: &Path) {
        assert_eq!(
            move_out(&self.runtime(), PROJECT, "a1", label, home),
            Ok(())
        );
    }

    fn back(
        &self,
        run: Label,
        choice: HomeCaches,
        name: &str,
    ) -> (Result<Option<Label>, &'static str>, PathBuf) {
        let home = self.home(name);
        let got = move_in(&self.runtime(), PROJECT, "a1", run, choice, &home);
        (got, home)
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

const SANDBOXED: Label = Label {
    level: AgentAccess::Sandboxed,
    writes: false,
};
const FULL: Label = Label {
    level: AgentAccess::Full,
    writes: true,
};

/// Caches a Sandboxed run filled, carried through a Full run under Keep, are still cleared for
/// a Full run under Clear when raised.
#[test]
fn a_narrow_runs_caches_stay_narrow_through_a_wider_run_under_keep() {
    let root = Root::new();
    root.out(SANDBOXED, &root.filled("first"));
    let (got, home) = root.back(FULL, HomeCaches::Keep, "second");
    assert_eq!(got, Ok(Some(SANDBOXED)));
    assert_eq!(held(&home), (true, true));
    root.out(SANDBOXED.lower(FULL), &home);
    let (got, home) = root.back(FULL, HomeCaches::ClearWhenRaised, "third");
    assert_eq!(got, Ok(None));
    assert_eq!(held(&home), (false, false));
    assert!(root.shelves().is_empty());
}

#[test]
fn a_run_is_raised_by_a_wider_level_or_by_writing_the_checkout() {
    let label = |level, writes| Label::of(level, writes);
    let order = [
        label(AgentAccess::Sandboxed, false),
        label(AgentAccess::OwnBranch, false),
        label(AgentAccess::Full, false),
    ];
    for (filled, held) in order.iter().enumerate() {
        for (run, next) in order.iter().enumerate() {
            assert_eq!(held.raised(*next), run > filled, "{held:?} {next:?}");
            assert_eq!(held.lower(*next), order[filled.min(run)]);
        }
    }
    let writing = label(AgentAccess::Sandboxed, true);
    assert!(order[0].raised(writing));
    assert!(!writing.raised(order[0]));
    assert_eq!(writing.lower(order[0]), order[0]);
    assert_eq!(writing.lower(FULL), writing);
}

#[test]
fn each_choice_gives_a_start_the_caches_it_says() {
    let writing = Label::of(AgentAccess::Sandboxed, true);
    let cases = [
        (HomeCaches::Keep, SANDBOXED, FULL, true),
        (HomeCaches::ClearWhenRaised, SANDBOXED, SANDBOXED, true),
        (HomeCaches::ClearWhenRaised, FULL, SANDBOXED, true),
        (HomeCaches::ClearWhenRaised, SANDBOXED, FULL, false),
        (HomeCaches::ClearWhenRaised, SANDBOXED, writing, false),
        (HomeCaches::ClearEveryLaunch, SANDBOXED, SANDBOXED, false),
    ];
    for (choice, filled, run, kept) in cases {
        let root = Root::new();
        root.out(filled, &root.filled("first"));
        let (got, home) = root.back(run, choice, "second");
        assert_eq!(got, Ok(kept.then_some(filled)), "{choice:?} {run:?}");
        assert_eq!(held(&home), (kept, kept), "{choice:?} {run:?}");
        assert!(root.shelves().is_empty(), "{choice:?} {run:?}");
    }
}

#[test]
fn only_the_two_caches_move_and_another_agent_gets_none() {
    let root = Root::new();
    let first = root.filled("first");
    root.out(SANDBOXED, &first);
    assert!(first.join(".npm/_npx/program").is_file());
    assert!(!first.join(".cache").exists() && !first.join(".npm/_cacache").exists());
    let other = root.home("other");
    let runtime = root.runtime();
    let keep = HomeCaches::Keep;
    assert_eq!(
        move_in(&runtime, PROJECT, "a2", SANDBOXED, keep, &other),
        Ok(None)
    );
    assert_eq!(held(&other), (false, false));
    let (_, home) = root.back(SANDBOXED, keep, "second");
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
        root.out(SANDBOXED, &home);
        assert!(root.shelves().is_empty(), "{planted}");
        assert_eq!(held(&outside), (true, true), "{planted}");
    }
}

#[test]
fn a_link_in_the_new_homes_npm_folder_gets_no_cache_and_keeps_none() {
    let root = Root::new();
    root.out(SANDBOXED, &root.filled("first"));
    let outside = root.home("outside");
    let home = root.home("second");
    symlink(&outside, home.join(".npm")).unwrap();
    let got = move_in(
        &root.runtime(),
        PROJECT,
        "a1",
        SANDBOXED,
        HomeCaches::Keep,
        &home,
    );
    assert_eq!(got, Err(UNMOVED));
    assert!(!home.join(".cache").exists() && !outside.join("_cacache").exists());
    assert!(root.shelves().is_empty());
}

#[test]
fn a_shut_cache_folder_is_carried() {
    let root = Root::new();
    let first = root.filled("first");
    fs::set_permissions(first.join(".cache"), fs::Permissions::from_mode(0o500)).unwrap();
    root.out(SANDBOXED, &first);
    let (got, home) = root.back(SANDBOXED, HomeCaches::Keep, "second");
    assert_eq!(got, Ok(Some(SANDBOXED)));
    assert_eq!(held(&home), (true, true));
}

/// A host that dies after any rename leaves the shelf under the right label, or nothing.
#[test]
fn a_cut_after_each_rename_ends_in_a_right_label_or_empty_caches() {
    let writing = Label::of(AgentAccess::Sandboxed, true);
    for rename in [1, 2] {
        let root = Root::new();
        let first = root.filled("first");
        cut_at(rename, || {
            move_out(&root.runtime(), PROJECT, "a1", SANDBOXED, &first)
        });
        assert_eq!(root.shelves(), [SANDBOXED.shelf("a1")], "out {rename}");
        let (got, home) = root.back(writing, HomeCaches::ClearWhenRaised, "second");
        assert_eq!((got, held(&home)), (Ok(None), (false, false)), "{rename}");

        let root = Root::new();
        root.out(SANDBOXED, &root.filled("first"));
        let second = root.home("second");
        cut_at(rename, || {
            let keep = HomeCaches::Keep;
            move_in(&root.runtime(), PROJECT, "a1", FULL, keep, &second)
        });
        assert_eq!(root.shelves(), [SANDBOXED.shelf("a1")], "in {rename}");
        let (got, home) = root.back(FULL, HomeCaches::ClearWhenRaised, "third");
        assert_eq!((got, held(&home)), (Ok(None), (false, false)), "{rename}");
    }
}

#[test]
fn two_shelves_or_an_unreadable_name_give_no_caches() {
    for planted in [FULL.shelf("a1"), format!("{}wide", prefix("a1"))] {
        let root = Root::new();
        root.out(SANDBOXED, &root.filled("first"));
        let folder = project_folder(&root.runtime(), PROJECT);
        fs::create_dir(folder.join(&planted)).unwrap();
        let (got, home) = root.back(SANDBOXED, HomeCaches::Keep, "second");
        assert_eq!(got, Err("home_cache_unclear"), "{planted}");
        assert_eq!(held(&home), (false, false));
        assert!(root.shelves().is_empty());
    }
}

#[test]
fn a_shelf_goes_with_its_agent_and_a_stray_one_at_the_next_start() {
    let root = Root::new();
    let runtime = root.runtime();
    for (agent, name) in [("a1", "one"), ("a2", "two"), ("a3", "three")] {
        let home = root.filled(name);
        assert_eq!(move_out(&runtime, PROJECT, agent, SANDBOXED, &home), Ok(()));
    }
    assert_eq!(set_aside_agents(&runtime, PROJECT, &["a1"]), Ok(()));
    let mut left = [SANDBOXED.shelf("a2"), SANDBOXED.shelf("a3")];
    left.sort();
    assert_eq!(root.shelves(), left);
    assert_eq!(set_aside_strays(&runtime, &["a3"]), Ok(()));
    assert_eq!(root.shelves(), [SANDBOXED.shelf("a3")]);
}
