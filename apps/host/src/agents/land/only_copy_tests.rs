use std::cell::Cell;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use sdk::generated::agents::{Agent, CleanupMode, CleanupSettings, Provide};

use super::putback_tests::{accept, branch_held, commit, file, finished, kept, on_disk, put};
use super::settle_tests::activity;
use super::steps::acting;
use crate::agents::tests::{Case, PLUGIN, git};

/// Runs `act` the first time the landing passes `moment`, and says whether it did.
pub(super) fn once(
    moment: &'static str,
    act: impl Fn() + 'static,
) -> (impl FnMut(&str), Rc<Cell<bool>>) {
    let done = Rc::new(Cell::new(false));
    let seen = Rc::clone(&done);
    let run = move |point: &str| {
        if point == moment && !seen.replace(true) {
            act();
        }
    };
    (run, done)
}

/// The change's own folders under the project's git folder.
fn own_folders(project: &Path) -> Vec<PathBuf> {
    let held = fs::read_dir(project.join(".git")).expect("git's folder");
    let held = held.map(|entry| entry.expect("an entry").path());
    held.filter(|path| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        name.starts_with("crazyagent-kept-")
    })
    .collect()
}

/// The folders the project's activity names in rows of a kind.
fn told(case: &Case, kind: &str) -> Vec<PathBuf> {
    let rows = activity(case);
    let rows = rows.iter().filter(|(held, _)| held == kind);
    rows.flat_map(|(_, text)| text.split(' '))
        .filter(|word| word.starts_with(".git/"))
        .map(|word| case.project.join(word))
        .collect()
}

#[test]
fn a_newer_file_that_cannot_be_kept_is_left_where_it_is_and_named() {
    let mut case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "a.txt", "the agent's\n");
    put(&copy, "kept.txt", "the agent's\n");
    let project = case.project.clone();
    let (write, wrote) = once("switched", move || {
        for name in ["a.txt", "kept.txt"] {
            put(&project, name, &format!("my only {name}\n"));
        }
        for folder in own_folders(&project) {
            fs::create_dir_all(folder.join("out")).expect("made");
            fs::write(folder.join("kept"), "in the way").expect("blocked");
        }
    });
    let refused = branch_held(&case, || acting(write, || accept(&case, &agent)));
    assert!(wrote.get());
    assert_eq!(refused, Err("agents_project_left_changed".into()));
    let places = told(&case, "files_left");
    let mut held: Vec<PathBuf> = places.clone();
    held.push(case.project.clone());
    for name in ["a.txt", "kept.txt"] {
        let only = file(&format!("my only {name}\n"));
        let found = held
            .iter()
            .any(|folder| folder.is_dir() && on_disk(folder).get(Path::new(name)) == Some(&only));
        assert!(found, "{name} is in none of {held:?}");
    }
    for folder in own_folders(&case.project) {
        fs::remove_file(folder.join("kept")).expect("out of the way");
    }
    case.caps = case.restarted();
    let mut all = on_disk(&case.project);
    all.extend(
        kept(&case.project)
            .into_iter()
            .map(|(path, thing)| (Path::new("k").join(path), thing)),
    );
    for name in ["a.txt", "kept.txt"] {
        let only = file(&format!("my only {name}\n"));
        assert!(all.values().any(|thing| *thing == only), "{name} {all:?}");
    }
    assert!(
        all.values().any(|thing| *thing == file("first\n")),
        "{all:?}"
    );
}

#[test]
fn a_save_into_a_file_already_out_is_named_when_it_cannot_be_kept() {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    let project = case.project.clone();
    let (write, wrote) = once("saved", move || {
        for folder in own_folders(&project) {
            put(&folder, "older/kept.txt", "a late save\n");
            fs::write(folder.join("kept"), "in the way").expect("blocked");
        }
    });
    acting(write, || accept(&case, &agent)).expect("accepted");
    assert!(wrote.get());
    let held = told(&case, "files_kept");
    let found = held.iter().filter(|folder| folder.is_dir());
    let found = found
        .map(|folder| on_disk(folder))
        .any(|held| held.get(Path::new("kept.txt")) == Some(&file("a late save\n")));
    assert!(found, "{held:?}");
}

#[test]
fn a_change_git_was_told_not_to_look_for_is_never_lost() {
    for flag in ["--assume-unchanged", "--skip-worktree"] {
        let case = Case::new();
        put(&case.project, "gone.txt", "first\n");
        commit(&case);
        let (agent, copy) = finished(&case);
        put(&copy, "kept.txt", "the agent's\n");
        fs::remove_file(copy.join("gone.txt")).expect("removed");
        git(
            &case.project,
            &["update-index", flag, "kept.txt", "gone.txt"],
        );
        put(&case.project, "kept.txt", "only on my disk\n");
        put(&case.project, "gone.txt", "this one too\n");
        let answer = accept(&case, &agent);
        let mut held: Vec<_> = on_disk(&case.project).into_values().collect();
        held.extend(kept(&case.project).into_values());
        for text in ["only on my disk\n", "this one too\n"] {
            assert!(held.contains(&file(text)), "{flag} {text:?} {answer:?}");
        }
    }
}

