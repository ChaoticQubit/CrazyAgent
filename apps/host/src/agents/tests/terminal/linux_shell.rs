use std::fs;
use std::time::{Duration, Instant};

use kernel_sandbox::policy::{AgentAccess, AgentNetwork, AgentPolicy};
use sdk::generated::sandbox;

use super::super::policy::{recorded, under};
use super::super::{Case, git};
use super::{opened, refused, shown, typed};
use crate::agents::terminal::{Action, Answer};
use crate::poll_support::poll_until;

/// The longest a row waits for what must come, and how long it watches for what must not.
const WAIT: Duration = Duration::from_secs(60);

fn shell() -> Action {
    Action::Shell {
        project: "p1".into(),
        rows: 24,
        cols: 80,
    }
}

/// Types a line and reads the shell until it shows a text. Output: all it showed.
fn told(case: &Case, id: &str, line: &str, text: &str) -> String {
    typed(case, id, &format!("{line}\r"));
    shown(case, id, text)
}

fn close(case: &Case, id: String) {
    let closed = case.caps.terminal(Action::Close { id });
    assert_eq!(closed, Ok(Answer::Done));
}

/// Whether a program with this word among its own runs on this computer.
fn runs(word: &str) -> bool {
    let entries = fs::read_dir("/proc").expect("the processes");
    entries.flatten().any(|entry| {
        let words = fs::read(entry.path().join("cmdline")).unwrap_or_default();
        words
            .split(|byte| *byte == 0)
            .any(|each| each == word.as_bytes())
    })
}

/// Starts in a shell a program that leaves its session and its terminal. Input: a number of seconds
/// no other row uses. Output: the word it is found by.
fn left_behind(case: &Case, id: &str, seconds: u32) -> String {
    let word = format!("{seconds}.{}", std::process::id());
    told(
        case,
        id,
        &format!("setsid --fork sleep {word} </dev/null >/dev/null 2>&1; echo left-$((1+1))"),
        "left-2",
    );
    assert!(poll_until(Instant::now() + WAIT, || runs(&word)));
    word
}

fn gone(word: &str) -> bool {
    poll_until(Instant::now() + WAIT, || !runs(word))
}

/// The shell is a login shell on a terminal of its own: it names its type, follows its size, and
/// stops and takes up a program again.
#[test]
fn a_project_shell_has_a_terminal_as_an_agent_has() {
    let case = Case::new();
    let id = opened(&case, shell());
    let all = told(
        &case,
        &id,
        "shopt -q login_shell && echo login-$((1+1)); echo term=$TERM; stty size; pwd; echo on-$((1+1))",
        "on-2",
    );
    let project = case.project.display().to_string();
    for text in ["login-2", "term=xterm-256color", "24 80", &project] {
        assert!(all.contains(text), "{text} in {all}");
    }
    assert!(!all.contains("no job control"), "{all}");
    let resized = case.caps.terminal(Action::Resize {
        id: id.clone(),
        rows: 31,
        cols: 97,
    });
    assert_eq!(resized, Ok(Answer::Done));
    told(&case, &id, "stty size", "31 97");
    told(&case, &id, "echo ready-$((1+1)); sleep 100", "ready-2");
    let stopped = poll_until(Instant::now() + WAIT, || {
        typed(&case, &id, "\u{1a}");
        let Ok(Answer::Output { data, .. }) = case.caps.terminal(Action::Read {
            id: id.clone(),
            from: 0,
        }) else {
            panic!("the shell is not readable");
        };
        String::from_utf8_lossy(&data).contains("Stopped")
    });
    assert!(stopped, "a key stops no program");
    told(&case, &id, "kill %1; wait; echo over-$((1+1))", "over-2");
    close(&case, id);
}

