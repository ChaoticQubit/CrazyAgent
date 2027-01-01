use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use sdk::generated::agents::{Agent, Provide as _};

use super::super::large::tests::{changed, read};
use super::super::putback_tests::put;
use super::super::settle_tests::activity;
use super::super::steps::acting;
#[cfg(target_os = "macos")]
use super::tests::{Stuck, stuck};
use super::tests::{WAYS, Way, gone, killed_at, own_git, patient, ready};
use crate::agents::AgentCaps;
use crate::agents::tests::{Case, PLUGIN, git, repository_of_someone, shown};

/// The copies that stay beside the others once every deletion is over.
fn kept(case: &Case) -> Vec<PathBuf> {
    case.caps.leaving.wait();
    let copies = fs::read_dir(case.project.join(".crazyagent/worktrees")).expect("the copies");
    let paths = copies.map(|entry| entry.expect("an entry").path());
    let aside = |path: &PathBuf| path.to_string_lossy().contains("-removed-");
    paths.filter(aside).collect()
}

/// Checks that one copy stays, which is told of once and can be removed, and that a restore gives the
/// agent's changes back beside it. Output: where it is.
fn one_kept(case: &Case, agent: &Agent, tree: &str, label: &str) -> PathBuf {
    let [place] = kept(case).try_into().expect(label);
    let from_project = place.strip_prefix(&case.project).expect("in the project");
    let said = format!("It is in {} in", from_project.display());
    let rows = activity(case);
    let told = |row: &&(String, String)| row.0 == "files_kept" && row.1.contains(&said);
    assert_eq!(rows.iter().filter(told).count(), 1, "{label} {rows:?}");
    let _ = case.caps.undo(PLUGIN, agent.id.clone());
    let restored = case.caps.restore(PLUGIN, agent.id.clone());
    restored.expect(label);
    assert_eq!(shown(case, agent), tree, "{label}");
    assert_eq!(kept(case), std::slice::from_ref(&place), "{label}");
    let listed = case.caps.leftovers(PLUGIN, "p1".into(), 0);
    let name = place.file_name().expect("a name").to_string_lossy();
    assert_eq!(listed.expect("a list").items, [&*name], "{label}");
    place
}

fn removed(case: &Case, place: &Path) {
    let name = place.file_name().expect("a name").to_string_lossy();
    let done = case
        .caps
        .remove_leftover(PLUGIN, "p1".into(), name.into_owned());
    done.expect("removed");
    assert!(!place.exists());
}

#[test]
fn a_repository_made_while_a_copy_is_discarded_is_kept_and_told() {
    let (case, agent, _, copy) = changed();
    put(&copy, "sub/notes.txt", "a\n");
    let tree = shown(&case, &agent);
    let at = copy.join("sub");
    let act = move |point: &str| {
        if point == "copy looked through" {
            repository_of_someone(&at);
            git(&at, &["add", "-A"]);
            git(&at, &["commit", "-qm", "the owner's"]);
        }
    };
    let id = agent.id.clone();
    acting(act, || case.caps.discard(PLUGIN, id, tree.clone())).expect("discarded");
    assert!(gone(&case, &agent, &copy));
    let place = one_kept(&case, &agent, &tree, "a repository");
    let said = git(&place.join("sub"), &["log", "--format=%s"]);
    assert_eq!(said, "the owner's");
    removed(&case, &place);
}

/// Makes a repository with one commit. Input: its folder.
fn repository(at: &Path) {
    put(at, "work.txt", "work\n");
    repository_of_someone(at);
    git(at, &["add", "-A"]);
    git(at, &["commit", "-qm", "the owner's"]);
}

/// A case whose copy has a tracked folder and one that git ignores.
fn with_ignored() -> (Case, Agent, String, PathBuf) {
    let (case, agent, _, copy) = changed();
    put(&copy, ".gitignore", "/.env\n/cache/\n");
    put(&copy, "sub/notes.txt", "a\n");
    put(&copy, "cache/made.txt", "made\n");
    let tree = shown(&case, &agent);
    (case, agent, tree, copy)
}

/// One moved in where git looks stops the discard. One moved in where git ignores all comes back with
/// the ignored files.
#[test]
fn a_repository_moved_in_while_a_copy_is_discarded_is_not_lost() {
    for (place, refused) in [("sub", true), ("cache", false)] {
        let (case, agent, tree, copy) = with_ignored();
        let outside = case.project.with_file_name("moved");
        repository(&outside);
        let to = copy.join(place).join("moved");
        let at = to.clone();
        let act = move |point: &str| {
            if point == "copy looked through" {
                fs::rename(&outside, &at).expect("moved in");
            }
        };
        let id = agent.id.clone();
        let done = acting(act, || case.caps.discard(PLUGIN, id, tree.clone()));
        assert_eq!(done.is_err(), refused, "{place} {done:?}");
        if !refused {
            assert_eq!(kept(&case), Vec::<PathBuf>::new());
            let restored = case.caps.restore(PLUGIN, agent.id.clone());
            restored.expect("restored");
        }
        let said = git(&to, &["log", "--format=%s"]);
        assert_eq!(said, "the owner's", "{place}");
    }
}

