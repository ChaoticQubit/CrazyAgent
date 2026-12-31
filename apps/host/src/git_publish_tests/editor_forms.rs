//! The ways an owner usually writes their ssh settings, and what ssh does with those that are
//! written in an unusual way.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use super::super::editor::address::address;
use super::super::editor::sign_in::{SignIn, Trust};
use super::Case;
use super::editor_reach::taken;

const SHORT: &str = "without its whole path";
const UNCLEAR: &str = "more than one plain command or path";
const VARIABLE: &str = "a variable whose value the editor does not know";
/// The settings the help page of 1Password gives for a computer that is also reached over ssh.
const ONE_PASSWORD: &str = "Match host * exec \"test -z $SSH_TTY\"\n  \
     IdentityAgent \"~/Library/Group Containers/2BUA8C4S2C.com.1password/t/agent.sock\"\n";

#[test]
fn a_plain_test_and_a_server_in_brackets_are_used() {
    let case = Case::following();
    for text in [
        ONE_PASSWORD,
        "Match exec \"test -z $SSH_CONNECTION\"\n",
        "Match exec \"[ -z \\\"$SSH_TTY\\\" ]\"\n",
        "Match exec \"[ -z ${SSH_TTY} -a %h = far.invalid ]\"\n",
        "Match exec \"[ -S \\\"$HOME/agent.sock\\\" ]\"\n",
        "Match exec \"[ ! -f ~/.ssh/away ]\"\n",
        "Match exec \"test -d '/Applications/My  App.app'\"\n",
        "ProxyCommand ssh -W [%h]:%p jump.invalid\n",
        "ProxyCommand ssh -qW \"[%h]:%p\" o@jump.invalid\n",
        "ProxyCommand sh -c 'ssh jump.invalid -W [%h]:%p'\n",
    ] {
        assert_eq!(case.with_ssh_settings(text), None, "{text}");
    }
    let nested = "ssh -o 'ProxyCommand ssh -W [%h]:%p o@jump.invalid'";
    taken("core.sshcommand", nested).unwrap();
}

#[test]
fn a_test_that_runs_or_writes_more_is_not_used() {
    let case = Case::following();
    for (line, why) in [
        ("Match exec \"test -z $(id)\"", UNCLEAR),
        ("Match exec \"test -z `id`\"", UNCLEAR),
        ("Match exec \"test -z $SSH_TTY; id\"", UNCLEAR),
        ("Match exec \"[ -z $SSH_TTY ] && id\"", UNCLEAR),
        ("Match exec \"[ -z $SSH_TTY ] || [ -z x ]\"", UNCLEAR),
        ("Match exec \"[ -z $SSH_TTY\"", UNCLEAR),
        ("Match exec \"test -f $PLACE/key\"", UNCLEAR),
        ("Match exec \"test $SSH_TTY >/dev/null\"", UNCLEAR),
        ("Match exec \"check $SSH_TTY\"", UNCLEAR),
        ("Match exec \"[ $SSH_TTY -nt sub/key ]\"", SHORT),
        ("ProxyCommand test -z $SSH_TTY", UNCLEAR),
        ("ProxyCommand ssh -W [%h]:%p[a] jump.invalid", UNCLEAR),
        ("ProxyCommand nc [%h]:%p", UNCLEAR),
    ] {
        let refused = case.with_ssh_settings(&format!("\n{line}\n")).expect(line);
        assert!(refused.contains(why), "{line}: {refused}");
    }
    let key = "Match exec \"test -z $SSH_TTY\"\nIdentityFile key\n";
    let refused = case.with_ssh_settings(key).unwrap();
    assert!(refused.contains(SHORT), "{refused}");
}

#[test]
fn every_part_ssh_puts_in_a_files_name_is_known() {
    let case = Case::following();
    let sockets = case.home().join("sockets");
    fs::create_dir(&sockets).unwrap();
    for token in "CdhijkLlnpru".chars() {
        let line = format!("ControlPath ~/sockets/%{token}\n");
        assert_eq!(case.with_ssh_settings(&line), None, "{token}");
    }
    let theirs = case.project.join("theirs");
    std::os::unix::fs::symlink(theirs, sockets.join("far.invalid")).unwrap();
    for token in "Chijklnpru".chars() {
        let line = format!("ControlPath ~/sockets/%{token}\n");
        let refused = case.with_ssh_settings(&line).expect(&line);
        assert!(refused.contains("an agent may change it"), "{refused}");
    }
    for token in "fHIKTtx".chars() {
        let line = format!("ControlPath ~/sockets/%{token}\n");
        let refused = case.with_ssh_settings(&line).expect(&line);
        assert!(refused.contains(UNCLEAR), "{refused}");
    }
    for keyword in ["HostKeyAlias", "HostName", "User"] {
        let line = format!("ControlPath ~/none/%k\n{keyword} ../../away\n");
        let refused = case.with_ssh_settings(&line).expect(&line);
        assert!(refused.starts_with("Line 2 of"), "{refused}");
    }
}

