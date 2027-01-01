use std::cell::Cell;
use std::fs;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::Path;
#[cfg(target_os = "macos")]
use std::path::PathBuf;
#[cfg(target_os = "macos")]
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(target_os = "macos")]
use kernel_processes::spawn_gate;
#[cfg(target_os = "macos")]
use kernel_sandbox::policy::AgentAccess;
use kernel_storage::folder::seeing;
use sdk::Refusal;
#[cfg(target_os = "macos")]
use sdk::generated::agents::Agent;
use sdk::generated::agents::Provide;

use super::is_aside;
use super::late::{Since, passed, written};
#[cfg(target_os = "macos")]
use crate::agents::land::settle_tests::activity;
#[cfg(target_os = "macos")]
use crate::agents::tests::raise::{at, raise, worked};
use crate::agents::tests::{Case, PLUGIN};

/// Longer than a look in a row takes.
const SOON: Duration = Duration::from_secs(60);

/// The folders of a project that hold what is set aside.
const PLACES: [&str; 2] = [".crazyagent/worktrees", ".git/crazyagent-discarded"];

#[cfg(target_os = "macos")]
fn ran(program: &str, words: &[&str], path: &Path) {
    let done = spawn_gate::status(Command::new(program).args(words).arg(path));
    assert!(done.expect("it runs").success(), "{program} {path:?}");
}

/// A file outside the project, locked by the owner, with a second name in a folder of an agent's.
/// The lock goes with this.
#[cfg(target_os = "macos")]
struct Locked(PathBuf);

#[cfg(target_os = "macos")]
impl Locked {
    fn new(case: &Case, second: &Path) -> Self {
        let outside = case.project.with_file_name("outside");
        fs::write(&outside, "the owner's\n").expect("a file");
        fs::create_dir_all(second.parent().expect("a folder")).expect("folders");
        fs::hard_link(&outside, second).expect("a second name");
        ran("/usr/bin/chflags", &["uchg"], &outside);
        Self(outside)
    }
}

#[cfg(target_os = "macos")]
impl Drop for Locked {
    fn drop(&mut self) {
        ran("/usr/bin/chflags", &["nouchg"], &self.0);
    }
}

/// The names in both places that something was set aside under for an agent.
#[cfg(target_os = "macos")]
fn asides(case: &Case, agent: &Agent) -> Vec<PathBuf> {
    let held = PLACES.map(|place| fs::read_dir(case.project.join(place)));
    let entries = held.into_iter().flatten().flatten().flatten();
    let start = format!("{}-removed-", agent.id);
    entries
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(&start))
        .map(|entry| entry.path())
        .collect()
}

#[cfg(target_os = "macos")]
fn name(folder: &Path) -> String {
    let name = folder.file_name().expect("a name");
    name.to_string_lossy().into_owned()
}

fn listed(case: &Case) -> Vec<String> {
    let left = case.caps.leftovers(PLUGIN, "p1".into(), 0);
    left.expect("the leftovers").items
}

fn removed(case: &Case, name: &str) -> Result<(), Refusal> {
    case.caps
        .remove_leftover(PLUGIN, "p1".into(), name.to_owned())
}

/// The rows of the project's activity that name a folder of the project.
#[cfg(target_os = "macos")]
fn told(case: &Case, folder: &Path) -> usize {
    let place = folder.strip_prefix(&case.project).expect("in the project");
    let place = format!("They are in {} in", place.display());
    let rows = activity(case);
    let named = |row: &&(String, String)| row.0 == "files_left" && row.1.contains(&place);
    rows.iter().filter(named).count()
}

fn restart(case: &mut Case) {
    case.caps = case.restarted();
    case.caps.leaving.wait();
}

#[test]
fn only_an_agents_name_with_the_mark_and_a_time_is_one_set_aside() {
    for name in ["ag-1-2-removed-3", "ag-1-removed-2-removed-3"] {
        assert!(is_aside(name.as_ref()), "{name}");
    }
    for name in [
        "ag-1-2",
        "-removed-3",
        "ag-1-removed-",
        "ag-1-removed-x",
        "notes-removed-3",
    ] {
        assert!(!is_aside(name.as_ref()), "{name}");
    }
}

