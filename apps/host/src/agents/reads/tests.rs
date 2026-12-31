use std::fs;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use sdk::Refusal;
use sdk::generated::agents::{Agent, ChangeList, Diff, Provide};

use super::super::tests::{Case, PLUGIN};
use super::super::{AgentCaps, SEQ};
use super::{AT_ONCE_MAX, Files, READING, Reading, Want};
use crate::agents::git::PACKS_MAX;
use crate::poll_support::poll_until;

const SOON: Duration = Duration::from_millis(50);

fn ready() -> (Case, Agent) {
    let case = Case::new();
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    (case, agent)
}

fn diff(caps: &AgentCaps, agent: &Agent, after: u32) -> Result<Diff, Refusal> {
    caps.diff(PLUGIN, agent.id.clone(), after)
}

fn changes(caps: &AgentCaps, agent: &Agent) -> Result<ChangeList, Refusal> {
    caps.changes(PLUGIN, agent.id.clone(), 0)
}

/// How many git runs a piece of work starts.
fn runs<T>(work: impl FnOnce() -> T) -> (u64, T) {
    let before = SEQ.load(Ordering::SeqCst);
    let done = work();
    (SEQ.load(Ordering::SeqCst) - before, done)
}

fn still_reading<T: std::fmt::Debug>(answer: Result<T, Refusal>) {
    let code = READING.to_owned();
    assert_eq!(answer.expect_err("still read"), Refusal::Failed { code });
}

/// The git runs a read has beside those of the first one: it goes on from what that staged and lists
/// what git does not ignore by then.
const LISTED: u64 = 1;

#[test]
fn a_long_read_says_so_holds_nothing_up_and_is_shared_by_all_who_wait() {
    let (mut case, agent) = ready();
    case.caps.answer_within = SOON;
    let caps = &case.caps;
    let busy: Vec<_> = (0..AT_ONCE_MAX).map(|_| caps.reads.turn()).collect();
    let (started, ()) = runs(|| {
        still_reading(diff(caps, &agent, 0));
        still_reading(changes(caps, &agent));
        still_reading(diff(caps, &agent, 0));
        assert_eq!(caps.counts(PLUGIN).expect("counts").items.len(), 1);
        let listed = caps.list(PLUGIN, "p1".into(), 0).expect("a list");
        assert_eq!(listed.items.len(), 1);
    });
    assert_eq!(started, 0, "no git runs before its turn");
    drop(busy);
    let mut read = None;
    let (started, found) = runs(|| {
        poll_until(std::time::Instant::now() + Duration::from_secs(60), || {
            read = diff(caps, &agent, 0).ok();
            read.is_some()
        })
    });
    assert!(found, "the read goes on to its end");
    let one_read = started;
    let (again, listed) = runs(|| changes(caps, &agent).expect("the same read"));
    assert_eq!(again, 0, "the files come from the read of the lines");
    assert_eq!(listed.total, read.expect("read").total);
    case.caps.answer_within = Duration::from_secs(60);
    let (next, _) = runs(|| diff(&case.caps, &agent, 0).expect("a read of its own"));
    let next = next - LISTED;
    assert_eq!(next + 2, one_read, "all who waited had one read");
}

#[test]
fn the_files_are_given_before_their_lines_are_read() {
    let reading = Reading::default();
    assert_eq!(reading.found(Want::Files, SOON).err(), Some(READING));
    let ends = Files {
        from: "a".into(),
        to: "b".into(),
        tree: "b".into(),
        listed: Vec::new(),
    };
    reading.listed(Ok(Arc::new(ends)));
    let files = reading.found(Want::Files, Duration::from_secs(60));
    assert!(files.is_ok_and(|found| found.patch.is_none()));
    assert_eq!(reading.found(Want::Lines, SOON).err(), Some(READING));
    reading.end(Ok(Arc::new(b"lines".to_vec())));
    let lines = reading.found(Want::Lines, SOON).expect("the lines").patch;
    assert_eq!(lines, Some(Ok(Arc::new(b"lines".to_vec()))));
}

#[test]
fn files_that_stayed_the_same_are_not_compared_again() {
    let (case, agent) = ready();
    let (all, first) = runs(|| diff(&case.caps, &agent, 0).expect("the first read"));
    let (again, second) = runs(|| diff(&case.caps, &agent, 0).expect("the second read"));
    let again = again - LISTED;
    assert_eq!((all, again), (5, 3), "the list and the patch are kept");
    assert_eq!(first, second);
    fs::write(case.worktree(&agent).join("late.txt"), "late\n").expect("a late file");
    let (all, third) = runs(|| diff(&case.caps, &agent, 0).expect("the third read"));
    assert_eq!((all - LISTED, third.total), (5, first.total + 1));
}

#[test]
fn a_later_page_and_a_closed_change_start_no_git() {
    let (case, agent) = ready();
    let first = diff(&case.caps, &agent, 0).expect("the first page");
    let (started, second) = runs(|| diff(&case.caps, &agent, 1).expect("the second page"));
    assert_eq!((started, &second.tree), (0, &first.tree));
    let accepted = case
        .caps
        .accept(PLUGIN, agent.id.clone(), first.tree, "work".into());
    accepted.expect("accepted");
    diff(&case.caps, &agent, 0).expect("the closed change");
    let (started, closed) = runs(|| diff(&case.caps, &agent, 0).expect("the closed change"));
    assert_eq!((started, closed.tree.as_str()), (0, ""));
}