#[test]
fn a_file_named_by_a_variable_is_refused_as_that() {
    let case = Case::following();
    for line in [
        "ControlPath ${PLACE}/%h",
        "IdentityFile ${PLACE}",
        "IdentityFile ~/${PLACE}/key",
        "UserKnownHostsFile ${HOMES}/known",
        "RemoteForward /run/far.sock ${PLACE}/near.sock",
        "IdentityAgent $AGENT",
        "ForwardAgent $AGENT",
    ] {
        let refused = case.with_ssh_settings(&format!("\n{line}\n")).expect(line);
        assert!(refused.starts_with("Line 2 of"), "{refused}");
        assert!(refused.contains(VARIABLE), "{line}: {refused}");
    }
}

#[test]
fn a_repository_above_the_state_folder_adds_nothing_to_the_owners_settings() {
    let case = Case::following();
    let ran = case.home().join("ran");
    for above in [case.home().as_path(), case.layout.state_root()] {
        let made = Command::new("/usr/bin/git")
            .args(["init", "-q"])
            .arg(above)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap();
        assert!(made.success());
        let text = format!("[core]\n\tsshCommand = touch {}\n", ran.display());
        fs::write(above.join(".git/config"), text).unwrap();
        assert_eq!(case.reaches("fetch").0.unwrap().code, 0);
        assert!(case.went_out() && !ran.exists());
        fs::remove_dir_all(above.join(".git")).unwrap();
    }
}

#[test]
fn a_command_after_an_empty_value_is_judged() {
    let case = Case::following();
    for line in [
        "Match tagged= exec ./check",
        "Match tagged=\"\" exec ./check",
        "Match tagged= exec=./check",
        "Match command= !exec ./check",
        "Match !tagged = exec ./check",
        "Match !host = exec ./check",
        "Match !user =x exec ./check",
        "Match host= exec ./check",
        "Match host= far.invalid exec ./check",
        "Match host = far.invalid exec ./check",
        "Match exec= ./check",
        "Match exec = ./check",
    ] {
        let refused = case.with_ssh_settings(&format!("\n{line}\n")).expect(line);
        assert!(refused.contains(SHORT), "{line}: {refused}");
    }
    assert!(case.with_ssh_settings("Match exec=\n").is_some());
    let usual = "Match user=o exec=/usr/bin/true\nMatch host=other exec ./check\n";
    assert_eq!(case.with_ssh_settings(usual), None);
}

#[test]
fn a_server_named_by_numbers_may_be_any_and_a_bracket_is_itself() {
    let case = Case::following();
    let other = "Host other\n IdentityFile key\n";
    for name in [
        "127.1",
        "10.0.0.1",
        "0x7f000001",
        "2130706433",
        "127.0x1",
        "0:0::1",
    ] {
        let text = format!("{other}Host far.invalid\n HostName {name}\n");
        let refused = case.with_ssh_settings(&text).expect(name);
        assert!(refused.contains(SHORT), "{refused}");
        let jump = format!("{other}Host far.invalid\n ProxyJump o@[{name}]:22\n");
        assert!(case.with_ssh_settings(&jump).is_some(), "{name}");
        let unused = format!("{other}Host near.invalid\n HostName {name}\n");
        assert_eq!(case.with_ssh_settings(&unused), None);
    }
    let named = format!("{other}Host far.invalid\n HostName 1and1.invalid\n");
    assert_eq!(case.with_ssh_settings(&named), None);
    for pattern in ["[f]ar.invalid", "[a-z]ar.invalid", "*[!x]"] {
        let text = format!("Host {pattern}\n IdentityFile key\n");
        assert_eq!(case.with_ssh_settings(&text), None, "{pattern}");
    }
    let itself = "HostName [fd00::1]\nHost [fd*\n IdentityFile key\n";
    assert!(case.with_ssh_settings(itself).is_some());

    let trust = owner(&case, None, Vec::new());
    fs::write(case.home().join(".ssh/config"), other).unwrap();
    let to = |server: &str| {
        let address = address(&format!("git@{server}:o/x.git")).unwrap();
        trust.unasked(&address, &SignIn::default())
    };
    assert!(to("127.1").is_err());
    assert_eq!(to("far.invalid"), Ok(()));
}

/// The owner of a case. Inputs: the usual file of ssh settings for the whole computer, when those
/// count, and the folders a program is looked for in.
fn owner(case: &Case, all_ssh: Option<PathBuf>, looked_in: Vec<PathBuf>) -> Trust<'static> {
    fs::create_dir_all(case.home().join(".ssh")).unwrap();
    Trust {
        theirs: vec![case.project.clone()],
        open: Box::new(|_| false),
        home: case.home(),
        looked_in,
        known: RefCell::default(),
        all_ssh,
    }
}