/// A folder the host did not set aside stays, whatever its name, until the owner removes it.
#[test]
fn a_start_deletes_no_folder_the_host_did_not_set_aside() {
    let mut case = Case::new();
    let names = [
        "notes-removed-5",
        "ag-1-2-removed-3",
        "ag-1767000000000-0-removed-1767000000000000000",
    ];
    let folders = PLACES.map(|place| names.map(|name| case.project.join(place).join(name)));
    for folder in folders.iter().flatten() {
        fs::create_dir_all(folder).expect("a folder");
        fs::write(folder.join("work"), "the owner's\n").expect("a file");
    }
    restart(&mut case);
    for folder in folders.iter().flatten() {
        let work = fs::read_to_string(folder.join("work"));
        assert_eq!(work.ok().as_deref(), Some("the owner's\n"), "{folder:?}");
    }
    assert_eq!(listed(&case), names[1..]);
    removed(&case, names[1]).expect("removed");
    assert!(!folders[0][1].exists());
}

/// What a host set aside and did not come to delete goes at the next start, and a folder that has
/// its place by then does not.
#[test]
fn a_start_deletes_what_the_host_before_it_set_aside() {
    let mut case = Case::new();
    let copies = case.project.join(PLACES[0]);
    let set_aside = |case: &Case| {
        fs::create_dir_all(copies.join("ag-1-2/deep")).expect("folders");
        let folder = copies.join("ag-1-2");
        let aside = case
            .caps
            .leaving
            .set_aside(&folder, &copies, "ag-1-2", None);
        aside.expect("set aside").expect("a folder")
    };
    let (first, second) = (set_aside(&case), set_aside(&case));
    fs::rename(&second, copies.join("mine")).expect("the owner moved it");
    fs::create_dir(&second).expect("the owner's folder");
    restart(&mut case);
    assert!(!first.exists());
    assert!(second.exists() && copies.join("mine").exists());
}

/// A host that stopped before it looked through what it set aside looks through it at its next start.
#[test]
fn a_start_looks_through_what_the_host_before_it_did_not() {
    let mut case = Case::new();
    let copies = case.project.join(PLACES[0]);
    let set_aside = |agent: &str, moment: u64| {
        let folder = copies.join(agent);
        fs::create_dir_all(folder.join("deep")).expect("folders");
        let since = Some(Since::moment(moment));
        let aside = case.caps.leaving.set_aside(&folder, &copies, agent, since);
        aside.expect("set aside").expect("a folder")
    };
    let written = set_aside("ag-1-2", 1);
    fs::create_dir_all(copies.join("ag-3-4/deep")).expect("folders");
    let later = a_moment(&case.project.join("clock"));
    let whole = set_aside("ag-3-4", later);
    for _ in 0..2 {
        restart(&mut case);
        assert!(written.join("deep").exists() && !whole.exists());
        assert_eq!(case.caps.leaving.0.notes.since(&written), None);
    }
}

/// A moment after all that was written so far and before all that is written from now on. Input: a
/// file to read the disk's clock from.
fn a_moment(clock: &Path) -> u64 {
    let written = || {
        fs::write(clock, "x").expect("a file");
        let written = fs::metadata(clock).expect("its times");
        u64::try_from(written.ctime() * 1000 + written.ctime_nsec() / 1_000_000).expect("a time")
    };
    let before = written();
    let mut later = std::iter::repeat_with(written).take(1 << 20);
    let moment = later.find(|at| *at > before);
    let moment = moment.expect("the clock goes on");
    let mut after = std::iter::repeat_with(written).take(1 << 20);
    assert!(after.any(|at| at > moment), "the clock goes on");
    moment
}

/// What is written right after a moment that has passed counts as written since then, however fast.
#[test]
fn what_is_written_right_after_a_passed_moment_came_after_it() {
    let held = tempfile::tempdir().expect("a folder");
    for at in 0..200 {
        let top = held.path().join(at.to_string());
        fs::create_dir(&top).expect("a folder");
        let moment = passed();
        fs::write(top.join("late.txt"), "late\n").expect("a file");
        assert!(written(&top, Since::moment(moment), SOON), "{at}");
    }
}

