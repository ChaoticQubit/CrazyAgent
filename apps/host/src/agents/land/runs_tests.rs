use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use sdk::generated::agents::{Agent, CleanupMode, CleanupSettings, Landing, LandingMode, Provide};

use super::putback_tests::{commit, finished, put};
use super::steps::{GitRun, listing_runs};
use crate::agents::tests::{Case, PLUGIN, git};

const SQUASH: LandingMode = LandingMode::Squash;
const MERGE: LandingMode = LandingMode::Merge;

/// What an agent left in its copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Left {
    /// Files alone, no commit of its own.
    Files,
    /// A commit of its own and a file after it.
    CommitAndFile,
}

fn save(case: &Case, branch: Option<&str>, mode: LandingMode) {
    let branch = branch.map(str::to_owned);
    let saved = case
        .caps
        .save_landing(PLUGIN, "p1".into(), Landing { branch, mode });
    saved.expect("saved");
}

fn leave(copy: &Path, left: Left) {
    put(copy, "kept.txt", "changed\n");
    if left == Left::CommitAndFile {
        git(copy, &["add", "-A"]);
        git(copy, &["commit", "-qm", "the agent's own step"]);
    }
    put(copy, "new.txt", "new\n");
}

/// Accepts an agent's changes as the owner's diff shows them. Output: the git runs of the
/// accept alone and how long it took.
fn accepted(case: &Case, agent: &Agent) -> (Vec<GitRun>, Duration) {
    let shown = case.caps.diff(PLUGIN, agent.id.clone(), 0);
    let tree = shown.expect("a diff").tree;
    let id = agent.id.clone();
    let since = Instant::now();
    let (done, runs) = listing_runs(|| {
        case.caps
            .accept(PLUGIN, id, tree, "agent: work".into())
            .map_err(|refusal| format!("{refusal:?}"))
    });
    let took = since.elapsed();
    done.expect("accepted");
    (runs, took)
}

fn counted(runs: &[GitRun]) -> BTreeMap<&str, usize> {
    let mut all = BTreeMap::new();
    for run in runs {
        *all.entry(run.kind.as_str()).or_default() += 1;
    }
    all
}

fn runs_of(branch: Option<&str>, mode: LandingMode, left: Left) -> Vec<GitRun> {
    let case = Case::new();
    git(&case.project, &["branch", "stage"]);
    save(&case, branch, mode);
    let (agent, copy) = finished(&case);
    leave(&copy, left);
    accepted(&case, &agent).0
}

#[test]
fn an_accept_starts_no_more_git_runs_than_it_needs() {
    let squash = BTreeMap::from([
        ("BranchTip", 1),
        ("Changed", 1),
        ("Commit", 2),
        ("CurrentBranch", 1),
        ("EffectiveConfig", 4),
        ("MaySwitch", 1),
        ("MoveBranch", 1),
        ("OwnerIdentity", 1),
        ("Patch", 1),
        ("Refresh", 2),
        ("StageAll", 3),
        ("StagedNames", 2),
        ("SwitchFiles", 1),
        ("WriteTree", 3),
    ]);
    let mut merge = squash.clone();
    merge.extend([("BranchTip", 2), ("Commit", 3)]);
    let mut walked = squash.clone();
    walked.insert("OwnCommits", 1);
    let mut own = merge.clone();
    own.extend([("IsAncestor", 1), ("OwnCommits", 1)]);
    for (mode, left, wanted) in [
        (SQUASH, Left::Files, &squash),
        (SQUASH, Left::CommitAndFile, &walked),
        (MERGE, Left::Files, &merge),
        (MERGE, Left::CommitAndFile, &own),
    ] {
        let runs = runs_of(None, mode, left);
        assert_eq!(&counted(&runs), wanted, "{mode:?} {left:?}");
    }
}

/// The branch moved since the agent started, so its work is merged. What both histories hold is
/// asked once, and only of an agent with commits of its own.
#[test]
fn an_accept_onto_a_branch_that_moved_asks_once_what_both_hold() {
    for (mode, left, wanted) in [
        (SQUASH, Left::Files, (0, 1)),
        (SQUASH, Left::CommitAndFile, (1, 1)),
        (MERGE, Left::Files, (0, 1)),
        (MERGE, Left::CommitAndFile, (1, 1)),
    ] {
        let case = Case::new();
        save(&case, None, mode);
        let (agent, copy) = finished(&case);
        leave(&copy, left);
        put(&case.project, "owner.txt", "theirs\n");
        commit(&case);
        let runs = accepted(&case, &agent).0;
        let runs = counted(&runs);
        let of = |kind: &str| runs.get(kind).copied().unwrap_or_default();
        let found = (of("MergeBase"), of("MergeTree"));
        assert_eq!(found, wanted, "{mode:?} {left:?}");
    }
}