/// What the host itself takes out of an ignored repository is not a change of the owner.
#[test]
fn a_copy_with_an_ignored_repository_is_not_kept() {
    let (case, agent, tree, copy) = with_ignored();
    let own = copy.join("cache/own");
    repository(&own);
    let done = case.caps.discard(PLUGIN, agent.id.clone(), tree);
    done.expect("discarded");
    assert_eq!(kept(&case), Vec::<PathBuf>::new());
    let told = |row: &(String, String)| row.1.contains("changed when it was about to be deleted");
    assert!(!activity(&case).iter().any(told));
    let restored = case.caps.restore(PLUGIN, agent.id.clone());
    restored.expect("restored");
    assert_eq!(git(&own, &["log", "--format=%s"]), "the owner's");
}

#[test]
fn a_file_written_as_a_copy_goes_is_kept_and_told() {
    for way in [Way::Discard, Way::Accept, Way::Days] {
        let label = format!("{way:?}");
        let (case, agent, tree, copy) = changed();
        let press = ready(&case, &agent, way);
        let at = copy.clone();
        let act = move |point: &str| {
            if point == "copy goes" {
                put(&at, "late.txt", "late\n");
            }
        };
        acting(act, press).expect(&label);
        let place = one_kept(&case, &agent, &tree, &label);
        assert_eq!(read(&place.join("late.txt")), "late\n", "{label}");
        removed(&case, &place);
    }
}

/// A change of a file shows nowhere outside of its folder, so one that cannot be read keeps the copy.
#[test]
fn a_file_changed_in_a_folder_that_cannot_be_read_is_kept_and_told() {
    let (case, agent, _, copy) = changed();
    put(&copy, ".gitignore", "node_modules/\n");
    let below = "node_modules/shut/file.txt";
    put(&copy, below, "made\n");
    let tree = shown(&case, &agent);
    let give = |file: &Path, mode| {
        let folder = file.parent().expect("a folder");
        let mode = fs::Permissions::from_mode(mode);
        fs::set_permissions(folder, mode).expect("its rights");
    };
    let file = copy.join(below);
    give(&file, 0o300);
    let act = move |point: &str| {
        if point == "copy goes" {
            assert_eq!(read(&file), "made\n");
            fs::write(&file, "late\n").expect("written");
        }
    };
    let id = agent.id.clone();
    acting(act, || case.caps.discard(PLUGIN, id, tree.clone())).expect("discarded");
    let file = one_kept(&case, &agent, &tree, "a file").join(below);
    give(&file, 0o700);
    assert_eq!(read(&file), "late\n");
}

/// A folder that was made before the copy was read and lost a file as it came in has one time for all
/// that changed, as an untouched one has.
#[test]
fn what_is_left_of_a_folder_moved_in_as_a_copy_goes_is_kept_and_told() {
    let (case, agent, tree, copy) = changed();
    let outside = case.project.with_file_name("pkg");
    put(&outside, "a.txt", "older\n");
    put(&outside, "b.txt", "older\n");
    let act = move |point: &str| {
        if point == "copy goes" {
            fs::rename(&outside, copy.join("pkg")).expect("moved in");
            fs::remove_file(copy.join("pkg/b.txt")).expect("removed");
        }
    };
    let id = agent.id.clone();
    acting(act, || case.caps.discard(PLUGIN, id, tree.clone())).expect("discarded");
    let place = one_kept(&case, &agent, &tree, "a folder");
    assert_eq!(read(&place.join("pkg/a.txt")), "older\n");
}

