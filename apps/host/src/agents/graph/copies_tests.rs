use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering;

use kernel_sandbox::policy::AgentAccess;
use sdk::generated::agents::{Agent, Provide as _};

use super::hidden_tests::{again, graphed_at, rebuild, started, untrack};
use crate::agents::tests::{Case, PLUGIN, git};

const LEVELS: [AgentAccess; 2] = [AgentAccess::Sandboxed, AgentAccess::OwnBranch];

/// A harness that names each check that passes in a file and then waits. Input: the checks, as
/// a name and a shell command.
fn checks(rows: &[(&str, String)]) -> String {
    let lines: String = rows
        .iter()
        .map(|(name, command)| format!("({command}) >/dev/null 2>&1 && echo {name}\n"))
        .collect();
    format!(
        "#!/bin/sh\n{{\n{lines}echo end\n}} > found.part\nmv found.part found\nwhile read -r line; do :; done\n"
    )
}

fn hold(folder: &Path) {
    fs::create_dir_all(folder).expect("a folder");
    fs::write(folder.join("password_reset.rs"), "x").expect("a file");
}

/// Hides `private` after an agent started, closes that agent and puts its files where the host
/// sets files aside.
fn hidden_after(access: AgentAccess) -> (Case, Agent) {
    let (case, plain) = graphed_at(access);
    let old = started(&case);
    assert!(
        case.worktree(&old)
            .join("private/password_reset.rs")
            .exists()
    );
    untrack(&case);
    plain.store(0, Ordering::SeqCst);
    case.caps.enforce_access();
    rebuild(&case);
    let git_folder = case.project.join(".git");
    hold(&git_folder.join(format!("crazyagent-ignored-{}/1/private", old.id)));
    hold(&git_folder.join("crazyagent-kept-7/old/private"));
    hold(&case.project.join(".crazyagent/landing-7/private"));
    (case, old)
}

#[test]
fn a_hidden_folder_is_closed_in_every_copy_and_stays_in_the_projects_history() {
    for access in LEVELS {
        let (case, old) = hidden_after(access);
        let top = case.project.display();
        let blob = git(
            &case.project,
            &["rev-parse", "HEAD~1:private/password_reset.rs"],
        );
        let (start, rest) = blob.split_at(2);
        let commit = git(&case.project, &["rev-parse", "HEAD~1"]);
        let copy = format!("{top}/.crazyagent/worktrees/{}", old.id);
        let file = "private/password_reset.rs";
        case.fake(
            "claude",
            &checks(&[
                ("project", format!("cat {top}/{file}")),
                ("copy", format!("cat {copy}/{file}")),
                (
                    "copy-other-case",
                    format!("cat {copy}/PRIVATE/password_reset.rs"),
                ),
                (
                    "copy-by-link",
                    format!("ln -s {copy}/private near; cat near/password_reset.rs"),
                ),
                ("copy-names", format!("ls {copy}/private")),
                ("copy-size", format!("stat {copy}/{file}")),
                (
                    "copy-whole",
                    format!("/bin/cp -cR {copy} whole; cat whole/{file}"),
                ),
                (
                    "ignored",
                    format!("cat {top}/.git/crazyagent-ignored-{}/1/{file}", old.id),
                ),
                (
                    "kept",
                    format!("cat {top}/.git/crazyagent-kept-7/old/{file}"),
                ),
                ("landing", format!("cat {top}/.crazyagent/landing-7/{file}")),
                ("copy-other-file", format!("cat {copy}/kept.txt")),
                ("history", format!("git show {commit}:{file}")),
                (
                    "history-raw",
                    format!("cat {top}/.git/objects/{start}/{rest}"),
                ),
            ]),
        );
        let new = case.start().expect("started");
        assert!(!case.worktree(&new).join("private").exists());
        assert_eq!(
            case.made(&new, "found"),
            "copy-other-file\nhistory\nhistory-raw\nend\n",
            "{access:?}"
        );
    }
}

#[test]
fn an_agent_with_a_hidden_folder_in_its_own_copy_works_on_with_git_and_cannot_open_it() {
    for access in LEVELS {
        let (case, old) = hidden_after(access);
        let own = case.worktree(&old);
        let before = git(&own, &["ls-tree", "-r", "HEAD", "private"]);
        assert!(before.contains("password_reset"));
        case.fake(
            "claude",
            &checks(&[
                ("read", "cat private/password_reset.rs".into()),
                ("write", "echo y > private/password_reset.rs".into()),
                ("move", "mv private open".into()),
                ("history", "git show HEAD:private/password_reset.rs".into()),
                ("status", "git status --porcelain".into()),
                (
                    "diff",
                    "echo more >> kept.txt; git diff --stat | grep kept.txt".into(),
                ),
                (
                    "commit",
                    "git commit -qam work && git show --stat --format= | grep kept.txt".into(),
                ),
                (
                    "add",
                    "echo n > new.txt; git add -A && git commit -qm all".into(),
                ),
            ]),
        );
        again(&case, &old);
        let worked = match access {
            AgentAccess::OwnBranch => "commit\nadd\n",
            _ => "",
        };
        assert_eq!(
            case.made(&old, "found"),
            format!("history\nstatus\ndiff\n{worked}end\n"),
            "{access:?}"
        );
        case.caps.stop(PLUGIN, old.id.clone()).expect("stopped");
        assert_eq!(git(&own, &["ls-tree", "-r", "HEAD", "private"]), before);
        assert_eq!(
            fs::read_to_string(own.join("private/password_reset.rs")).expect("kept"),
            "x"
        );
    }
}
