use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use super::super::editor::mirror::COPIES;
use super::super::editor::sign_in::{Found, Trust, kept};
use super::Case;
use super::editor_reach::Left;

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
