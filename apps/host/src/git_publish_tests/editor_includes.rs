//! The files the owner's ssh settings include, which are judged as the settings themselves are.

use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::super::editor::address::address;
use super::super::editor::sign_in::{SignIn, Trust};
use super::Case;

/// The most files one after the other that ssh follows from its first one.
const DEEP: usize = 16;

impl Case {
    fn ssh_folder(&self) -> PathBuf {
        self.home().join(".ssh")
    }

    /// Writes a file of the owner's below `.ssh`, with its folders.
    fn ssh_file(&self, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let file = self.ssh_folder().join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, text).unwrap();
        file
    }

    /// The sentence a fetch is refused with, which never started the owner's ssh.
    fn refused(&self) -> String {
        let refused = self.reaches("fetch").0.expect_err("refused");
        assert!(!self.went_out(), "{refused}");
        refused
    }
}

/// A case whose project holds `theirs`, a file of ssh settings, and to whose folder
/// `.ssh/conf.d/linked` and `.ssh/away` lead.
fn case() -> Case {
    let case = Case::following();
    case.write("theirs", "User o\n");
    let theirs = case.project.join("theirs");
    case.ssh_file("conf.d/1.conf", "User o\n");
    case.ssh_file("own", "User o\n");
    symlink(&theirs, case.ssh_folder().join("conf.d/linked")).unwrap();
    symlink(&theirs, case.ssh_folder().join("conf.d/.hidden")).unwrap();
    symlink(&theirs, case.ssh_folder().join("a file")).unwrap();
    symlink(&case.project, case.ssh_folder().join("away")).unwrap();
    case
}

#[test]
fn a_file_the_ssh_settings_include_is_judged_like_the_settings() {
    let case = case();
    let theirs = case.project.join("theirs");
    let whole = format!("\n\nInclude {}\n", theirs.display());
    case.ssh_file("nested", "\n\nInclude away/theirs\n");
    for text in [
        whole.as_str(),
        "\n\nInclude away/theirs\n",
        "\n\nInclude ~/.ssh/away/theirs\n",
        "\n\nInclude away/not-there\n",
        "Host a\n User o\n  include own away/theirs\n",
        "Host a\nMatch host b\nInclude=away/theirs\n",
        "\n\n\"Include\" \"a file\"\n",
        "\n\nInc\"lude\" 'a file'\n",
        "\n\n=Include a\\ file\n",
        "\n\n\tInclude = missing\taway/theirs # own\r\n",
        "\n\nInclude conf.d/*\n",
        "\n\nInclude conf.d/link??\n",
        "\n\nInclude conf.d/.h*\n",
        "\n\nInclude conf.d/[k-m]inked\n",
        "\n\nInclude */linked\n",
        "\n\nInclude away/*.conf\n",
        "\n\nInclude aw*/*.conf\n",
        "\n\nInclude conf.d/../away/theirs\n",
    ] {
        case.ssh_file("config", text);
        let refused = case.refused();
        assert!(refused.contains("an agent may change it"), "{refused}");
        assert!(
            refused.contains("line 3 of `~/.ssh/config`"),
            "{text}: {refused}"
        );
    }
    case.ssh_file("config", "Include nested\n");
    let refused = case.refused();
    assert!(refused.contains("line 3 of `~/.ssh/nested`"), "{refused}");
}

#[test]
fn an_include_whose_files_are_not_certain_is_refused_with_its_line() {
    let case = case();
    for text in [
        &b"\nInclude %d/own\n"[..],
        b"\nInclude ${HOME}/own\n",
        b"\nInclude $HOME/own\n",
        b"\nInclude ~o/own\n",
        b"\nInclude own \"own\n",
        b"\nInclude \"\"\n",
        b"\nInclude ow\\n\n",
        b"\nInclude own\\\\*\n",
        b"\nInclude own\xff\n",
        b"\nInclude own\0more\n",
        b"\nHost \xff\nInclude %d/own\n",
    ] {
        case.ssh_file("config", text);
        let refused = case.refused();
        let line = text.iter().filter(|byte| **byte == b'\n').count();
        let named = format!("Line {line} of `~/.ssh/config` includes");
        assert!(refused.starts_with(&named), "{refused}");
        assert!(refused.contains("whole path"), "{refused}");
    }
}

#[test]
fn an_include_that_cannot_be_read_is_refused_with_its_line() {
    let case = case();
    let closed = case.ssh_file("closed", "User o\n");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    let pipe = case.ssh_folder().join("pipe");
    let made = Command::new("mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    case.ssh_file("large", vec![b'#'; (1 << 20) + 1]);
    for name in ["closed", "pipe", "large"] {
        case.ssh_file("config", format!("\nInclude {name}\n"));
        let refused = case.refused();
        let said = format!("`~/.ssh/{name}`, which line 2 of `~/.ssh/config` includes, cannot");
        assert!(refused.contains(&said), "{refused}");
    }
    let shut = case.ssh_folder().join("shut");
    fs::create_dir(&shut).unwrap();
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o000)).unwrap();
    case.ssh_file("config", "\nInclude shut/*\n");
    let refused = case.refused();
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(refused.contains("line 2 of `~/.ssh/config`"), "{refused}");
}

#[test]
fn the_owners_own_includes_are_used() {
    let case = case();
    case.ssh_file("own", "Include conf.d/1.conf\n");
    let own = case.ssh_folder().join("own");
    let text = format!(
        "# Include away/theirs\n#Include away/theirs\nInclude own missing ~/.ssh/own {}\n\
         Include conf.d/?.conf conf.d/[0-9].conf none/*\nInclude conf.d /dev/null\n\
         User include\nHost include away/theirs\n Include own # away/theirs\n\
         IncludeMore away/theirs\n Include conf.d/*.conf\r\n",
        own.display()
    );
    case.ssh_file("config", text);
    assert_eq!(case.reaches("fetch").0.unwrap().code, 0);
}