/// What counts as written into a folder after a moment, and what does not.
#[test]
fn only_what_came_after_the_moment_counts_as_written() {
    let held = tempfile::tempdir().expect("a folder");
    let [top, outside] = ["top", "outside"].map(|name| held.path().join(name));
    let clock = held.path().join("clock");
    let since = |files, folders| Since { files, folders };
    fs::create_dir_all(top.join("a/b")).expect("folders");
    fs::create_dir_all(outside.join("c/.git")).expect("folders");
    for file in [
        top.join("a/b/file"),
        top.join("gone"),
        outside.join("c/.git/HEAD"),
    ] {
        fs::write(file, "x").expect("a file");
    }
    let first = a_moment(&clock);
    fs::remove_file(top.join("gone")).expect("removed");
    assert!(!written(&top, since(first, first), SOON), "nothing is new");
    fs::remove_file(top.join("a/b/file")).expect("taken out by the host");
    let later = a_moment(&clock);
    assert!(!written(&top, since(first, later), SOON));
    assert!(written(&top, since(first, first), SOON), "a folder changed");
    fs::rename(outside.join("c"), top.join("a/c")).expect("moved in");
    let arrived = a_moment(&clock);
    assert!(written(&top, since(first, arrived), SOON), "moved in");
    fs::remove_dir_all(top.join("a/c/.git")).expect("taken out by the host");
    let emptied = a_moment(&clock);
    assert!(!written(&top, since(first, emptied), SOON));
    assert!(
        written(&top, since(emptied, later), SOON),
        "a folder is new"
    );
    assert!(written(&held.path().join("none"), since(0, 0), SOON));
}

/// A folder that cannot be read says nothing only where nobody could go into it.
#[test]
fn a_folder_that_cannot_be_read_counts_as_written_where_its_files_can_be_changed() {
    let held = tempfile::tempdir().expect("a folder");
    let top = held.path().join("top");
    let shut = top.join("a/shut");
    fs::create_dir_all(&shut).expect("folders");
    fs::write(shut.join("file"), "x").expect("a file");
    let give = |mode| {
        let mode = fs::Permissions::from_mode(mode);
        fs::set_permissions(&shut, mode).expect("its rights");
    };
    for (mode, enterable) in [(0o000, false), (0o200, false), (0o100, true), (0o300, true)] {
        give(mode);
        let moment = Since::moment(a_moment(&held.path().join("clock")));
        let wrote = fs::write(shut.join("file"), "y").is_ok();
        assert_eq!(wrote, enterable, "{mode:o}");
        assert_eq!(written(&top, moment, SOON), enterable, "{mode:o}");
        give(0o700);
    }
}

/// The opens of folders by the look on this thread.
fn opens(run: impl FnOnce()) -> usize {
    thread_local!(static OPENS: Cell<usize> = const { Cell::new(0) });
    OPENS.set(0);
    let count = |what: &str| OPENS.set(OPENS.get() + usize::from(what == "open"));
    seeing(count, run);
    OPENS.get()
}

/// Each folder of a chain is opened from the one it is in, however long the chain is, and what lies
/// at its end is still looked at.
#[test]
fn a_long_chain_of_folders_is_opened_a_level_at_a_time() {
    const LEVELS: usize = 300;
    let held = tempfile::tempdir().expect("a folder");
    let top = held.path().join("top");
    let end = top.join(vec!["d"; LEVELS].join("/"));
    fs::create_dir_all(&end).expect("folders");
    let clock = held.path().join("clock");
    let moment = a_moment(&clock);
    let looked = opens(|| assert!(!written(&top, Since::moment(moment), SOON)));
    assert!(looked < 10 * LEVELS, "{looked}");
    fs::write(end.join("late"), "x").expect("a file");
    assert!(written(&top, Since::moment(moment), SOON));
}

/// With the clock set back since a folder was decided on, nothing can be told of it.
#[test]
fn a_clock_behind_the_moment_tells_nothing() {
    let held = tempfile::tempdir().expect("a folder");
    let ahead = SystemTime::now() + Duration::from_secs(3600);
    let ahead = ahead
        .duration_since(UNIX_EPOCH)
        .expect("a time")
        .as_millis();
    let ahead = u64::try_from(ahead).expect("a time");
    assert!(written(held.path(), Since::moment(ahead), SOON));
}

