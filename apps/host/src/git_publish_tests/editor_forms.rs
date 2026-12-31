//! The ways an owner usually writes their ssh settings, and what ssh does with those that are
//! written in an unusual way.

use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::super::editor::address::address;
use super::super::editor::sign_in::{Found, SignIn, Trust, kept};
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
        let line = format!("ControlPath ~/none/%k/x\n{keyword} ..\n");
        assert!(case.with_ssh_settings(&line).is_some(), "{keyword}");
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
        "127.0.0.01",
        "::102:304",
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

#[test]
fn an_address_as_ssh_writes_it_is_a_server_like_any_other() {
    let case = Case::following();
    let trust = owner(&case, None, Vec::new());
    let block = |server: &str| format!("Host {server}\n IdentityFile key\n");
    let config = |text: &str| fs::write(case.home().join(".ssh/config"), text).unwrap();
    let to = |text: &str| trust.unasked(&address(text).unwrap(), &SignIn::default());
    for name in [
        "192.168.12.34",
        "0.0.0.0",
        "fd00::1",
        "::1",
        "::ffff:1.2.3.4",
    ] {
        let itself = format!("git@{name}:o/x.git");
        let home = format!("Host home\n HostName {name}\n");
        let jump = format!("Host home\n ProxyJump o@[{name}]:22\n");
        let mut ways = vec![(home.as_str(), "git@home:x.git"), (&jump, "git@home:x.git")];
        ways.extend((!name.contains(':')).then_some(("", itself.as_str())));
        for (way, remote) in ways {
            config(&format!(
                "{way}{}Match final host 10.*\n User o\n",
                block("other")
            ));
            assert_eq!(to(remote), Ok(()), "{way}{remote}");
            config(&format!(
                "{way}Match final host {name}\n IdentityFile key\n"
            ));
            assert!(to(remote).unwrap_err().contains(SHORT), "{way}{remote}");
        }
    }
    config(&block("other"));
    for remote in [
        "127.1",
        "0x7f000001",
        "2130706433",
        "127.0.0.01",
        "256.0.0.1",
    ] {
        let refused = to(&format!("git@{remote}:o/x.git")).expect_err(remote);
        assert!(refused.contains(SHORT), "{refused}");
    }
}

#[test]
fn an_ssh_that_reads_from_a_file_is_seen_as_ssh() {
    let case = Case::following();
    let jump = "Host jump.invalid\n IdentityFile key\n";
    let far = "Host far.invalid\n ProxyCommand";
    for command in [
        "ssh</dev/null -W %h:%p jump.invalid",
        "ssh </dev/null -W %h:%p jump.invalid",
        "ssh < /dev/null jump.invalid -W %h:%p",
        "ssh 2>/dev/null jump.invalid -W %h:%p",
        "ssh -T</dev/null jump.invalid",
        "ssh -W %h:%p jump.invalid</dev/null",
        "/usr/bin/ssh>/dev/null jump.invalid",
        "SSH jump.invalid",
    ] {
        let refused = case.with_ssh_settings(&format!("{jump}{far} {command}\n"));
        let refused = refused.expect(command);
        assert!(refused.starts_with("Line 2 of"), "{command}: {refused}");
        assert!(refused.contains(SHORT), "{refused}");
        let used = case.with_ssh_settings(&format!("Host 2\n IdentityFile key\n{far} {command}\n"));
        assert_eq!(used, None, "{command}");
    }
    for command in [
        "ssh</dev/null -F conf a.invalid",
        "ssh -p2< /dev/null a.invalid",
    ] {
        assert!(
            case.with_ssh_settings(&format!("{far} {command}\n"))
                .is_some()
        );
    }
}

