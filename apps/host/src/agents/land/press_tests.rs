use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use sdk::Refusal;
use sdk::generated::agents::{Agent, Provide as _};

use super::super::ignored::Ignored;
use super::super::removal::tests::in_the_midst;
use super::super::settle_tests::leftovers;
use super::super::steps::{acting, listing_runs};
use super::tests::{
    ALL, ENDLESS, LOOK, NOT_KEPT, READING, SOON, changed, code, read, sparse, unkept,
};
use super::{beside, large};
use crate::agents::AgentCaps;
use crate::agents::tests::{Case, PLUGIN, finished, git, shown};

/// The most git runs one press may take, however many large files there are.
const RUNS_MAX: usize = 20;

fn press(case: &Case, agent: &Agent, files: Option<&[String]>) -> Result<(), Refusal> {
    let id = agent.id.clone();
    match files {
        None => case.caps.discard(PLUGIN, id, String::new()),
        Some(files) => {
            let files = files.to_vec();
            case.caps.discard_without(PLUGIN, id, String::new(), files)
        }
    }
}

/// Where the first large file is out of the copy.
const MIDDLE: &str = "large file out";

#[test]
fn others_are_looked_at_in_the_middle_of_a_press_and_changed_after_it() {
    let (case, agent, _, copy) = changed();
    sparse(&copy.join("sub/endless.bin"), 1 << 40);
    let others = [finished(&case), finished(&case)];
    let tree = shown(&case, &others[1]);
    let look = || {
        case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
        assert_eq!(shown(&case, &others[1]), tree);
    };
    let change = || {
        let [stopped, discarded] = others.each_ref().map(|agent| agent.id.clone());
        case.caps.stop(PLUGIN, stopped).expect("stopped");
        case.start().expect("started");
        let done = case.caps.discard(PLUGIN, discarded, tree.clone());
        done.expect("discarded");
    };
    let done = || press(&case, &agent, None);
    let (pressed, ()) = in_the_midst(&case, MIDDLE, done, look, change);
    assert_eq!(code(pressed), NOT_KEPT);
}

#[test]
fn a_copy_that_is_being_discarded_is_not_read_and_is_whole_for_the_next_change() {
    let (case, agent, tree, copy) = changed();
    let file = copy.join("sub/endless.bin");
    sparse(&file, 1 << 40);
    let id = || agent.id.clone();
    let look = || {
        assert_eq!(code(case.caps.diff(PLUGIN, id(), 0)), READING);
        assert_eq!(code(case.caps.changes(PLUGIN, id(), 0)), READING);
    };
    let change = || {
        case.caps.stop(PLUGIN, id()).expect("nothing to stop");
        let whole = fs::metadata(&file).is_ok_and(|file| file.len() == 1 << 40);
        case.caps.update(PLUGIN, id()).expect("nothing to bring in");
        whole
    };
    let done = || press(&case, &agent, None);
    let (pressed, whole) = in_the_midst(&case, MIDDLE, done, look, change);
    assert!(whole, "the next change finds every file back");
    assert_eq!(code(pressed), NOT_KEPT);
    assert_eq!(read(&copy.join(".env")), "KEY=mine\n");
    assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
    let files = unkept(&case, &agent);
    assert_eq!(files, ["sub/endless.bin (larger than 512 MB)"]);
    press(&case, &agent, Some(&files)).expect("discarded");
    case.caps.restore(PLUGIN, id()).expect("restored");
    assert_eq!(shown(&case, &agent), tree);
}

#[test]
fn work_that_is_written_in_the_middle_of_a_press_is_not_deleted() {
    let (case, agent, _, copy) = changed();
    sparse(&copy.join("sub/endless.bin"), 1 << 40);
    assert_eq!(code(press(&case, &agent, None)), NOT_KEPT);
    let files = unkept(&case, &agent);
    assert_eq!(files, [ENDLESS]);
    let late = copy.join("late.txt");
    let late_too = late.clone();
    let act = move |point: &str| {
        if point == "copy read" {
            fs::write(&late_too, "late\n").expect("a file");
        }
    };
    let pressed = acting(act, || press(&case, &agent, Some(&files)));
    assert_eq!(code(pressed), "agents_changes_moved");
    assert_eq!(read(&late), "late\n");
    assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
    let files = unkept(&case, &agent);
    assert_eq!(files, [ENDLESS]);
    press(&case, &agent, Some(&files)).expect("discarded");
}

/// A project that tracks small files in a folder, and a stopped agent that made each endless.
fn many(count: usize) -> (Case, Agent, PathBuf) {
    let mut case = Case::new();
    case.caps.git_limits.copy_within = LOOK;
    let data = case.project.join("data");
    fs::create_dir(&data).expect("a folder");
    for at in 0..count {
        fs::write(named(&data, at), format!("small {at}\n")).expect("a file");
    }
    git(&case.project, &["add", "."]);
    git(&case.project, &["commit", "-qm", "data"]);
    let agent = finished(&case);
    let copy = case.worktree(&agent);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    for at in 0..count {
        sparse(&named(&copy.join("data"), at), 1 << 40);
    }
    (case, agent, copy)
}

