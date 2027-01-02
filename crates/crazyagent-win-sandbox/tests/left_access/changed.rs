use super::super::container_sids::sid_text;
use super::super::{
    Case, case, entries, icacls, output, plain, ran, read_sddl, without, write_raw,
};
use super::guarded::{guards, mate, stops};
use super::sid_of;
use super::started::{ENDS, starting, succeeds};
use super::told::names;
use crazyagent_win_sandbox::private;
use crazyagent_win_sandbox::profile::Guard;
use crazyagent_win_sandbox::release;
use crazyagent_win_sandbox::request::REFUSED_EXIT;
use std::fs;
use std::path::{Path, PathBuf};

const RECORD: &str = "protected.dacls";
/// What the log says of a list that no guard wrote, and of one that an older build left.
const OWNERS: &str = "has an access list that no guard of CrazyAgent wrote";
const OLDER: &str = "was guarded by an older build of CrazyAgent";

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

/// The entry by which the list of a folder a container guards is told.
pub(super) fn mark(container: &str) -> String {
    format!("(D;;WO;;;{})", sid_of(container))
}

/// Starts an agent, which has to end well. Output: what the helper said.
pub(super) fn starts(profile: &Path, case: &Case) -> String {
    let started = output(starting(profile, &case.project, None), &ENDS);
    assert!(started.status.success(), "{}", ran(&started));
    String::from_utf8_lossy(&started.stderr).into_owned()
}

/// Whether one line of what a helper said has some words, names a path and ends with how to open it again.
fn says(told: &str, words: &str, path: &Path) -> bool {
    let path = plain(path);
    told.lines().any(|line| {
        line.contains(words) && names(line, &path) && line.trim_end().ends_with("/inheritance:e")
    })
}

/// The list of a folder has one entry for each agent that guards it, at its head and for the folder alone, which goes
/// with that agent's guard. What is in the folder has none.
#[test]
fn a_guarded_folder_has_an_entry_for_each_agent_that_guards_it() {
    const ONE: &str = "crazyagent.test.changed.entry";
    const TWO: &str = "crazyagent.test.changed.entry.two";
    for guard in [Guard::Hidden, Guard::ReadOnly] {
        let (case, paths) = guarding(ONE, guard);
        let before = lists(&paths);
        let other = mate(&case, TWO, &[(&paths[1], guard)]);
        for (profile, here) in [(&case.profile, &[ONE][..]), (&other, &[ONE, TWO])] {
            starts(profile, &case);
            let now = lists(&paths);
            for container in here {
                assert_eq!(now[1].matches(&mark(container)).count(), 1, "{now:?}");
            }
            let first = now[1].find("(A;").unwrap();
            assert_eq!(now[1][..first].matches("(D;;WO;").count(), here.len());
            assert!(!now[0].contains("(D;"), "{now:?}");
        }
        release(&case.profile, ONE).unwrap();
        let left = read_sddl(&paths[1]);
        assert!(
            !left.contains(&mark(ONE)) && left.contains(&mark(TWO)),
            "{left}"
        );
        release(&other, TWO).unwrap();
        assert_eq!(lists(&paths), before, "{guard:?}");
    }
}

/// A release is stopped after a folder has its own list again and before the record forgets it. The owner then leaves
/// the folder, takes another container off it or closes it: that is so still when the next agent that guards it ends,
/// and the log names a folder whose list is another one than was found.
#[test]
fn what_the_owner_does_after_a_stopped_release_stays() {
    const CONTAINER: &str = "crazyagent.test.changed.release";
    const OTHER: &str = "crazyagent.test.changed.release.other";
    for guard in [Guard::Hidden, Guard::ReadOnly] {
        for change in ["", "/remove:g", "/inheritance:d"] {
            let (case, paths) = guarding(CONTAINER, guard);
            let (context, other) = (&paths[1], format!("*{}", sid_of(OTHER)));
            icacls(context, &["/grant", &format!("{other}:(OI)(CI)(RX)")]);
            let before = lists(&paths);
            starts(&case.profile, &case);
            let record = case.grants.join(RECORD);
            let noted = fs::read(&record).unwrap();
            release(&case.profile, CONTAINER).unwrap();
            assert_eq!(lists(&paths), before);
            fs::write(&record, noted).unwrap();
            match change {
                "" => {}
                "/remove:g" => icacls(context, &[change, &other]),
                _ => icacls(context, &[change]),
            }
            let owners = lists(&paths);
            assert_eq!(owners == before, change.is_empty(), "{owners:?}");
            let told = starts(&case.profile, &case);
            assert_eq!(says(&told, OWNERS, context), !change.is_empty(), "{told}");
            release(&case.profile, CONTAINER).unwrap();
            assert_eq!(lists(&paths), owners, "{guard:?} {change}");
        }
    }
}