#[test]
fn a_file_saved_in_the_agents_copy_while_it_lands_keeps_the_copy() {
    for late in [true, false] {
        let case = Case::new();
        let (agent, copy) = finished(&case);
        put(&copy, "kept.txt", "the agent's\n");
        let (mode, days) = (CleanupMode::OnceLanded, 1);
        let saved = case
            .caps
            .save_cleanup(PLUGIN, CleanupSettings { mode, days });
        saved.expect("saved");
        let there = copy.clone();
        let (write, wrote) = once("switched", move || {
            if late {
                put(&there, "mine.txt", "written meanwhile\n");
            }
        });
        acting(write, || accept(&case, &agent)).expect("accepted");
        assert!(wrote.get());
        assert_eq!(copy.exists(), late);
        if late {
            let mine = fs::read_to_string(copy.join("mine.txt")).expect("still there");
            assert_eq!(mine, "written meanwhile\n");
        }
        assert_eq!(copies_told(&case, &agent), usize::from(late));
    }
}

/// How many rows say that an agent's copy was changed since and where it is.
fn copies_told(case: &Case, agent: &Agent) -> usize {
    let place = format!(".crazyagent/worktrees/{}", agent.id);
    let rows = activity(case);
    let named = |(kind, text): &&(String, String)| {
        kind == "files_kept"
            && text.contains(&place)
            && text.contains("changed after you accepted it, or could not all be checked")
    };
    rows.iter().filter(named).count()
}

#[test]
fn a_file_saved_in_an_accepted_agents_copy_keeps_the_copy_when_its_days_are_over() {
    for late in [true, false] {
        let mut case = Case::new();
        let (agent, copy) = finished(&case);
        put(&copy, "kept.txt", "the agent's\n");
        accept(&case, &agent).expect("accepted");
        if late {
            put(&copy, "mine.txt", "written after\n");
        }
        let mut held = case.caps.held();
        let mut record = held.records.get(&agent.id).expect("a record").clone();
        record.accepted_at_ms -= 25 * 60 * 60 * 1000;
        held.records.put(record).expect("saved");
        drop(held);
        let listed = |case: &Case| {
            let listed = case.caps.finished(PLUGIN, "p1".into(), 0);
            assert_eq!(listed.expect("listed").items.len(), 1);
        };
        listed(&case);
        listed(&case);
        case.caps = case.restarted();
        listed(&case);
        assert_eq!(copy.exists(), late);
        assert_eq!(copies_told(&case, &agent), usize::from(late));
        if late {
            let mine = fs::read_to_string(copy.join("mine.txt")).expect("still there");
            assert_eq!(mine, "written after\n");
        }
        case.caps
            .remove(PLUGIN, agent.id.clone())
            .expect("the owner may still remove it");
        assert!(!copy.exists());
    }
}

/// What happens to a copy after its accept, by its name, and whether the copy then stays.
type Since = (&'static str, fn(&Path), bool);

#[test]
fn an_ignored_file_that_may_have_changed_since_the_accept_keeps_the_copy() {
    let shut = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("a mode");
    };
    let cases: [Since; 5] = [
        ("nothing", |_| {}, false),
        (
            "what tools make",
            |copy| put(copy, "target/made", "again\n"),
            false,
        ),
        (
            "a changed file",
            |copy| put(copy, ".env", "KEY=two\n"),
            true,
        ),
        (
            "a new file",
            |copy| put(copy, "logs/two.log", "a log\n"),
            true,
        ),
        (
            "a folder nobody can read",
            |copy| {
                let shut = fs::Permissions::from_mode(0o000);
                fs::set_permissions(copy.join("logs"), shut).expect("a mode");
            },
            true,
        ),
    ];
    for (what, change, stays) in cases {
        let case = Case::new();
        put(&case.project, ".gitignore", ".env\nlogs/\ntarget/\n");
        commit(&case);
        let (agent, copy) = finished(&case);
        put(&copy, "kept.txt", "the agent's\n");
        for path in [".env", "logs/one.log", "target/made"] {
            put(&copy, path, "before\n");
        }
        let (mode, days) = (CleanupMode::OnceLanded, 1);
        let saved = case
            .caps
            .save_cleanup(PLUGIN, CleanupSettings { mode, days });
        saved.expect("saved");
        let there = copy.clone();
        let (write, wrote) = once("switched", move || change(&there));
        acting(write, || accept(&case, &agent)).expect("accepted");
        assert!(wrote.get());
        assert_eq!(copy.exists(), stays, "{what}");
        assert_eq!(copies_told(&case, &agent), usize::from(stays), "{what}");
        if stays {
            shut(&copy.join("logs"), 0o755);
        }
    }
}

#[test]
fn a_cleanup_choice_that_cannot_be_read_removes_no_copy() {
    let case = Case::new();
    let file = case.records_folder().join("cleanup.settings");
    let read = || case.caps.cleanup(PLUGIN).expect("a choice").mode;
    assert_eq!(read(), CleanupMode::AfterDays);
    fs::write(&file, r#"{"mode":"once_landed","days":1}"#).expect("saved");
    assert_eq!(read(), CleanupMode::OnceLanded);
    for broken in ["", r#"{"mode":"once_la"#, r#"{"mode":"later"}"#] {
        fs::write(&file, broken).expect("broken");
        assert_eq!(read(), CleanupMode::Manual, "{broken:?}");
    }
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).expect("a mode");
    assert_eq!(read(), CleanupMode::Manual);
}
