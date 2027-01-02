use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::agents::terminal::{remove_shell_startup, reset_tool_settings};
use crate::layout::HOST_HOOKS;
use kernel_sandbox::toolchains::{make_tmp, tmp_path};

/// A shell home inside a state root, with a folder outside both. What the home's short temp folder
/// holds goes with it.
struct Home {
    _dir: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    outside: PathBuf,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a folder");
        let base = dir.path().canonicalize().expect("resolves");
        let (root, outside) = (base.join("state"), base.join("outside"));
        let home = root.join("home");
        for folder in [&home, &outside] {
            fs::create_dir_all(folder).expect("a folder");
        }
        Self {
            _dir: dir,
            root,
            home,
            outside,
        }
    }

    fn put(&self, place: &str) -> PathBuf {
        let path = self.home.join(place);
        fs::create_dir_all(path.parent().expect("a folder above")).expect("the folders");
        fs::write(&path, "planted").expect("a file");
        path
    }

    fn cleared(&self) -> Result<(), &'static str> {
        remove_shell_startup(&self.home, &self.root)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(tmp_path(&self.home));
    }
}

fn nothing_at(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err()
}

/// A start file of any shell goes, fish's too, and so does a folder that has the name of one, shut
/// or not, while the rest of the home stays.
#[test]
fn a_folder_or_a_fish_file_at_the_name_of_a_start_file_is_removed() {
    let it = Home::new();
    let gone = [
        ".config/fish/config.fish",
        ".config/fish/conf.d/run.fish",
        ".config/fish/functions/ls.fish",
        ".local/share/fish/vendor_conf.d/run.fish",
        ".zcompdump",
        ".inputrc",
        ".cshrc/inside/deep",
        ".zshrc/file",
    ]
    .map(|place| it.put(place));
    let kept = [".config/other/file", ".local/share/fish/fish_history"].map(|place| it.put(place));
    let shut = it.home.join(".cshrc/inside");
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o000)).expect("shut");
    assert_eq!(it.cleared(), Ok(()));
    for path in &gone {
        assert!(nothing_at(path), "{path:?} stays");
    }
    for name in [".cshrc", ".zshrc", ".config/fish"] {
        assert!(nothing_at(&it.home.join(name)), "{name} stays");
    }
    assert!(kept.iter().all(|path| path.is_file()), "{kept:?}");
    assert_eq!(it.cleared(), Ok(()), "a home with none of them");
}

/// No link is followed out of the home, whether it has the name of a start file or of a folder above
/// one.
#[test]
fn a_link_at_the_name_of_a_start_file_loses_nothing_it_leads_to() {
    let it = Home::new();
    let theirs = it.outside.join("fish/config.fish");
    fs::create_dir(it.outside.join("fish")).expect("a folder");
    fs::write(&theirs, "theirs").expect("a file");
    symlink(&it.outside, it.home.join(".config")).expect("a link");
    symlink(&it.outside, it.home.join(".cshrc")).expect("a link");
    symlink(&theirs, it.home.join(".zshrc")).expect("a link");
    assert_eq!(it.cleared(), Ok(()));
    for name in [".config", ".cshrc", ".zshrc"] {
        assert!(nothing_at(&it.home.join(name)), "{name} stays");
    }
    assert_eq!(fs::read(&theirs).expect("kept"), b"theirs");
}

/// What a shell put into the folder first on its search path is gone before the next one starts,
/// whatever it did to that folder, and the host's own `git` there stays.
#[test]
fn a_program_left_first_on_the_search_path_is_removed() {
    let it = Home::new();
    let scratch = make_tmp(HOST_HOOKS.toolchain, &it.home).expect("the temp folder");
    let bin = scratch.join("bin");
    fs::create_dir_all(&bin).expect("the folder");
    let own = fs::read(bin.join("git")).ok();
    for name in ["ls", "-x"] {
        fs::write(bin.join(name), "planted").expect("a program");
    }
    fs::create_dir(bin.join("folder")).expect("a folder");
    symlink(&it.outside, bin.join("link")).expect("a link");
    fs::write(scratch.join("note"), "kept").expect("a file");
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o000)).expect("shut");
    fs::set_permissions(&scratch, fs::Permissions::from_mode(0o000)).expect("shut");
    assert_eq!(it.cleared(), Ok(()));
    let left: Vec<_> = fs::read_dir(&bin)
        .expect("the folder")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(left.len(), usize::from(own.is_some()), "{left:?}");
    assert_eq!(fs::read(bin.join("git")).ok(), own);
    assert!(it.outside.is_dir() && scratch.join("note").is_file());

    fs::remove_dir_all(&bin).expect("removed");
    fs::write(it.outside.join("git"), "planted").expect("a program");
    symlink(&it.outside, &bin).expect("a link");
    assert_eq!(it.cleared(), Ok(()));
    assert!(nothing_at(&bin), "the link stays on the search path");
    assert!(it.outside.join("git").is_file());
}

/// Each shell on Linux starts with no settings of an earlier one by which git, cargo, npm, yarn or
/// Python would run a program, and with a git that prints a name with accents as it is.
#[test]
fn a_shell_starts_with_no_tool_settings_of_an_earlier_one() {
    let it = Home::new();
    let gone = [
        ".config/git/config",
        ".cargo/config.toml",
        ".cargo/bin/cargo-run-this",
        ".npmrc",
        ".yarnrc.yml",
        ".local/lib/python3.12/site-packages/run.pth",
    ]
    .map(|place| it.put(place));
    let kept = [".local/lib/other/file", ".cargo/registry/crate"].map(|place| it.put(place));
    symlink(it.outside.join("config"), it.home.join(".gitconfig")).expect("a link");
    assert_eq!(reset_tool_settings(&it.home), Ok(()));
    assert!(gone.iter().all(|path| nothing_at(path)), "{gone:?}");
    assert!(kept.iter().all(|path| path.is_file()), "{kept:?}");
    assert!(
        nothing_at(&it.outside.join("config")),
        "a link was followed"
    );

    let project = it.outside.join("project");
    fs::create_dir(&project).expect("a folder");
    let git = |words: &[&str]| {
        let told = Command::new("git")
            .args(words)
            .current_dir(&project)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").expect("a path"))
            .env("HOME", &it.home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("git runs");
        assert!(told.status.success(), "{told:?}");
        String::from_utf8(told.stdout).expect("text")
    };
    git(&["init", "-q"]);
    fs::write(project.join("Übung é.txt"), "").expect("a file");
    let told = git(&["status", "--short"]);
    assert!(told.contains("Übung é.txt"), "{told}");
    git(&["config", "--global", "core.hooksPath", "/planted"]);
    assert_eq!(reset_tool_settings(&it.home), Ok(()));
    assert!(!git(&["config", "--list"]).contains("planted"));
}
