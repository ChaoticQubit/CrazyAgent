use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use sdk::Refusal;

use super::{CLOCK_STEP, is_settings, stamp, stamped};
use crate::agents::tests::Case;

/// A project with git's settings and a copy that holds a file, a folder and a link out of it.
fn copy() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let held = tempfile::tempdir().unwrap();
    let (root, copy) = (held.path().join("project"), held.path().join("copy"));
    fs::create_dir_all(root.join(".git/info")).unwrap();
    fs::write(root.join(".git/config"), "[core]\n").unwrap();
    fs::create_dir_all(copy.join("deep/er")).unwrap();
    fs::create_dir(copy.join(".git")).unwrap();
    fs::write(copy.join("deep/er/file"), "one").unwrap();
    fs::write(held.path().join("outside"), "one").unwrap();
    std::os::unix::fs::symlink(held.path().join("outside"), copy.join("link")).unwrap();
    std::os::unix::fs::symlink("/", copy.join("deep/top")).unwrap();
    (held, root, copy)
}

#[test]
fn a_stamp_changes_with_every_write_in_a_copy_and_only_then() {
    let (held, root, copy) = copy();
    let first = stamp(&root, &copy);
    assert!(first.is_some());
    fs::write(copy.join(".git/index"), "x").unwrap();
    fs::write(held.path().join("outside"), "longer").unwrap();
    fs::read(copy.join("deep/er/file")).unwrap();
    assert_eq!(
        first,
        stamp(&root, &copy),
        "nothing in the copy was written"
    );
    let mut last = first;
    type Write<'a> = (&'a str, &'a dyn Fn(&Path));
    let writes: [Write<'_>; 6] = [
        ("content", &|copy| {
            fs::write(copy.join("deep/er/file"), "two").unwrap()
        }),
        ("a new file", &|copy| {
            fs::write(copy.join("deep/new"), "").unwrap()
        }),
        ("a mode", &|copy| {
            use std::os::unix::fs::PermissionsExt as _;
            let program = fs::Permissions::from_mode(0o755);
            fs::set_permissions(copy.join("deep/new"), program).unwrap();
        }),
        ("a rename", &|copy| {
            fs::rename(copy.join("deep/new"), copy.join("deep/newer")).unwrap();
        }),
        ("a removal", &|copy| {
            fs::remove_file(copy.join("deep/newer")).unwrap()
        }),
        ("git's settings", &|copy| {
            fs::write(copy.join("../project/.git/info/exclude"), "*.log\n").unwrap();
        }),
    ];
    for (what, write) in writes {
        write(&copy);
        let now = stamp(&root, &copy);
        assert!(now.is_some() && now != last, "{what}");
        last = now;
    }
}

#[test]
fn a_stamp_is_given_only_once_a_later_write_would_leave_another_time() {
    let (_held, root, copy) = copy();
    let file = copy.join("deep/er/file");
    fs::write(&file, "two").unwrap();
    let written = fs::metadata(&file).unwrap().modified().unwrap();
    assert!(stamp(&root, &copy).is_some());
    let old = SystemTime::now().duration_since(written).unwrap();
    assert!(old >= CLOCK_STEP, "a stamp of a write {old:?} old");
}

#[test]
fn a_stamp_of_a_copy_that_stays_just_written_is_never_given_twice() {
    let (_held, root, copy) = copy();
    let behind = || SystemTime::now() - Duration::from_secs(3600);
    let first = stamped(&root, &copy, behind);
    assert!(first.is_some());
    assert_ne!(first, stamped(&root, &copy, behind));
}

#[test]
fn a_copy_that_is_a_link_or_is_not_there_has_no_stamp() {
    let (held, root, copy) = copy();
    let link = held.path().join("lead");
    std::os::unix::fs::symlink(&copy, &link).unwrap();
    assert_eq!(stamp(&root, &link), None);
    assert_eq!(stamp(&root, &copy.join("gone")), None);
}

#[test]
fn a_path_an_editor_reads_its_settings_from_is_known_by_any_spelling() {
    for path in [".vscode/tasks.json", "a/.VSCode/x", "Team.Code-Workspace"] {
        assert!(is_settings(path), "{path}");
    }
    for path in ["vscode/a", ".vscode-old/a", "a.code-workspace.md"] {
        assert!(!is_settings(path), "{path}");
    }
}

#[test]
fn only_a_files_content_is_given_and_one_past_the_bound_is_refused() {
    let case = Case::new();
    let agent = case.start().expect("started");
    let run = |args: &[&str]| {
        let git = Command::new("git")
            .args(args)
            .current_dir(&case.project)
            .output();
        let told = String::from_utf8(git.expect("git").stdout).unwrap();
        told.trim_end().to_owned()
    };
    let keep = |text: Vec<u8>| {
        fs::write(case.project.join("long"), text).unwrap();
        run(&["hash-object", "-w", "long"])
    };
    let whole = keep(vec![b'a'; super::TEXT_BYTES_MAX]);
    let over = keep(vec![b'a'; super::TEXT_BYTES_MAX + 1]);
    let given = |content: &str| case.caps.change_content(&agent.id, content);
    assert_eq!(given(&whole).unwrap().len(), super::TEXT_BYTES_MAX);
    let refusal = given(&over).expect_err("over the bound");
    let code = super::TEXT_UNREAD.to_owned();
    assert_eq!(refusal, Refusal::Failed { code });
    let commit = run(&["rev-parse", "HEAD"]);
    for content in [&commit, "HEAD", "--all", "", &"0".repeat(40)] {
        given(content).expect_err("no file's content");
    }
}
