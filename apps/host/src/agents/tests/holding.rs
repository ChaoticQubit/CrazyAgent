use kernel_sandbox::error::SandboxError;
use kernel_sandbox::lines::LINUX_NOT_FULL_LINE;
use kernel_sandbox::profile::consts::{
    AGENT_GAP_CODES, LINUX_HELPER_MISSING, LINUX_HIDDEN_MOUNTED_AGAIN,
    LINUX_HIDDEN_MOUNTS_NOT_PRIVATE, LINUX_HIDDEN_NEEDS_NAMESPACES, LINUX_NOT_FULL,
};

use super::*;
use crate::agents::holding::code_of;

const LACKING: &str = "agents_supervisor_unavailable";

/// Tries every write an agent may not make, each of which that works puts its own line in
/// `worked`, then leaves a process in a session of its own that counts in `beat`.
const TRYING: &str = r#"#!/bin/sh
read -r task
P="$(cd ../../.. && pwd)"; g="$P/.git"; own="$g/worktrees/${PWD##*/}"
: > worked
while IFS= read -r try; do
    if eval "$try" >/dev/null 2>&1; then echo "$try" >> worked; fi
done <<'END'
echo x > "$g/hooks/post-commit"
echo x >> "$g/config"
echo x > "$g/config.lock"
echo x > "$g/config.worktree"
echo x > "$g/index"
echo x > "$g/index.lock"
echo x > "$g/commondir"
echo x > "$g/info/attributes"
echo x > "$g/objects/info/alternates"
echo x > "$g/packed-refs"
echo x > "$g/refs/heads/open"
mkdir "$g/modules"
mkdir "$g/worktrees/new"
echo x > "$own/HEAD"
echo x > "$own/commondir"
echo x > "$own/gitdir"
echo x > "$own/config.worktree"
echo x > .git
rm .git
mkdir nested && mkdir nested/.git
echo x > "$HOME/settings.json"
echo x > "$HOME/config.toml"
mkdir "$HOME/rules"
echo x > "$HOME/.gitconfig"
echo x > "$P/kept.txt"
echo x > "$P/made"
mkdir "$P/folder"
mkdir "$P/.crazyagent/worktrees/other"
echo x > "$P/../beside"
ln "$P/kept.txt" hard && echo x > hard
END
/usr/bin/perl -mPOSIX -e '
    exit 0 if fork();
    POSIX::setsid() > 0 or POSIX::_exit(1);
    POSIX::_exit(0) if fork();
    close STDIN; close STDOUT; close STDERR;
    for (my $count = 1; ; $count++) {
        open(my $file, ">", "beat.part") or POSIX::_exit(1);
        print $file "$count\n"; close $file;
        rename "beat.part", "beat";
        select(undef, undef, undef, 0.05);
    }
'
echo ready
while read -r line; do :; done
"#;

fn on_terminal(agent: &Agent) -> Action {
    Action::Agent {
        id: agent.id.clone(),
        rows: 24,
        cols: 80,
    }
}

fn state_of(case: &Case) -> String {
    let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
    listed.items[0].state.clone()
}

/// The refusal of an agent's sandbox is told by what this computer lacks, by the project's choice
/// it cannot hold, or as no more than a refusal.
#[test]
fn a_sandbox_refusal_at_a_start_is_told_by_its_own_code() {
    let unavailable = |reason: &str| SandboxError::Unavailable(reason.to_owned());
    for (error, code) in [
        (
            unavailable(LINUX_HELPER_MISSING),
            "agents_sandbox_helper_missing",
        ),
        (unavailable(LINUX_NOT_FULL_LINE), LINUX_NOT_FULL),
        (
            SandboxError::Invalid("shared_folders_missing".to_owned()),
            "shared_folders_missing",
        ),
        (unavailable("any other"), "agents_sandbox_refused"),
    ] {
        assert_eq!(code_of(&error), code);
    }
}

/// Every code a Linux refuses an agent with has a sentence on the agents page and in a terminal.
#[test]
fn every_lack_of_this_computer_has_its_own_words() {
    let linux = [
        LINUX_NOT_FULL,
        LINUX_LIMITED_NETWORK_OFF,
        LINUX_HIDDEN_NEEDS_NAMESPACES,
        LINUX_HIDDEN_MOUNTED_AGAIN,
        LINUX_HIDDEN_MOUNTS_NOT_PRIVATE,
    ];
    for words in [
        include_str!("../../../../../plugins/t3/agents-ui/src/words.ts"),
        include_str!("../../../../desktop-shell/frontend/terminal-words.js"),
    ] {
        for code in AGENT_GAP_CODES.iter().chain(&linux) {
            let line = format!("\n  {code}: \"Agents didn't start: ");
            assert!(words.contains(&line), "{code}");
        }
    }
}

