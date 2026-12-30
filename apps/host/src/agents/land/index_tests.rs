use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sdk::generated::agents::{Agent, Provide};
use serde_json::{Value, json};

use super::moved_tests::stopped;
use super::only_copy_tests::once;
use super::putback_tests::{accept, finished, on_disk, put, undo};
use super::settle_tests::{activity, head, leftovers, stopped_at};
use super::steps::acting;
use crate::agents::tests::{Case, PLUGIN, git};
use crate::editor::git_shim::OwnGit as _;
use crate::git_publish::editor::EditorGit;

#[test]
fn a_new_file_swapped_before_it_is_moved_in_stops_the_change() {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    put(&copy, "new.txt", "the agent's\n");
    let before = on_disk(&case.project);
    let own = case.project.join(".crazyagent");
    let (swap, swapped) = once("listed", move || {
        for entry in fs::read_dir(&own).expect("the folder") {
            let folder = entry.expect("an entry").path();
            if folder.join("new.txt").exists() && folder.join("kept.txt").exists() {
                put(&folder, "other", "not what was read\n");
                fs::rename(folder.join("other"), folder.join("new.txt")).expect("swapped");
            }
        }
    });
    let head = git(&case.project, &["rev-parse", "HEAD"]);
    let refused = acting(swap, || accept(&case, &agent));
    assert!(swapped.get());
    assert_eq!(refused, Err("agents_new_files_changed".into()));
    assert_eq!(on_disk(&case.project), before);
    assert_eq!(git(&case.project, &["rev-parse", "HEAD"]), head);
    accept(&case, &agent).expect("accepted the next time");
}

#[test]
fn a_lock_taken_away_before_the_branch_moves_stops_the_change() {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    let before = on_disk(&case.project);
    let lock = case.project.join(".git/index.lock");
    let (take, taken) = once("indexed", move || {
        fs::remove_file(&lock).expect("taken away")
    });
    let refused = acting(take, || accept(&case, &agent));
    assert!(taken.get());
    assert_eq!(refused, Err("agents_index_lock_taken".into()));
    assert_eq!(on_disk(&case.project), before);
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
    accept(&case, &agent).expect("accepted the next time");
}

#[test]
fn an_index_that_could_not_be_written_is_said_and_told() {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    let git_folder = case.project.join(".git");
    let (take, taken) = once("moved", move || {
        fs::remove_file(git_folder.join("index.lock")).expect("taken away");
        fs::write(git_folder.join("index.lock"), "theirs").expect("another git's");
    });
    let answer = acting(take, || accept(&case, &agent));
    assert!(taken.get());
    assert_eq!(answer, Err("agents_index_left_old".into()));
    let lock = case.project.join(".git/index.lock");
    assert_eq!(fs::read_to_string(&lock).expect("still there"), "theirs");
    fs::remove_file(lock).expect("released");
    let rows: BTreeMap<_, _> = activity(&case).into_iter().collect();
    assert!(rows.contains_key("accepted"), "{rows:?}");
    assert!(
        rows["index_left"].contains("git reset -- followed by"),
        "{rows:?}"
    );
    git(&case.project, &["reset", "-q"]);
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
}

#[test]
fn a_lock_of_another_git_is_not_taken_by_the_owners_commit() {
    let case = Case::new();
    put(&case.project, "mine.txt", "mine\n");
    let git_folder = case.project.join(".git");
    let (take, taken) = once("moved", move || {
        fs::remove_file(git_folder.join("index.lock")).expect("taken away");
        fs::write(git_folder.join("index.lock"), "theirs").expect("another git's");
    });
    let commit = || {
        case.caps
            .commit_owner_files(PLUGIN, "p1".into(), "mine".into())
    };
    let answer = acting(take, commit);
    assert!(taken.get());
    assert!(
        format!("{answer:?}").contains("agents_index_left_old"),
        "{answer:?}"
    );
    let lock = case.project.join(".git/index.lock");
    assert_eq!(fs::read_to_string(lock).expect("still there"), "theirs");
}