#[test]
fn an_option_of_ssh_with_a_redirect_on_it_is_not_used() {
    for options in [
        "-F ~/conf</dev/null",
        "-F/etc/conf>/dev/null",
        "-J jump.invalid</dev/null",
        "-oProxyJump=jump.invalid</dev/null",
        "-o HostName=near.invalid</dev/null",
        "-p 22</dev/null",
    ] {
        let refused = taken("core.sshcommand", &format!("ssh {options}")).expect_err(options);
        assert!(refused.contains(UNCLEAR), "{options}: {refused}");
    }
    for options in [
        "-o 'ProxyCommand ssh -W %h:%p jump.invalid 2>/dev/null'",
        "-4</dev/null",
        "-J jump.invalid </dev/null",
    ] {
        taken("core.sshcommand", &format!("ssh {options}")).expect(options);
    }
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

/// How a sign-in to `github.com` goes with one git setting.
fn signs_in(trust: &Trust<'_>, https: bool, key: &str, value: &str) -> Result<(), String> {
    let found = Found {
        file: trust.home.join(".gitconfig"),
        key: key.into(),
        value: Some(value.into()),
    };
    let sign_in = kept(vec![found], trust)?;
    let there = address(match https {
        true => "https://github.com/o/x.git",
        false => "git@github.com:o/x.git",
    })?;
    sign_in.fits(&there)?;
    trust.unasked(&there, &sign_in)
}

#[test]
fn the_ssh_settings_are_judged_for_a_helper_that_starts_ssh() {
    let case = Case::following();
    let all = case.home().join("all");
    let trust = owner(&case, Some(all.clone()), Vec::new());
    let config = case.home().join(".ssh/config");
    let goes = |helper: &str| signs_in(&trust, true, "credential.helper", helper);
    let starts = [
        "!ssh o@a.invalid token",
        "!sh -c 'ssh a.invalid token'",
        "/usr/bin/ssh a",
    ];
    for (own, every) in [("IdentityFile key\n", ""), ("", "IdentityFile key\n")] {
        fs::write(&config, own).unwrap();
        fs::write(&all, every).unwrap();
        for helper in starts {
            let refused = goes(helper).expect_err(helper);
            assert!(refused.starts_with("Line 1 of"), "{refused}");
            assert!(refused.contains(SHORT), "{refused}");
        }
        assert_eq!(goes("!own token"), Ok(()));
    }
    fs::write(&all, "").unwrap();
    for helper in starts {
        assert_eq!(goes(helper), Ok(()), "{helper}");
    }
}

/// Writes a program `ssh` that has the name of its settings file in it. Output: the program and
/// that file.
fn made_with_settings(folder: &Path) -> (PathBuf, PathBuf) {
    let (program, settings) = (folder.join("bin/ssh"), folder.join("etc/ssh/ssh_config"));
    for file in [&program, &settings] {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
    }
    let text = format!("\u{1}\0%s/ssh_config\0{}\0\u{2}", settings.display());
    fs::write(&program, text).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    (program, settings)
}

#[test]
fn an_ssh_from_elsewhere_is_judged_with_the_settings_file_it_reads() {
    let case = Case::following();
    let all = case.home().join("all");
    let (program, settings) = made_with_settings(&case.home().join("brew"));
    let bin = program.parent().unwrap().to_owned();
    let own = case.home().join(".ssh/config");
    let by_name = owner(&case, Some(all.clone()), vec![bin]);
    let by_path = owner(&case, Some(all.clone()), Vec::new());
    let path = program.display();
    let connect = format!("ProxyCommand {path} -W %h:%p a.invalid\n");
    fs::create_dir(settings.with_file_name("more")).unwrap();
    let included = settings.with_file_name("more/1.conf");
    for (trust, ssh, config) in [
        (&by_name, "ssh -4".to_owned(), ""),
        (&by_path, format!("{path} -4"), ""),
        (&by_path, "ssh -4".to_owned(), connect.as_str()),
    ] {
        fs::write(&own, config).unwrap();
        let goes = || signs_in(trust, false, "core.sshcommand", &ssh);
        fs::write(&settings, "Include more/*\n").unwrap();
        fs::write(&all, "").unwrap();
        fs::write(&included, "").unwrap();
        assert_eq!(goes(), Ok(()), "{ssh}");
        fs::write(&included, "IdentityFile key\n").unwrap();
        let refused = goes().expect_err(&ssh);
        assert!(refused.contains("brew/etc/ssh/more/1.conf`"), "{refused}");
        fs::write(&included, "").unwrap();
        fs::write(&all, "IdentityFile key\n").unwrap();
        assert!(goes().unwrap_err().contains("Line 1 of `~/all`"));
    }
    let helper = format!("!{path} a.invalid token");
    fs::write(&all, "").unwrap();
    fs::write(&settings, "IdentityFile key\n").unwrap();
    fs::write(&own, "").unwrap();
    assert!(signs_in(&by_path, true, "credential.helper", &helper).is_err());
    let none = owner(&case, None, Vec::new());
    assert_eq!(
        signs_in(&none, false, "core.sshcommand", &format!("{path} -4")),
        Ok(())
    );
}

#[test]
fn the_text_of_this_computers_ssh_names_its_settings_file() {
    let case = Case::following();
    let trust = owner(
        &case,
        Some(case.home().join("all")),
        vec!["/usr/bin".into()],
    );
    let there = address("git@github.com:o/x.git").unwrap();
    let _either_way = trust.unasked(&there, &SignIn::default());
    let known = trust.known.borrow();
    let read = |file: &str| known.keys().any(|step| step.at == Path::new(file));
    assert!(read("/etc/ssh/ssh_config") || read("/private/etc/ssh/ssh_config"));
}