#[test]
fn each_file_names_the_page_its_lines_start_at() {
    let (case, agent) = ready();
    let long: String = (0..2000).map(|at| format!("line {at}\n")).collect();
    fs::write(case.worktree(&agent).join("before.txt"), long).expect("a long file");
    diff(&case.caps, &agent, 0).expect("the lines are read");
    let listed = changes(&case.caps, &agent).expect("the files").files;
    let found: Vec<_> = listed
        .iter()
        .map(|file| {
            let part = file.part.expect("its lines can be shown");
            let page = diff(&case.caps, &agent, part).expect("the page");
            let shown = page.files[0].new_path.clone().expect("a path");
            assert!(page.lines.starts_with(b"@.@@"), "{part}");
            (file.path.clone(), shown)
        })
        .collect();
    assert_eq!(found.len(), 4);
    assert!(found.iter().all(|(path, shown)| path == shown), "{found:?}");
    let huge = "text of a line\n".repeat(400_000);
    fs::write(case.worktree(&agent).join("huge.txt"), huge).expect("a huge file");
    diff(&case.caps, &agent, 0).expect("the names are read");
    let listed = changes(&case.caps, &agent).expect("the files").files;
    assert!(listed.iter().all(|file| file.part.is_none()));
}

#[test]
fn a_change_of_a_copy_waits_for_the_read_of_it_and_no_read_starts_meanwhile() {
    let (mut case, agent) = ready();
    case.caps.answer_within = SOON;
    let caps = &case.caps;
    let changing = caps.reads.changing(Some(&agent.id));
    still_reading(diff(caps, &agent, 0));
    drop(changing);
    let busy: Vec<_> = (0..AT_ONCE_MAX).map(|_| caps.reads.turn()).collect();
    still_reading(diff(caps, &agent, 0));
    std::thread::scope(|scope| {
        let removed = scope.spawn(|| caps.reads.changing(Some(&agent.id)).is_ok());
        still_reading(diff(caps, &agent, 0));
        assert!(!removed.is_finished(), "the read is still open");
        drop(busy);
        assert!(removed.join().expect("the change went on"));
    });
}

#[test]
fn a_change_waits_for_a_long_read_of_its_own_copy_and_not_for_one_of_another() {
    let (mut case, agent) = ready();
    let reads = Arc::get_mut(&mut case.caps.reads).expect("no read runs");
    reads.others_within = SOON;
    let file = fs::File::create(case.worktree(&agent).join("endless.bin")).expect("a file");
    file.set_len(1 << 40).expect("longer than git reads");
    let caps = &case.caps;
    let soon = || std::time::Instant::now() + Duration::from_secs(2);
    std::thread::scope(|scope| {
        let read = scope.spawn(|| caps.change_files(&agent.id).is_ok());
        let said = || super::lock(&caps.reads.doors).of.contains(&agent.id);
        assert!(poll_until(soon() + Duration::from_secs(30), said));
        assert!(caps.reads.changing(Some("another")).is_ok());
        assert!(caps.reads.changing(None).is_err(), "a read is open");
        let own = scope.spawn(|| caps.reads.changing(Some(&agent.id)).is_ok());
        assert!(!poll_until(soon(), || own.is_finished()));
        assert!(caps.reads.changing(Some("another")).is_ok());
        file.set_len(0).expect("an end");
        assert!(own.join().expect("the change went on"));
        assert!(!read.join().expect("the read ended"));
    });
}

#[test]
fn a_change_is_staged_as_one_pack_until_the_project_has_many() {
    let (case, agent) = ready();
    let objects = case.project.join(".git/objects");
    let packs = || {
        let found = fs::read_dir(objects.join("pack")).expect("the packs");
        found
            .filter(|entry| {
                let entry = entry.as_ref().expect("a pack");
                entry.path().extension().is_some_and(|end| end == "pack")
            })
            .count()
    };
    let stage = |word: &str| {
        let copy = case.worktree(&agent);
        for at in 0..3 {
            fs::write(
                copy.join(format!("{word}{at}.txt")),
                format!("{word} {at}\n"),
            )
            .expect("new");
        }
        fs::write(copy.join(format!("{word}.dos")), format!("{word}\r\n")).expect("new");
        let held = case.caps.held();
        let record = AgentCaps::record(&held, &agent.id).expect("the agent");
        let git = case.caps.git(&record.root);
        AgentCaps::staged(&git, &AgentCaps::lease(&record)).expect("staged")
    };
    let before = packs();
    fs::write(case.worktree(&agent).join(".gitattributes"), "*.dos text\n").expect("written");
    let tree = stage("few");
    assert_eq!(packs(), before + 1, "one pack");
    for at in packs()..PACKS_MAX {
        fs::write(objects.join(format!("pack/none{at}.pack")), b"").expect("a pack");
    }
    fs::remove_file(case.worktree(&agent).join("few0.txt")).expect("gone");
    assert_ne!(stage("many"), tree);
    assert_eq!(packs(), PACKS_MAX, "no further pack");
}