#[test]
fn a_file_changed_in_the_second_it_was_staged_in_goes_into_the_owners_commit() {
    let case = Case::new();
    git(&case.project, &["config", "core.checkStat", "minimal"]);
    git(&case.project, &["config", "core.trustctime", "false"]);
    let then = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let dated = |path: &str| {
        let file = fs::File::options()
            .write(true)
            .open(case.project.join(path));
        file.expect("open").set_modified(then).expect("its time");
    };
    put(&case.project, "mine.txt", "1\n");
    dated("mine.txt");
    git(&case.project, &["add", "mine.txt"]);
    git(&case.project, &["commit", "-q", "-m", "one"]);
    put(&case.project, "mine.txt", "2\n");
    dated("mine.txt");
    dated(".git/index");
    let done = case
        .caps
        .commit_owner_files(PLUGIN, "p1".into(), "mine".into());
    done.expect("committed");
    let kept = git(&case.project, &["show", "HEAD:mine.txt"]);
    assert_eq!(kept.trim(), "2");
}

/// Leaves what git leaves when it is ended while it moves a branch, at a point of a landing
/// that then stops as a killed host does. Inputs: the point, what the lock on HEAD holds and
/// how long before it was made. Output: the case, its agent and the lock on HEAD.
fn with_head_lock(moment: &str, holds: &str, age: Duration) -> (Case, Agent, PathBuf) {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    let (points, _) = stopped_at(usize::MAX, || accept(&case, &agent));
    case.caps.undo(PLUGIN, agent.id.clone()).expect("undone");
    let number = points.iter().position(|point| *point == moment);
    let number = number.expect("a point") + 1;
    stopped_at(number, || accept(&case, &agent));
    let git_folder = case.project.join(".git");
    let lists = fs::read_dir(case.state_root().join("landings")).expect("lists");
    let lists = lists.map(|entry| entry.expect("an entry").path());
    let list = lists.last().expect("a list");
    let list: Value = serde_json::from_slice(&fs::read(list).expect("read")).expect("a list");
    let new = list["new"].as_str().expect("a commit");
    if moment == "indexed" {
        let branch = git_folder.join("refs/heads/main.lock");
        fs::write(branch, format!("{new}\n")).expect("the branch's lock");
    }
    let lock = git_folder.join("HEAD.lock");
    fs::write(&lock, holds).expect("the lock on HEAD");
    let made = SystemTime::now() - age;
    let file = fs::File::options().write(true).open(&lock).expect("open");
    file.set_modified(made).expect("its time");
    (case, agent, lock)
}

#[test]
fn a_lock_on_head_our_own_git_left_when_it_was_ended_goes_at_the_next_start() {
    for moment in ["indexed", "moved"] {
        let (mut case, agent, lock) = with_head_lock(moment, "", Duration::ZERO);
        case.caps = case.restarted();
        assert!(!lock.exists(), "{moment}");
        assert_eq!(accept(&case, &agent).is_ok(), moment == "indexed");
        case.caps.undo(PLUGIN, agent.id).expect("undone");
    }
}

#[test]
fn a_lock_on_head_that_cannot_be_read_at_a_start_goes_at_the_next_try() {
    let (mut case, agent, lock) = with_head_lock("moved", "", Duration::ZERO);
    let rights = |mode| fs::set_permissions(&lock, fs::Permissions::from_mode(mode));
    rights(0).expect("shut");
    case.caps = case.restarted();
    assert!(lock.exists());
    rights(0o644).expect("open");
    case.caps.undo(PLUGIN, agent.id).expect("undone");
    assert!(!lock.exists());
}

#[test]
fn a_lock_on_head_of_another_git_stays() {
    let (mut case, _, lock) = with_head_lock("moved", "ref: refs/heads/x\n", Duration::ZERO);
    case.caps = case.restarted();
    assert!(lock.exists());
}

#[test]
fn a_lock_on_head_stays_while_the_host_runs() {
    let (case, agent, lock) = with_head_lock("moved", "", Duration::ZERO);
    let _ = accept(&case, &agent);
    let left = leftovers(&case)
        .into_iter()
        .map(|path| path.file_name().map(ToOwned::to_owned));
    assert_eq!(left.collect::<Vec<_>>(), [Some("HEAD.lock".into())]);
    assert!(lock.exists());
}

