use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sdk::generated::agents::{Agent, Landing, LandingMode, Provide};

use super::putback_tests::{accept, code, commit, finished, on_disk, put};
use super::settle_tests::stopped_at;
use super::steps::{GitRun, acting, listing_runs};
use crate::agents::tests::{Case, PLUGIN, git, policy};
use crate::project_policy::new_project_policy;

const MODES: [LandingMode; 2] = [LandingMode::Squash, LandingMode::Merge];

pub(super) fn save(case: &Case, branch: Option<&str>, mode: LandingMode) {
    let branch = branch.map(str::to_owned);
    let landing = Landing { branch, mode };
    let saved = case.caps.save_landing(PLUGIN, "p1".into(), landing);
    saved.expect("saved");
}

fn load() -> String {
    let told = std::process::Command::new("/usr/bin/uptime").output();
    let told = String::from_utf8(told.expect("uptime").stdout).expect("text");
    let last = told.rsplit(": ").next().unwrap_or_default();
    last.trim().to_owned()
}

fn told(what: &str, runs: &[GitRun], took: Duration, load: &str) {
    let kinds: Vec<&str> = runs.iter().map(|run| run.kind.as_str()).collect();
    println!(
        "TIMED {what} runs {} ms {:.1} load {load} {}",
        runs.len(),
        took.as_secs_f64() * 1000.0,
        kinds.join(",")
    );
}

/// Times one start of an agent and one Update of its copy without commits of its own, and
/// one Update of a copy with them, when `UPDATE_TIMED` is set.
#[test]
fn how_long_a_start_and_an_update_take() {
    if std::env::var_os("UPDATE_TIMED").is_none() {
        return;
    }
    for commits in [false, true] {
        let case = Case::new();
        for file in 0..200 {
            let name = format!("d{}/f{file}.txt", file % 20);
            put(&case.project, &name, &format!("{file}\n").repeat(50));
        }
        commit(&case);
        let began = load();
        let since = Instant::now();
        let (agent, runs) = listing_runs(|| case.start().expect("started"));
        told("start", &runs, since.elapsed(), &began);
        case.printed(&agent, "ready");
        case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
        let copy = case.worktree(&agent);
        put(&copy, "own.txt", "mine\n");
        if commits {
            git(&copy, &["add", "own.txt"]);
            git(&copy, &["commit", "-qm", "own"]);
        }
        put(&copy, "later.txt", "later\n");
        put(&case.project, "owner.txt", "theirs\n");
        commit(&case);
        let began = load();
        let since = Instant::now();
        let (done, runs) = listing_runs(|| case.caps.update(PLUGIN, agent.id.clone()));
        let what = format!("update commits {commits} ok {}", done.is_ok());
        told(&what, &runs, since.elapsed(), &began);
    }
}

/// Runs git in a copy as an agent that calls it by its full path.
pub(super) fn run(copy: &Path, args: &[&str]) -> String {
    let named = ["-c", "user.name=Agent", "-c", "user.email=a@x.invalid"];
    git(copy, &[&named[..], args].concat())
}

pub(super) fn own_step(copy: &Path, file: &str) -> String {
    put(copy, file, "mine\n");
    run(copy, &["add", "--", file]);
    run(copy, &["commit", "-qm", &format!("own step {file}")]);
    run(copy, &["rev-parse", "HEAD"])
}

/// Every kind of copy an agent has, one that shares the project's git folder and that of a new
/// project, under every kind of commit the owner can choose. The row is told whether the copy has
/// a git folder of its own, which that of a new project has where this system can hold one.
pub(super) fn each(row: impl Fn(&mut Case, LandingMode, bool, &str)) {
    each_under(&MODES, row);
}

/// [`each`] under some kinds of commit alone.
pub(super) fn each_under(modes: &[LandingMode], row: impl Fn(&mut Case, LandingMode, bool, &str)) {
    for new in [false, true] {
        let own = new && policy::new_has_own_git();
        for &mode in modes {
            let mut case = match new {
                true => policy::under(new_project_policy()).0,
                false => Case::new(),
            };
            put(&case.project, "both.txt", "one\ntwo\nthree\n");
            commit(&case);
            save(&case, None, mode);
            row(
                &mut case,
                mode,
                own,
                &format!("new {new} own {own} {mode:?}"),
            );
        }
    }
}

/// A stopped agent with a commit of its own and staged, unstaged and untracked work after it.
/// Output: the agent, its copy and its commit.
fn worked(case: &Case) -> (Agent, PathBuf, String) {
    let (agent, copy) = finished(case);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    let own = own_step(&copy, "own.txt");
    put(&copy, "staged.txt", "staged\n");
    run(&copy, &["add", "staged.txt"]);
    put(&copy, "kept.txt", "not staged\n");
    put(&copy, "later.txt", "later\n");
    (agent, copy, own)
}

