//! The ways an owner usually writes their ssh settings, and what ssh does with those that are
//! written in an unusual way.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use super::super::editor::address::address;
use super::super::editor::sign_in::{SignIn, Trust};
use super::Case;

const SHORT: &str = "without its whole path";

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
