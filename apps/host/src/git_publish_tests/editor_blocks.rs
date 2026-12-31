use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use kernel_processes::finding::Places;

use super::super::editor::address::address;
use super::super::editor::mirror::COPIES;
use super::super::editor::sign_in::{Found, SignIn, Trust, kept};
use super::Case;
use super::editor_reach::Left;
use crate::layout::{LayoutScope, host_finding_seed};

impl Case {
    /// Writes a program of the owner's in their home. Output: its path.
    fn program(&self, name: &str, text: &str) -> PathBuf {
        let program = self.home().join(name);
        fs::write(&program, format!("#!/bin/sh\n{text}\n")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    /// Fetches while the private folder of the git that signs in holds a program `h`, the same
    /// one as `bin/connect`, and a file `conf`. Output: how it went, and whether a program ran.
    pub(super) fn fetches_among_planted(&self) -> (Left, bool) {
        let ran = self.home().join("ran");
        let plant = |point: &str| {
            if point != "settings-judged" {
                return;
            }
            let copies = fs::read_dir(self.layout.state_root().join(COPIES)).unwrap();
            let folders = copies.map(|entry| entry.unwrap().path());
            let private = folders.filter(|path| path.extension().is_none_or(|end| end != "git"));
            for folder in private {
                fs::create_dir_all(folder.join("bin")).unwrap();
                fs::write(folder.join("conf"), "planted\n").unwrap();
                for name in ["h", "bin/connect"] {
                    let text = format!("#!/bin/sh\n: > {}\n", ran.display());
                    fs::write(folder.join(name), text).unwrap();
                    let runs = fs::Permissions::from_mode(0o755);
                    fs::set_permissions(folder.join(name), runs).unwrap();
                }
            }
        };
        let left = self.asks_while("fetch", &|| false, &|_| panic!("asked"), &plant);
        (left, ran.exists())
    }

    /// How a fetch goes once `.ssh/config` holds a text. Output: the sentence it is refused with.
    fn with_blocks(&self, text: &str) -> Option<String> {
        let folder = self.home().join(".ssh");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("config"), text).unwrap();
        self.reaches("fetch").0.err()
    }
}

#[test]
fn a_bare_name_leads_to_nothing_in_the_folder_of_the_git_that_signs_in() {
    let case = Case::following();
    let read = case.home().join("read");
    let nc = case.program("nc", "cat \"$2\" > \"$(dirname \"$0\")/read\"");
    let jump = case.program(
        "jump",
        "for each do case $each in ProxyCommand*) exec sh -c \"exec ${each#ProxyCommand }\";; esac; done",
    );
    for command in [
        "PATH=bin connect".to_owned(),
        "sh h".to_owned(),
        format!(
            "{} -o 'ProxyCommand {} -F conf'",
            jump.display(),
            nc.display()
        ),
    ] {
        let text = format!("[core]\n\tsshCommand = \"{command}\"\n[ssh]\n\tvariant = ssh\n");
        fs::write(case.home().join(".gitconfig"), text).unwrap();
        let ((left, _), ran) = case.fetches_among_planted();
        assert_ne!(left.unwrap().code, 0, "{command}");
        assert!(!ran, "{command}");
    }
    assert_eq!(fs::read_to_string(read).unwrap(), "");

    case.settings("");
    assert_eq!(case.reaches("fetch").0.unwrap().code, 0);
    let env = fs::read_to_string(case.home().join("ssh.env")).unwrap();
    assert!(env.lines().any(|line| line == "PWD=/"), "{env}");
}

#[test]
fn a_bare_name_that_leads_from_the_top_folder_to_a_temp_folder_is_not_used() {
    let trust = Trust {
        theirs: Vec::new(),
        open: Box::new(|step| step.at.starts_with("/tmp")),
        home: "/home/o".into(),
        looked_in: Vec::new(),
        known: RefCell::default(),
        all_ssh: None,
    };
    for (key, value) in [
        ("core.sshcommand", "PATH=tmp connect"),
        ("core.sshcommand", "PATH=bin:tmp connect"),
        ("core.sshcommand", "ssh -o 'ProxyCommand sh tmp'"),
    ] {
        let found = Found {
            file: "/home/o/.gitconfig".into(),
            key: key.into(),
            value: Some(value.into()),
        };
        let refused = kept(vec![found], &trust).expect_err(value);
        assert!(refused.contains("an agent may change it"), "{refused}");
    }
}

#[test]
fn a_block_of_the_ssh_settings_for_other_servers_refuses_nothing() {
    let case = Case::following();
    for text in [
        "Host i-* mi-*\n ProxyCommand sh -c \"aws ssm start-session $(cat place) | cat\"\n",
        "Host work-*\n IdentityFile key\n ControlPath cm\n LocalForward ./near 80\n",
        "Host github.com !far.invalid\n IdentityFile key\n",
        "Host far.invalid.org xfar.invalid\n IdentityFile key\n",
        "Match host work-* exec \"check | grep x\"\n ProxyCommand ./connect\n",
        "Match originalhost a,b exec ./check\n IdentityFile key\n",
        "Host far.invalid\n ProxyJump o@jump.invalid:22\nHost jump\n IdentityFile key\n",
        "Host far.invalid\n CanonicalizeHostname no\nHost other\n IdentityFile key\n",
        "Host other\n CanonicalizeHostname yes\n HostName far.invalid\n IdentityFile key\n",
    ] {
        assert_eq!(case.with_blocks(text), None, "{text}");
    }
}

#[test]
fn a_block_of_the_ssh_settings_that_may_apply_is_judged() {
    let case = Case::following();
    let line = "IdentityFile key\n";
    let run = "ProxyCommand sh -c \"$(cat place)\"\n";
    let included = case.home().join("included");
    fs::write(&included, "Match exec ./check\n User o\n").unwrap();
    let within = format!("Host other\n Include {}\n", included.display());
    for text in [
        line.to_owned(),
        format!("Host *\n {line}"),
        format!("Host far.*\n {line}"),
        format!("Host other f?r.invalid\n {line}"),
        format!("Host FAR.invalid\n {line}"),
        format!("Host far.invalid\n {run}"),
        "Host far.invalid\n ProxyCommand nc %h %p | cat\n".to_owned(),
        format!("Host * !far.invalid\n {line}"),
        format!("Host !other\n {line}"),
        format!("Host far.invalid\n HostName real.invalid\nHost real.invalid\n {line}"),
        format!("Match host real.*\n {line}Host far.invalid\n HostName real.invalid\n"),
        format!("HostName %h.corp.invalid\nHost *.corp.invalid\n {line}"),
        format!("HostName %k\nHost other\n {line}"),
        format!("Match exec /usr/bin/true\n {line}"),
        format!("Match user o\n {line}"),
        format!("Match !host far.invalid\n {line}"),
        format!("Match host other,far.invalid\n {line}"),
        format!("Match all\n {line}"),
        format!("Match final\n {line}"),
        "Match exec ./check host other\n User o\n".to_owned(),
        format!("CanonicalizeHostname yes\nHost other\n {line}"),
        format!("Host far.invalid\n ProxyJump a.invalid,o@jump.invalid:22\nHost jump.*\n {line}"),
        format!("Host jump\n {line}Host *.invalid\n ProxyCommand ssh -4 -W %h:%p o@jump nc\n"),
        format!("Host jump-*\n {line}Host far.*\n ProxyCommand ssh -p 2 jump-%h nc\n"),
        within,
    ] {
        let _none_yet = fs::remove_file(case.home().join("ssh.log"));
        assert!(case.with_blocks(&text).is_some(), "{text}");
        assert!(!case.went_out(), "{text}");
    }
    let options = "-o 'ProxyJump jump.invalid'";
    let ssh = case.home().join("ssh").display().to_string();
    let text = format!("[core]\n\tsshCommand = {ssh} {options}\n[ssh]\n\tvariant = ssh\n");
    fs::write(case.home().join(".gitconfig"), text).unwrap();
    let jump = format!("Host jump.invalid\n {line}");
    assert!(case.with_blocks(&jump).is_some());
}

#[test]
fn the_block_of_a_server_on_the_way_is_judged_when_the_way_leads_there() {
    let case = Case::following();
    let theirs = case.project.join("theirs").display().to_string();
    let end = |name: &str| format!("Host second\n IdentityFile {name}\n");
    let first = "Host first\n HostName first.invalid\nHost first.invalid\n ProxyJump second\n";
    let there = "Host far.invalid\n ProxyJump first\n";
    for (name, why) in [
        ("key", "without its whole path"),
        (theirs.as_str(), "an agent may change it"),
    ] {
        let refused = case.with_blocks(&format!("{}{first}{there}", end(name)));
        let refused = refused.expect(name);
        assert!(refused.contains(why), "{refused}");
        assert!(refused.contains("ine 2 of `~/.ssh/config`"), "{refused}");
        assert!(!case.went_out());
    }
    let elsewhere = "Host other\n ProxyJump first\n";
    let unused = case.with_blocks(&format!("{}{first}{elsewhere}", end("key")));
    assert_eq!(unused, None);

    let _it_went = fs::remove_file(case.home().join("ssh.log"));
    let long: String = (0..80)
        .map(|at| format!("Host s{at}\n ProxyJump s{}\n", at + 1))
        .collect();
    let start = "Host far.invalid\n ProxyJump s0\n";
    let refused = case.with_blocks(&format!("{start}{long}Host other\n IdentityFile key\n"));
    assert!(refused.is_some_and(|why| why.contains("without its whole path")));
    assert!(!case.went_out());
}

#[test]
fn the_blocks_are_those_of_the_server_the_owners_git_settings_lead_to() {
    let case = Case::following();
    let new = "ssh://git@new.invalid/repo.git";
    case.allows(new);
    let block = |server: &str| format!("Host {server}\n IdentityFile key\n");
    let other = "far.invalid";
    for (rule, line) in [("insteadOf", "fetch"), ("pushInsteadOf", "push")] {
        let text = format!("[url \"ssh://git@new.invalid/\"]\n\t{rule} = ssh://git@far.invalid/\n");
        case.settings(&text);
        let goes = |server: &str| {
            fs::create_dir_all(case.home().join(".ssh")).unwrap();
            fs::write(case.home().join(".ssh/config"), block(server)).unwrap();
            let _none_yet = fs::remove_file(case.home().join("ssh.log"));
            case.asks(line, &|| false, &|_| true).0
        };
        let refused = goes("new.invalid").unwrap_err();
        assert!(refused.contains("without its whole path"), "{refused}");
        assert!(!case.went_out(), "{rule}");
        goes(other).expect(rule);
        assert!(case.went_out(), "{rule}");
        let log = fs::read_to_string(case.home().join("ssh.log")).unwrap();
        assert!(
            log.contains("git@new.invalid") && !log.contains(other),
            "{log}"
        );
    }
}

#[test]
fn the_ssh_settings_of_the_whole_computer_lead_to_blocks_of_the_owner() {
    let case = Case::following();
    let all = case.home().join("all");
    fs::create_dir_all(all.join("more")).unwrap();
    fs::create_dir(case.home().join(".ssh")).unwrap();
    let block = |server: &str| format!("Host {server}\n IdentityFile key\n");
    let trust = Trust {
        theirs: Vec::new(),
        open: Box::new(|_| false),
        home: case.home(),
        looked_in: Vec::new(),
        known: RefCell::default(),
        all_ssh: Some(all.join("ssh_config")),
    };
    let judged = |own: &str, all_say: &str| {
        fs::write(case.home().join(".ssh/config"), own).unwrap();
        fs::write(all.join("more/1.conf"), all_say).unwrap();
        fs::write(all.join("ssh_config"), "Host *\nInclude more/*\n").unwrap();
        trust.unasked(
            &address("git@github.com:o/x.git").unwrap(),
            &SignIn::default(),
        )
    };
    for all_say in [
        "ProxyJump jump\n",
        "Host github.com\n ProxyCommand ssh -W %h:%p jump\n",
        "HostName jump\n",
        "CanonicalizeHostname yes\n",
        &block("github.com"),
    ] {
        let refused = judged(&block("jump"), all_say).expect_err(all_say);
        assert!(refused.contains("without its whole path"), "{refused}");
    }
    assert_eq!(judged(&block("jump"), "SendEnv LANG\n"), Ok(()));
    let other = "Host unix/*\n ProxyCommand ./connect\n";
    assert_eq!(judged(&block("jump"), other), Ok(()));
}

#[test]
fn a_jump_host_written_as_an_address_is_told_apart() {
    let case = Case::following();
    for (jump, server) in [
        ("[fd00::1]:22", "fd00::1"),
        ("o@fd00::1", "fd00::1"),
        ("ssh://o@[fd00::1]:22", "fd00::1"),
    ] {
        let text =
            format!("Host far.invalid\n ProxyJump {jump}\nHost {server}\n IdentityFile key\n");
        let _none_yet = fs::remove_file(case.home().join("ssh.log"));
        assert!(case.with_blocks(&text).is_some(), "{jump}");
        assert!(!case.went_out(), "{jump}");
    }
}

/// The keys among `below` that ssh would use for a server, without reaching it.
fn used_by_ssh(case: &Case, settings: &Path, below: &Path, server: &str) -> BTreeSet<String> {
    let out = Command::new("/usr/bin/ssh")
        .args(["-G", "-F"])
        .arg(settings)
        .arg(server)
        .env_clear()
        .env("HOME", case.home())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let said = String::from_utf8(out.stdout).unwrap();
    let start = format!("identityfile {}/", below.display());
    let keys = said.lines().filter_map(|line| line.strip_prefix(&start));
    keys.map(str::to_owned).collect()
}

#[test]
fn every_block_ssh_uses_is_judged_and_none_for_other_servers() {
    let case = Case::following();
    let below = case.home().join("keys");
    fs::create_dir(&below).unwrap();
    let more = case.home().join("more");
    let key = |name: &str| format!(" IdentityFile {}/{name}\n", below.display());
    fs::write(
        &more,
        format!(
            "{}Host github.com\n{}Host b\n{}",
            key("p"),
            key("q"),
            key("r")
        ),
    )
    .unwrap();
    let include = format!(" Include {}\n", more.display());
    let (a, b, c) = (key("a"), key("b"), key("c"));
    let jumps = |text: String| (text, &["github.com", "jump"][..]);
    let one = |text: String| (text, &["github.com"][..]);
    for ((text, servers), expected) in [
        (one(format!("{a}Host *\n{b}Host i-*\n{c}")), "ab"),
        (
            one(format!(
                "Host github.*\n{a}Host gitlab.com git\n{b}Host g?thub.com\n{c}"
            )),
            "ac",
        ),
        (
            one(format!(
                "Host * !github.com\n{a}Host gitlab.com !x\n{b}Host * !x\n{c}"
            )),
            "ac",
        ),
        (
            one(format!(
                "Host github.com\n HostName ssh.github.com\nHost ssh.*\n{a}Match host ssh.*\n{b}Match host x\n{c}"
            )),
            "ab",
        ),
        (
            one(format!(
                "Host real\n{a}Host github.com\n HostName real\n{b}Match final\n{c}"
            )),
            "abc",
        ),
        (
            one(format!(
                "HostName %h.corp\nMatch host *.corp\n{a}Match originalhost github.com\n{b}Match host y,z\n{c}"
            )),
            "ab",
        ),
        (
            one(format!(
                "Match exec /usr/bin/true\n{a}Match exec /usr/bin/false\n{b}Match host x exec /usr/bin/true\n{c}"
            )),
            "ab",
        ),
        (
            one(format!("Host github.com\n{include}{a}Host b\n{b}")),
            "apq",
        ),
        (one(format!("Host b\n{include}{a}Match all\n{b}")), "b"),
        (
            one(format!(
                "HostName 192.168.12.34\nMatch final host 192.168.*\n{a}Host other\n{b}"
            )),
            "a",
        ),
        (
            one(format!(
                "HostName fd00::1\nMatch final host fd00::1\n{a}Host other\n{b}"
            )),
            "a",
        ),
        (
            one(format!(
                "HostName 127.1\nMatch final host 127.0.0.1\n{a}Host other\n{b}"
            )),
            "ab",
        ),
        (
            one(format!(
                "HostName [::1]\nMatch host [::1]\n{a}Match host [a-z:]*\n{b}Host [g]*\n{c}"
            )),
            "a",
        ),
        (one(format!("Host [g]ithub.com\n{a}Host g*\n{b}")), "b"),
        (
            jumps(format!(
                "Host github.com\n ProxyJump o@jump:22\n{a}Host jump\n{b}Host 22 o\n{c}"
            )),
            "ab",
        ),
        (
            jumps(format!(
                "Host jump\n{a}Host github.com\n ProxyCommand ssh -W %h:%p jump\n{b}Host nc\n{c}"
            )),
            "ab",
        ),
    ] {
        let settings = case.home().join("settings");
        fs::write(&settings, &text).unwrap();
        let trust = Trust {
            theirs: Vec::new(),
            open: Box::new(|_| false),
            home: case.home(),
            looked_in: Vec::new(),
            known: RefCell::default(),
            all_ssh: None,
        };
        let found = Found {
            file: case.home().join(".gitconfig"),
            key: "core.sshcommand".into(),
            value: Some(format!("ssh -F {}", settings.display())),
        };
        let sign_in = kept(vec![found], &trust).unwrap();
        let there = address("git@github.com:o/x.git").unwrap();
        trust.unasked(&there, &sign_in).expect(&text);
        let known = trust.known.borrow();
        let judged = known.keys().filter(|step| step.at.parent() == Some(&below));
        let judged: BTreeSet<String> = judged
            .map(|step| step.at.file_name().unwrap().to_str().unwrap().to_owned())
            .collect();
        for server in servers {
            let used = used_by_ssh(&case, &settings, &below, server);
            assert!(used.is_subset(&judged), "{text}: {used:?} {judged:?}");
        }
        let expected: BTreeSet<String> = expected.chars().map(String::from).collect();
        assert_eq!(judged, expected, "{text}");
    }
}

#[test]
fn a_connection_shared_in_the_temp_folder_is_refused_for_its_own_server_alone() {
    let case = Case::following();
    let _scope = LayoutScope::enter(&case.layout);
    let root = case.layout.state_root();
    let places = Places::from_environment(Some(root), host_finding_seed(&case.layout));
    let home = case.home();
    let trust = Trust {
        theirs: Vec::new(),
        open: Box::new(move |step| {
            let made_here = step.at.starts_with(&home) || home.starts_with(&step.at);
            !made_here && places.open_to_agents(step)
        }),
        home: case.home(),
        looked_in: Vec::new(),
        known: RefCell::default(),
        all_ssh: None,
    };
    let bare = Found {
        file: case.home().join(".gitconfig"),
        key: "core.sshcommand".into(),
        value: Some("ssh -o IdentitiesOnly=yes".into()),
    };
    kept(vec![bare], &trust).unwrap();
    fs::create_dir(case.home().join(".ssh")).unwrap();
    let judged = |host: &str| {
        let text = format!("Host {host}\n ControlPath /tmp/ssh-%r@%h:%p\n");
        fs::write(case.home().join(".ssh/config"), text).unwrap();
        trust.unasked(
            &address("git@github.com:o/x.git").unwrap(),
            &SignIn::default(),
        )
    };
    assert_eq!(judged("work-*"), Ok(()));
    let refused = judged("github.com").unwrap_err();
    assert_eq!(
        refused,
        "What line 2 of `~/.ssh/config` names is in a project's folder or a temp folder, or uses \
         something there, where an agent may change it. Use your own terminal."
    );
}