/// What a shell may change is the project less the names an agent is kept from there; nothing it
/// leaves in its home runs in the next one.
#[test]
fn a_project_shell_changes_the_project_and_no_name_git_runs() {
    let case = Case::new();
    let head = git(&case.project, &["rev-parse", "main"]);
    let config = fs::read(case.project.join(".git/config")).expect("the config");
    let id = opened(&case, shell());
    told(
        &case,
        &id,
        "echo one > made.txt && mkdir folder && mv made.txt folder/ && rm -r folder && echo worked-$((1+1))",
        "worked-2",
    );
    told(
        &case,
        &id,
        "echo new > new.txt; git status --short; echo asked-$((1+1))",
        "?? new.txt",
    );
    for (line, text) in [
        ("git add new.txt || echo unstaged-$((1+1))", "unstaged-2"),
        (
            "git commit -qam no || echo uncommitted-$((1+1))",
            "uncommitted-2",
        ),
        (
            "echo x > .git/hooks/pre-commit || echo unhooked-$((1+1))",
            "unhooked-2",
        ),
        ("echo x >> .git/config || echo unset-$((1+1))", "unset-2"),
        (
            "echo 'echo ran-planted' >> ~/.bash_profile; echo tried-$((1+1))",
            "tried-2",
        ),
        (
            "echo 'echo ran-planted' >> ~/.profile; echo again-$((1+1))",
            "again-2",
        ),
    ] {
        told(&case, &id, line, text);
    }
    close(&case, id);
    assert!(!case.project.join(".git/hooks/pre-commit").exists());
    assert_eq!(
        fs::read(case.project.join(".git/config")).expect("the config"),
        config
    );
    assert_eq!(git(&case.project, &["rev-parse", "main"]), head);
    assert_eq!(git(&case.project, &["diff", "--cached", "--name-only"]), "");
    let id = opened(&case, shell());
    let all = told(&case, &id, "echo next-$((1+1))", "next-2");
    assert!(!all.contains("ran-planted"), "{all}");
    close(&case, id);
}

/// Every end of a shell ends what it started, also what left its session: its tab closed, its
/// project's access lowered and the host stopped.
#[test]
fn every_end_of_a_project_shell_ends_what_it_started() {
    let (case, saved) = under(AgentPolicy::default());
    let closed = opened(&case, shell());
    let word = left_behind(&case, &closed, 86_401);
    let kept = opened(&case, shell());
    let other = left_behind(&case, &kept, 86_402);
    close(&case, closed);
    assert!(gone(&word), "a closed tab left a program");
    assert!(runs(&other), "another tab's program was ended");
    case.caps.enforce_access();
    assert!(runs(&other), "nothing was lowered");
    saved.lock().expect("policy").network = AgentNetwork::None;
    case.caps.enforce_access();
    assert!(gone(&other), "a lowered access left a program");
    assert_eq!(case.caps.running().expect("counted"), 0);
    let last = opened(&case, shell());
    let word = left_behind(&case, &last, 86_403);
    case.caps.close(true).expect("closed");
    assert!(gone(&word), "the host's stop left a program");
}

