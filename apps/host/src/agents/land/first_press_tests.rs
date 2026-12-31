//! A discard of a copy that nobody changed meanwhile, whatever git ignores in it, and what is left
//! in the copy's index once somebody did.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use sdk::Refusal;
use sdk::generated::agents::{Agent, Provide as _};

use super::super::only_copy_tests::once;
use super::super::putback_tests::{commit, finished, put};
use super::super::removal::tests::killed_at;
use super::super::settle_tests::leftovers;
use super::super::steps::{acting, later};
use super::tests::{NOT_KEPT, code, read, sparse, unkept};
use crate::agents::tests::{Case, PLUGIN, git, shown};

const MOVED: &str = "agents_changes_moved";

/// More than is kept of what git ignores.
const TOO_LARGE: u64 = 70 << 20;

/// What git ignores in a copy.
struct Shape {
    what: &'static str,
    /// The files, each with its text.
    files: &'static [(&'static str, &'static str)],
    /// The file that is too large to keep.
    large: Option<&'static str>,
    /// The folder its owner may not look into.
    shut: Option<&'static str>,
    /// The files that come back with a restore.
    back: &'static [&'static str],
    /// The file that git does not ignore.
    shown: Option<&'static str>,
}

impl Shape {
    /// The file a discard is refused for, none where it is in a folder that tools make again.
    fn lost(&self) -> Option<&'static str> {
        self.large.filter(|large| !large.starts_with(".venv/"))
    }
}

const SHAPES: [Shape; 9] = [
    Shape {
        what: "a Python environment",
        files: &[
            (".venv/.gitignore", "*\n"),
            (".venv/lib/pkg/build/a.py", "made\n"),
        ],
        large: None,
        shut: None,
        back: &[],
        shown: None,
    },
    Shape {
        what: "a Python environment with a large file",
        files: &[(".venv/.gitignore", "*\n")],
        large: Some(".venv/lib/a.so"),
        shut: None,
        back: &[],
        shown: None,
    },
    Shape {
        what: "a tool's folder",
        files: &[
            ("tool/.gitignore", "*\n"),
            ("tool/state", "kept\n"),
            ("tool/node_modules/a.js", "made\n"),
        ],
        large: None,
        shut: None,
        back: &["tool/.gitignore", "tool/state"],
        shown: None,
    },
    Shape {
        what: "a tool's folder with a large file",
        files: &[("tool/.gitignore", "*\n"), ("tool/state", "kept\n")],
        large: Some("tool/cache.bin"),
        shut: None,
        back: &["tool/.gitignore", "tool/state"],
        shown: None,
    },
    Shape {
        what: "an ignore file that names itself",
        files: &[
            (".gitignore", "node_modules\n.gitignore\n"),
            ("node_modules/a.js", "made\n"),
        ],
        large: None,
        shut: None,
        back: &[".gitignore"],
        shown: None,
    },
    Shape {
        what: "a folder that the rules above it take back",
        files: &[
            (".gitignore", "*\n!*/\n!.gitignore\n!*.py\n"),
            ("tool/.gitignore", "*\n"),
            ("tool/build/a.py", "made\n"),
        ],
        large: None,
        shut: None,
        back: &[".gitignore", "tool/.gitignore"],
        shown: Some(".gitignore"),
    },
    Shape {
        what: "a closed folder",
        files: &[("shut/one", "closed\n"), ("shut/dist/a.js", "made\n")],
        large: None,
        shut: Some("shut"),
        back: &["shut/one"],
        shown: None,
    },
    Shape {
        what: "a closed folder with a large file",
        files: &[("shut/one", "closed\n")],
        large: Some("shut/large.dat"),
        shut: Some("shut"),
        back: &["shut/one"],
        shown: None,
    },
    Shape {
        what: "a closed folder with a file git tracks",
        files: &[("tracked/dist/a.js", "made\n"), ("tracked/one", "closed\n")],
        large: None,
        shut: Some("tracked"),
        back: &["tracked/one", "tracked/first.txt"],
        shown: None,
    },
];

fn give(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("a mode");
}

/// A stopped agent with changes and a shape in its copy, with the copy and the bytes of its index.
fn shaped(shape: &Shape) -> (Case, Agent, PathBuf, Vec<u8>) {
    let case = Case::new();
    put(&case.project, "tracked/first.txt", "first\n");
    commit(&case);
    let (agent, copy) = finished(&case);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    put(&copy, "kept.txt", "the agent's\n");
    for (path, text) in shape.files {
        put(&copy, path, text);
    }
    if let Some(large) = shape.large {
        sparse(&copy.join(large), TOO_LARGE);
    }
    if let Some(shut) = shape.shut {
        give(&copy.join(shut), 0o000);
    }
    let index = index(&case, &agent);
    (case, agent, copy, index)
}