/// A look that is not over in time tells nothing.
#[test]
fn a_look_that_runs_out_of_time_tells_nothing() {
    let held = tempfile::tempdir().expect("a folder");
    let top = held.path().join("top");
    fs::create_dir_all(top.join("a")).expect("folders");
    let moment = Since::moment(a_moment(&held.path().join("clock")));
    assert!(!written(&top, moment, SOON));
    assert!(written(&top, moment, Duration::ZERO));
}

/// Wide and long at once: what lies below more folders than are held open is all looked at.
#[test]
fn what_lies_below_more_folders_than_are_held_open_is_looked_at() {
    let held = tempfile::tempdir().expect("a folder");
    let top = held.path().join("top");
    let chain = top.join(vec!["d"; 130].join("/"));
    let ends = ["one", "two"].map(|name| chain.join(name).join("e"));
    for end in &ends {
        fs::create_dir_all(end).expect("folders");
    }
    let clock = held.path().join("clock");
    for end in ends {
        let moment = Since::moment(a_moment(&clock));
        assert!(!written(&top, moment, SOON));
        fs::write(end.join("late"), "x").expect("a file");
        assert!(written(&top, moment, SOON), "{end:?}");
    }
}

/// A folder the owner puts in the place of one that waits to be deleted stays.
#[test]
fn a_folder_that_takes_the_place_of_a_waiting_one_stays() {
    let held = tempfile::tempdir().expect("a folder");
    let place = held.path().canonicalize().expect("its place");
    let folder = place.join("ag-1-2");
    fs::create_dir(&folder).expect("a folder");
    let leaving = super::Leaving::new(&place, &place);
    let aside = leaving.set_aside(&folder, &place, "ag-1-2", None);
    let aside = aside.expect("set aside").expect("a folder");
    fs::rename(&aside, place.join("mine")).expect("the owner moved it");
    fs::create_dir(&aside).expect("the owner's folder");
    leaving.add(aside.clone(), None);
    leaving.wait();
    assert!(aside.exists() && place.join("mine").exists());
}

#[test]
fn a_note_is_of_one_folder_wherever_its_project_is_and_unread_notes_name_none() {
    let held = tempfile::tempdir().expect("a folder");
    let [before, after] = ["before", "after"].map(|name| held.path().join(name));
    let notes = || super::Notes::read(held.path());
    fs::create_dir_all(before.join("ag-1")).expect("folders");
    let name = notes().add(
        &before.join("ag-1"),
        |time| format!("ag-1-removed-{time}"),
        None,
    );
    let name = name.expect("noted");
    fs::rename(before.join("ag-1"), before.join(&name)).expect("set aside");
    fs::rename(&before, &after).expect("the project moved");
    assert!(notes().has(&after.join(&name)));
    fs::create_dir_all(before.join(&name)).expect("another folder of the name");
    assert!(!notes().has(&before.join(&name)));
    let now = notes();
    now.keep(&[after.join(&name)]);
    assert!(notes().has(&after.join(&name)));
    now.keep(&[]);
    assert!(!notes().has(&after.join(&name)));
    fs::write(held.path().join("set-aside.folders"), "{").expect("a broken file");
    assert!(!notes().has(&after.join(&name)));
}

#[test]
#[should_panic(expected = "only what the host set aside is deleted here")]
fn a_folder_the_host_did_not_set_aside_is_never_taken_to_be_deleted() {
    let held = tempfile::tempdir().expect("a folder");
    let folder = held.path().join("ag-1-2-removed-3");
    fs::create_dir(&folder).expect("a folder");
    super::Leaving::new(held.path(), held.path()).add(folder, None);
}

