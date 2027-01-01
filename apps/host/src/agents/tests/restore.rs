use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;

use sdk::generated::agents::{Agent, CleanupMode, CleanupSettings, Landing, LandingMode, Provide};

use super::policy::under;
use super::{Case, PLUGIN, git, read, shown, told};
use crate::agents::land::putback_tests::accept;
use crate::agents::land::settle_tests::stopped_at;
use crate::project_policy::new_project_policy;
use kernel_sandbox::policy::{AgentAccess, AgentPolicy};

fn confined_own_branch() -> Option<AgentPolicy> {
    let policy = new_project_policy();
    (policy.access == AgentAccess::OwnBranch).then_some(policy)
}

#[test]
fn a_restored_own_branch_agent_starts_with_its_commits_and_files() {
    let Some(policy) = confined_own_branch() else {
        return;
    };
    let (case, saved) = under(policy);
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    let copy = case.worktree(&agent);
    git(&copy, &["config", "user.name", "Agent"]);
    git(&copy, &["config", "user.email", "agent@example.invalid"]);
    git(&copy, &["add", "added.txt"]);
    git(&copy, &["commit", "-qm", "the agent's own commit"]);
    let committed = git(&copy, &["rev-parse", "HEAD"]);
    fs::write(copy.join("loose.txt"), "not committed\n").expect("a file");
    let tree = shown(&case, &agent);
    case.caps
        .discard(PLUGIN, agent.id.clone(), tree)
        .expect("discarded");
    assert!(!copy.exists());

    case.caps
        .restore(PLUGIN, agent.id.clone())
        .expect("restored");

    assert!(
        fs::symlink_metadata(copy.join(".git"))
            .expect("a git folder")
            .is_dir()
    );
    assert_eq!(git(&copy, &["rev-parse", "HEAD"]), committed);
    assert_eq!(read(copy.join("loose.txt")), "not committed\n");
    assert_eq!(read(copy.join("kept.txt")), "changed\n");
    let status = git(&copy, &["status", "--porcelain"]);
    assert!(
        status.contains("loose.txt") && !status.contains("added.txt"),
        "{status}"
    );
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("starts again");
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");

    saved.lock().expect("policy").access = AgentAccess::Full;
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("starts at Full access");
}

/// Runs a step while no agent's record can be saved. Input: the case and the step. Output:
/// what the step answered.
fn unsaved<T>(case: &Case, step: impl FnOnce() -> T) -> T {
    let folder = case.caps.held().records.folder().to_owned();
    let mode = |mode| {
        fs::set_permissions(&folder, Permissions::from_mode(mode)).expect("the records' mode");
    };
    mode(0o500);
    let answer = step();
    mode(0o700);
    answer
}

#[test]
fn a_discard_or_restore_that_fails_loses_none_of_the_agents_commits() {
    let Some(policy) = confined_own_branch() else {
        return;
    };
    let (case, _) = under(policy);
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    let copy = case.worktree(&agent);
    git(&copy, &["config", "user.name", "Agent"]);
    git(&copy, &["config", "user.email", "agent@example.invalid"]);
    git(&copy, &["add", "added.txt"]);
    git(&copy, &["commit", "-qm", "the agent's own commit"]);
    let committed = git(&copy, &["rev-parse", "HEAD"]);
    let tree = shown(&case, &agent);
    let discard = || case.caps.discard(PLUGIN, agent.id.clone(), tree.clone());
    let restore = || case.caps.restore(PLUGIN, agent.id.clone());

    unsaved(&case, discard).expect_err("a discard that is not saved");
    assert_eq!(git(&copy, &["rev-parse", "HEAD"]), committed);

    discard().expect("discarded");
    let aside = case.project.join(".git/crazyagent-discarded");
    let mode = |mode| {
        fs::set_permissions(&aside, Permissions::from_mode(mode)).expect("the folder's mode");
    };
    mode(0o000);
    restore().expect_err("a restore that cannot look at what is aside");
    mode(0o700);
    unsaved(&case, restore).expect_err("a restore that is not saved");
    restore().expect("restored");
    assert_eq!(git(&copy, &["rev-parse", "HEAD"]), committed);
}