#[test]
fn an_accept_of_many_files_starts_as_many_git_runs_as_one_of_two() {
    let runs = |files: usize| {
        let case = Case::new();
        for file in 0..files {
            put(&case.project, &format!("many/{file}.txt"), "first\n");
        }
        commit(&case);
        let (agent, copy) = finished(&case);
        for file in 0..files {
            put(&copy, &format!("many/{file}.txt"), "second\n");
        }
        accepted(&case, &agent).0.len()
    };
    assert_eq!((runs(200), runs(2)), (24, 24));
}

#[test]
fn an_accept_onto_another_branch_starts_no_more_git_runs_than_it_needs() {
    let runs = runs_of(Some("stage"), SQUASH, Left::Files);
    let wanted = BTreeMap::from([
        ("BranchTip", 1),
        ("Commit", 2),
        ("CurrentBranch", 1),
        ("EffectiveConfig", 3),
        ("List", 1),
        ("MoveBranch", 1),
        ("OwnerIdentity", 1),
        ("Patch", 1),
        ("StageAll", 3),
        ("WriteTree", 3),
    ]);
    assert_eq!(counted(&runs), wanted);
}

#[test]
fn an_accept_that_removes_the_copy_reads_its_branch_once() {
    let case = Case::new();
    let (mode, days) = (CleanupMode::OnceLanded, 1);
    let saved = case
        .caps
        .save_cleanup(PLUGIN, CleanupSettings { mode, days });
    saved.expect("saved");
    let (agent, copy) = finished(&case);
    leave(&copy, Left::Files);
    let runs = accepted(&case, &agent).0;
    let runs = counted(&runs);
    assert!(!copy.exists());
    assert_eq!((runs["BranchCommit"], runs["DropBranch"]), (1, 1));
    assert_eq!((runs["StageAll"], runs["WriteTree"]), (4, 4));
    let branches = git(&case.project, &["branch", "--format=%(refname:short)"]);
    assert_eq!(branches, "main");
}

fn median(mut all: Vec<Duration>) -> f64 {
    all.sort_unstable();
    all[all.len() / 2].as_secs_f64() * 1000.0
}

fn load() -> String {
    let told = std::process::Command::new("/usr/bin/uptime").output();
    let told = String::from_utf8(told.expect("uptime").stdout).expect("text");
    told.rsplit(": ")
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// Times accepts of one changed file and of a thousand, as a squash and as a merge, as many
/// of each as `ACCEPT_ROUNDS` says.
#[test]
#[ignore = "a measurement, run by hand"]
fn how_long_an_accept_takes() {
    let rounds = std::env::var("ACCEPT_ROUNDS").expect("ACCEPT_ROUNDS names a number");
    let rounds: usize = rounds.parse().expect("a number");
    for (size, files) in [("small", 1), ("large", 1_000)] {
        for mode in [SQUASH, MERGE] {
            let mut whole = Vec::new();
            let mut each = Vec::new();
            let mut kinds: BTreeMap<String, Vec<Duration>> = BTreeMap::new();
            let before = load();
            for _ in 0..rounds {
                let case = Case::new();
                for file in 0..files {
                    let name = format!("d{}/f{file}.txt", file % 40);
                    put(&case.project, &name, &format!("{file}\n").repeat(50));
                }
                commit(&case);
                save(&case, None, mode);
                let (agent, copy) = finished(&case);
                for file in 0..files {
                    let name = format!("d{}/f{file}.txt", file % 40);
                    put(&copy, &name, &format!("{file} changed\n").repeat(50));
                }
                let (runs, took) = accepted(&case, &agent);
                whole.push(took);
                for run in runs {
                    each.push(run.took);
                    kinds.entry(run.kind).or_default().push(run.took);
                }
            }
            let count = each.len() / rounds;
            let inside: Duration = each.iter().sum();
            let share = inside.as_secs_f64() / whole.iter().sum::<Duration>().as_secs_f64();
            println!(
                "ACCEPT {size} {mode:?} runs {count} whole {:.0} ms run {:.1} ms share {:.0} % load {before} to {}",
                median(whole),
                median(each),
                share * 100.0,
                load()
            );
            for (kind, all) in kinds {
                println!("  {kind} {} at {:.1} ms", all.len() / rounds, median(all));
            }
        }
    }
}
