#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use kernel_processes::update::service_command;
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
        let data = temp.path().join("home/.crazyagent");
        fs::create_dir_all(&data).expect("the old data");
        fs::write(data.join("engine.db"), "2.4.4").expect("a row");
        Self { temp, command }
    }

    fn run(&self, program: &Path, args: &[&str]) -> Output {
        Command::new(program)
            .args(args)
            .env("HOME", self.temp.path().join("home"))
            .output()
            .expect("ran")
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
fn every_call_2_4_4_makes_succeeds_and_leaves_its_data_alone() {
    let installed = Installed::new();
    let before = installed.old_data();
    for action in ["stop", "start", "link-cli"] {
        service_command(&installed.command, action).expect(action);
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
    assert_eq!(opened.stdout, b"tui tui\n");
    assert_eq!(opened.status.code(), Some(7));
    fs::remove_file(installed.command.with_file_name("crazyagent-tui")).expect("removed");
    assert_eq!(installed.run(&link, &[]).status.code(), Some(1));
}