pub(super) fn owner_step(case: &Case, file: &str, text: &str) -> String {
    put(&case.project, file, text);
    commit(case);
    git(&case.project, &["rev-parse", "HEAD"])
}

pub(super) fn update(case: &Case, agent: &Agent) -> Result<(), String> {
    case.caps.update(PLUGIN, agent.id.clone()).map_err(code)
}

/// The text of a file of a folder, empty when it is not there.
pub(super) fn text(folder: &Path, file: &str) -> String {
    fs::read_to_string(folder.join(file)).unwrap_or_default()
}

fn holds_work(copy: &Path, own: &str, what: &str) {
    let files = [
        ("own.txt", "mine\n"),
        ("staged.txt", "staged\n"),
        ("kept.txt", "not staged\n"),
        ("later.txt", "later\n"),
    ];
    for (file, wanted) in files {
        assert_eq!(text(copy, file), wanted, "{what} {file}");
    }
    let commits = run(copy, &["rev-list", "HEAD"]);
    assert!(commits.lines().any(|line| line == own), "{what} {commits}");
}

/// The files an agent's diff names, in order.
fn changed(case: &Case, agent: &Agent) -> Vec<String> {
    let list = case.caps.changes(PLUGIN, agent.id.clone(), 0);
    let items = list.expect("changes").files.into_iter();
    let mut all: Vec<String> = items.map(|item| item.path).collect();
    all.sort();
    all
}

const WORK: [&str; 6] = [
    "added.txt",
    "kept.txt",
    "later.txt",
    "own.txt",
    "staged.txt",
    "task.json",
];

/// Accepts and compares the project with the copy, whose files the owner was shown.
pub(super) fn lands_what_was_shown(case: &Case, agent: &Agent, copy: &Path, what: &str) {
    let shown = case.caps.diff(PLUGIN, agent.id.clone(), 0);
    let shown = shown.expect("a diff").tree;
    let files = on_disk(copy);
    accept(case, agent).unwrap_or_else(|code| panic!("{what} {code}"));
    let landed = git(&case.project, &["rev-parse", "HEAD^{tree}"]);
    assert_eq!(landed, shown, "{what}");
    assert_eq!(on_disk(&case.project), files, "{what}");
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "", "{what}");
}

#[test]
fn an_update_keeps_the_commits_and_all_other_work_of_the_agent() {
    each(|case, mode, own_git, what| {
        let (agent, copy, own) = worked(case);
        let owner = owner_step(case, "owner.txt", "theirs\n");
        update(case, &agent).expect(what);
        holds_work(&copy, &own, what);
        assert_eq!(text(&copy, "owner.txt"), "theirs\n", "{what}");
        assert_eq!(changed(case, &agent), WORK, "{what}");
        if !own_git {
            let parents = run(&copy, &["log", "-1", "--format=%P"]);
            assert_eq!(parents, format!("{own} {owner}"), "{what}");
            let status = run(&copy, &["status", "--porcelain"]);
            assert!(!status.contains("own"), "{what} {status}");
            assert!(status.contains("later.txt"), "{what} {status}");
        }
        lands_what_was_shown(case, &agent, &copy, what);
        let history = git(&case.project, &["rev-list", "HEAD"]);
        let merge = mode == LandingMode::Merge;
        assert_eq!(history.contains(&own), merge, "{what}");
    });
}

#[test]
fn an_update_after_an_update_keeps_every_commit_between_them() {
    each(|case, _, _, what| {
        let (agent, copy, own) = worked(case);
        owner_step(case, "both.txt", "ONE\ntwo\nthree\n");
        update(case, &agent).expect(what);
        let second = own_step(&copy, "second.txt");
        owner_step(case, "both.txt", "ONE again\ntwo\nthree\n");
        update(case, &agent).expect(what);
        update(case, &agent).expect(what);
        holds_work(&copy, &own, what);
        holds_work(&copy, &second, what);
        assert_eq!(text(&copy, "both.txt"), "ONE again\ntwo\nthree\n", "{what}");
        lands_what_was_shown(case, &agent, &copy, what);
    });
}

/// Everything of a copy a refused update must leave: its files, its commit and its branch.
pub(super) fn copy_state(copy: &Path) -> (String, String, String) {
    (
        format!("{:?}", on_disk(copy)),
        run(copy, &["rev-parse", "HEAD"]),
        run(copy, &["for-each-ref"]),
    )
}

