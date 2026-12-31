use super::LaunchPaths;
use super::reach_tests::{put, reads};
use super::tests::{Folders, build, folders};
use crate::layout::{LayoutScope, project_shell};
use kernel_sandbox::net::SandboxNetwork;
use kernel_sandbox::policy::AgentPolicy;
use std::path::{Path, PathBuf};
use std::process::Command;

const OWN: &str = ".crazyagent/worktrees/w";

fn hiding(folders: &Folders, relative: &str) -> LaunchPaths {
    let folder = folders.project.join(relative);
    LaunchPaths::under_hiding(AgentPolicy::default(), folder.to_str().unwrap())
}

/// Runs a shell line under a profile. Output: whether it passed.
fn runs(profile: &Path, line: &str) -> bool {
    Command::new("/usr/bin/sandbox-exec")
        .arg("-f")
        .arg(profile)
        .args(["/bin/sh", "-c", line])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap()
        .status
        .success()
}

/// The profile a project's shell starts under with a folder hidden.
fn shell(folders: &Folders, relative: &str) -> PathBuf {
    let _scope = LayoutScope::enter(&folders.layout);
    let command = project_shell(
        &folders.layout,
        "project",
        &folders.project,
        Path::new("/bin/zsh"),
        &hiding(folders, relative),
        SandboxNetwork::Open,
    )
    .unwrap();
    PathBuf::from(command.get_args().nth(1).unwrap())
}

/// The line that has the system clone a folder whole.
fn cloned(from: &Path, to: &Path) -> String {
    format!(
        "/usr/bin/perl -e 'exit(syscall(462, -2, $ARGV[0], -2, $ARGV[1], 0) == 0 ? 0 : 1)' '{}' '{}'",
        from.display(),
        to.display()
    )
}

#[test]
fn a_hidden_folder_is_closed_in_every_place_a_copy_is_kept_and_nowhere_else() {
    let folders = folders();
    let project = &folders.project;
    let inside = "server/logs/key";
    let copies = [
        format!("{OWN}/server/Logs/key"),
        format!("{OWN}/.claude/worktrees/x/{inside}"),
        format!(".crazyagent/worktrees/old/{inside}"),
        format!(".crazyagent/worktrees/old/.host-teammates/x/{inside}"),
        format!(".claude/worktrees/x/{inside}"),
        format!("worktrees/x/{inside}"),
        format!(".crazyagent/landing-7/{inside}"),
        format!(".git/crazyagent-kept-7/old/{inside}"),
        format!(".git/crazyagent-ignored-x/1/{inside}"),
    ];
    let open = [
        format!("{OWN}/logs/key"),
        format!("{OWN}/other/{inside}"),
        format!("{OWN}/server/logs-old/key"),
        ".crazyagent/worktrees/old/server/key".into(),
        "worktrees/server/logs/key".into(),
    ];
    put(project, inside);
    for file in copies[..5].iter().chain(&open) {
        put(project, file);
    }
    let installed = build(&folders, &hiding(&folders, "server/logs")).unwrap();
    let shell = shell(&folders, "server/logs");
    for file in &copies[5..] {
        put(project, file);
    }
    for file in copies.iter().map(String::as_str).chain([inside]) {
        let cat = format!("cat '{}'", project.join(file).display());
        assert!(!reads(&installed, &project.join(file)), "{file}");
        assert!(!runs(&shell, &cat), "a shell, {file}");
    }
    for file in &open {
        assert!(reads(&installed, &project.join(file)), "{file}");
    }
}

#[test]
fn a_folder_named_as_one_of_gits_own_leaves_an_agents_git_working() {
    let folders = folders();
    for hidden in ["logs", "refs", "objects"] {
        put(&folders.project, &format!("{hidden}/key"));
        let installed = build(&folders, &hiding(&folders, hidden)).unwrap();
        let own = folders.project.join(OWN);
        let git = "/Library/Developer/CommandLineTools/usr/bin/git";
        let line = format!("cd '{}' && {git} log -g -1 && {git} status", own.display());
        assert!(runs(installed.profile(), &line), "{hidden}");
    }
}

