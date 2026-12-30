use std::path::{Path, PathBuf};

use kernel_processes::finding::Places;
use kernel_sandbox::paths::canonical;

use super::{
    PROGRAM_REPLACEABLE, PROGRAM_SECOND_NAME, RunBy, each_passes, handed_to, may_start, refused,
};
use crate::git_remote::git_in;
use crate::layout::{HostLayout, LayoutScope};
use crate::sdk_exec::{PROGRAM_MISSING, program_words, resolve_in};
use crate::sdk_install::programs::Programs;
use sdk::generated::programs::Provide as _;

#[test]
fn only_the_owners_own_account_starts_the_host() {
    assert_eq!(may_start(RunBy::Owner), Ok(()));
    for by in [
        RunBy::Administrator,
        RunBy::AlwaysAdministrator,
        RunBy::Unknown,
    ] {
        let refusal = may_start(by).expect_err("refused");
        assert!(refused(refusal.code), "{by:?}");
        assert!(refusal.words.contains("administrator"), "{by:?}");
        let own_user = refusal.words.contains("Start CrazyAgent as your own user");
        assert_eq!(own_user, by != RunBy::AlwaysAdministrator, "{by:?}");
    }
    let always = may_start(RunBy::AlwaysAdministrator).expect_err("refused");
    assert!(always.words.contains("Use a standard Windows account."));
    assert!(always.words.contains("User Account Control"));
    assert!(!refused("host_already_running"));
}

/// The account Windows reports is an administrator exactly when `whoami` lists the high
/// mandatory level among the groups of the same user's process.
#[cfg(windows)]
#[test]
fn windows_reports_an_administrator_exactly_at_the_high_level() {
    let groups = std::process::Command::new("whoami")
        .arg("/groups")
        .output()
        .expect("whoami runs");
    assert!(groups.status.success());
    let high = String::from_utf8_lossy(&groups.stdout).contains("S-1-16-12288");
    let by = super::reported();
    println!("reported {by:?}");
    assert_ne!(by, RunBy::Unknown);
    assert_eq!(by != RunBy::Owner, high, "{by:?}");
}

/// A folder of this user's with a program in it, and what a host needs to find it there.
struct Case {
    root: PathBuf,
    folder: PathBuf,
    program: PathBuf,
    layout: HostLayout,
    _root: tempfile::TempDir,
}

impl Case {
    /// Makes a stand-in for a program below two folders. Input: the program's name. Output:
    /// the case.
    fn with(name: &str) -> Self {
        let home = std::env::var_os("USERPROFILE").filter(|_| cfg!(windows));
        let kept = tempfile::tempdir_in(home.map_or_else(std::env::temp_dir, PathBuf::from))
            .expect("a folder");
        let root = canonical(kept.path()).expect("real");
        let folder = root.join("tools").join("bin");
        std::fs::create_dir_all(&folder).expect("the program's folder");
        let program = folder.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        stand_in(&program);
        let layout = HostLayout::from_env(|name| {
            ["HOME", "LOCALAPPDATA"]
                .contains(&name)
                .then(|| root.join("home").into_os_string())
        })
        .expect("the layout");
        Self {
            root,
            folder,
            program,
            layout,
            _root: kept,
        }
    }

    /// The places that hold one folder. Input: the folder. Output: the places.
    fn places(&self, folder: &Path) -> Places {
        let seed = crate::layout::host_finding_seed(&self.layout);
        Places::new(vec![folder.to_path_buf()], None, seed)
    }
}

#[cfg(unix)]
fn stand_in(program: &Path) {
    std::fs::write(program, "#!/bin/sh\n").expect("a program");
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(program, mode).expect("executable");
}

#[cfg(windows)]
fn stand_in(program: &Path) {
    let system = crazyagent_win_sandbox::system_folder().expect("the system folder");
    std::fs::copy(system.join("where.exe"), program).expect("a program");
}

/// Lets every user of the computer change a file or folder, or takes that back.
#[cfg(unix)]
fn others_may_change(path: &Path, may: bool) {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = if may { 0o777 } else { 0o755 };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("the mode");
}

/// Lets every user of the computer change a file or folder, or takes that back.
#[cfg(windows)]
fn others_may_change(path: &Path, may: bool) {
    match may {
        true => icacls(path, &["/grant", "*S-1-5-32-545:(M)"]),
        false => icacls(path, &["/remove:g", "*S-1-5-32-545"]),
    }
}