#[test]
fn a_conflict_changes_nothing_until_the_agent_has_merged_the_branch_itself() {
    each(|case, _, _, what| {
        let (agent, copy, own) = worked(case);
        put(&copy, "both.txt", "agent\ntwo\nthree\n");
        run(&copy, &["add", "-A"]);
        run(&copy, &["commit", "-qm", "both"]);
        put(&copy, "staged.txt", "staged later\n");
        run(&copy, &["add", "staged.txt"]);
        put(&copy, "kept.txt", "not staged either\n");
        put(&copy, "loose.txt", "loose\n");
        let main = owner_step(case, "both.txt", "owner\ntwo\nthree\n");
        let before = copy_state(&copy);
        let refused = Err("agents_update_conflict".to_owned());
        assert_eq!(update(case, &agent), refused, "{what}");
        assert_eq!(copy_state(&copy), before, "{what}");
        let conflicts = Err("agents_accept_conflict".to_owned());
        assert_eq!(accept(case, &agent), conflicts, "{what}");
        assert_eq!(copy_state(&copy), before, "{what}");
        run(&copy, &["add", "-A"]);
        run(&copy, &["commit", "-qm", "all"]);

        let ours = ["merge", "-q", "--no-edit", "-X", "ours", &main];
        run(&copy, &ours);
        put(&copy, "both.txt", "agent and owner\ntwo\nthree\n");
        owner_step(case, "owner.txt", "theirs\n");
        update(case, &agent).expect(what);
        let commits = run(&copy, &["rev-list", "HEAD"]);
        assert!(commits.contains(&own), "{what}");
        assert_eq!(text(&copy, "staged.txt"), "staged later\n", "{what}");
        assert_eq!(text(&copy, "kept.txt"), "not staged either\n", "{what}");
        assert_eq!(text(&copy, "loose.txt"), "loose\n", "{what}");
        let wanted = "agent and owner\ntwo\nthree\n";
        assert_eq!(text(&copy, "both.txt"), wanted, "{what}");
        assert_eq!(text(&copy, "owner.txt"), "theirs\n", "{what}");
        lands_what_was_shown(case, &agent, &copy, what);
    });
}

#[test]
fn an_update_stopped_between_any_two_steps_loses_nothing_and_is_done_by_the_next() {
    const POINTS: [&str; 4] = [
        "update made",
        "update files",
        "update branch",
        "update saved",
    ];
    for number in 1..=POINTS.len() {
        each_under(&MODES[1..], |case, _, own_git, what| {
            let what = &format!("{what} stopped at {}", POINTS[number - 1]);
            let (agent, copy, own) = worked(case);
            owner_step(case, "owner.txt", "theirs\n");
            let (passed, _) = stopped_at(number, || update(case, &agent));
            assert_eq!(passed, POINTS[..number], "{what}");
            case.caps = case.restarted();
            holds_work(&copy, &own, what);
            owner_step(case, "owner2.txt", "theirs\n");
            update(case, &agent).expect(what);
            holds_work(&copy, &own, what);
            assert_eq!(changed(case, &agent), WORK, "{what}");
            let merges = run(&copy, &["rev-list", "--count", "--merges", "HEAD"]);
            let wanted = match number {
                _ if own_git => "0",
                1 | 2 => "1",
                _ => "2",
            };
            assert_eq!(merges, wanted, "{what}");
            lands_what_was_shown(case, &agent, &copy, what);
        });
    }
}

#[test]
fn a_stopped_update_is_done_by_the_next_without_a_second_merge() {
    for number in 1..=4 {
        let mut case = Case::new();
        let (agent, copy, own) = worked(&case);
        let owner = owner_step(&case, "owner.txt", "theirs\n");
        stopped_at(number, || update(&case, &agent));
        case.caps = case.restarted();
        update(&case, &agent).expect("updated");
        let parents = run(&copy, &["log", "-1", "--format=%P"]);
        assert_eq!(parents, format!("{own} {owner}"), "{number}");
        holds_work(&copy, &own, "again");
    }
}

#[test]
fn a_commit_made_while_an_update_runs_is_kept() {
    for point in ["update made", "update files"] {
        each_under(&MODES[1..], |case, _, _, what| {
            let what = &format!("{what} at {point}");
            let (agent, copy, own) = worked(case);
            owner_step(case, "owner.txt", "theirs\n");
            let there = copy.clone();
            let act = move |passed: &str| {
                if passed == point {
                    own_step(&there, "meanwhile.txt");
                }
            };
            acting(act, || update(case, &agent)).expect(what);
            holds_work(&copy, &own, what);
            assert_eq!(text(&copy, "meanwhile.txt"), "mine\n", "{what}");
            let commits = run(&copy, &["log", "--format=%s"]);
            assert!(commits.contains("own step meanwhile.txt"), "{what}");
            assert_eq!(text(&copy, "owner.txt"), "theirs\n", "{what}");
            lands_what_was_shown(case, &agent, &copy, what);
        });
    }
}

