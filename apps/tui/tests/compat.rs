#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use kernel_processes::update::service_step;
use kernel_processes::version::VERSION;

/// A bundle folder holding the command under its released name beside a fake terminal
/// client, and a home holding what 2.4.4 kept.
struct Installed {
    temp: tempfile::TempDir,
    command: PathBuf,
}

impl Installed {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("a temp folder");
        let bundle = temp.path().join("bundle");
        fs::create_dir(&bundle).expect("the bundle");
        let command = bundle.join("crazyagent");
        fs::copy(env!("CARGO_BIN_EXE_crazyagent-cli"), &command).expect("the command");
        let tui = bundle.join("crazyagent-tui");
        fs::write(&tui, "#!/bin/sh\necho \"tui $*\"\nexit 7\n").expect("the fake client");
        fs::set_permissions(&tui, fs::Permissions::from_mode(0o755)).expect("executable");
        let host = bundle.join("crazyagent-host");
        fs::write(&host, "#!/bin/sh\necho \"host $*\"\n").expect("the fake host");
        fs::set_permissions(&host, fs::Permissions::from_mode(0o755)).expect("executable");
        let data = temp.path().join("home/.crazyagent");
        fs::create_dir_all(&data).expect("the old data");
        fs::write(data.join("engine.db"), "2.4.4").expect("a row");
        Self { temp, command }
    }

    fn run(&self, program: &Path, args: &[&str]) -> Output {
        Command::new(program)
            .args(args)
            .env("HOME", self.temp.path().join("home"))
            .env("XDG_DATA_HOME", self.temp.path().join("home/data"))
            .output()
            .expect("ran")
    }

    /// What the command said and the code it left with.
    fn said(&self, args: &[&str]) -> (String, String, Option<i32>) {
        let out = self.run(&self.command, args);
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).expect("text");
        (text(out.stdout), text(out.stderr), out.status.code())
    }

    fn old_data(&self) -> Vec<(String, String)> {
        fs::read_dir(self.temp.path().join("home/.crazyagent"))
            .expect("the old data")
            .map(|entry| entry.expect("an entry").path())
            .map(|path| {
                let text = fs::read_to_string(&path).expect("readable");
                (path.display().to_string(), text)
            })
            .collect()
    }
}

#[test]
fn every_call_2_4_4_makes_reaches_the_host_beside_it_and_leaves_its_data_alone() {
    let installed = Installed::new();
    let before = installed.old_data();
    for action in ["stop", "start", "link-cli"] {
        let mut command = Command::new(&installed.command);
        command.args(["service", action]);
        command.env("HOME", installed.temp.path().join("home"));
        let said = service_step(&mut command, action).expect(action);
        assert_eq!(said, format!("host service {action}"));
    }
    let engine = installed.run(&installed.command, &["engine"]);
    assert!(engine.status.success() && engine.stdout.is_empty());
    let version = installed.run(&installed.command, &["--version"]);
    let said = String::from_utf8(version.stdout).expect("text");
    let words: Vec<&str> = said.split_whitespace().take(2).collect();
    assert_eq!(words, ["crazyagent", VERSION]);
    assert_eq!(installed.old_data(), before);
}

#[test]
fn the_2_4_4_command_link_opens_the_terminal_client() {
    let installed = Installed::new();
    let link = installed.temp.path().join("crazyagent");
    symlink(&installed.command, &link).expect("the old link");
    let opened = installed.run(&link, &["tui"]);
    assert_eq!(opened.stdout, b"tui \n");
    assert_eq!(opened.status.code(), Some(7));
    fs::remove_file(installed.command.with_file_name("crazyagent-tui")).expect("removed");
    assert_eq!(installed.run(&link, &[]).status.code(), Some(1));
}

#[test]
fn help_and_notices_are_answered_by_the_command_itself() {
    let installed = Installed::new();
    for word in ["--help", "-h", "help"] {
        let (out, _, code) = installed.said(&[word]);
        assert_eq!(code, Some(0), "{word}");
        for line in [
            "crazyagent tui [SOCKET]",
            "crazyagent service install|uninstall|start|stop|status|link-cli",
            "crazyagent update [--check] [--channel stable|dev]",
        ] {
            assert!(out.contains(line), "{out}");
        }
    }
    let (out, _, code) = installed.said(&["--third-party-notices"]);
    assert_eq!(code, Some(0));
    assert!(out.starts_with("# Third-party notices"), "{out}");
}

#[test]
fn a_word_it_does_not_know_is_a_usage_error_and_starts_nothing() {
    let installed = Installed::new();
    for args in [&["launch"][..], &["--version", "x"], &["service"]] {
        let (out, err, code) = installed.said(args);
        if args == ["service"] {
            assert_eq!((out.as_str(), code), ("host service\n", Some(0)));
        } else {
            assert_eq!((out.as_str(), code), ("", Some(2)), "{args:?}");
            assert!(err.contains("usage: crazyagent"), "{err}");
        }
    }
    let (out, _, code) = installed.said(&["tui", "/tmp/a.sock"]);
    assert_eq!((out.as_str(), code), ("tui /tmp/a.sock\n", Some(7)));
}

#[test]
fn a_service_word_without_the_host_program_fails() {
    let installed = Installed::new();
    fs::remove_file(installed.command.with_file_name("crazyagent-host")).expect("removed");
    let (_, err, code) = installed.said(&["service", "status"]);
    assert_eq!(code, Some(1));
    assert!(err.contains("Install CrazyAgent again"), "{err}");
}

#[test]
fn a_bad_update_channel_prints_the_usage_and_saves_nothing() {
    let installed = Installed::new();
    let (out, err, code) = installed.said(&["update", "--channel", "nightly"]);
    assert_eq!((out.as_str(), code), ("", Some(2)));
    assert!(err.contains("usage: crazyagent update"), "{err}");
    let made = installed.temp.path().join("home/Library");
    assert!(!made.exists());
    assert!(!installed.temp.path().join("home/.local").exists());
}

#[test]
fn the_tui_word_reaches_the_real_client_with_its_own_words_only() {
    let installed = Installed::new();
    let client = installed.command.with_file_name("crazyagent-tui");
    fs::copy(env!("CARGO_BIN_EXE_crazyagent-tui"), client).expect("the real client");
    let (out, _, code) = installed.said(&["tui", "--help"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("usage: crazyagent-tui [SOCKET]"), "{out}");
    let nowhere = installed.temp.path().join("none.sock");
    let (_, err, code) = installed.said(&["tui", nowhere.to_str().expect("text")]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("tui_connect_failed"), "{err}");
}