#[test]
fn an_agent_discarded_before_its_project_moved_is_restored_with_its_commits() {
    let Some(policy) = confined_own_branch() else {
        return;
    };
    let (case, _) = under(policy);
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    let copy = case.worktree(&agent);
    git(&copy, &["config", "user.name", "Agent"]);
    git(&copy, &["config", "user.email", "agent@example.invalid"]);
    git(&copy, &["add", "added.txt"]);
    git(&copy, &["commit", "-qm", "the agent's own commit"]);
    let commits = git(&copy, &["log", "--format=%H"]);
    assert!(commits.lines().count() > 1, "one is the project's");
    discarded(&case, &agent.id);
    let from = case.project.clone();
    let to = from.with_file_name("moved");
    fs::rename(&from, &to).expect("moved");
    crate::agents::project_move::relink(&from, &to).expect("relinked");
    case.caps.repoint("p1", &from, &to).expect("repointed");

    case.caps
        .restore(PLUGIN, agent.id.clone())
        .expect("restored");

    let copy = to.join(".crazyagent/worktrees").join(&agent.id);
    assert_eq!(git(&copy, &["log", "--format=%H"]), commits);
}

fn discarded(case: &Case, id: &str) {
    let tree = case
        .caps
        .diff(PLUGIN, id.to_owned(), 0)
        .expect("a diff")
        .tree;
    case.caps
        .discard(PLUGIN, id.to_owned(), tree)
        .expect("discarded");
}

fn accepted_after_restore(case: &Case, id: &str) {
    case.caps.restore(PLUGIN, id.to_owned()).expect("restored");
    let tree = case
        .caps
        .diff(PLUGIN, id.to_owned(), 0)
        .expect("a diff")
        .tree;
    case.caps
        .accept(PLUGIN, id.to_owned(), tree, "agent: work".into())
        .expect("accepted");
}

#[test]
fn a_restored_copy_is_one_a_confined_agent_wrote_last() {
    let (case, _) = under(AgentPolicy {
        access: AgentAccess::Full,
        ..new_project_policy()
    });
    let started = case.start();
    if cfg!(target_os = "linux") {
        assert_eq!(told(started), "agents_sandbox_refused");
        return;
    }
    let agent = started.expect("started");
    case.printed(&agent, "ready");
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    let copy = case.worktree(&agent);
    git(&copy, &["config", "probe.set", "by-the-agent"]);
    discarded(&case, &agent.id);

    case.caps
        .restore(PLUGIN, agent.id.clone())
        .expect("restored");
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("starts again");

    let config = read(copy.join(".git/config"));
    assert!(!config.contains("by-the-agent"), "{config}");
}

#[test]
fn a_set_aside_git_folder_goes_with_an_accepted_agent_and_a_missing_one_is_made_anew() {
    let Some(policy) = confined_own_branch() else {
        return;
    };
    let (case, _) = under(policy);
    let kept = case.project.join(".git/crazyagent-discarded");
    let [gone, lost] = [(), ()].map(|()| {
        let agent = case.start().expect("started");
        case.printed(&agent, "ready");
        discarded(&case, &agent.id);
        assert!(kept.join(&agent.id).is_dir());
        agent
    });

    case.caps.remove(PLUGIN, gone.id.clone()).expect("done");
    assert!(kept.join(&gone.id).is_dir(), "it can still be restored");
    accepted_after_restore(&case, &gone.id);
    case.caps.remove(PLUGIN, gone.id.clone()).expect("removed");
    assert!(!kept.join(&gone.id).exists());

    fs::remove_dir_all(kept.join(&lost.id)).expect("gone by hand");
    case.caps
        .restore(PLUGIN, lost.id.clone())
        .expect("restored");
    assert!(case.worktree(&lost).join(".git").is_dir());
    case.caps.restart(PLUGIN, lost.id).expect("starts again");
}

#[test]
fn an_accepted_agent_whose_copy_was_removed_starts_again_after_undo_and_restore() {
    let Some(policy) = confined_own_branch() else {
        return;
    };
    let (case, _) = under(policy);
    case.caps
        .save_cleanup(
            PLUGIN,
            CleanupSettings {
                mode: CleanupMode::OnceLanded,
                days: 1,
            },
        )
        .expect("saved");
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    let tree = case
        .caps
        .diff(PLUGIN, agent.id.clone(), 0)
        .expect("a diff")
        .tree;
    case.caps
        .accept(PLUGIN, agent.id.clone(), tree, "agent: work".into())
        .expect("accepted");
    assert!(!case.worktree(&agent).exists());

    case.caps.undo(PLUGIN, agent.id.clone()).expect("undone");
    case.caps
        .restore(PLUGIN, agent.id.clone())
        .expect("restored");

    assert_eq!(read(case.worktree(&agent).join("added.txt")), "new\n");
    case.caps.restart(PLUGIN, agent.id).expect("starts again");
}

