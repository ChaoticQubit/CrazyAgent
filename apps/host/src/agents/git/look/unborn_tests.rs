use std::fs;
use std::path::Path;
use std::process::Command;

use kernel_storage::folder::Below;

use super::{HEAD_BYTES_MAX, Now, now};
use crate::agents::tests::git;

/// A folder with a repository without a commit in it.
fn repository() -> tempfile::TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    let inner = folder.path().join("inner");
    fs::create_dir(&inner).expect("a folder");
    git(&inner, &["init", "-q", "-b", "main"]);
    folder
}

/// Whether git finds a commit in the repository.
fn has_commit(at: &Path) -> bool {
    let mut asked = Command::new("git");
    asked.args(["rev-parse", "-q", "--verify", "HEAD"]);
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        asked.env_remove(name);
    }
    let asked = asked.current_dir(at.join("inner")).output().expect("git");
    asked.status.success()
}

fn looked(at: &Path, head: &[u8]) -> Now {
    fs::write(at.join("inner/.git/HEAD"), head).expect("a head");
    now(&Below::open(at).expect("a copy"), b"inner").expect("looked at")
}

#[test]
fn a_head_is_read_with_the_blanks_git_takes() {
    let folder = repository();
    let at = folder.path();
    let heads: [&[u8]; 8] = [
        b"ref: refs/heads/main\n",
        b"ref:refs/heads/main\n",
        b"ref:  refs/heads/main\n",
        b"ref:\t refs/heads/main\n",
        b"ref:\n\r refs/heads/main\n",
        b"ref: refs/heads/main",
        b"ref: refs/heads/main \t\r\n\n",
        b"ref:refs/heads/main ",
    ];
    for head in heads {
        assert_eq!(looked(at, head), Now::Unborn, "{}", head.escape_ascii());
        assert!(!has_commit(at), "{}", head.escape_ascii());
    }
    looked(at, heads[0]);
    let inner = at.join("inner");
    git(&inner, &["config", "user.name", "a"]);
    git(&inner, &["config", "user.email", "a@b"]);
    git(&inner, &["commit", "-q", "--allow-empty", "-m", "own"]);
    for head in heads {
        assert_eq!(looked(at, head), Now::Other, "{}", head.escape_ascii());
        assert!(has_commit(at), "{}", head.escape_ascii());
    }
}

#[test]
fn a_head_that_names_no_branch_for_sure_may_have_a_commit() {
    let folder = repository();
    let long = HEAD_BYTES_MAX as usize;
    let cut = [&b"ref: refs/heads/main"[..], &vec![b' '; long], b"x"].concat();
    let heads: [&[u8]; 9] = [
        b"",
        b"ref:",
        b"ref: \n",
        b"refs/heads/main\n",
        b"ref: main\n",
        b"ref: refs/heads/main\x0c\n",
        b"ref: refs/heads/main other\n",
        b"1111111111111111111111111111111111111111\n",
        &cut,
    ];
    for head in heads {
        let found = looked(folder.path(), head);
        assert_eq!(
            found,
            Now::Other,
            "{}",
            head[..head.len().min(50)].escape_ascii()
        );
    }
}