#[test]
fn no_folder_above_a_hidden_one_is_moved_or_cloned_to_a_place_that_is_open() {
    let folders = folders();
    let project = folders.project.clone();
    let own = project.join(OWN);
    let old = project.join(".crazyagent/worktrees/old");
    for top in [&project, &own, &old] {
        put(top, "a/b/private/key");
        put(top, "a/plain/key");
    }
    let installed = build(&folders, &hiding(&folders, "a/b/private")).unwrap();
    let shell = shell(&folders, "a/b/private");
    let moved = |from: PathBuf, to: PathBuf| format!("mv '{}' '{}'", from.display(), to.display());
    let mut passed = Vec::new();
    for (who, profile, to, tops) in [
        ("agent", installed.profile(), &own, &[&own][..]),
        ("shell", &shell, &project, &[&project, &own, &old]),
    ] {
        for top in tops {
            for above in ["a", "a/b", "A/B"] {
                let line = moved(top.join(above), to.join("moved"));
                if runs(profile, &line) {
                    passed.push(format!("{who}: {line}"));
                    std::fs::rename(to.join("moved"), top.join(above)).unwrap();
                }
            }
        }
        for (at, from) in [&project, &old, &own.join("a"), &old.join("a/b")]
            .into_iter()
            .enumerate()
        {
            let line = cloned(from, &to.join(format!("clone-{at}")));
            if runs(profile, &line) {
                passed.push(format!("{who}: {line}"));
            }
        }
    }
    assert!(passed.is_empty(), "{passed:#?}");
    let free = moved(own.join("a/plain"), own.join("a/moved"));
    assert!(runs(installed.profile(), &free));
    std::fs::remove_dir_all(own.join("a/b")).unwrap();
    let installed = build(&folders, &hiding(&folders, "a/b/private")).unwrap();
    let free = moved(own.join("a"), own.join("moved"));
    assert!(
        runs(installed.profile(), &free),
        "a copy without the folder"
    );
}

#[test]
fn a_hidden_folder_with_a_long_or_deep_path_starts_an_agent_and_is_closed_in_its_copy() {
    let folders = folders();
    let own = folders.project.join(OWN);
    let part = "ssssffkk".repeat(8);
    for relative in [
        [part.as_str(); 8].join("/"),
        format!("{}/private", "abcdefghij-".repeat(20)),
        "s".repeat(250),
        ["ab"; 60].join("/"),
        "initialization/civilities/miniskirts/divisibility/private".into(),
    ] {
        for top in [&folders.project, &own] {
            put(top, &format!("{relative}/key"));
            put(top, "open/key");
        }
        let installed = build(&folders, &hiding(&folders, &relative)).unwrap();
        assert!(
            !reads(&installed, &own.join(&relative).join("key")),
            "{relative}"
        );
        assert!(reads(&installed, &own.join("open/key")), "{relative}");
        let first = own.join(relative.split('/').next().unwrap());
        let line = format!("mv '{}' '{}'", first.display(), own.join("moved").display());
        assert!(!runs(installed.profile(), &line), "{relative}");
    }
}

/// The lines that move and swap a folder away. Inputs: the folder and two free paths beside
/// which it may land. Output: each line with the pair to put back.
fn taken(from: &Path, to: &Path) -> [(String, String); 2] {
    let swap = |one: &Path, other: &Path| {
        format!(
            "/usr/bin/perl -e 'exit(syscall(488, -2, $ARGV[0], -2, $ARGV[1], 2) == 0 ? 0 : 1)' '{}' '{}'",
            one.display(),
            other.display()
        )
    };
    let moved = |one: &Path, other: &Path| format!("mv '{}' '{}'", one.display(), other.display());
    let spare = to.with_extension("swap");
    [
        (moved(from, to), moved(to, from)),
        (
            format!("mkdir -p '{}' && {}", spare.display(), swap(from, &spare)),
            swap(from, &spare),
        ),
    ]
}

/// Takes each folder away under a profile and puts back what went. Inputs: the profile, the
/// folders and a folder the profile writes. Output: the lines that passed.
fn gone(profile: &Path, folders: &[PathBuf], to: &Path) -> Vec<String> {
    let mut passed = Vec::new();
    for from in folders {
        for (line, back) in taken(from, &to.join("moved")) {
            if runs(profile, &line) {
                assert!(runs(profile, &back), "{back}");
                passed.push(line);
            }
        }
    }
    passed
}

fn line_of(tool: &str, paths: &[&Path]) -> String {
    let paths: Vec<String> = paths
        .iter()
        .map(|path| format!("'{}'", path.display()))
        .collect();
    format!("{tool} {}", paths.join(" "))
}