fn named(folder: &Path, at: usize) -> PathBuf {
    folder.join(format!("{at:05}.bin"))
}

#[test]
fn many_large_files_take_no_more_git_runs_than_one() {
    for count in [1, 100, 5_000] {
        let (case, agent, copy) = many(count);
        let began = Instant::now();
        let (pressed, runs) = listing_runs(|| press(&case, &agent, None));
        let took = began.elapsed();
        assert_eq!(code(pressed), NOT_KEPT);
        assert!(runs.len() <= RUNS_MAX, "{count} files: {} runs", runs.len());
        assert!(took < SOON, "{count} files: {took:?}");
        let data = copy.join("data");
        assert_eq!(fs::read_dir(&data).expect("a folder").count(), count);
        let last = fs::metadata(named(&data, count - 1)).expect("the file");
        assert_eq!(last.len(), 1 << 40);
        let whole = gone_on(&case, &agent);
        assert!(whole || count > 100, "{count} files took too long to move");
        let restored = case.caps.restore(PLUGIN, agent.id.clone());
        restored.expect("restored");
        let small = format!("small {}\n", count - 1);
        assert_eq!(read(&named(&data, count - 1)), small);
    }
}

/// Goes on without what is listed, read anew each time it is another list, as it is when a busy
/// machine moves fewer files in time. Output: whether the changes beside the files were kept.
fn gone_on(case: &Case, agent: &Agent) -> bool {
    for _ in 0..3 {
        let files = unkept(case, agent);
        match press(case, agent, Some(&files)) {
            Ok(()) => return files[0] != ALL,
            refused => assert_eq!(code(refused), NOT_KEPT),
        }
    }
    panic!("the list never stays the same");
}

#[test]
fn a_copy_is_read_beside_thousands_of_large_files() {
    let (case, agent, copy) = many(5_000);
    let record = AgentCaps::record(&case.caps.held(), &agent.id).expect("a record");
    let ignored = Ignored::open(&record).expect("its files");
    let files = large(&ignored.copy, || false);
    assert_eq!(files.len(), 5_000);
    let repository = case.caps.git(&record.root);
    let long = Duration::from_secs(600);
    let (part, seen) = repository.within(long, || {
        beside(&repository, &record, &ignored, &files, None)
    });
    let Ok(seen) = seen else {
        panic!("the copy was not read");
    };
    assert!(part.is_some());
    let changed = git(&copy, &["diff", "--name-status", "HEAD", &seen.tree]);
    let made = "A\tadded.txt\nM\tkept.txt\nA\ttask.json";
    assert_eq!(changed.trim(), made, "and every large file as last read");
    case.caps.back(&ignored, &record);
    assert_eq!(large(&ignored.copy, || false).len(), 5_000);
}

#[test]
fn more_large_files_than_are_moved_stand_for_every_change() {
    let (case, agent, copy) = many(10_001);
    let moves = |point: &str| assert_ne!(point, "large file out");
    let pressed = acting(moves, || press(&case, &agent, None));
    assert_eq!(code(pressed), NOT_KEPT);
    let files = unkept(&case, &agent);
    let line = "10001 files in data/ (larger than 512 MB)";
    assert_eq!(files, [ALL, line]);
    press(&case, &agent, Some(&files)).expect("discarded");
    assert!(!copy.exists());
}

/// Waits until a time has gone by.
fn waited(long: Duration) {
    let (_still, never) = mpsc::channel::<()>();
    assert!(never.recv_timeout(long).is_err());
}

#[test]
fn the_check_before_a_discard_and_the_files_beside_it_share_one_limit() {
    for readable in [true, false] {
        let (mut case, agent, tree, copy) = changed();
        let mut files = Vec::new();
        if !readable {
            sparse(&copy.join("sub/endless.bin"), 1 << 40);
            assert_eq!(code(press(&case, &agent, None)), NOT_KEPT);
            files = unkept(&case, &agent);
            assert_eq!(files, [ENDLESS]);
        }
        case.caps.git_limits.copy_within = Duration::from_secs(3);
        let within = case.caps.git_limits.copy_within;
        let act = move |point: &str| {
            if point == "copy checked" {
                waited(within);
            }
        };
        let id = agent.id.clone();
        let pressed = acting(act, || match readable {
            true => case.caps.discard(PLUGIN, id, tree),
            false => press(&case, &agent, Some(&files)),
        });
        assert_eq!(code(pressed), NOT_KEPT, "{readable}");
        assert_eq!(read(&copy.join(".env")), "KEY=mine\n");
        assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
    }
}
