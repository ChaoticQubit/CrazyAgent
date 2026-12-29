use std::fs;

use sdk::generated::agents::{Agent, Landing, LandingMode, Provide};

use super::tests::{Case, PLUGIN, git};

fn save(case: &Case, branch: Option<&str>, mode: LandingMode) -> Result<(), sdk::Refusal> {
    let landing = Landing {
        branch: branch.map(str::to_owned),
        mode,
    };
    case.caps.save_landing(PLUGIN, "p1".into(), landing)
}

fn finished(case: &Case) -> Agent {
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    agent
}

fn accept(case: &Case, agent: &Agent) -> Result<String, sdk::Refusal> {
    let tree = case
        .caps
        .diff(PLUGIN, agent.id.clone(), 0)
        .expect("a diff")
        .tree;
    case.caps
        .accept(PLUGIN, agent.id.clone(), tree, "agent: work".into())
        .map(|accepted| accepted.commit)
}

fn tip(case: &Case, branch: &str) -> String {
    git(&case.project, &["rev-parse", branch])
}

fn parents(case: &Case, commit: &str) -> Vec<String> {
    let line = git(&case.project, &["rev-list", "--parents", "-n", "1", commit]);
    line.split(' ').skip(1).map(str::to_owned).collect()
}

/// An agent that committed once itself and then changed one more file.
fn committed(case: &Case) -> (Agent, String) {
    let agent = finished(case);
    let copy = case.worktree(&agent);
    git(&copy, &["add", "-A"]);
    git(&copy, &["commit", "-qm", "the agent's own step"]);
    let own = git(&copy, &["rev-parse", "HEAD"]);
    fs::write(copy.join("later.txt"), "later\n").expect("a later file");
    (agent, own)
}

#[test]
fn nothing_saved_reads_as_a_squash_on_the_starting_branch() {
    let case = Case::new();
    let read = case.caps.landing(PLUGIN, "p1".into()).expect("read");
    assert_eq!(read.branch, None);
    assert_eq!(read.mode, LandingMode::Squash);
    save(&case, Some(""), LandingMode::Merge).expect("saved");
    let read = case.caps.landing(PLUGIN, "p1".into()).expect("read");
    assert_eq!((read.branch, read.mode), (None, LandingMode::Merge));
}

#[test]
fn a_branch_that_is_not_there_or_is_an_agents_own_is_refused() {
    let case = Case::new();
    git(&case.project, &["branch", "agent/other"]);
    for name in ["nowhere", "agent/other", "-x", "a..b", "HEAD"] {
        let refused = save(&case, Some(name), LandingMode::Squash);
        assert!(refused.is_err(), "{name}");
    }
    assert_eq!(
        case.caps.landing(PLUGIN, "p1".into()).expect("read").branch,
        None
    );
}

#[test]
fn every_branch_and_kind_of_commit_lands_and_undoes() {
    for mode in [LandingMode::Squash, LandingMode::Merge] {
        for elsewhere in [false, true] {
            let case = Case::new();
            git(&case.project, &["branch", "stage"]);
            let branch = if elsewhere { "stage" } else { "main" };
            save(&case, Some(branch), mode).expect("saved");
            let (agent, own) = committed(&case);
            fs::write(case.project.join("mine.txt"), "mine\n").expect("an owner file");
            let before = tip(&case, branch);
            let main = tip(&case, "main");
            let new = accept(&case, &agent).expect("accepted");
            assert_eq!(tip(&case, branch), new);
            let found = parents(&case, &new);
            assert_eq!(found[0], before);
            match mode {
                LandingMode::Squash => assert_eq!(found.len(), 1),
                LandingMode::Merge => {
                    assert_eq!(found.len(), 2);
                    assert_eq!(parents(&case, &found[1]), std::slice::from_ref(&own));
                }
            }
            let landed = git(&case.project, &["show", &format!("{branch}:later.txt")]);
            assert_eq!(landed, "later");
            assert_eq!(case.project.join("later.txt").exists(), !elsewhere);
            if elsewhere {
                assert_eq!(tip(&case, "main"), main);
                assert_eq!(
                    git(&case.project, &["status", "--porcelain"]),
                    "?? mine.txt"
                );
            }
            case.caps.undo(PLUGIN, agent.id.clone()).expect("undone");
            let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("listed");
            assert_eq!(listed.items[0].target, branch);
            assert_eq!(tip(&case, branch), before);
            assert!(!case.project.join("later.txt").exists());
            assert_eq!(
                fs::read_to_string(case.project.join("mine.txt")).expect("mine"),
                "mine\n"
            );
        }
    }
}

#[test]
fn a_new_agent_starts_from_the_chosen_branch() {
    let case = Case::new();
    git(&case.project, &["branch", "stage"]);
    fs::write(case.project.join("kept.txt"), "newer\n").expect("a file");
    git(&case.project, &["commit", "-qam", "main moved on"]);
    save(&case, Some("stage"), LandingMode::Squash).expect("saved");
    let agent = finished(&case);
    assert_eq!(agent.base, tip(&case, "stage"));
    assert_eq!(agent.target, "stage");
}