#[test]
fn a_nested_copy_that_holds_a_hidden_folder_is_not_moved_and_an_empty_one_is_removed() {
    let folders = folders();
    let project = folders.project.clone();
    let own = project.join(OWN);
    let within_own = [
        ".claude/worktrees/n",
        ".host-teammates/t",
        ".claude/worktrees/q\"t",
    ]
    .map(|copy| own.join(copy));
    let beside = [
        ".claude/worktrees/x",
        "worktrees/x",
        ".crazyagent/landing-7",
    ]
    .map(|copy| project.join(copy));
    put(&project, "a/b/private/key");
    for copy in within_own.iter().chain(&beside) {
        put(copy, "a/b/private/key");
        put(copy, "a/plain/key");
    }
    let empty = [
        own.join(".claude/worktrees/empty"),
        project.join(".claude/worktrees/empty"),
    ];
    for folder in &empty {
        std::fs::create_dir_all(folder).unwrap();
    }
    let installed = build(&folders, &hiding(&folders, "a/b/private")).unwrap();
    let shell = shell(&folders, "a/b/private");
    let held = |copies: &[PathBuf]| -> Vec<PathBuf> {
        let mut held = Vec::new();
        for copy in copies {
            for above in ["a", "a/b", "A/B"] {
                held.push(copy.join(above));
            }
            held.push(copy.clone());
            held.push(copy.parent().unwrap().to_owned());
        }
        held.push(own.join(".claude"));
        held
    };
    let every: Vec<PathBuf> = within_own.iter().chain(&beside).cloned().collect();
    let mut passed = gone(installed.profile(), &held(&within_own), &own);
    passed.extend(gone(&shell, &held(&every), &project));
    assert!(passed.is_empty(), "{passed:#?}");
    for (profile, copy, folder) in [
        (installed.profile(), &within_own[0], &empty[0]),
        (&shell, &beside[0], &empty[1]),
    ] {
        let (from, to) = (copy.join("a/plain"), copy.join("a/moved"));
        assert!(runs(profile, &line_of("mv", &[&from, &to])), "{from:?}");
        assert!(runs(profile, &line_of("rmdir", &[folder])), "{folder:?}");
    }
}

#[test]
fn copies_the_launch_cannot_name_one_by_one_are_all_held_where_they_are() {
    for case in [
        "a control character",
        "past the depth",
        "past the count",
        "past the held",
    ] {
        let folders = folders();
        let project = folders.project.clone();
        let own = project.join(OWN);
        let copy = match case {
            "a control character" => own.join(".claude/worktrees/c\u{1}c"),
            "past the depth" => own.join(".claude/worktrees/d/".repeat(8)),
            _ => own.join(".claude/worktrees/zz"),
        };
        let empty = own.join(".claude/worktrees/empty");
        std::fs::create_dir_all(&empty).unwrap();
        for at in 0..4200 {
            if case != "past the count" {
                break;
            }
            std::fs::create_dir_all(own.join(format!(".claude/worktrees/e{at}"))).unwrap();
        }
        for at in 0..300 {
            if case != "past the held" {
                break;
            }
            put(
                &own.join(format!(".claude/worktrees/h{at}")),
                "a/b/private/key",
            );
        }
        put(&project, "a/b/private/key");
        put(&copy, "a/b/private/key");
        put(&copy, "a/plain/key");
        let installed = build(&folders, &hiding(&folders, "a/b/private")).unwrap();
        let shell = shell(&folders, "a/b/private");
        let above = [
            copy.join("a"),
            copy.join("a/b"),
            copy.clone(),
            copy.parent().unwrap().to_owned(),
            own.join(".claude"),
        ];
        let mut passed = gone(installed.profile(), &above, &own);
        passed.extend(gone(&shell, &above, &project));
        assert!(passed.is_empty(), "{case}: {passed:#?}");
        for profile in [installed.profile(), &shell] {
            assert!(!runs(profile, &line_of("rmdir", &[&empty])), "{case}");
            let (from, to) = (copy.join("a/plain"), copy.join("a/moved"));
            assert!(runs(profile, &line_of("mv", &[&from, &to])), "{case}");
            std::fs::rename(&to, &from).unwrap();
        }
    }
}