/// A git folder set aside for a removed agent, of which something cannot be deleted, is named in
/// the activity and listed, and goes once the owner opened it up. A folder the owner makes under
/// its name afterwards stays.
#[cfg(target_os = "macos")]
#[test]
fn what_stays_of_a_discarded_git_folder_is_told_listed_and_can_be_removed() {
    let (mut case, _) = at(AgentAccess::OwnBranch);
    let agent = worked(&case, "echo work > work.txt");
    let copy = case.worktree(&agent);
    let locked = Locked::new(&case, &copy.join(".git/info/second"));
    let tree = case.caps.diff(PLUGIN, agent.id.clone(), 0);
    let tree = tree.expect("a diff").tree;
    case.caps
        .accept(PLUGIN, agent.id.clone(), tree, "agent: work".into())
        .expect("accepted");
    case.caps
        .remove(PLUGIN, agent.id.clone())
        .expect("removed for good");
    case.caps.leaving.wait();
    let [left] = asides(&case, &agent).try_into().expect("one folder");
    assert!(left.starts_with(case.project.join(PLACES[1])), "{left:?}");
    assert_eq!(told(&case, &left), 1);
    assert_eq!(listed(&case), [name(&left)]);
    assert!(removed(&case, &name(&left)).is_err());
    restart(&mut case);
    assert_eq!(told(&case, &left), 1, "told once");
    assert_eq!(listed(&case), [name(&left)]);
    drop(locked);
    removed(&case, &name(&left)).expect("removed");
    assert!(!left.exists());
    fs::create_dir(&left).expect("the owner's folder");
    restart(&mut case);
    assert!(left.exists());
}

/// The git folder an earlier raise put away leaves the agent's admin folder in one step, whatever
/// is in it, and is deleted afterwards. What stays of it is told and listed.
#[cfg(target_os = "macos")]
#[test]
fn an_earlier_git_folder_is_moved_out_and_what_stays_of_it_is_told_and_listed() {
    let (mut case, saved) = at(AgentAccess::OwnBranch);
    let agent = worked(&case, "echo work > work.txt");
    let admin = case.project.join(".git/worktrees").join(&agent.id);
    let earlier = admin.join("raise-0123456789abcdef");
    let others = ["raise-1", "raise-0123456789abcdeX"].map(|name| admin.join(name));
    for other in &others {
        fs::create_dir(other).expect("a folder");
    }
    let locked = Locked::new(&case, &earlier.join(".git/second"));
    raise(&case, &saved);
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("started again");
    assert!(!earlier.exists(), "it is out of the admin folder");
    assert!(others.iter().all(|other| other.exists()));
    case.caps.leaving.wait();
    let [left] = asides(&case, &agent).try_into().expect("one folder");
    assert_eq!(told(&case, &left), 1);
    assert_eq!(listed(&case), [name(&left)]);
    drop(locked);
    restart(&mut case);
    assert!(!left.exists());
}

/// Opens an entry, so that what is set on it next does not shut out what is set after it, and
/// gives it an access list, a mode and a lock where they are named.
#[cfg(target_os = "macos")]
fn shut(path: &Path, list: Option<&str>, mode: bool, lock: bool) {
    use std::os::fd::AsFd as _;
    let open = fs::File::open(path).expect("a handle");
    if let Some(list) = list {
        ran("/bin/chmod", &["+a", list], path);
    }
    if mode {
        rustix::fs::fchmod(&open, rustix::fs::Mode::empty()).expect("a mode");
    }
    if lock {
        crazyagent_macos_fs::set_flags(open.as_fd(), 0x2).expect("a lock");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_folder_locked_against_its_own_move_is_set_aside_whole() {
    const ALL: &str = "everyone deny list,search,add_file,add_subdirectory,delete_child,delete,readattr,writeattr,readextattr,writeextattr,readsecurity,writesecurity,chown";
    for (list, mode, lock) in [
        (None, false, true),
        (None, true, false),
        (None, true, true),
        (Some("everyone deny delete"), false, false),
        (Some("everyone deny search"), false, false),
        (Some(ALL), false, false),
        (Some(ALL), true, true),
    ] {
        let state = tempfile::tempdir().expect("a folder");
        let held = tempfile::tempdir().expect("a folder");
        let place = held.path().canonicalize().expect("its place");
        let folder = place.join("ag-1");
        fs::create_dir(&folder).expect("a folder");
        fs::write(folder.join("work"), "work").expect("a file");
        shut(&folder, list, mode, lock);
        let what = format!("{list:?} {mode} {lock}");
        let leaving = super::Leaving::new(state.path(), state.path());
        let aside = leaving
            .set_aside(&folder, &place, "ag-1", None)
            .expect(&what);
        let aside = aside.expect("a folder");
        assert!(!folder.exists(), "{what}");
        let work = fs::read_to_string(aside.join("work"));
        assert_eq!(work.expect("the work"), "work", "{what}");
        leaving.remove(&aside).expect("removed");
        assert!(!aside.exists(), "{what}");
    }
}
