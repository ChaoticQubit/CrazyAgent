use std::fs;
use std::path::{Path, PathBuf};

use super::*;

/// One repository with an agent's linked copy under it, as the host makes one. Every walk
/// ends at a `.git` inside the scratch folder.
struct Project {
    _root: tempfile::TempDir,
    checkout: PathBuf,
    working: PathBuf,
}

fn project() -> Project {
    let root = tempfile::tempdir().expect("scratch");
    let checkout = fs::canonicalize(root.path())
        .expect("canonical")
        .join("repo");
    let working = checkout.join(".crazyagent/worktrees/a1");
    fs::create_dir_all(checkout.join(".git")).expect("repository");
    fs::create_dir_all(&working).expect("copy");
    fs::write(working.join(".git"), "gitdir: /elsewhere\n").expect("linked");
    Project {
        _root: root,
        checkout,
        working,
    }
}

fn text(folder: &Path) -> String {
    folder.to_str().expect("text").to_owned()
}

fn untrusted(folders: &[&Path]) -> Trust {
    Trust::Untrusted(folders.iter().map(|folder| text(folder)).collect())
}

fn looked(working: &Path, checkout: &Path) -> Trust {
    terminal_trust(working, checkout, true).expect("looked")
}

#[test]
fn an_ordinary_project_has_its_working_folder_trusted() {
    let project = project();
    fs::create_dir(project.working.join("src")).expect("source");
    fs::write(project.working.join("codex.toml"), "").expect("file");
    fs::write(project.checkout.join(".codexignore"), "").expect("file");
    assert_eq!(looked(&project.working, &project.checkout), Trust::Working);
}

#[test]
fn settings_in_the_copy_or_in_the_main_checkout_untrust_every_walk_folder() {
    for in_copy in [true, false] {
        let project = project();
        let holder = if in_copy {
            &project.working
        } else {
            &project.checkout
        };
        fs::create_dir(holder.join(".codex")).expect("settings");
        assert_eq!(
            looked(&project.working, &project.checkout),
            untrusted(&[&project.working, &project.checkout]),
            "{in_copy}"
        );
    }
}

#[test]
fn settings_between_a_subfolder_and_the_repository_root_count() {
    let project = project();
    let sub = project.checkout.join("a/b");
    fs::create_dir_all(&sub).expect("sub");
    fs::create_dir(project.checkout.join("a/.codex")).expect("settings");
    let walked = [
        sub.as_path(),
        &project.checkout.join("a"),
        &project.checkout,
    ];
    let mut twice = walked.to_vec();
    twice.extend(walked);
    assert_eq!(looked(&sub, &sub), untrusted(&twice));
}

#[test]
fn settings_above_the_repository_root_do_not_count() {
    let project = project();
    let above = project.checkout.parent().expect("scratch");
    fs::create_dir(above.join(".codex")).expect("settings");
    assert_eq!(looked(&project.working, &project.checkout), Trust::Working);
}

#[test]
fn any_entry_named_like_the_settings_folder_counts() {
    for name in [".codex", ".Codex", ".CODEX"] {
        let project = project();
        fs::write(project.working.join(name), "not a folder").expect("file");
        assert_ne!(
            looked(&project.working, &project.checkout),
            Trust::Working,
            "{name}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_link_counts_wherever_it_leads() {
    for target in ["missing", "."] {
        let project = project();
        std::os::unix::fs::symlink(target, project.working.join(".codex")).expect("link");
        assert_ne!(
            looked(&project.working, &project.checkout),
            Trust::Working,
            "{target}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_git_link_does_not_end_the_walk() {
    let project = project();
    let sub = project.checkout.join("sub");
    fs::create_dir(&sub).expect("sub");
    std::os::unix::fs::symlink(project.checkout.join(".git"), sub.join(".git")).expect("link");
    fs::create_dir(project.checkout.join(".codex")).expect("settings");
    assert_ne!(looked(&sub, &sub), Trust::Working);
}

#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_listed_counts() {
    use std::os::unix::fs::PermissionsExt as _;
    let project = project();
    let mode = |mode| {
        fs::set_permissions(&project.checkout, fs::Permissions::from_mode(mode)).expect("mode");
    };
    mode(0o300);
    let found = terminal_trust(&project.working, &project.checkout, true);
    mode(0o700);
    assert_ne!(found.expect("looked"), Trust::Working);
}

#[cfg(unix)]
#[test]
fn a_folder_whose_entries_cannot_be_looked_up_counts() {
    use std::os::unix::fs::PermissionsExt as _;
    let project = project();
    let mode = |mode| {
        fs::set_permissions(&project.checkout, fs::Permissions::from_mode(mode)).expect("mode");
    };
    mode(0o600);
    let found = terminal_trust(&project.checkout, &project.checkout, true);
    mode(0o700);
    assert_ne!(found.expect("looked"), Trust::Working);
}

#[test]
fn a_launch_no_sandbox_can_hold_trusts_nothing() {
    let project = project();
    assert_eq!(
        terminal_trust(&project.working, &project.checkout, false).expect("looked"),
        untrusted(&[&project.working, &project.checkout])
    );
}

#[test]
fn a_working_folder_inside_a_settings_folder_is_not_trusted() {
    let root = tempfile::tempdir().expect("scratch");
    let repository = fs::canonicalize(root.path())
        .expect("canonical")
        .join(".Codex/worktrees/repo");
    fs::create_dir_all(repository.join(".git")).expect("repository");
    assert_eq!(
        terminal_trust(&repository, &repository, true).expect("looked"),
        untrusted(&[&repository, &repository])
    );
}

#[test]
fn a_walk_ends_at_the_first_git_entry_that_is_not_a_link() {
    let root = tempfile::tempdir().expect("scratch");
    let base = fs::canonicalize(root.path()).expect("canonical");
    let deep = base.join("a/b/c");
    fs::create_dir_all(&deep).expect("folders");
    fs::write(base.join("a/.git"), "gitdir: x\n").expect("a marker file");
    std::os::unix::fs::symlink(base.join("a/.git"), base.join("a/b/.git")).expect("a link");
    let found = walk(&deep);
    assert_eq!(found, [deep.as_path(), &base.join("a/b"), &base.join("a")]);
    fs::create_dir(deep.join(".git")).expect("a marker folder");
    assert_eq!(walk(&deep), [deep.as_path()]);
    let bare = Path::new("/nonexistent-one/two");
    let all = [bare, Path::new("/nonexistent-one"), Path::new("/")];
    assert_eq!(walk(bare), all);
}