/// Only there does an older time of change also move the time a file was made.
#[cfg(target_os = "macos")]
#[test]
fn an_older_lock_on_head_stays() {
    let hour = Duration::from_secs(3600);
    let (mut case, _, lock) = with_head_lock("moved", "", hour);
    case.caps = case.restarted();
    assert!(lock.exists());
}

#[test]
fn an_accept_and_a_commit_from_the_editor_wait_for_each_other() {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    let root = case.project.clone();
    let editor = EditorGit::over(Box::new(move |_| Some(root.clone())));

    let commit = editor.hold("p1").expect("held for the editor's commit");
    let before = on_disk(&case.project);
    assert_eq!(accept(&case, &agent), Err("agents_index_locked".into()));
    assert_eq!(on_disk(&case.project), before);
    drop(commit);

    let during = EditorGit::over({
        let root = case.project.clone();
        Box::new(move |_| Some(root.clone()))
    });
    let (during, tried) = once("indexed", move || {
        let busy = during
            .hold("p1")
            .map(|_| ())
            .expect_err("the accept holds it");
        assert!(busy.contains("Another git process seems to be running"));
    });
    acting(during, || accept(&case, &agent)).expect("accepted");
    assert!(tried.get());
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
    drop(editor.hold("p1").expect("free again"));
    assert!(!case.project.join(".git/index.lock").exists());
}

type Touch = fn(&Path);

/// What another program does to a lock.
const TOUCHES: [(&str, Touch); 2] = [
    ("more bytes", |lock| {
        let file = fs::File::options().append(true).open(lock);
        let written = file.and_then(|mut file| std::io::Write::write_all(&mut file, b"more"));
        written.expect("written to");
    }),
    ("another name", |lock| {
        fs::hard_link(lock, lock.with_file_name("second-name")).expect("a second name");
    }),
];

/// The bytes of a project's index.
fn index(case: &Case) -> Vec<u8> {
    fs::read(case.project.join(".git/index")).expect("the index")
}

#[test]
fn a_change_whose_lock_is_not_as_it_was_written_stops_before_the_branch_moves() {
    for (what, touch) in TOUCHES {
        let case = Case::new();
        let (agent, copy) = finished(&case);
        put(&copy, "kept.txt", "the agent's\n");
        let before = (on_disk(&case.project), index(&case), head(&case));
        let lock = case.project.join(".git/index.lock");
        let (touches, touched) = once("indexed", move || touch(&lock));
        let refused = acting(touches, || accept(&case, &agent));
        assert!(touched.get());
        assert_eq!(refused, Err("agents_index_lock_taken".into()), "{what}");
        let after = (on_disk(&case.project), index(&case), head(&case));
        assert!(after == before, "{what}");
        assert_eq!(leftovers(&case), Vec::<PathBuf>::new(), "{what}");
        accept(&case, &agent).expect("accepted the next time");
    }
}

#[test]
fn a_lock_that_is_not_as_it_was_written_never_becomes_the_index() {
    for (what, touch) in TOUCHES {
        for own in [false, true] {
            let case = Case::new();
            let (agent, copy) = finished(&case);
            put(&copy, "kept.txt", "the agent's\n");
            if own {
                put(&case.project, "mine.txt", "mine\n");
            }
            let (before, on) = (index(&case), head(&case));
            let lock = case.project.join(".git/index.lock");
            let (touches, touched) = once("moved", move || touch(&lock));
            let answer = acting(touches, || match own {
                true => case
                    .caps
                    .commit_owner_files(PLUGIN, "p1".into(), "mine".into())
                    .map(drop)
                    .map_err(super::putback_tests::code),
                false => accept(&case, &agent).map(drop),
            });
            assert!(touched.get());
            assert_eq!(answer, Err("agents_index_left_old".into()), "{what} {own}");
            assert_ne!(head(&case), on, "{what} {own}");
            assert!(index(&case) == before, "{what} {own}");
            assert_eq!(leftovers(&case), Vec::<PathBuf>::new(), "{what} {own}");
        }
    }
}