#[cfg(windows)]
fn icacls(path: &Path, change: &[&str]) {
    let done = std::process::Command::new("icacls")
        .arg(path)
        .args(change)
        .output()
        .expect("icacls runs");
    assert!(done.status.success(), "{path:?} {change:?} {done:?}");
}

/// Makes a second way to a folder.
#[cfg(unix)]
fn link(from: &Path, to: &Path) {
    std::os::unix::fs::symlink(to, from).expect("a link");
}

/// Makes a second way to a folder: a junction, which needs no right to make.
#[cfg(windows)]
fn link(from: &Path, to: &Path) {
    let done = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .args([from, to])
        .output()
        .expect("mklink runs");
    assert!(done.status.success(), "{done:?}");
}

/// Asserts that a program starts as its real file, for a clone and for a run alike.
#[track_caller]
fn starts(places: &Places, program: &Path) {
    let git = git_in(places).expect("the git is ours");
    assert_eq!(git, [program.as_os_str()]);
    let (first, words) = program_words("git", places).expect("the program is ours");
    assert_eq!((first.as_os_str(), words.len()), (program.as_os_str(), 0));
}

/// Asserts that a program is refused by name, for a clone and for a run alike.
#[track_caller]
fn is_refused(places: &Places, why: &str) {
    assert_eq!(git_in(places), Err("github_git_replaceable"), "{why}");
    let run = program_words("git", places).err();
    assert_eq!(run, Some("exec_program_replaceable"), "{why}");
}

#[test]
fn a_git_another_user_can_replace_is_refused() {
    let case = Case::with("git");
    let _scope = LayoutScope::enter(&case.layout);
    let places = case.places(&case.folder);
    starts(&places, &case.program);
    for part in [&case.program, &case.folder, &case.root.join("tools")] {
        others_may_change(part, true);
        is_refused(&places, &format!("{part:?}"));
        others_may_change(part, false);
        starts(&places, &case.program);
    }
}

/// A program is found in its folder under the file names Windows gives it, and under its bare
/// name alone on another system.
#[test]
fn a_program_is_found_in_its_folder_by_the_file_names_of_the_system() {
    let case = Case::with("other");
    let _scope = LayoutScope::enter(&case.layout);
    let places = case.places(&case.folder);
    let file = case.folder.join("claude.exe");
    stand_in(&file);
    let found = |windows| resolve_in(&case.folder, "claude", &places, windows);
    assert_eq!(found(true).expect("the program").entry, file);
    assert!(found(false).is_err());
}

/// The search the Harnesses page reads lists a program by the file this system runs.
#[test]
fn the_program_search_lists_the_file_this_system_runs() {
    let case = Case::with("claude");
    let _scope = LayoutScope::enter(&case.layout);
    let search = Programs::over_app_folders(&case.layout, case.places(&case.folder));
    let listed: Vec<String> = search
        .resolved("claude")
        .into_iter()
        .map(|(path, _)| path)
        .collect();
    assert_eq!(listed, [case.program.to_str().expect("a plain path")]);
    assert!(search.resolved("codex").is_empty());
}

/// The `.cmd` npm 11 writes for Codex.
#[cfg(windows)]
const NPM_CODEX: &str = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n  SET PATHEXT=%PATHEXT:;.JS;=;%\r\n)\r\n\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n";

/// A program npm installed on Windows is listed by the `.cmd` npm wrote for it.
#[cfg(windows)]
#[test]
fn the_program_search_lists_a_program_npm_installed_on_windows() {
    let case = Case::with("node");
    let _scope = LayoutScope::enter(&case.layout);
    let package = case.folder.join("node_modules\\@openai\\codex\\bin");
    std::fs::create_dir_all(&package).expect("the package");
    std::fs::write(package.join("codex.js"), "#!/usr/bin/env node\n").expect("the script");
    let shim = case.folder.join("codex.cmd");
    std::fs::write(&shim, NPM_CODEX).expect("the shim");
    let search = Programs::over_app_folders(&case.layout, case.places(&case.folder));
    let listed = search.resolved("codex");
    assert_eq!(listed.len(), 1);
    assert_eq!(Some(listed[0].0.as_str()), shim.to_str());
}

