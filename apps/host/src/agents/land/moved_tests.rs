use std::collections::BTreeMap;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::PathBuf;
use std::process::Command;

use sdk::generated::agents::Agent;
use serde_json::Value;

use super::putback_tests::{Thing, accept, kept, on_disk, put, undo};
use super::settle_tests::{activity, every_kind, head, leftovers, stopped_at};
use super::steps::acting;
use crate::agents::tests::{Case, git};

/// The points of a change before its next index is whole.
const HALF: [&str; 4] = ["listed", "aside", "placed", "switched"];

/// The two ways the owner moves a branch without the index.
const WAYS: [&[&str]; 2] = [
    &["reset", "-q", "--soft"],
    &["update-ref", "refs/heads/main"],
];

/// Where the owner moves the branch while the host is stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Goes {
    /// To the commit the stopped change was to move it to.
    Exactly,
    /// To another commit that git's history alone cannot tell from a change that is done.
    Past,
}

/// A change that was stopped as a killed host does, and what the project held before it.
pub(super) struct Stopped {
    pub(super) case: Case,
    pub(super) agent: Agent,
    pub(super) before: BTreeMap<PathBuf, Thing>,
    pub(super) list: PathBuf,
}

/// Stops an accept or an undo the first time it passes a point. The owner has a file that is
/// staged and was written to after that.
pub(super) fn stopped(undoing: bool, point: &str) -> Stopped {
    let (case, agent, _copy) = every_kind();
    let run = |case: &Case, undoing: bool| match undoing {
        true => undo(case, &agent),
        false => accept(case, &agent).map(drop),
    };
    if undoing {
        run(&case, false).expect("accepted");
    }
    put(&case.project, "mine.txt", "staged only\n");
    git(&case.project, &["add", "mine.txt"]);
    put(&case.project, "mine.txt", "later text\n");
    let before = on_disk(&case.project);
    let stop = point.to_owned();
    let act = move |passed: &str| {
        if passed == stop {
            resume_unwind(Box::new("stopped"));
        }
    };
    let ran = catch_unwind(AssertUnwindSafe(|| acting(act, || run(&case, undoing))));
    assert!(ran.is_err(), "{point} is never passed");
    let lists = fs::read_dir(case.state_root().join("landings")).expect("lists");
    let mut lists = lists.map(|entry| entry.expect("a list").path());
    let list = lists.next().expect("the change's list");
    Stopped {
        case,
        agent,
        before,
        list,
    }
}

impl Stopped {
    pub(super) fn named(&self) -> Value {
        serde_json::from_slice(&fs::read(&self.list).expect("the list")).expect("a list")
    }

    /// Has the list say a stage as an older host wrote it, or none at all.
    pub(super) fn says(&self, stage: Option<&str>) {
        let mut list = self.named();
        let fields = list.as_object_mut().expect("an object");
        fields.remove("stage");
        if let Some(stage) = stage {
            fields.insert("stage".into(), stage.into());
        }
        fs::write(&self.list, list.to_string()).expect("written");
    }

    /// Moves the branch as the owner does. Output: the commit it is on then.
    fn owner_moves(&self, undoing: bool, way: &[&str], goes: Goes) -> String {
        let project = &self.case.project;
        let new = self.named()["new"].as_str().expect("a commit").to_owned();
        let to = match (goes, undoing) {
            (Goes::Exactly, _) => new,
            (Goes::Past, true) => git(project, &["rev-parse", &format!("{new}~1")]),
            (Goes::Past, false) => {
                let tree = format!("{new}^{{tree}}");
                git(project, &["commit-tree", &tree, "-p", &new, "-m", "mine"])
            }
        };
        git(project, &[way, &[to.as_str()]].concat());
        assert_eq!(head(&self.case), to);
        to
    }

    /// Starts the host again and checks that the change was taken back: every file, the
    /// owner's index and the branch are as the owner left them, and Activity says so.
    pub(super) fn taken_back(mut self, what: &str) {
        let index = self.case.project.join(".git/index");
        let (staged, on) = (fs::read(&index).expect("the index"), head(&self.case));
        let old = self.named()["old"].as_str().map(str::to_owned);
        self.case.caps = self.case.restarted();
        assert!(
            fs::read(&index).expect("the index") == staged,
            "the owner's index is another one: {what}"
        );
        assert_eq!(on_disk(&self.case.project), self.before, "{what}");
        assert_eq!(head(&self.case), on, "{what}");
        assert_eq!(leftovers(&self.case), Vec::<PathBuf>::new(), "{what}");
        assert_eq!(kept(&self.case.project).len(), 0, "{what}");
        self.staged_text_is_there(what);
        let rows = activity(&self.case);
        let told = |name: &str| rows.iter().any(|(kind, _)| kind == name);
        assert!(told("landing_undone"), "{what} {rows:?}");
        assert!(!told("landing_finished"), "{what} {rows:?}");
        let stays = rows
            .iter()
            .any(|(_, text)| text.contains("your branch stays"));
        assert_eq!(stays, Some(on) != old, "{what} {rows:?}");
    }