#[test]
fn the_projects_index_keeps_its_mode() {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    let index = case.project.join(".git/index");
    let mode = || fs::metadata(&index).expect("the index").mode() & 0o777;
    for wanted in [0o640, 0o644] {
        fs::set_permissions(&index, fs::Permissions::from_mode(wanted)).expect("its mode");
        accept(&case, &agent).expect("accepted");
        assert_eq!(mode(), wanted);
        undo(&case, &agent).expect("undone");
        assert_eq!(mode(), wanted);
    }
}

/// How far a change of the version that made its lock under a name of its own came before it
/// moved a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Came {
    Listed,
    Made,
    Named,
    Locked,
}

#[test]
fn a_change_an_earlier_version_stopped_before_it_moved_a_file_is_taken_back() {
    for undoing in [false, true] {
        for came in [Came::Listed, Came::Made, Came::Named, Came::Locked] {
            let stopped = stopped(undoing, "noted");
            let git_folder = stopped.case.project.join(".git");
            for left in leftovers(&stopped.case) {
                if left.extension().is_some_and(|end| end == "lock") {
                    fs::remove_file(left).expect("removed");
                }
            }
            let mut list = stopped.named();
            let name = list["name"].as_str().expect("a name").to_owned();
            let own = git_folder.join(format!("crazyagent-owner-{name}.lock"));
            list["lock"] = Value::Null;
            if came >= Came::Made {
                let private = format!("worktrees/crazyagent-owner-{name}");
                fs::create_dir_all(git_folder.join(private)).expect("the private folder");
                fs::File::create_new(&own).expect("its lock");
            }
            if came >= Came::Named {
                let about = fs::metadata(&own).expect("its lock");
                let made = about.created().expect("a time");
                let made = made.duration_since(SystemTime::UNIX_EPOCH).expect("since");
                list["lock"] = json!({
                    "device": about.dev(),
                    "number": about.ino(),
                    "made": [made.as_secs(), made.subsec_nanos()],
                });
            }
            if came >= Came::Locked {
                fs::rename(&own, git_folder.join("index.lock")).expect("locked");
            }
            fs::write(&stopped.list, list.to_string()).expect("the list");
            stopped.taken_back(&format!("{came:?} undoing {undoing}"));
        }
    }
}

#[test]
fn a_stopped_change_whose_lock_was_written_to_keeps_the_older_index_and_says_so() {
    for undoing in [false, true] {
        for (what, touch) in TOUCHES {
            let mut stopped = stopped(undoing, "moved");
            let told = format!("{what} undoing {undoing}");
            let list = stopped.named();
            let lock = list["lock"].as_object().expect("the lock").keys();
            assert_eq!(lock.collect::<Vec<_>>(), ["made", "number"]);
            let project = stopped.case.project.clone();
            let before = (index(&stopped.case), head(&stopped.case), on_disk(&project));
            touch(&project.join(".git/index.lock"));
            stopped.case.caps = stopped.case.restarted();
            let after = (index(&stopped.case), head(&stopped.case), on_disk(&project));
            assert!(after == before, "{told}");
            assert_eq!(leftovers(&stopped.case), Vec::<PathBuf>::new(), "{told}");
            let rows = activity(&stopped.case);
            assert!(rows.iter().any(|(kind, _)| kind == "index_left"), "{told}");
        }
    }
}

#[test]
fn a_change_whose_branch_moved_is_finished_however_often_the_host_is_stopped() {
    for undoing in [false, true] {
        for (what, touch) in TOUCHES {
            let mut stopped = stopped(undoing, "moved");
            let told = format!("{what} undoing {undoing}");
            let project = stopped.case.project.clone();
            let before = (index(&stopped.case), head(&stopped.case), on_disk(&project));
            touch(&project.join(".git/index.lock"));
            let (passed, ended) = stopped_at(1, || stopped.case.restarted());
            assert!(ended.is_none(), "{told}");
            assert_eq!(passed, ["told"], "{told}");
            stopped.case.caps = stopped.case.restarted();
            let after = (index(&stopped.case), head(&stopped.case), on_disk(&project));
            assert!(after == before, "{told}");
            assert_eq!(leftovers(&stopped.case), Vec::<PathBuf>::new(), "{told}");
            let rows = activity(&stopped.case);
            for kind in ["index_left", "landing_finished"] {
                assert!(rows.iter().any(|(name, _)| name == kind), "{told} {kind}");
            }
        }
    }
}

