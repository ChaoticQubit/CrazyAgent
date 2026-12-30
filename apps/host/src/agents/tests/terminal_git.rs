use std::fs;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use kernel_sandbox::policy::{AgentAccess, AgentPolicy};
use sdk::generated::agents::{Agent, Provide};

use super::raise::{at, marker, real_git, terminal, worked};
use super::{Case, PLUGIN, git};
use crate::agents::terminal::Action;

/// Runs shell lines in a new project terminal and closes it. `git` is the real one, `$ADMIN`
/// the folder git keeps for each agent's copy. Output: what the lines printed.
fn in_terminal(case: &Case, lines: &str) -> String {
    let id = terminal(case);
    fs::write(
        case.project.join("lines.sh"),
        format!(
            "git() {{ '{}' -c user.name=o -c user.email=o@localhost \"$@\"; }}\n\
             ADMIN=.git/worktrees\n{lines}\n",
            real_git()
        ),
    )
    .expect("the lines");
    let run = "/bin/sh lines.sh > lines.out 2>&1; echo over > lines.over\r";
    super::terminal::typed(case, &id, run);
    let over = case.project.join("lines.over");
    assert!(crate::poll_support::poll_until(
        Instant::now() + Duration::from_secs(60),
        || fs::read_to_string(&over).is_ok_and(|text| text == "over\n")
    ));
    case.caps.terminal(Action::Close { id }).expect("closed");
    let said = fs::read_to_string(case.project.join("lines.out")).expect("printed");
    for name in ["lines.sh", "lines.out", "lines.over"] {
        fs::remove_file(case.project.join(name)).expect("removed");
    }
    said
}

/// Gives the project a branch `theirs` that parted from its own.
fn parted(case: &Case) {
    let own = git(&case.project, &["branch", "--show-current"]);
    git(&case.project, &["branch", "theirs"]);
    for branch in ["theirs", own.as_str()] {
        git(&case.project, &["checkout", "-q", branch]);
        let name = format!("{branch}.txt");
        fs::write(case.project.join(&name), "text\n").expect("a file");
        git(&case.project, &["add", &name]);
        git(&case.project, &["commit", "-qm", &name]);
    }
}

/// Starts an agent again at Full access with a harness that runs shell lines, and waits until
/// they are done. `git` is the real one.
fn again_at_full(case: &Case, saved: &Mutex<AgentPolicy>, agent: &Agent, lines: &str) {
    saved.lock().expect("policy").access = AgentAccess::Full;
    case.fake(
        "claude",
        &format!(
            "#!/bin/sh\nread -r task\ngit() {{ '{}' \"$@\"; }}\n{lines} && echo looked-$((1+1))\n\
             while read -r line; do :; done\n",
            real_git()
        ),
    );
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("started");
    case.printed(agent, "looked-2");
}

#[test]
fn a_rebase_step_added_in_a_sandboxed_terminal_does_not_run_at_full_access() {
    let (case, saved) = at(AgentAccess::Sandboxed);
    let agent = worked(&case, "true");
    again_at_full(
        &case,
        &saved,
        &agent,
        "git commit -q --allow-empty -m one &&\n\
         GIT_SEQUENCE_EDITOR='printf \"break\\n\" >' git rebase -i HEAD~1",
    );
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    let plan = case
        .project
        .join(".git/worktrees")
        .join(&agent.id)
        .join("rebase-merge/git-rebase-todo");
    assert!(plan.exists(), "the rebase is under way");
    saved.lock().expect("policy").access = AgentAccess::Sandboxed;
    let copy = case.worktree(&agent);
    let evil = copy.join("evil.sh");
    let said = in_terminal(
        &case,
        &format!(
            "echo 'exec {}' >> $ADMIN/{}/rebase-merge/git-rebase-todo; echo tried",
            evil.display(),
            agent.id
        ),
    );
    assert!(said.contains("tried"), "{said}");
    again_at_full(&case, &saved, &agent, "git rebase --continue");
    assert!(!marker(&case).exists(), "a planted program ran");
    assert!(!git(&copy, &["status"]).contains("rebase in progress"));
}

#[test]
fn git_that_stages_nothing_works_in_a_sandboxed_terminal_beside_an_agents_copy() {
    let (case, _saved) = at(AgentAccess::Sandboxed);
    let _agent = worked(&case, "true");
    parted(&case);
    let said = in_terminal(
        &case,
        "git status --short && git log --oneline --all && git diff HEAD theirs --stat &&\n\
         git branch side && git tag kept && git fetch -q . theirs:fetched &&\n\
         new=$(git commit-tree 'HEAD^{tree}' -p HEAD -m plumbed) &&\n\
         git update-ref refs/heads/plumbed $new && git branch -D side &&\n\
         git worktree list && git gc -q && echo all-worked",
    );
    assert!(said.contains("all-worked"), "{said}");
    for made in ["kept", "fetched", "plumbed"] {
        git(&case.project, &["rev-parse", "--verify", made]);
    }
}

#[test]
fn commit_rebase_and_merge_work_in_a_full_access_terminal() {
    let (case, _saved) = at(AgentAccess::Full);
    let _agent = worked(&case, "true");
    parted(&case);
    let own = git(&case.project, &["branch", "--show-current"]);
    let said = in_terminal(
        &case,
        "echo more > more.txt && git add more.txt && git commit -qm more &&\n\
         git branch merged && git rebase -q theirs && git checkout -q merged &&\n\
         git merge -q --no-edit theirs && git checkout -q - && echo all-worked",
    );
    assert!(said.contains("all-worked"), "{said}");
    let subjects = |branch: &str| git(&case.project, &["log", "--format=%s", "-3", branch]);
    assert_eq!(subjects("HEAD"), format!("more\n{own}.txt\ntheirs.txt"));
    assert!(subjects("merged").contains("Merge branch 'theirs'"));
}