#[test]
fn a_copy_whose_removal_was_cut_short_is_looked_through_before_it_goes() {
    for (way, late) in WAYS.into_iter().flat_map(|way| [(way, true), (way, false)]) {
        let label = format!("{way:?} {late}");
        let (mut case, agent, tree, copy) = changed();
        patient(&mut case, way);
        killed_at("copy goes", ready(&case, &agent, way));
        if late {
            put(&copy, "late.txt", "the owner's\n");
        }
        case.caps = case.restarted();
        case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
        assert!(gone(&case, &agent, &copy), "{label}");
        if late {
            let place = one_kept(&case, &agent, &tree, &label);
            assert_eq!(read(&place.join("late.txt")), "the owner's\n", "{label}");
        } else {
            assert_eq!(kept(&case), Vec::<PathBuf>::new(), "{label}");
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn what_was_written_into_the_rest_of_a_copy_outlives_a_restore() {
    for way in [Way::Discard, Way::Days] {
        let label = format!("{way:?}");
        let (mut case, agent, tree, copy) = changed();
        let press = ready(&case, &agent, way);
        if way == Way::Days {
            killed_at("copy goes", press);
            case.caps = case.restarted();
            let list = || case.caps.list(PLUGIN, "p1".into(), 0);
            stuck(&case, Stuck::Copy, None, list).expect("a list");
        } else {
            stuck(&case, Stuck::Copy, Some("copy goes"), press).expect_err("it stays");
        }
        put(&copy, "late.txt", "the owner's\n");
        let place = one_kept_after_restore(&case, &agent, &tree, &label);
        assert_eq!(read(&place.join("late.txt")), "the owner's\n", "{label}");
        assert!(!copy.join("late.txt").exists(), "{label}");
    }
}

/// Restores an agent whose copy is still there, then checks what [`one_kept`] does.
#[cfg(target_os = "macos")]
fn one_kept_after_restore(case: &Case, agent: &Agent, tree: &str, label: &str) -> PathBuf {
    let _ = case.caps.undo(PLUGIN, agent.id.clone());
    let restored = case.caps.restore(PLUGIN, agent.id.clone());
    restored.expect(label);
    assert_eq!(shown(case, agent), tree, "{label}");
    let [place] = kept(case).try_into().expect(label);
    let name = place.file_name().expect("a name").to_string_lossy();
    let rows = activity(case);
    let told = |row: &&(String, String)| row.0 == "files_kept" && row.1.contains(&*name);
    assert_eq!(rows.iter().filter(told).count(), 1, "{label} {rows:?}");
    place
}

/// The rest of a discarded agent's copy can be removed, and only while there is one is that offered.
/// Its own commits are not deleted with it.
#[cfg(target_os = "macos")]
#[test]
fn the_rest_of_a_discarded_copy_can_be_removed_and_all_restored() {
    let (mut case, agent, tree, copy) = changed();
    let left = |case: &Case| {
        let list = case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
        list.items[0].copy_left
    };
    let press = ready(&case, &agent, Way::Discard);
    own_git(&case, &agent, &copy);
    assert!(!left(&case));
    stuck(&case, Stuck::Copy, Some("copy goes"), press).expect_err("it stays");
    case.caps = case.restarted();
    assert!(left(&case) && copy.exists());
    let rows = activity(&case);
    let button = |row: &&(String, String)| row.1.contains("Remove copy on the agent");
    assert_eq!(rows.iter().filter(button).count(), 1, "{rows:?}");
    case.caps.remove(PLUGIN, agent.id.clone()).expect("removed");
    assert!(!left(&case) && gone(&case, &agent, &copy));
    case.caps.restore(PLUGIN, agent.id.clone()).expect("back");
    assert_eq!(read(&copy.join(".git/own")), "mine\n");
    assert_eq!(shown(&case, &agent), tree);
}

/// However often the rest of a discarded agent's copy is removed, a restore still gives it all back.
#[test]
fn a_second_press_of_remove_copy_takes_nothing_a_restore_needs() {
    let (case, agent, tree, copy) = changed();
    let press = ready(&case, &agent, Way::Discard);
    own_git(&case, &agent, &copy);
    press().expect("discarded");
    case.caps.leaving.wait();
    for _ in 0..2 {
        case.caps.remove(PLUGIN, agent.id.clone()).expect("done");
    }
    case.caps.restore(PLUGIN, agent.id.clone()).expect("back");
    assert_eq!(read(&copy.join(".git/own")), "mine\n");
    assert_eq!(shown(&case, &agent), tree);
}

/// A file written after a copy was read is kept by the host that finds the deletion cut short, also
/// when the deletion was noted after the write.
#[test]
fn a_file_written_between_the_read_of_a_copy_and_a_crash_is_kept() {
    for way in [Way::Discard, Way::Accept, Way::Days] {
        let label = format!("{way:?}");
        let (mut case, agent, tree, copy) = changed();
        killed_at("copy goes", ready(&case, &agent, way));
        put(&copy, "late.txt", "late\n");
        noted_now(&case, &agent);
        case.caps = case.restarted();
        case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
        let place = one_kept(&case, &agent, &tree, &label);
        assert_eq!(read(&place.join("late.txt")), "late\n", "{label}");
    }
}

/// Moves the moment the deletion of an agent's copy was noted at to now, as a slow host leaves it.
fn noted_now(case: &Case, agent: &Agent) {
    let mut held = case.caps.held();
    let mut record = AgentCaps::record(&held, &agent.id).expect("a record");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a time");
    record.removal_ms = u64::try_from(now.as_millis()).expect("a time");
    AgentCaps::put(&mut held, record).expect("saved");
}

/// A folder the host opens up to move an ignored file out from below it is no write by anyone else,
/// so the copy goes.
#[test]
fn a_copy_with_a_folder_the_host_opened_up_goes() {
    let (case, agent, _, copy) = changed();
    put(&copy, "outer/in/.gitignore", "secret\n");
    put(&copy, "outer/in/secret", "mine\n");
    let tree = shown(&case, &agent);
    let outer = copy.join("outer");
    fs::set_permissions(&outer, fs::Permissions::from_mode(0o500)).expect("its rights");
    case.caps
        .discard(PLUGIN, agent.id.clone(), tree)
        .expect("discarded");
    assert_eq!(kept(&case), Vec::<PathBuf>::new(), "{:?}", activity(&case));
    assert!(!copy.exists());
}