/// A stopped agent in a copy that shares the project's git folder, with a commit of its own and
/// a file after it. Output: the agent and its commits.
fn committed(case: &Case) -> (Agent, String) {
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    let copy = case.worktree(&agent);
    git(&copy, &["add", "added.txt"]);
    git(&copy, &["commit", "-qm", "the agent's own commit"]);
    fs::write(copy.join("loose.txt"), "not committed\n").expect("a file");
    (agent, git(&copy, &["log", "--format=%H"]))
}

/// Restores an agent and compares its commits and files with what it had.
fn has_all_again(case: &Case, agent: &Agent, commits: &str) {
    case.caps
        .restore(PLUGIN, agent.id.clone())
        .expect("restored");
    has_all(case, agent, commits);
}

/// Compares the commits and files of an agent's copy with what it had.
fn has_all(case: &Case, agent: &Agent, commits: &str) {
    let copy = case.worktree(agent);
    assert_eq!(git(&copy, &["log", "--format=%H"]), commits);
    assert_eq!(
        git(&copy, &["branch", "--show-current"]),
        agent.branch,
        "on its own branch"
    );
    assert_eq!(read(copy.join("loose.txt")), "not committed\n");
    assert_eq!(read(copy.join("kept.txt")), "changed\n");
    let status = git(&copy, &["status", "--porcelain"]);
    assert!(
        status.contains("loose.txt") && !status.contains("added.txt"),
        "{status}"
    );
}

#[test]
fn a_restored_copy_in_the_projects_git_has_its_commits_and_files() {
    let mut case = Case::new();
    let (agent, commits) = committed(&case);
    discarded(&case, &agent.id);
    git(&case.project, &["gc", "-q", "--prune=now"]);
    let restore = || case.caps.restore(PLUGIN, agent.id.clone());
    let (passed, _) = stopped_at(3, restore);
    assert_eq!(passed, ["copy removed", "copy begun", "copy made"]);
    case.caps = case.restarted();
    has_all_again(&case, &agent, &commits);
    discarded(&case, &agent.id);
    has_all_again(&case, &agent, &commits);
}

#[test]
fn a_restore_stopped_at_any_point_gives_packed_commits_back_when_tried_again() {
    let mut case = Case::new();
    let (agent, commits) = committed(&case);
    git(&case.project, &["pack-refs", "--all"]);
    discarded(&case, &agent.id);
    let restore = |case: &Case| case.caps.restore(PLUGIN, agent.id.clone()).map(drop);
    let (points, _) = stopped_at(usize::MAX, || restore(&case));
    assert!(points.iter().any(|point| point == "restored"), "{points:?}");
    for number in 1..=points.len() {
        git(&case.project, &["pack-refs", "--all"]);
        discarded(&case, &agent.id);
        stopped_at(number, || restore(&case));
        case.caps = case.restarted();
        let again = restore(&case).is_ok();
        assert_eq!(again, number <= 3, "{number}");
        has_all(&case, &agent, &commits);
    }
}

#[test]
fn an_accept_taken_back_after_its_copy_went_gives_the_commits_back() {
    for mode in [LandingMode::Squash, LandingMode::Merge] {
        let case = Case::new();
        let landing = Landing { branch: None, mode };
        let saved = case.caps.save_landing(PLUGIN, "p1".into(), landing);
        saved.expect("saved");
        let once = CleanupSettings {
            mode: CleanupMode::OnceLanded,
            days: 1,
        };
        case.caps.save_cleanup(PLUGIN, once).expect("saved");
        let (agent, commits) = committed(&case);
        accept(&case, &agent).expect("accepted");
        assert!(!case.worktree(&agent).exists());
        case.caps.undo(PLUGIN, agent.id.clone()).expect("undone");
        has_all_again(&case, &agent, &commits);
    }
}

#[test]
fn a_merge_of_another_branch_is_still_seen_after_a_discard_and_a_restore() {
    let case = Case::new();
    git(&case.project, &["checkout", "-q", "-b", "side"]);
    fs::write(case.project.join("side.txt"), "side\n").expect("a file");
    git(&case.project, &["add", "-A"]);
    git(&case.project, &["commit", "-qm", "side"]);
    git(&case.project, &["checkout", "-q", "main"]);
    let (agent, _) = committed(&case);
    let copy = case.worktree(&agent);
    git(&copy, &["merge", "-q", "--no-ff", "--no-edit", "side"]);
    git(&case.project, &["pack-refs", "--all"]);
    let refused = Err("agents_merged_other_work".to_owned());
    assert_eq!(accept(&case, &agent), refused);
    discarded(&case, &agent.id);
    case.caps
        .restore(PLUGIN, agent.id.clone())
        .expect("restored");
    assert_eq!(accept(&case, &agent), refused);
}