#[test]
fn a_merge_commit_never_brings_history_the_diff_left_out() {
    let case = Case::new();
    git(&case.project, &["branch", "stage"]);
    fs::write(case.project.join("other.txt"), "only main\n").expect("a file");
    git(&case.project, &["add", "-A"]);
    git(&case.project, &["commit", "-qm", "only on main"]);
    let agent = finished(&case);
    save(&case, Some("stage"), LandingMode::Merge).expect("saved");
    let before = tip(&case, "stage");
    let refused = accept(&case, &agent).expect_err("refused");
    assert!(
        format!("{refused:?}").contains("agents_merge_needs_shared_history"),
        "{refused:?}"
    );
    assert_eq!(tip(&case, "stage"), before);
}

#[test]
fn a_chosen_branch_another_copy_has_checked_out_is_not_moved() {
    let case = Case::new();
    git(&case.project, &["branch", "stage"]);
    save(&case, Some("stage"), LandingMode::Squash).expect("saved");
    let agent = finished(&case);
    let beside = case.project.with_file_name("beside");
    let beside = beside.to_str().expect("utf-8");
    git(&case.project, &["worktree", "add", "-q", beside, "stage"]);
    let before = tip(&case, "stage");
    let refused = accept(&case, &agent).expect_err("refused");
    assert!(
        format!("{refused:?}").contains("agents_target_checked_out_elsewhere"),
        "{refused:?}"
    );
    assert_eq!(tip(&case, "stage"), before);
}

/// A fake harness with a git folder of its own: two commits, then one more file.
#[cfg(target_os = "macos")]
const COMMITS: &str = "#!/bin/sh\n\
    read -r task\n\
    echo one > one.txt\n\
    git add one.txt && git commit -qm 'step one'\n\
    echo two > two.txt\n\
    git add two.txt && git commit -qm 'step two'\n\
    echo left > left.txt\n\
    echo ready\n\
    while read -r line; do :; done\n";

#[cfg(target_os = "macos")]
#[test]
fn an_own_branch_agents_commits_stay_under_a_merge_and_become_one_under_a_squash() {
    for mode in [LandingMode::Merge, LandingMode::Squash] {
        let (case, _) = super::tests::policy::under(crate::project_policy::new_project_policy());
        case.fake("claude", COMMITS);
        save(&case, None, mode).expect("saved");
        let before = tip(&case, "main");
        let agent = finished(&case);
        let new = accept(&case, &agent).expect("accepted");
        let log = git(&case.project, &["log", "--format=%s", "main"]);
        let found = parents(&case, &new);
        match mode {
            LandingMode::Merge => {
                assert_eq!(found.len(), 2);
                assert!(
                    log.contains("step one") && log.contains("step two"),
                    "{log}"
                );
            }
            LandingMode::Squash => {
                assert_eq!(found, std::slice::from_ref(&before));
                assert!(!log.contains("step one"), "{log}");
            }
        }
        for name in ["one.txt", "two.txt", "left.txt"] {
            assert!(case.project.join(name).exists(), "{name}");
        }
        git(&case.project, &["fsck", "--connectivity-only"]);
        case.caps.undo(PLUGIN, agent.id.clone()).expect("undone");
        assert_eq!(tip(&case, "main"), before);
        assert!(!case.project.join("one.txt").exists());
    }
}

/// A fake harness whose commit holds a tree git itself calls malformed.
#[cfg(target_os = "macos")]
const MALFORMED: &str = "#!/bin/sh\n\
    read -r task\n\
    blob=$(echo x | git hash-object -w --stdin)\n\
    tree=$(printf '100644 blob %s\\t.git\\n' $blob | git mktree)\n\
    git update-ref HEAD $(git commit-tree $tree -p HEAD -m bad)\n\
    echo left > left.txt\n\
    echo ready\n\
    while read -r line; do :; done\n";

#[cfg(target_os = "macos")]
#[test]
fn a_malformed_object_of_an_agent_never_enters_the_project() {
    let (case, _) = super::tests::policy::under(crate::project_policy::new_project_policy());
    case.fake("claude", MALFORMED);
    save(&case, None, LandingMode::Merge).expect("saved");
    let before = tip(&case, "main");
    let agent = finished(&case);
    let made = git(&case.worktree(&agent), &["log", "--format=%s", "-1"]);
    assert_eq!(made.trim(), "bad");
    let refused = format!("{:?}", accept(&case, &agent).err());
    assert!(refused.contains("agents_git_failed"), "{refused}");
    assert_eq!(tip(&case, "main"), before);
    git(&case.project, &["fsck", "--full"]);
}

#[test]
fn an_unreadable_landing_file_refuses_accept_and_save_and_is_kept() {
    let case = Case::new();
    git(&case.project, &["branch", "release"]);
    let agent = finished(&case);
    save(&case, Some("release"), LandingMode::Squash).expect("saved");
    let file = case.records_folder().join("landing");
    let whole = fs::read(&file).expect("the file");
    let half = &whole[..whole.len() / 2];
    fs::write(&file, half).expect("cut short");
    let tips = || git(&case.project, &["rev-parse", "HEAD", "release"]);
    let before = tips();
    let unreadable = sdk::Refusal::Failed {
        code: "agents_landing_unreadable".into(),
    };
    assert_eq!(accept(&case, &agent), Err(unreadable.clone()));
    assert_eq!(tips(), before);
    assert_eq!(
        save(&case, None, LandingMode::Merge),
        Err(unreadable.clone())
    );
    assert_eq!(case.caps.landing(PLUGIN, "p1".into()), Err(unreadable));
    assert_eq!(fs::read(&file).expect("kept"), half);
    let listed = case
        .caps
        .list(PLUGIN, "p1".into(), 0)
        .expect("still listed");
    assert_eq!(listed.items.len(), 1);
}
