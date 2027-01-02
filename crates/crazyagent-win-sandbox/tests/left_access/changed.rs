use super::super::{Case, case, entries, icacls, output, plain, ran, read_sddl};
use super::guarded::{guards, stops};
use super::sid_of;
use super::started::{ENDS, starting, succeeds};
use super::told::names;
use crazyagent_win_sandbox::profile::Guard;
use crazyagent_win_sandbox::release;
use crazyagent_win_sandbox::request::REFUSED_EXIT;
use std::path::{Path, PathBuf};

/// A case whose agent has one folder of its project guarded. Output: the case, and a file in the folder and the
/// folder.
fn guarding(container: &str, guard: Guard) -> (Case, [PathBuf; 2]) {
    let case = case(container);
    let context = case.project.join("context");
    guards(&case, &[(&context, guard)]);
    (case, [context.join("brief.md"), context])
}

fn lists(paths: &[PathBuf]) -> Vec<String> {
    paths.iter().map(|path| entries(path)).collect()
}

/// The owner has a folder take nothing from above any more and keeps what it had from there. Output: the lists of
/// it and the file in it.
fn closes(paths: &[PathBuf; 2]) -> Vec<String> {
    assert!(!read_sddl(&paths[1]).starts_with("D:P"), "no guard stands");
    icacls(&paths[1], &["/inheritance:d"]);
    let closed = lists(paths);
    assert!(closed[1].starts_with("D:P"), "{closed:?}");
    closed
}

/// The entries of a folder, each as if it were the folder's own.
fn owned(folder: &Path) -> Vec<String> {
    let list = read_sddl(folder);
    let mut all: Vec<String> = list
        .split_inclusive(')')
        .map(|entry| entry[entry.find('(').unwrap()..].replacen("ID;", ";", 1))
        .collect();
    all.sort();
    all
}

/// A start that guards a folder cannot write its list. The owner closes the folder after it, and it stays closed when
/// the agent is released, with nothing said of whose the list is.
#[test]
fn a_folder_its_owner_closes_after_a_write_that_failed_stays_closed() {
    const CONTAINER: &str = "crazyagent.test.changed.failed";
    for guard in [Guard::Hidden, Guard::ReadOnly] {
        for again in [false, true] {
            let (case, paths) = guarding(CONTAINER, guard);
            let before = lists(&paths);
            let refused = starting(&case.profile, &case.project, Some("unwritten"));
            let refused = output(refused, &ENDS);
            let code = refused.status.code();
            assert_eq!(code, Some(i32::from(REFUSED_EXIT)), "{}", ran(&refused));
            assert_eq!(lists(&paths), before, "nothing is written");
            let closed = closes(&paths);
            if again {
                let started = output(starting(&case.profile, &case.project, None), &ENDS);
                assert!(started.status.success(), "{}", ran(&started));
                let told = String::from_utf8_lossy(&started.stderr).into_owned();
                assert!(!told.contains("nobody can tell"), "{told}");
            }
            release(&case.profile, CONTAINER).unwrap();
            assert_eq!(lists(&paths), closed, "{guard:?} {again}");
        }
    }
}

/// A helper is stopped after it noted what it writes on a folder and before it did. The owner closes the folder, which
/// for an agent that is kept out makes the very list the helper noted. It stays closed, and the next start says that
/// nobody can tell who closed it and names it.
#[test]
fn a_folder_its_owner_closes_after_a_stopped_start_stays_closed() {
    const CONTAINER: &str = "crazyagent.test.changed.stopped";
    for guard in [Guard::Hidden, Guard::ReadOnly] {
        for again in [false, true] {
            let (case, paths) = guarding(CONTAINER, guard);
            let before = lists(&paths);
            stops(&case.profile, &case, "noted");
            assert_eq!(lists(&paths), before, "nothing is written");
            let closed = closes(&paths);
            if again {
                let started = output(starting(&case.profile, &case.project, None), &ENDS);
                assert!(started.status.success(), "{}", ran(&started));
                let told = String::from_utf8_lossy(&started.stderr).into_owned();
                let says = told.lines().find(|line| line.contains("nobody can tell"));
                let named = says.is_some_and(|line| names(line, &plain(&paths[1])));
                assert_eq!(named, guard == Guard::Hidden, "{told}");
            }
            release(&case.profile, CONTAINER).unwrap();
            assert_eq!(lists(&paths), closed, "{guard:?} {again}");
        }
    }
}

/// The project lets another container in, and so does a guarded folder in it, by an entry that the guard made the
/// folder's own. The owner has the folder take from above again: Windows leaves that entry beside the one from above.
/// Once the guard ended the folder lets in whom it did, and nobody else.
#[test]
fn a_guarded_folder_its_owner_opens_lets_in_whom_it_did() {
    const CONTAINER: &str = "crazyagent.test.changed.opened";
    const OTHER: &str = "crazyagent.test.changed.opened.other";
    let (case, paths) = guarding(CONTAINER, Guard::ReadOnly);
    let (context, other) = (&paths[1], sid_of(OTHER));
    icacls(
        &case.project,
        &["/grant", &format!("*{other}:(OI)(CI)(RX)")],
    );
    let before = owned(context);
    succeeds(starting(&case.profile, &case.project, None));
    icacls(context, &["/inheritance:e"]);
    let opened = read_sddl(context);
    assert!(!opened.starts_with("D:P"), "{opened}");
    assert_eq!(
        opened.matches(&other).count(),
        2,
        "its own and from above: {opened}"
    );
    release(&case.profile, CONTAINER).unwrap();
    let mut last = owned(context);
    last.dedup();
    assert_eq!(last, before);
    assert!(!read_sddl(context).starts_with("D:P"));
}

/// What a folder has from above cannot be taken off it, and does not go when its owner tries. Once a guard made it the
/// folder's own it can: what the owner takes off then is gone and does not come back when the guard ends.
#[test]
fn what_the_owner_takes_off_a_guarded_folder_does_not_come_back_from_above() {
    const CONTAINER: &str = "crazyagent.test.changed.taken";
    const OTHER: &str = "crazyagent.test.changed.taken.other";
    let (case, paths) = guarding(CONTAINER, Guard::ReadOnly);
    let (context, other) = (&paths[1], sid_of(OTHER));
    icacls(
        &case.project,
        &["/grant", &format!("*{other}:(OI)(CI)(RX)")],
    );
    let takes_off = || icacls(context, &["/remove:g", &format!("*{other}")]);
    takes_off();
    assert!(read_sddl(context).contains(&other), "it is from above");
    succeeds(starting(&case.profile, &case.project, None));
    assert!(
        read_sddl(context).contains(&other),
        "the guard lets it read"
    );
    takes_off();
    assert!(!read_sddl(context).contains(&other));
    release(&case.profile, CONTAINER).unwrap();
    for path in &paths {
        let last = read_sddl(path);
        assert!(
            !last.contains(&other) && !last.contains(&sid_of(CONTAINER)),
            "{last}"
        );
    }
    assert!(read_sddl(&case.project).contains(&other));
}