    pub(super) fn staged_text_is_there(&self, what: &str) {
        let git = |words: &[&str]| {
            let mut run = Command::new("git");
            let ran = run.current_dir(&self.case.project).args(words).output();
            let ran = ran.expect("git runs");
            assert!(ran.status.success(), "{what} {words:?} {ran:?}");
            String::from_utf8(ran.stdout).expect("text")
        };
        git(&["status", "--porcelain"]);
        assert_eq!(git(&["show", ":mine.txt"]), "staged only\n", "{what}");
    }
}

fn a_branch_the_owner_moved_takes_the_change_back(undoing: bool) {
    let exactly = HALF.map(|point| WAYS.map(|way| (point, way, Goes::Exactly)));
    let past = HALF.map(|point| (point, WAYS[1], Goes::Past));
    for (point, way, goes) in exactly.into_iter().flatten().chain(past) {
        let stopped = stopped(undoing, point);
        stopped.owner_moves(undoing, way, goes);
        stopped.taken_back(&format!("{point} {way:?} {goes:?}"));
    }
}

#[test]
fn an_undo_is_taken_back_when_the_owner_moved_the_branch_before_the_host_could() {
    a_branch_the_owner_moved_takes_the_change_back(true);
}

#[test]
fn an_accept_is_taken_back_when_the_owner_moved_the_branch_before_the_host_could() {
    a_branch_the_owner_moved_takes_the_change_back(false);
}

#[test]
fn a_change_half_taken_back_is_never_finished_when_the_owner_moves_the_branch() {
    for undoing in [true, false] {
        let whole = stopped(undoing, "indexed");
        let (steps, _) = stopped_at(usize::MAX, || whole.case.restarted());
        let steps = steps.iter().filter(|step| *step == "undoing").count();
        assert!(steps > 4, "{steps}");
        for (old, numbers) in [
            (false, vec![1, steps / 2, steps]),
            (true, vec![steps / 2, steps]),
        ] {
            for number in numbers {
                let stopped = stopped(undoing, "indexed");
                let (_, ended) = stopped_at(number, || stopped.case.restarted());
                assert!(ended.is_none(), "{number}");
                if old {
                    stopped.says(Some("Open"));
                }
                stopped.owner_moves(undoing, WAYS[0], Goes::Exactly);
                stopped.taken_back(&format!("undoing {undoing} old {old} {number}"));
            }
        }
    }
}

#[test]
fn a_list_an_older_host_took_for_done_is_taken_back_while_its_index_is_not_written() {
    for point in HALF {
        let stopped = stopped(true, point);
        stopped.owner_moves(true, WAYS[0], Goes::Exactly);
        stopped.says(Some("Moved"));
        stopped.taken_back(point);
    }
}

#[test]
fn a_list_of_an_older_host_is_finished_when_the_host_itself_moved_the_branch() {
    for undoing in [true, false] {
        for stage in [None, Some("Open")] {
            let mut stopped = stopped(undoing, "moved");
            let done = on_disk(&stopped.case.project);
            let on = head(&stopped.case);
            stopped.says(stage);
            stopped.case.caps = stopped.case.restarted();
            assert_eq!(on_disk(&stopped.case.project), done);
            assert_eq!(head(&stopped.case), on);
            assert_eq!(leftovers(&stopped.case), Vec::<PathBuf>::new());
            stopped.staged_text_is_there("finished");
            let status = git(&stopped.case.project, &["status", "--porcelain"]);
            assert_eq!(status, "AM mine.txt");
            let rows = activity(&stopped.case);
            assert!(rows.iter().any(|(kind, _)| kind == "landing_finished"));
            if !undoing {
                undo(&stopped.case, &stopped.agent).expect("undone");
            }
        }
    }
}

#[test]
fn a_change_whose_files_and_index_are_whole_is_finished_where_the_owner_moved_the_branch() {
    for undoing in [true, false] {
        for goes in [Goes::Exactly, Goes::Past] {
            let mut stopped = stopped(undoing, "ready");
            let done = on_disk(&stopped.case.project);
            let on = stopped.owner_moves(undoing, WAYS[1], goes);
            stopped.case.caps = stopped.case.restarted();
            assert_eq!(on_disk(&stopped.case.project), done);
            assert_eq!(head(&stopped.case), on);
            assert_eq!(leftovers(&stopped.case), Vec::<PathBuf>::new());
            stopped.staged_text_is_there("ready");
        }
    }
}
