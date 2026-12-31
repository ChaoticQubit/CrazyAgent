use std::fs;
use std::path::Path;

use kernel_storage::folder::Below;
use tempfile::TempDir;

use super::super::{INDEX, Part, SHARED, index_names, parts};
use super::{Name, held};
use crate::agents::tests::git;

/// How many files a repository begins with, more than one word of a list of them.
const FILES: usize = 200;

/// A repository whose files are staged, one of them a link to a commit of another. Input: the kind of
/// its object ids.
fn repository(ids: &str) -> TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    let at = folder.path();
    git(at, &["init", "-q", &format!("--object-format={ids}")]);
    for file in 0..FILES {
        let of = at.join(format!("folder{}", file % 7));
        fs::create_dir_all(&of).expect("a folder");
        fs::write(of.join(format!("file{file}")), "first\n").expect("a file");
    }
    git(at, &["add", "-A"]);
    let commit = "1".repeat(if ids == "sha1" { 40 } else { 64 });
    let link = format!("160000,{commit},other");
    git(at, &["update-index", "--add", "--cacheinfo", &link]);
    folder
}

fn files(at: &Path) -> Vec<Part> {
    let folder = Below::open(&at.join(".git")).expect("the git folder");
    let names = index_names(&folder).expect("the names");
    parts(&folder, names).expect("the files")
}

/// The names git itself lists.
fn listed(at: &Path) -> Vec<Name> {
    let out = git(at, &["ls-files", "-s"]);
    let name = |line: &str| Name {
        path: line.split_once('\t').expect("a path").1.into(),
        is_link: line.starts_with("160000 "),
    };
    out.lines().map(name).collect()
}

#[test]
fn an_index_of_any_form_holds_the_names_git_lists() {
    for (ids, id) in [("sha1", 20), ("sha256", 32)] {
        for form in ["2", "3", "4"] {
            for split in [false, true] {
                let label = format!("{ids} {form} {split}");
                let folder = repository(ids);
                let at = folder.path();
                git(at, &["config", "splitIndex.maxPercentChange", "100"]);
                if form == "3" {
                    fs::write(at.join("later"), "later\n").expect("a file");
                    git(at, &["add", "-N", "later"]);
                } else {
                    git(at, &["update-index", "--index-version", form]);
                }
                if split {
                    git(at, &["update-index", "--split-index"]);
                }
                assert_eq!(held(&files(at), id), Some(listed(at)), "{label}");
                git(at, &["rm", "-q", "--cached", "-r", "folder3"]);
                git(at, &["rm", "-q", "--cached", "folder0/file196"]);
                fs::write(at.join("folder1/file1"), "second\n").expect("a file");
                fs::write(at.join("a new one"), "new\n").expect("a file");
                git(at, &["add", "a new one", "folder1"]);
                let parts = files(at);
                assert_eq!(held(&parts, id), Some(listed(at)), "{label} changed");
                let is_split = parts.iter().any(|part| part.name.starts_with(SHARED));
                assert_eq!(is_split, split, "{label}");
            }
        }
    }
}

#[test]
fn a_copy_without_an_index_holds_nothing_and_a_broken_one_cannot_be_told() {
    assert_eq!(held(&[], 20), Some(Vec::new()));
    let folder = repository("sha1");
    git(folder.path(), &["update-index", "--split-index"]);
    git(folder.path(), &["rm", "-q", "--cached", "folder0/file0"]);
    let whole = files(folder.path());
    let known = held(&whole, 20);
    assert!(known.is_some());
    let without: Vec<Part> = whole
        .iter()
        .filter(|part| part.name == INDEX)
        .cloned()
        .collect();
    assert_eq!(held(&without, 20), None, "its shared file is gone");
    for at in 0..whole.len() {
        let bytes = whole[at].bytes.len();
        for cut in (0..bytes).step_by(13) {
            let mut broken = whole.clone();
            broken[at].bytes = whole[at].bytes[..cut].to_vec().into();
            let _any_answer = held(&broken, 20);
        }
        for byte in (0..bytes).step_by(7) {
            let mut broken = whole.clone();
            let mut other = whole[at].bytes.to_vec();
            other[byte] ^= 0xff;
            broken[at].bytes = other.into();
            let _any_answer = held(&broken, 20);
        }
    }
}
