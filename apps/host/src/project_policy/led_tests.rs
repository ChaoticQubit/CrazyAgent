use super::reach_tests::{choice, git, prepared, put, reads, repository, writes};
use super::tests::{Folders, build};
use super::tracked;
use kernel_sandbox::shared_folders::{SharedAccess, SharedScope};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

/// Which of `files` an agent under All and Read-write may change.
fn written(folders: &Folders, files: &[&str]) -> Vec<bool> {
    let paths = choice(SharedScope::All, SharedAccess::ReadWrite, &[]);
    let installed = build(folders, &paths).unwrap();
    files
        .iter()
        .map(|file| writes(&installed, &folders.project.join(file)))
        .collect()
}

fn local(files: &[&str]) -> Folders {
    let folders = prepared();
    for file in files {
        put(&folders.project, file);
    }
    folders
}

fn linked(target: &str, at: &Path) {
    let _ = fs::remove_dir_all(at);
    let _ = fs::remove_file(at);
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    symlink(target, at).unwrap();
}

#[test]
fn a_linked_hooks_folder_keeps_every_folder_it_passes_through_read_only() {
    let folders = local(&["hop/x", "tools/hooks/pre-commit"]);
    let project = &folders.project;
    linked("../hop/next", &project.join(".git/hooks"));
    linked("../tools/hooks", &project.join("hop/next"));

    let files = ["hop/x", "tools/hooks/pre-commit", "data/x"];
    assert_eq!(written(&folders, &files), [false, false, true]);
}

#[test]
fn a_hook_that_is_a_link_keeps_its_target_folder_read_only_even_before_it_exists() {
    let folders = local(&["scripts/x", "later/x"]);
    let project = &folders.project;
    let hooks = project.join(".git/hooks");
    linked("../../scripts/x", &hooks.join("pre-commit"));
    linked("../../later/not-yet", &hooks.join("pre-push"));

    let files = ["scripts/x", "later/not-yet", "data/x"];
    assert_eq!(written(&folders, &files), [false, false, true]);
}

#[test]
fn a_hooks_path_keeps_the_folder_it_names_read_only_however_it_spells_it() {
    let absolute = |project: &Path| project.join("tools/hooks").display().to_string();
    let cased = |_: &Path| "TOOLS/Hooks".to_owned();
    let missing = |_: &Path| "tools/not-yet".to_owned();
    let spellings: [&dyn Fn(&Path) -> String; 3] = [&absolute, &cased, &missing];
    for spelled in spellings {
        let folders = local(&["tools/hooks/pre-commit"]);
        let value = spelled(&folders.project);
        git(&folders.project, &["config", "core.hooksPath", &value]);

        let files = ["tools/hooks/pre-commit", "data/x"];
        assert_eq!(written(&folders, &files), [false, true], "{value}");
    }
}

#[test]
fn a_hooks_folder_named_by_an_included_file_and_that_file_stay_read_only() {
    let folders = local(&["shared-hooks/x", "settings/x"]);
    let project = &folders.project;
    let included = "[core]\n\thooksPath = shared-hooks\n";
    fs::write(project.join("settings/git"), included).unwrap();
    git(project, &["config", "include.path", "../settings/git"]);

    let files = ["shared-hooks/x", "settings/git", "data/x"];
    assert_eq!(written(&folders, &files), [false, false, true]);
}

#[test]
fn a_submodule_and_a_checkout_deep_in_a_tracked_folder_lead_nowhere_writable() {
    let folders = local(&["for-module/x", "for-admin/x", "for-nested/x"]);
    let project = &folders.project;
    repository(&project.join("mod"), "code");
    fs::create_dir_all(project.join(".git/modules")).unwrap();
    git(
        &project.join("mod"),
        &["init", "-q", "--separate-git-dir", "../.git/modules/mod"],
    );
    git(project, &["add", "mod"]);
    git(
        &project.join("mod"),
        &["config", "core.hooksPath", "../for-module"],
    );
    linked(
        "../../../../for-admin/x",
        &project.join(".git/modules/mod/hooks/pre-commit"),
    );
    repository(&project.join("src/deep/dep"), "code");
    git(
        &project.join("src/deep/dep"),
        &["config", "core.hooksPath", "../../../for-nested"],
    );

    let files = ["for-module/x", "for-admin/x", "for-nested/x", "data/x"];
    assert_eq!(written(&folders, &files), [false, false, false, true]);
}

#[test]
fn a_linked_worktree_outside_the_project_folder_counts_for_a_relative_hooks_path() {
    let folders = local(&["tools/x"]);
    let project = &folders.project;
    git(
        project,
        &["worktree", "add", "-q", "--detach", "../elsewhere"],
    );
    git(project, &["config", "core.hooksPath", "../project/tools"]);

    assert_eq!(written(&folders, &["tools/x", "data/x"]), [false, true]);
}

/// Builds under All and Read-write and tells whether any of `files` may be changed and
/// whether the sandbox records that the choice was held read-only.
fn held(folders: &Folders, files: &[&str]) -> (bool, bool) {
    let paths = choice(SharedScope::All, SharedAccess::ReadWrite, &[]);
    let installed = build(folders, &paths).unwrap();
    for file in files {
        assert!(reads(&installed, &folders.project.join(file)), "{file}");
    }
    let written = files
        .iter()
        .any(|file| writes(&installed, &folders.project.join(file)));
    (written, installed.sandbox().shared_held_read_only())
}