fn index(case: &Case, agent: &Agent) -> Vec<u8> {
    let admin = case.project.join(".git/worktrees").join(&agent.id);
    fs::read(admin.join("index")).expect("an index")
}

fn discard(case: &Case, agent: &Agent, tree: &str) -> Result<(), Refusal> {
    case.caps.discard(PLUGIN, agent.id.clone(), tree.to_owned())
}

/// The files of a tree or commit, a line each.
fn names(case: &Case, tree: &str) -> BTreeSet<String> {
    let listed = git(&case.project, &["ls-tree", "-r", "--name-only", tree]);
    listed.lines().map(str::to_owned).collect()
}

fn opened(shape: &Shape, copy: &Path) {
    if let Some(shut) = shape.shut.map(|shut| copy.join(shut)) {
        let mode = fs::metadata(&shut).expect("there").permissions().mode() & 0o777;
        assert_eq!(mode, 0o000, "{}", shape.what);
        give(&shut, 0o755);
    }
}

#[test]
fn an_untouched_copy_is_discarded_at_the_first_press_and_comes_back() {
    for shape in &SHAPES {
        let what = shape.what;
        let (case, agent, copy, before) = shaped(shape);
        let tree = shown(&case, &agent);
        assert_eq!(index(&case, &agent), before, "{what} after a look");
        let pressed = discard(&case, &agent, &tree);
        match shape.lost() {
            None => pressed.expect(what),
            Some(large) => {
                assert_eq!(code(pressed), NOT_KEPT, "{what}");
                assert_eq!(index(&case, &agent), before, "{what} after a refusal");
                let files = unkept(&case, &agent);
                assert!(
                    files.iter().all(|line| line.starts_with(large)),
                    "{files:?}"
                );
                let (id, tree) = (agent.id.clone(), tree.clone());
                let pressed = case.caps.discard_without(PLUGIN, id, tree, files);
                pressed.expect(what);
            }
        }
        assert!(!copy.exists(), "{what}");
        let restored = case.caps.restore(PLUGIN, agent.id.clone());
        restored.expect(what);
        assert_eq!(shown(&case, &agent), tree, "{what}");
        opened(shape, &copy);
        for path in shape.back {
            assert!(copy.join(path).exists(), "{what} {path}");
        }
        for (path, text) in shape.files {
            if shape.back.contains(path) {
                assert_eq!(read(&copy.join(path)), *text, "{what}");
            }
        }
        assert_eq!(leftovers(&case), Vec::<PathBuf>::new(), "{what}");
    }
}

#[test]
fn a_discard_that_ends_early_stages_nothing_and_an_accept_takes_no_ignored_file() {
    for (shape, stops) in SHAPES
        .iter()
        .flat_map(|shape| [(shape, true), (shape, false)])
    {
        let label = format!("{} stops {stops}", shape.what);
        let (mut case, agent, copy, before) = shaped(shape);
        let tree = shown(&case, &agent);
        if stops {
            killed_at("ignored files out", || discard(&case, &agent, &tree));
            case.caps = case.restarted();
        } else {
            let at = copy.clone();
            let (act, wrote) = once("ignored files out", move || put(&at, "late", "late\n"));
            let refused = code(acting(act, || discard(&case, &agent, &tree)));
            let wanted = if shape.lost().is_some() {
                NOT_KEPT
            } else {
                MOVED
            };
            assert_eq!(refused, wanted, "{label}");
            assert!(wrote.get(), "{label}");
            fs::remove_file(copy.join("late")).expect("removed");
        }
        assert_eq!(index(&case, &agent), before, "{label}");
        assert_eq!(leftovers(&case), Vec::<PathBuf>::new(), "{label}");
        assert_eq!(shown(&case, &agent), tree, "{label}");
        let id = agent.id.clone();
        let done = case
            .caps
            .accept(PLUGIN, id, tree.clone(), "agent: work".into());
        let commit = done.expect(&label).commit;
        assert_eq!(names(&case, &commit), names(&case, &tree), "{label}");
        for path in shape.files.iter().map(|(path, _)| *path).chain(shape.large) {
            let listed = names(&case, &commit).contains(path);
            assert_eq!(listed, shape.shown == Some(path), "{label} {path}");
        }
        opened(shape, &copy);
    }
}