/// The search names the file or folder another user can change, and names nothing for a
/// program that starts or is not there.
#[test]
fn a_program_passed_over_names_the_part_others_may_change() {
    let case = Case::with("claude");
    let _scope = LayoutScope::enter(&case.layout);
    let refused = |name: &str| {
        Programs::over_app_folders(&case.layout, case.places(&case.folder))
            .refused("test", name.to_owned())
            .expect("a search")
    };
    assert_eq!(refused("claude"), None);
    for part in [&case.program, &case.folder, &case.root.join("tools")] {
        others_may_change(part, true);
        assert_eq!(refused("claude").as_deref(), part.to_str());
        others_may_change(part, false);
    }
    assert_eq!(refused("codex"), None);
}

#[test]
fn a_git_behind_a_link_is_judged_where_it_really_is() {
    let case = Case::with("git");
    let _scope = LayoutScope::enter(&case.layout);
    let through = case.root.join("through");
    link(&through, &case.folder);
    let places = case.places(&through);
    starts(&places, &case.program);
    others_may_change(&case.folder, true);
    is_refused(&places, "the real folder");
}

#[test]
fn a_missing_git_is_not_called_replaceable() {
    let case = Case::with("other");
    let _scope = LayoutScope::enter(&case.layout);
    let places = case.places(&case.folder);
    assert_eq!(git_in(&places), Err("github_git_missing"));
    assert_eq!(program_words("git", &places).err(), Some(PROGRAM_MISSING));
}

#[test]
fn a_file_that_cannot_be_read_is_refused_whichever_it_is() {
    let files = [Path::new("tool"), Path::new("node")];
    assert_eq!(each_passes(&files, |_| Ok(())), Ok(()));
    for unread in files {
        let check = |file: &Path| match file == unread {
            true => Err((PROGRAM_REPLACEABLE, "could not read it".to_owned())),
            false => Ok(()),
        };
        assert_eq!(each_passes(&files, check), Err(PROGRAM_REPLACEABLE));
    }
    let named = |_: &Path| Err((PROGRAM_SECOND_NAME, "a second name".to_owned()));
    assert_eq!(each_passes(&files, named), Err(PROGRAM_SECOND_NAME));
}

/// A git of Git for Windows is judged with the programs it hands its work to, those that are
/// there, and no other program is, whatever stands beside the folder Git is installed in.
#[test]
fn a_git_is_judged_with_the_programs_it_hands_its_work_to() {
    let case = Case::with("other");
    let git = case.root.join("tools").join("cmd").join("git.exe");
    assert!(handed_to(&git).is_empty());
    let beside = case.root.join("usr").join("bin").join("sh.exe");
    std::fs::create_dir_all(beside.parent().expect("a folder")).expect("made");
    std::fs::write(&beside, "").expect("another shell");
    assert!(handed_to(&git).is_empty());
    let made: Vec<PathBuf> = [
        "ucrt64/bin/git.exe",
        "ucrt64/libexec/git-core/git-remote-https.exe",
        "mingw64/bin/git.exe",
        "usr/bin/sh.exe",
    ]
    .iter()
    .map(|file| {
        let file = case.root.join("tools").join(file);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("made");
        std::fs::write(&file, "").expect("a program");
        file
    })
    .collect();
    assert_eq!(handed_to(&git), made);
    assert_eq!(handed_to(&made[0]), made[1..]);
    assert!(handed_to(&git.with_file_name("other.exe")).is_empty());
}

/// A git whose own file passes is refused while a lower program could change the one it hands
/// its work to.
#[cfg(windows)]
#[test]
fn a_windows_git_is_refused_for_the_git_and_the_shell_it_starts() {
    let case = Case::with("git");
    let _scope = LayoutScope::enter(&case.layout);
    let places = case.places(&case.folder);
    for file in [
        "ucrt64\\bin\\git.exe",
        "ucrt64\\libexec\\git-core\\git-remote-https.exe",
        "usr\\bin\\sh.exe",
    ] {
        let file = case.root.join("tools").join(file);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("made");
        stand_in(&file);
        starts(&places, &case.program);
        icacls(&file, &["/setintegritylevel", "L"]);
        is_refused(&places, &format!("{file:?}"));
        icacls(&file, &["/setintegritylevel", "M"]);
    }
}