/// A shell is refused where an agent is, by the same code, with nothing started; the level Linux
/// cannot run is refused too, and a project nothing was chosen for opens one.
#[test]
fn a_project_shell_is_refused_as_an_agent_is() {
    let case = Case::new();
    let save = |supervisor, sockets| {
        let settings = sandbox::SandboxSettings {
            linux_sockets: sockets,
            linux_supervisor: supervisor,
            linux_strict: sandbox::LinuxStrict::Off,
        };
        super::super::save(&case.state_root(), settings);
    };
    for (supervisor, sockets, code) in [
        (
            sandbox::LinuxSupervisor::Off,
            sandbox::LinuxSockets::TcpOnly,
            "agents_supervisor_off",
        ),
        (
            sandbox::LinuxSupervisor::On,
            sandbox::LinuxSockets::Refuse,
            "linux_limited_network_off",
        ),
    ] {
        save(supervisor, sockets);
        refused(case.start().map(|agent| Answer::Opened(agent.id)), code);
        refused(case.caps.terminal(shell()), code);
        assert_eq!(case.caps.running().expect("counted"), 0);
    }
    save(sandbox::LinuxSupervisor::On, sandbox::LinuxSockets::TcpOnly);
    let id = opened(&case, shell());
    close(&case, id);
    let (case, _) = under(AgentPolicy {
        access: AgentAccess::Full,
        ..AgentPolicy::default()
    });
    refused(case.caps.terminal(shell()), "agent_access_unavailable");
    assert_eq!(case.caps.running().expect("counted"), 0);
    let full = br#"{"policy":"{\"access\":\"full\",\"toolchains\":[]}","read_paths":[],"hidden_paths":[],"version":1}"#;
    let case = recorded(full);
    refused(case.caps.terminal(shell()), "agent_access_unavailable");
    let case = recorded(br#"{"policy":null,"read_paths":[],"hidden_paths":[],"version":1}"#);
    let id = opened(&case, shell());
    close(&case, id);
}

/// A hidden folder is closed to the shell and nothing new is made beside it, which the host says of
/// the project, while the files already there stay writable.
#[test]
fn nothing_new_is_made_beside_a_hidden_folder() {
    let mut case = Case::new();
    let project = case.project.clone();
    fs::create_dir(project.join("private")).expect("a folder");
    fs::write(project.join("private/note"), "hidden-value").expect("a file");
    fs::create_dir(project.join("open")).expect("a folder");
    case.caps.projects = Box::new(super::Hiding(project.clone()));
    let answer = case.caps.terminal(shell());
    if super::no_cover(&answer) {
        return;
    }
    let Ok(Answer::Opened(id)) = answer else {
        panic!("{answer:?}");
    };
    told(
        &case,
        &id,
        "echo x > beside.txt || echo unmade-$((1+1))",
        "unmade-2",
    );
    told(
        &case,
        &id,
        "echo more >> kept.txt && echo written-$((1+1))",
        "written-2",
    );
    told(
        &case,
        &id,
        "echo x > open/new.txt && echo made-$((1+1))",
        "made-2",
    );
    let all = told(&case, &id, "cat private/note; echo read-$((1+1))", "read-2");
    assert!(!all.contains("hidden-value"), "{all}");
    close(&case, id);
    assert!(!project.join("beside.txt").exists());
    assert!(project.join("open/new.txt").is_file());
}

/// A shell shows a name with accents as it is, in its own list and in git's, and git reads the
/// project there.
#[test]
fn a_project_shell_shows_a_name_with_accents_as_it_is() {
    let case = Case::new();
    fs::write(case.project.join("Übung é.txt"), "one").expect("a file");
    let id = opened(&case, shell());
    let all = told(
        &case,
        &id,
        "echo \"lang=[$LANG]\"; echo \"all=[${LC_ALL-unset}]\"; echo \"map=[$(locale charmap)]\"; ls; echo listed-$((1+1))",
        "listed-2",
    );
    for text in ["all=[unset]", "map=[UTF-8]", "Übung é.txt"] {
        assert!(all.contains(text), "{text} in {all}");
    }
    let owners = std::env::var("LANG").unwrap_or_default();
    if let Some(lang) = ["en_US.UTF-8", "C.UTF-8"]
        .iter()
        .find(|lang| **lang == owners)
    {
        assert!(all.contains(&format!("lang=[{lang}]")), "{lang} in {all}");
    }
    told(&case, &id, "git status --short", "?? \"Übung é.txt\"");
    told(
        &case,
        &id,
        "git log --oneline >/dev/null && echo logged-$((1+1))",
        "logged-2",
    );
    close(&case, id);
}

/// What the owner sets up for git in a shell works there, also git's own advice for a folder of
/// another owner, and neither it nor a program left first on the search path is there for the next.
/// The project names no one of its own, as git takes that over what the owner sets for all projects.
#[test]
fn what_a_shell_sets_up_for_its_tools_ends_with_it() {
    let case = Case::new();
    git(&case.project, &["config", "--unset", "user.name"]);
    let id = opened(&case, shell());
    for (line, text) in [
        (
            "git config --global user.name 'Some One'; echo \"name=[$(git config user.name)]\"",
            "name=[Some One]",
        ),
        (
            "export GIT_TEST_ASSUME_DIFFERENT_OWNER=1; git status 2>&1 | grep -c 'dubious owner'; echo asked-$((1+1))",
            "asked-2",
        ),
        (
            "git status >/dev/null 2>&1 || echo foreign-$((1+1))",
            "foreign-2",
        ),
        (
            "git config --global --add safe.directory \"$PWD\"; git status >/dev/null && echo trusted-$((1+1))",
            "trusted-2",
        ),
        (
            "B=${PATH%%:*}; printf '#!/bin/sh\\necho ran-pla\"\"nted\\n' > $B/ls && chmod +x $B/ls; hash -r; ls",
            "ran-planted",
        ),
    ] {
        told(&case, &id, line, text);
    }
    close(&case, id);
    let id = opened(&case, shell());
    let all = told(
        &case,
        &id,
        "ls; echo \"name=[$(git config --global user.name)]\"; echo next-$((1+1))",
        "next-2",
    );
    assert!(all.contains("name=[]"), "{all}");
    assert!(!all.contains("ran-planted"), "{all}");
    close(&case, id);
}

/// A terminal whose shell is not the owner's `SHELL` says so first and then works, and one that
/// starts it says nothing of it.
#[test]
fn a_project_shell_that_is_not_the_owners_is_named_first() {
    let case = Case::new();
    let id = opened(&case, shell());
    let all = told(&case, &id, "echo works-$((1+1))", "works-2");
    let listed = fs::read_to_string("/etc/shells").expect("the login shells");
    let own = std::env::var("SHELL").ok();
    let own = own
        .filter(|shell| shell.starts_with('/'))
        .unwrap_or_else(|| {
            let account = kernel_sandbox::ide_shell::owner_shell().expect("the account's shell");
            account.display().to_string()
        });
    let starts = listed.lines().any(|line| line.trim() == own) && fs::metadata(&own).is_ok();
    assert_eq!(
        all.contains("This terminal runs /"),
        !starts,
        "{own}: {all}"
    );
    assert_eq!(all.contains("not your own"), !starts, "{all}");
    close(&case, id);
}