/// A program that, whenever it is told to, keeps every new file at its patterns open and gives
/// it one more name, and that at the end writes into what it kept and says how much that is.
#[cfg(target_os = "macos")]
const KEEPER: &str = r#"
$| = 1;
my $kept = ".git/kept";
mkdir($kept);
unlink(glob("$kept/*"));
my @held;
sub keep { open(my $each, ">>", $_[0]) or return; push(@held, $each); }
sub files { return grep { -f $_ } map { glob($_) } @ARGV; }
my %seen = map { $_ => 1 } files();
while (my $word = <STDIN>) {
  if ($word eq "write\n") {
    keep($_) for glob("$kept/*");
    syswrite($_, "more") for @held;
    print scalar(@held), "\n";
    exit;
  }
  for my $name (grep { !$seen{$_} } files()) {
    link($name, "$kept/" . rand());
    keep($name);
  }
  print "done\n";
}
"#;

/// Runs [`KEEPER`] in the sandbox of an editor of the project.
#[cfg(target_os = "macos")]
struct Keeper {
    child: std::process::Child,
    answers: std::io::BufReader<std::process::ChildStdout>,
    _desk: crate::editor::git_shim::tests::Desk,
}

#[cfg(target_os = "macos")]
impl Keeper {
    fn at(case: &Case, patterns: &[&str]) -> Self {
        use std::process::Stdio;
        let held = tempfile::Builder::new()
            .prefix("ca-oi-")
            .tempdir_in(std::fs::canonicalize("/tmp").unwrap())
            .expect("a short folder");
        let project = case.project.clone();
        let desk = crate::editor::git_shim::tests::Desk::around(held, project, |_, _| Vec::new());
        let mut command = desk.command(Path::new("/usr/bin/perl"), &[]);
        command.args(["-e", KEEPER]).args(patterns);
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.spawn().expect("the program");
        let answers = std::io::BufReader::new(child.stdout.take().expect("its answers"));
        Self {
            child,
            answers,
            _desk: desk,
        }
    }

    fn tell(&mut self, word: &str) -> String {
        use std::io::{BufRead as _, Write as _};
        let input = self.child.stdin.as_mut().expect("its input");
        writeln!(input, "{word}").expect("told");
        let mut answer = String::new();
        self.answers.read_line(&mut answer).expect("an answer");
        answer.trim_end().to_owned()
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_program_of_the_editor_never_holds_a_file_the_host_puts_in_place() {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    let runs: [fn(&Case, &Agent); 3] = [
        |case, _| {
            let mine = case
                .caps
                .commit_owner_files(PLUGIN, "p1".into(), "mine".into());
            mine.expect("committed");
        },
        |case, agent| drop(accept(case, agent).expect("accepted")),
        |case, agent| undo(case, agent).expect("undone"),
    ];
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    put(&case.project, "mine.txt", "mine\n");
    for run in runs {
        let patterns = [
            ".git/*",
            ".git/worktrees/crazyagent-*/*",
            ".git/crazyagent-*/*/*",
        ];
        let keeper = Rc::new(RefCell::new(Keeper::at(&case, &patterns)));
        assert_eq!(keeper.borrow_mut().tell("look"), "done");
        let steps = Rc::new(Cell::new(0));
        let looks = {
            let (keeper, steps) = (Rc::clone(&keeper), Rc::clone(&steps));
            move |_: &str| {
                steps.set(steps.get() + 1);
                assert_eq!(keeper.borrow_mut().tell("look"), "done");
            }
        };
        acting(looks, || run(&case, &agent));
        assert!(steps.get() >= 4);
        let whole = index(&case);
        let plain = case.project.join(".git/plain");
        fs::write(&plain, "").expect("a plain file");
        assert_eq!(keeper.borrow_mut().tell("look"), "done");
        let held = keeper.borrow_mut().tell("write");
        assert_eq!(held, "2", "only the plain file and its other name");
        assert!(keeper.borrow_mut().child.wait().expect("ended").success());
        assert_eq!(fs::read_to_string(&plain).expect("written"), "moremore");
        assert!(index(&case) == whole);
        assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
        fs::remove_file(plain).expect("removed");
    }
}