#[test]
fn includes_are_followed_as_deep_as_ssh_does() {
    let case = case();
    for at in 1..DEEP {
        case.ssh_file(&at.to_string(), format!("Include {}\n", at + 1));
    }
    case.ssh_file("config", "Include 1\n");
    case.ssh_file(&DEEP.to_string(), "User o\n");
    assert_eq!(case.reaches("fetch").0.unwrap().code, 0);
    fs::remove_file(case.home().join("ssh.log")).unwrap();

    case.ssh_file(&DEEP.to_string(), "\nInclude own\n");
    let refused = case.refused();
    let named = format!("Line 2 of `~/.ssh/{DEEP}` includes");
    assert!(refused.starts_with(&named), "{refused}");
    assert!(refused.contains("than the 16 in a row"), "{refused}");
}

#[test]
fn files_that_include_each_other_end() {
    let case = case();
    case.ssh_file("own", "Include config own conf.d/*.conf\n");
    case.ssh_file("config", "Include own config\nInclude own away/theirs\n");
    let refused = case.refused();
    assert!(refused.contains("line 2 of `~/.ssh/config`"), "{refused}");
}

#[test]
fn the_ssh_settings_a_command_names_are_followed_too() {
    let case = case();
    let ssh = case.home().join("ssh").display().to_string();
    let named = |options: &str| {
        let text = format!("[core]\n\tsshCommand = {ssh} {options}\n[ssh]\n\tvariant = ssh\n");
        fs::write(case.home().join(".gitconfig"), text).unwrap();
    };
    fs::write(case.home().join("work"), "\nInclude away/theirs\n").unwrap();
    for options in [
        "-F ~/work",
        "-F  ~/work",
        "-4F $HOME/work",
        "-i ~/key -vF ~/work",
    ] {
        named(options);
        let refused = case.refused();
        assert!(refused.contains("line 2 of `~/work`"), "{refused}");
    }
    for options in ["-F /dev/null", "-F none", "-i ~/work", "-oForwardAgent=no"] {
        named(options);
        assert_eq!(case.reaches("fetch").0.unwrap().code, 0, "{options}");
    }
}

#[test]
fn more_files_than_the_editor_follows_are_refused() {
    let case = case();
    for at in 0..1030 {
        case.ssh_file(&format!("many/{at}"), "");
    }
    case.ssh_file("config", "Include many/*\n");
    let refused = case.refused();
    assert!(refused.contains("more than 1024 files"), "{refused}");
}

/// The files of a folder that ssh takes settings from. Each holds `SendEnv F_<number>`, and ssh
/// reads no file but those the settings name by their whole path.
fn read_by_ssh(case: &Case, settings: &Path) -> Vec<String> {
    let out = Command::new("/usr/bin/ssh")
        .args(["-G", "-F"])
        .arg(settings)
        .arg("host.invalid")
        .env_clear()
        .env("HOME", case.home())
        .output()
        .unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    let names = said
        .lines()
        .filter_map(|line| line.strip_prefix("sendenv F_"));
    names.map(str::to_owned).collect()
}

#[test]
fn every_file_ssh_reads_is_judged() {
    let case = Case::following();
    let names = [
        "a", "b.conf", "c d", "e]", "f-g", ".h", "\u{e9}", "{x}", "[y", "9",
    ];
    let below = case.home().join("below");
    fs::create_dir(&below).unwrap();
    for (at, name) in names.iter().enumerate() {
        fs::write(below.join(name), format!("SendEnv F_{at}\n")).unwrap();
    }
    let starts = [
        "Include ",
        "\tinclude=",
        "=INCLUDE = ",
        "\"Inc\"lude ",
        "\"\"Include\t",
    ];
    let starts = starts.map(|start| format!("Host host.invalid\n{start}"));
    let there = address("ssh://host.invalid/x").unwrap();
    let mut read = 0;
    for name in [
        "a",
        "*",
        "?",
        "??",
        "*.conf",
        "'c d'",
        "\"c d\"",
        "c\\ d",
        "c' 'd",
        "[a-c]*",
        "[!a]",
        "[!a-c]*",
        "[]e]*",
        "*[]]",
        "[^a]",
        "[[:digit:]]",
        "[[:alpha:]9]",
        "[a",
        "[[]y",
        "[[:y",
        "?[-x]?",
        "f[a--]g",
        ".*",
        ".[h]",
        "{x}",
        "[!-~]",
        "*?",
        "a*a",
        "missing",
        "a#b",
        "a\r",
    ] {
        for start in &starts {
            let settings = case.ssh_file("config", format!("{start}{}/{name}\n", below.display()));
            let trust = Trust {
                theirs: Vec::new(),
                open: Box::new(|_| false),
                home: case.home(),
                looked_in: Vec::new(),
                known: RefCell::default(),
                all_ssh: None,
            };
            trust.unasked(&there, &SignIn::default()).expect(name);
            let known = trust.known.borrow();
            for at in read_by_ssh(&case, &settings) {
                let file = below.join(names[at.parse::<usize>().unwrap()]);
                let judged = known.keys().any(|step| step.at == file);
                assert!(judged, "{start}{name} reads {}", file.display());
                read += 1;
            }
        }
    }
    assert!(read >= 150, "{read}");
}