/// A guarded folder is moved and another one made in its place. The new one keeps the list it was made with, and the
/// moved one stays closed with the entry it was moved with, also once another agent guarded it there.
#[test]
fn a_guarded_folder_that_is_moved_keeps_its_list_and_gives_the_new_one_nothing() {
    const CONTAINER: &str = "crazyagent.test.changed.moved";
    const LATER: &str = "crazyagent.test.changed.moved.later";
    let (case, [_, context]) = guarding(CONTAINER, Guard::ReadOnly);
    let before = entries(&context);
    starts(&case.profile, &case);
    let moved = case.project.join("moved");
    fs::rename(&context, &moved).unwrap();
    fs::create_dir(&context).unwrap();
    assert!(entries(&moved).contains(&mark(CONTAINER)));
    release(&case.profile, CONTAINER).unwrap();
    assert_eq!(entries(&context), before);
    let left = entries(&moved);
    assert!(
        left.starts_with("D:P") && left.contains(&mark(CONTAINER)),
        "{left}"
    );
    assert!(
        !left
            .replace(&mark(CONTAINER), "")
            .contains(&sid_of(CONTAINER)),
        "{left}"
    );

    let later = mate(&case, LATER, &[(&moved, Guard::Hidden)]);
    starts(&later, &case);
    let both = entries(&moved);
    for container in [CONTAINER, LATER] {
        assert!(both.contains(&mark(container)), "{both}");
    }
    release(&later, LATER).unwrap();
    assert_eq!(entries(&moved), left);
    assert_eq!(entries(&context), before);
}

/// A record of an older build names a folder that is closed. The next start says so once and how to open it, and the
/// folder stays closed when its agent ends.
#[test]
fn a_folder_an_older_build_left_closed_stays_closed_and_is_named_once() {
    const CONTAINER: &str = "crazyagent.test.changed.older";
    const EMPTY: &str = "0200080000000000";
    for (version, more) in [(1, ""), (2, " -"), (3, " - -")] {
        let (case, paths) = guarding(CONTAINER, Guard::ReadOnly);
        let closed = closes(&paths);
        let line = format!("1 0 {EMPTY} {EMPTY}{more} {}", plain(&paths[1]));
        let text = format!("crazyagent-win-protected {version}\n{line}\n");
        fs::write(case.grants.join(RECORD), text).unwrap();
        for again in [false, true] {
            let told = starts(&case.profile, &case);
            assert_eq!(says(&told, OLDER, &paths[1]), !again, "{told}");
            assert!(!told.contains(OWNERS), "{told}");
        }
        release(&case.profile, CONTAINER).unwrap();
        assert_eq!(lists(&paths), closed, "{version}");
    }
}

/// A start that guards a folder cannot write its list. The owner closes the folder after it, and it stays closed when
/// the agent is released. The next start names the folder and how to open it again.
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
                let told = starts(&case.profile, &case);
                assert!(says(&told, OWNERS, &paths[1]), "{told}");
            }
            release(&case.profile, CONTAINER).unwrap();
            assert_eq!(lists(&paths), closed, "{guard:?} {again}");
        }
    }
}

/// A folder that has nothing from above has the entry of an agent that never came there before the first guard of it,
/// which cannot write its list. Its owner closes the folder and leaves its entries as they are: it stays closed, and
/// that entry stays.
#[test]
fn a_folder_with_an_entry_from_before_its_first_guard_stays_closed() {
    const CONTAINER: &str = "crazyagent.test.changed.before";
    const NEVER: &str = "crazyagent.test.changed.before.never";
    let owner = sid_text(&private::user_sid().unwrap());
    for guard in [Guard::Hidden, Guard::ReadOnly] {
        let (case, paths) = guarding(CONTAINER, guard);
        write_raw(&case.project, &format!("D:P(A;;FA;;;{owner})"));
        let own = format!("D:{}(A;OICI;FA;;;{owner})", mark(NEVER));
        write_raw(&paths[1], &own);
        let refused = starting(&case.profile, &case.project, Some("unwritten"));
        let refused = output(refused, &ENDS);
        let code = refused.status.code();
        assert_eq!(code, Some(i32::from(REFUSED_EXIT)), "{}", ran(&refused));
        let left = without(&read_sddl(&paths[1]), &sid_of(CONTAINER));
        assert!(!left.contains("ID;"), "it has something from above: {left}");
        let others = |lists: Vec<String>| {
            let all = lists.iter().map(|list| without(list, &sid_of(CONTAINER)));
            all.collect::<Vec<_>>()
        };
        let closed = others(closes(&paths));
        release(&case.profile, CONTAINER).unwrap();
        assert_eq!(others(lists(&paths)), closed, "{guard:?}");
        assert!(read_sddl(&paths[1]).starts_with("D:P"), "{guard:?}");
    }
}

/// A helper is stopped after it noted what it writes on a folder and before it did. The owner closes the folder, which
/// for an agent that is kept out makes the very list the helper noted but for its entry. It stays closed, and the next
/// start names it and how to open it again.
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
                let told = starts(&case.profile, &case);
                assert!(says(&told, OWNERS, &paths[1]), "{told}");
                assert!(!told.contains("nobody can tell"), "{told}");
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