#[test]
fn a_junk_file_in_the_project_starts_the_agent_with_the_folders_read_only() {
    let mode = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    let dep = |project: &Path| project.join("node_modules/dep");
    type Plant<'a> = &'a dyn Fn(&Path);
    let junk: [(&str, Plant<'_>); 5] = [
        ("a folder without read rights", &|project| {
            fs::create_dir_all(project.join("src/shut")).unwrap();
            mode(&project.join("src/shut"), 0o000);
        }),
        ("an empty .git file", &|project| {
            put(&dep(project), ".git");
            fs::write(dep(project).join(".git"), "").unwrap();
        }),
        ("a junk .git file", &|project| put(&dep(project), ".git")),
        ("a config that does not parse", &|project| {
            repository(&project.join("src/dep"), "code");
            fs::write(project.join("src/dep/.git/config"), "[core\n").unwrap();
        }),
        ("another user's hooks path", &|project| {
            git(project, &["config", "core.hooksPath", "~nobody/hooks"]);
        }),
    ];
    for (name, plant) in junk {
        let folders = local(&["data/x"]);
        plant(&folders.project);
        assert_eq!(held(&folders, &["data/x"]), (false, true), "{name}");
        if folders.project.join("src/shut").exists() {
            mode(&folders.project.join("src/shut"), 0o700);
        }
    }
}

#[test]
fn a_command_git_runs_keeps_the_folder_it_names_read_only() {
    for (key, value) in [
        ("hook.x.command", "sh tools/x.sh"),
        ("hook.x.command", "run --config=tools/x.sh"),
        ("hook.x.command", "python3 -Itools"),
        ("core.fsmonitor", "tools/x.sh"),
    ] {
        let folders = local(&["tools/x.sh"]);
        git(&folders.project, &["config", key, value]);

        let files = ["tools/x.sh", "data/x"];
        assert_eq!(written(&folders, &files), [false, true], "{key} {value}");
    }
}

#[test]
fn a_switch_for_the_built_in_watcher_holds_nothing_back() {
    for value in ["true", "FALSE"] {
        let folders = local(&["data/x"]);
        git(&folders.project, &["config", "core.fsmonitor", value]);

        assert_eq!(held(&folders, &["data/x"]), (true, false), "{value}");
    }
}

#[test]
fn a_command_that_is_more_than_plain_words_writes_nothing() {
    for value in ["cd tools && ./x.sh", "sh \"$HOME/x\"", "sh `which x`"] {
        let folders = local(&["data/x"]);
        git(&folders.project, &["config", "hook.x.command", value]);

        assert_eq!(held(&folders, &["data/x"]), (false, true), "{value}");
    }
}

#[test]
fn a_hook_file_with_a_second_hard_link_writes_nothing() {
    for hooks in [".git/hooks", "tracked/hooks"] {
        let folders = local(&["data/x"]);
        let project = &folders.project;
        put(project, &format!("{hooks}/pre-commit"));
        if hooks != ".git/hooks" {
            git(project, &["config", "core.hooksPath", hooks]);
            git(project, &["add", hooks]);
        }
        fs::hard_link(
            project.join(hooks).join("pre-commit"),
            project.join("data/again"),
        )
        .unwrap();

        assert_eq!(held(&folders, &["data/x"]), (false, true), "{hooks}");
    }
}

#[test]
fn a_hooks_path_of_a_linked_worktree_outside_the_project_counts() {
    let folders = local(&["tools/x"]);
    let project = &folders.project;
    git(project, &["config", "extensions.worktreeConfig", "true"]);
    git(
        project,
        &["worktree", "add", "-q", "--detach", "../elsewhere"],
    );
    let tools = project.join("tools").display().to_string();
    git(
        &project.join("../elsewhere"),
        &["config", "--worktree", "core.hooksPath", &tools],
    );

    assert_eq!(written(&folders, &["tools/x", "data/x"]), [false, true]);
}

#[test]
fn a_repository_setting_git_cannot_read_leaves_every_shared_folder_read_only() {
    let folders = local(&["settings/x"]);
    let project = &folders.project;
    fs::write(project.join("settings/git"), "[core\n").unwrap();
    repository(&project.join("src/dep"), "code");
    let include = project.join("settings/git").display().to_string();
    git(
        &project.join("src/dep"),
        &["config", "include.path", &include],
    );

    assert_eq!(held(&folders, &["data/x", "settings/x"]), (false, true));
}

#[test]
fn a_search_past_its_bounds_leaves_every_shared_folder_read_only() {
    let folders = local(&["data/x"]);
    for repository in 0..513 {
        let bare = folders.project.join(format!("src/bare/{repository}"));
        for part in ["objects", "refs", "head"] {
            fs::create_dir_all(bare.join(part)).unwrap();
        }
    }

    let paths = choice(SharedScope::All, SharedAccess::ReadWrite, &[]);
    let installed = build(&folders, &paths).unwrap();
    assert!(installed.sandbox().shared_held_read_only());
    for file in ["data/x", "models/x"] {
        let file = folders.project.join(file);
        assert!(reads(&installed, &file), "{}", file.display());
        assert!(!writes(&installed, &file), "{}", file.display());
    }
}

#[test]
fn the_tracked_top_names_are_each_name_git_tracks_something_in_once() {
    let folders = prepared();
    let project = &folders.project;
    repository(&project.join("mod"), "code");
    git(project, &["add", "mod"]);

    let mut tops = tracked(project).unwrap();
    tops.sort();
    assert_eq!(tops, [".gitignore", "mod", "src"]);
}