#[test]
fn a_branch_that_cannot_be_moved_is_said_and_the_next_update_goes_on() {
    let case = Case::new();
    let (agent, copy, own) = worked(&case);
    owner_step(&case, "owner.txt", "theirs\n");
    let heads = case.project.join(".git/refs/heads");
    let lock = heads.join(format!("{}.lock", agent.branch));
    fs::write(&lock, "").expect("a held branch");
    let unfinished = Err("agents_update_unfinished".to_owned());
    assert_eq!(update(&case, &agent), unfinished);
    holds_work(&copy, &own, "held");
    fs::remove_file(lock).expect("released");
    update(&case, &agent).expect("updated");
    holds_work(&copy, &own, "released");
    lands_what_was_shown(&case, &agent, &copy, "released");
}

#[test]
fn a_merge_of_another_branch_is_refused_after_an_update_too() {
    each(|case, _, _, what| {
        git(&case.project, &["checkout", "-q", "-b", "side"]);
        let side = owner_step(case, "side.txt", "side\n");
        git(&case.project, &["checkout", "-q", "main"]);
        let (agent, copy) = finished(case);
        case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
        own_step(&copy, "own.txt");
        run(&copy, &["merge", "-q", "--no-ff", "--no-edit", &side]);
        owner_step(case, "owner.txt", "theirs\n");
        update(case, &agent).expect(what);
        let refused = Err("agents_merged_other_work".to_owned());
        assert_eq!(accept(case, &agent), refused, "{what}");
    });
}

#[test]
fn an_update_from_commits_the_owner_took_back_brings_in_none_of_them() {
    each(|case, mode, own_git, what| {
        let (agent, copy, own) = worked(case);
        let first = owner_step(case, "owner.txt", "first try\n");
        update(case, &agent).expect(what);
        put(&case.project, "owner.txt", "second try\n");
        git(&case.project, &["commit", "-qa", "--amend", "-m", "again"]);
        update(case, &agent).expect(what);
        holds_work(&copy, &own, what);
        assert_eq!(text(&copy, "owner.txt"), "second try\n", "{what}");
        assert_eq!(changed(case, &agent), WORK, "{what}");
        if mode == LandingMode::Merge && !own_git {
            let shared = Err("agents_merge_needs_shared_history".to_owned());
            assert_eq!(accept(case, &agent), shared, "{what}");
            save(case, None, LandingMode::Squash);
        }
        lands_what_was_shown(case, &agent, &copy, what);
        let history = git(&case.project, &["rev-list", "HEAD"]);
        assert!(!history.contains(&first), "{what}");
    });
}

#[test]
fn an_update_of_a_copy_that_is_off_its_branch_leaves_its_commits_there() {
    for args in [
        &["checkout", "-q", "--detach"][..],
        &["checkout", "-q", "-b", "mine"],
    ] {
        each_under(&MODES[..1], |case, _, _, what| {
            let what = &format!("{what} {args:?}");
            let (agent, copy, own) = worked(case);
            run(&copy, args);
            let off = own_step(&copy, "off.txt");
            owner_step(case, "owner.txt", "theirs\n");
            update(case, &agent).expect(what);
            assert_eq!(run(&copy, &["rev-parse", "HEAD"]), off, "{what}");
            holds_work(&copy, &own, what);
            assert_eq!(text(&copy, "off.txt"), "mine\n", "{what}");
            assert_eq!(text(&copy, "owner.txt"), "theirs\n", "{what}");
            lands_what_was_shown(case, &agent, &copy, what);
        });
    }
}

#[test]
fn an_update_starts_no_more_git_runs_than_it_needs() {
    let files = BTreeMap::from([
        ("BranchCommit", 1),
        ("Changed", 1),
        ("Commit", 1),
        ("EffectiveConfig", 2),
        ("MergeTree", 1),
        ("MoveBranch", 1),
        ("OwnerIdentity", 1),
        ("StageAll", 2),
        ("SwitchFiles", 1),
        ("WriteTree", 2),
    ]);
    let mut commits = files.clone();
    commits.extend([
        ("Commit", 2),
        ("IsAncestor", 2),
        ("MergeBase", 1),
        ("MergeTree", 2),
        ("TreeOf", 1),
    ]);
    for (own, wanted) in [(false, files), (true, commits)] {
        let case = Case::new();
        let (agent, copy) = finished(&case);
        case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
        if own {
            own_step(&copy, "own.txt");
        }
        owner_step(&case, "owner.txt", "theirs\n");
        let (done, runs) = listing_runs(|| update(&case, &agent));
        done.expect("updated");
        let mut counted = BTreeMap::new();
        for run in &runs {
            *counted.entry(run.kind.as_str()).or_insert(0) += 1;
        }
        assert_eq!(counted, wanted, "{own}");
    }
}
