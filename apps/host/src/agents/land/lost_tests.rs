use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use sdk::Refusal;
use sdk::generated::agents::{self, Agent, Provide as _, Unkept};

use super::tests::{ALL, NOT_KEPT, changed, code, read, sparse, unkept};
use crate::agents::tests::{Case, PLUGIN, git, shown};

const INNER: &str = "inner/ (a Git repository of its own, with its commits and files)";

/// Discards an agent's changes read at a tree, with the lines the owner read, if any.
fn discard(
    case: &Case,
    agent: &Agent,
    tree: &str,
    files: Option<&[String]>,
) -> Result<(), Refusal> {
    let (id, tree) = (agent.id.clone(), tree.to_owned());
    match files {
        None => case.caps.discard(PLUGIN, id, tree),
        Some(files) => case.caps.discard_without(PLUGIN, id, tree, files.to_vec()),
    }
}

/// The lines a refused discard names, which are few enough for one answer.
fn named(case: &Case, agent: &Agent, tree: &str) -> Vec<String> {
    assert_eq!(code(discard(case, agent, tree, None)), NOT_KEPT);
    let files = unkept(case, agent);
    let answer = Unkept {
        files: files.clone(),
    };
    agents::check_unkept_output(&answer).expect("the page is given the list");
    files
}

/// Makes a repository in a copy whose branch git reads without end.
fn unreadable(copy: &Path) {
    for folder in ["objects", "refs/heads"] {
        fs::create_dir_all(copy.join("inner/.git").join(folder)).expect("a folder");
    }
    fs::write(copy.join("inner/.git/HEAD"), "ref: refs/heads/m\n").expect("a file");
    symlink("/dev/zero", copy.join("inner/.git/refs/heads/m")).expect("a link");
}

fn restored(case: &Case, agent: &Agent) {
    let done = case.caps.restore(PLUGIN, agent.id.clone());
    done.expect("restored");
}

#[cfg(target_os = "macos")]
#[test]
fn what_stands_for_every_change_is_told_first_however_many_files_there_are() {
    let (case, agent, _, copy) = changed();
    unreadable(&copy);
    for at in 0..105 {
        sparse(&copy.join(format!("cache/{at:05}.bin")), 513 << 20);
    }
    sparse(&copy.join("data/only.bin"), 513 << 20);
    let files = named(&case, &agent, "");
    assert_eq!(
        files,
        [
            ALL,
            INNER,
            "105 files in cache/ (larger than 512 MB)",
            "data/only.bin (larger than 512 MB)",
        ]
    );
    discard(&case, &agent, "", Some(&files)).expect("discarded");
}

/// Commits everything in an agent's copy on its branch. Output: the commit.
fn committed(copy: &Path) -> String {
    git(copy, &["add", "-A"]);
    let who = ["-c", "user.name=a", "-c", "user.email=a@b"];
    let words = [&who[..], &["commit", "-qm", "agent work"]].concat();
    git(copy, &words);
    git(copy, &["rev-parse", "HEAD"]).trim().to_owned()
}

/// Packs a project's refs into a file of more than a megabyte.
fn many_refs(case: &Case) {
    git(&case.project, &["pack-refs", "--all"]);
    let at = case.project.join(".git/packed-refs");
    let mut packed = fs::read_to_string(&at).expect("packed");
    let id = packed.lines().last().expect("a ref")[..40].to_owned();
    for number in 0..20_000 {
        packed.push_str(&format!("{id} refs/zz/{number:08}\n"));
    }
    fs::write(at, packed).expect("written");
}

#[test]
fn an_agents_commits_are_kept_in_a_project_of_many_refs() {
    let whole: &[bool] = match cfg!(target_os = "macos") {
        true => &[true, false],
        false => &[true],
    };
    for seen in whole.iter().copied() {
        let (case, agent, _, copy) = changed();
        let commit = committed(&copy);
        many_refs(&case);
        let tree = match seen {
            true => shown(&case, &agent),
            false => {
                unreadable(&copy);
                String::new()
            }
        };
        match seen {
            true => discard(&case, &agent, &tree, None).expect("discarded"),
            false => {
                let files = named(&case, &agent, &tree);
                assert!(files.contains(&ALL.to_owned()), "{files:?}");
                discard(&case, &agent, &tree, Some(&files)).expect("discarded");
            }
        }
        restored(&case, &agent);
        assert_eq!(read(&copy.join("added.txt")), "new\n", "{seen}");
        assert_eq!(git(&copy, &["rev-parse", "HEAD"]).trim(), commit, "{seen}");
    }
}

/// Makes a repository with a commit and a file beside it in a copy.
fn nested(copy: &Path) {
    let inner = copy.join("inner");
    fs::create_dir_all(&inner).expect("a folder");
    git(&inner, &["init", "-q"]);
    fs::write(inner.join("work.txt"), "committed\n").expect("a file");
    committed(&inner);
    fs::write(inner.join("more.txt"), "not committed\n").expect("a file");
}

#[test]
fn a_nested_repository_and_a_large_ignored_file_are_named_on_either_discard() {
    for seen in [true, false] {
        let (case, agent, _, copy) = changed();
        fs::write(copy.join(".gitignore"), "/.env\n/big.db\n/node_modules/\n").expect("a file");
        sparse(&copy.join("big.db"), 100 << 20);
        fs::create_dir_all(copy.join("node_modules/one/.git")).expect("a folder");
        nested(&copy);
        let tree = match seen {
            true => shown(&case, &agent),
            false => {
                sparse(&copy.join("sub/endless.bin"), 1 << 40);
                String::new()
            }
        };
        let files = named(&case, &agent, &tree);
        let mut told = vec![
            INNER,
            "big.db (over the 64 MB or 4,096 files that are kept of what Git ignores)",
        ];
        if !seen {
            told.push("sub/endless.bin (larger than 512 MB)");
        }
        assert_eq!(files, told, "{seen}");
        assert_eq!(read(&copy.join("inner/more.txt")), "not committed\n");
        discard(&case, &agent, &tree, Some(&files)).expect("discarded");
        restored(&case, &agent);
        assert_eq!(read(&copy.join(".env")), "KEY=mine\n");
        assert_eq!(read(&copy.join("added.txt")), "new\n");
        assert!(!copy.join("big.db").exists());
    }
}