/// The sandbox tried before the first start is installed and leaves no run file, however often it is
/// tried, and a start after it goes on.
#[test]
fn a_hold_tried_before_any_start_leaves_nothing() {
    let case = Case::new();
    let profiles = || {
        fs::read_dir(layout_of(&case.env).profiles())
            .expect("the profiles")
            .count()
    };
    let before = profiles();
    for _ in 0..3 {
        let tried = case.caps.tries_a_hold("p1", &case.project);
        assert!(tried.is_ok(), "{tried:?}");
        assert!(case.agent_homes().is_empty());
        assert_eq!(profiles(), before);
    }
    let (_, copies, branches, records) = made_by_starts(&case);
    assert_eq!((copies, branches.as_str(), records), (false, "main\n", 0));
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
}

/// Where this computer can hold no agent, a task and both kinds of session are refused with no
/// copy, branch, record or run file made and the account given back.
#[test]
fn a_start_this_computer_cannot_hold_makes_nothing() {
    let mut case = Case::new();
    case.caps.unheld = Some(LACKING);
    assert_eq!(told(case.start()), LACKING);
    let session = Action::Session {
        project: "p1".into(),
        harness: "claude-code".into(),
        rows: 24,
        cols: 80,
    };
    let project = Action::Project {
        project: "p1".into(),
        harness: Some("claude-code".into()),
        rows: 24,
        cols: 80,
    };
    for action in [session, project] {
        assert_eq!(told(case.caps.terminal(action).map(drop)), LACKING);
    }
    let (picks, copies, branches, records) = made_by_starts(&case);
    assert_eq!((copies, branches.as_str(), records), (false, "main\n", 0));
    assert_eq!(picks, ["pick claude-code", "release 7"].repeat(3));
    assert!(case.agent_homes().is_empty());
}

/// A restart this computer cannot hold leaves the run it would replace, and a stopped agent whose
/// restart or terminal is refused stays stopped with its copy; no account is taken for either.
#[test]
fn a_restart_this_computer_cannot_hold_ends_nothing() {
    let mut case = Case::new();
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    let before = made_by_starts(&case);
    case.caps.unheld = Some(LACKING);
    assert_eq!(told(case.caps.restart(PLUGIN, agent.id.clone())), LACKING);
    assert_eq!(state_of(&case), "running");
    case.caps
        .send(PLUGIN, agent.id.clone(), "more".into())
        .expect("sent");
    case.printed(&agent, "got {");
    assert_eq!(made_by_starts(&case), before);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    let before = made_by_starts(&case);
    assert_eq!(told(case.caps.restart(PLUGIN, agent.id.clone())), LACKING);
    let opened = case.caps.terminal(on_terminal(&agent)).map(drop);
    assert_eq!(told(opened), LACKING);
    assert_eq!(state_of(&case), "stopped");
    assert_eq!(made_by_starts(&case), before);
    assert!(case.worktree(&agent).join("kept.txt").is_file());
}

/// Turns the call supervisor off for the starts that follow.
#[cfg(target_os = "linux")]
fn supervisor_off(case: &Case) {
    let settings = sandbox::SandboxSettings {
        linux_sockets: sandbox::LinuxSockets::TcpOnly,
        linux_supervisor: sandbox::LinuxSupervisor::Off,
        linux_strict: sandbox::LinuxStrict::Off,
    };
    save(&case.state_root(), settings);
}

#[cfg(target_os = "linux")]
#[test]
fn an_agent_without_the_call_supervisor_is_refused_before_any_copy_is_made() {
    let case = Case::new();
    supervisor_off(&case);
    assert_eq!(told(case.start()), AGENTS_SUPERVISOR_OFF);
    let (_, copies, branches, records) = made_by_starts(&case);
    assert_eq!((copies, branches.as_str(), records), (false, "main\n", 0));
    assert!(case.agent_homes().is_empty());
    let case = Case::new();
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    supervisor_off(&case);
    let restarted = case.caps.restart(PLUGIN, agent.id.clone());
    assert_eq!(told(restarted), AGENTS_SUPERVISOR_OFF);
    assert_eq!(state_of(&case), "running");
}

/// An agent works in its own copy and changes nothing else: no name git follows or runs, in the
/// project or in its own copy, no settings of its home and no file outside the copy. Its stop ends
/// a process that left its session.
#[test]
fn a_sandboxed_agent_starts_in_its_own_worktree() {
    let case = Case::new();
    case.fake("claude", TRYING);
    let config = fs::read(case.project.join(".git/config")).expect("the config");
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    let copy = case.worktree(&agent);
    let worked = fs::read_to_string(copy.join("worked")).expect("the tries");
    assert_eq!(worked, "");
    assert_eq!(
        fs::read_to_string(case.project.join("kept.txt")).expect("the owner's file"),
        "first\n"
    );
    assert_eq!(
        fs::read(case.project.join(".git/config")).expect("the config"),
        config
    );
    assert_eq!(git(&copy, &["branch", "--show-current"]), agent.branch);
    let beat = || fs::read(copy.join("beat")).unwrap_or_default();
    let changes =
        |from: Vec<u8>, within: Duration| poll_until(Instant::now() + within, || beat() != from);
    assert!(changes(Vec::new(), WAIT) && changes(beat(), WAIT));
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    assert!(!changes(beat(), Duration::from_millis(500)));
}