/// What somebody does to a copy whose ignored files are out of it.
type Change = (&'static str, fn(&Path));

#[test]
fn a_copy_that_changed_while_its_ignored_files_were_moved_is_not_discarded() {
    let changes: [Change; 7] = [
        ("writes a file git tracks", |copy| {
            put(copy, "kept.txt", "late\n")
        }),
        ("takes away a file git tracks", |copy| {
            fs::remove_file(copy.join("tracked/first.txt")).expect("removed");
        }),
        ("takes away a new file", |copy| {
            fs::remove_file(copy.join("new.txt")).expect("removed");
        }),
        ("makes a file", |copy| {
            put(copy, "tracked/late.txt", "late\n")
        }),
        ("makes a file git ignores", |copy| {
            put(copy, "tool/late", "late\n")
        }),
        ("makes an ignored file again", |copy| {
            put(copy, "tool/state", "late\n")
        }),
        ("moves a file", |copy| {
            fs::rename(copy.join("new.txt"), copy.join("tracked/new.txt")).expect("moved");
        }),
    ];
    let tool = SHAPES.iter().find(|shape| shape.what == "a tool's folder");
    let tool = tool.expect("the shape");
    for (what, change) in changes {
        let (case, agent, copy, before) = shaped(tool);
        put(&copy, "new.txt", "new\n");
        let tree = shown(&case, &agent);
        let at = copy.clone();
        let (act, acted) = once("ignored files out", move || change(&at));
        let refused = acting(act, || discard(&case, &agent, &tree));
        assert_eq!(code(refused), MOVED, "{what}");
        assert!(acted.get() && copy.exists(), "{what}");
        assert_eq!(read(&copy.join("tool/.gitignore")), "*\n", "{what}");
        assert_eq!(index(&case, &agent), before, "{what}");
        let tree = shown(&case, &agent);
        discard(&case, &agent, &tree).expect(what);
    }
}

#[test]
fn what_a_tool_makes_again_meanwhile_does_not_stop_a_discard() {
    let tool = &SHAPES[2];
    let (case, agent, copy, _) = shaped(tool);
    let tree = shown(&case, &agent);
    let at = copy.clone();
    let act = once("ignored files out", move || {
        put(&at, "tool/node_modules/b.js", "made\n")
    })
    .0;
    acting(act, || discard(&case, &agent, &tree)).expect("discarded");
    assert!(!copy.exists());
}

#[test]
fn a_discard_that_ends_in_a_panic_has_the_ignored_files_back() {
    for shape in SHAPES.iter().filter(|shape| shape.large.is_none()) {
        let what = shape.what;
        for moment in ["ignored files out", "copy goes"] {
            let (mut case, agent, copy, before) = shaped(shape);
            let tree = shown(&case, &agent);
            let fails = move |point: &str| assert_ne!(point, moment);
            let ran = catch_unwind(AssertUnwindSafe(|| {
                acting(fails, || discard(&case, &agent, &tree))
            }));
            assert!(ran.is_err(), "{what}");
            if moment == "copy goes" {
                case.caps = case.restarted();
                let restored = case.caps.restore(PLUGIN, agent.id.clone());
                restored.expect(what);
                assert_eq!(shown(&case, &agent), tree, "{what}");
                opened(shape, &copy);
                assert!(shape.back.iter().all(|path| copy.join(path).exists()));
                continue;
            }
            assert_eq!(leftovers(&case), Vec::<PathBuf>::new(), "{what}");
            assert_eq!(index(&case, &agent), before, "{what}");
            opened(shape, &copy);
            for (path, text) in shape.files {
                assert_eq!(read(&copy.join(path)), *text, "{what}");
            }
        }
    }
}

#[test]
fn what_git_ignores_stays_ignored_when_there_is_no_time_to_put_all_files_back() {
    let (case, agent, copy, _) = shaped(&SHAPES[3]);
    put(&copy, "first/.gitignore", "*\n");
    put(&copy, "first/state", "kept\n");
    let tree = shown(&case, &agent);
    let within = case.caps.git_limits.back_within;
    let mut back = 0;
    let act = move |point: &str| {
        if point == "ignored file back" {
            back += 1;
            if back == 2 {
                later(within);
            }
        }
    };
    let pressed = acting(act, || discard(&case, &agent, &tree));
    assert_eq!(code(pressed), NOT_KEPT);
    assert!(
        !copy.join("first/state").exists(),
        "there was no time for it"
    );
    assert_eq!(shown(&case, &agent), tree);
}

#[test]
fn a_refused_update_leaves_the_index_as_it_was() {
    let (case, agent, copy, before) = shaped(&SHAPES[2]);
    let tree = shown(&case, &agent);
    put(&case.project, "kept.txt", "the owner's\n");
    commit(&case);
    let refused = case.caps.update(PLUGIN, agent.id.clone());
    assert_eq!(code(refused), "agents_update_conflict");
    assert_eq!(index(&case, &agent), before);
    assert_eq!(read(&copy.join("kept.txt")), "the agent's\n");
    assert_eq!(shown(&case, &agent), tree);
}