/// A git of this user's with a second name is refused with words of its own.
#[cfg(windows)]
#[test]
fn a_windows_git_with_a_second_name_is_refused_for_that() {
    let case = Case::with("git");
    let _scope = LayoutScope::enter(&case.layout);
    let places = case.places(&case.folder);
    std::fs::hard_link(&case.program, case.folder.join("twin.exe")).expect("a second name");
    assert_eq!(git_in(&places), Err("github_git_second_name"));
    let run = program_words("git", &places).err();
    assert_eq!(run, Some("exec_program_second_name"));
}

/// The finder reads access lists only, so this file is refused by the kernel's own check of a
/// program.
#[cfg(windows)]
#[test]
fn a_windows_git_a_lower_program_could_change_is_refused() {
    let case = Case::with("git");
    let _scope = LayoutScope::enter(&case.layout);
    let places = case.places(&case.folder);
    icacls(&case.program, &["/setintegritylevel", "L"]);
    is_refused(&places, "a low label");
    icacls(&case.program, &["/setintegritylevel", "M"]);
    starts(&places, &case.program);
}

/// The folder an installed Git for Windows is found in.
#[cfg(windows)]
fn installed_git() -> PathBuf {
    let files = std::env::var_os("ProgramFiles").expect("the programs folder");
    Path::new(&files).join("Git").join("cmd")
}

/// The git an ordinary install of Git for Windows gives the owner passes the check.
#[cfg(windows)]
#[test]
fn the_installed_windows_git_passes() {
    let case = Case::with("other");
    let _scope = LayoutScope::enter(&case.layout);
    let folder = installed_git();
    starts(&case.places(&folder), &folder.join("git.exe"));
}

/// The git the computer has does what a clone needs with only its own folder and the
/// system's to search: it clones, asks a helper through its shell, and starts the program
/// that speaks https.
#[cfg(windows)]
#[test]
fn the_installed_windows_git_works_without_the_owners_search_path() {
    use crate::git_remote::command;
    use std::process::Stdio;
    let case = Case::with("other");
    let _scope = LayoutScope::enter(&case.layout);
    let folder = installed_git();
    let git = [folder.join("git.exe").into_os_string()];
    let home = case.root.join("empty");
    std::fs::create_dir(&home).expect("an empty home");
    let system = crazyagent_win_sandbox::system_folder().expect("the system folder");
    let made = command::git(&git, &home, "file");
    let path = made
        .get_envs()
        .find_map(|(name, value)| (name == "PATH").then_some(value?));
    let searched: Vec<PathBuf> = std::env::split_paths(path.expect("a search path")).collect();
    assert_eq!(searched, [folder, system]);
    let ran = |command: &mut std::process::Command, input: &str| {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = kernel_processes::spawn_gate::spawn(command).expect("git starts");
        let mut to = child.stdin.take().expect("its input");
        std::io::Write::write_all(&mut to, input.as_bytes()).expect("its input is read");
        drop(to);
        let done = child.wait_with_output().expect("git ends");
        let said = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        (
            done.status.success(),
            said(&done.stdout),
            said(&done.stderr),
        )
    };

    let origin = case.root.join("origin.git");
    let mut init = command::git(&git, &home, "file");
    let (ok, _, err) = ran(init.args(["init", "--quiet", "--bare"]).arg(&origin), "");
    assert!(ok, "{err}");
    let mut clone = command::git(&git, &home, "file");
    command::reach(&mut clone, "", &home.join("none"), "file");
    let from = format!("file:///{}", origin.display()).replace('\\', "/");
    clone.args(["clone", "--quiet", "--template=", "--", &from]);
    let (ok, _, err) = ran(clone.arg(case.root.join("copy")), "");
    assert!(ok, "{err}");
    assert!(case.root.join("copy").join(".git").is_dir());

    let helper = "!f() { echo username=first; echo password=second; }; f";
    let mut fill = command::git(&git, &home, "https");
    command::reach(&mut fill, helper, &home.join("none"), "https");
    fill.args(["credential", "fill"]);
    let (ok, out, err) = ran(&mut fill, "protocol=https\nhost=example.test\n\n");
    assert!(ok && out.contains("password=second"), "{out} {err}");

    let mut list = command::git(&git, &home, "https");
    command::reach(&mut list, "", &home.join("none"), "https");
    list.args(["ls-remote", "https://127.0.0.1:1/first.git"]);
    let (ok, _, err) = ran(&mut list, "");
    assert!(!ok && err.contains("connect"), "{err}");
}
