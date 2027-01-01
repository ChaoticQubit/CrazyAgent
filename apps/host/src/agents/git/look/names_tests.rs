use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use kernel_storage::folder::{Below, folders_of};
use landing::PATH_BYTES_MAX;
use tempfile::TempDir;

use super::super::{INDEX, Look, Part, SHARED, index_names, parts};
use super::{NAMES_BYTES_MAX, Name, add_folders, any, held, is_marked, links_alike, without_times};
use crate::agents::tests::{Case, git};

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
        link: line.strip_prefix("160000 ").map(|rest| {
            let id = rest.split(' ').next().expect("an id").as_bytes();
            let byte = |two: &[u8]| {
                let two = str::from_utf8(two).expect("plain");
                u8::from_str_radix(two, 16).expect("a byte")
            };
            id.chunks(2).map(byte).collect()
        }),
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
                assert_eq!(
                    held(&files(at), id, &mut NAMES_BYTES_MAX.clone()),
                    Some(listed(at)),
                    "{label}"
                );
                git(at, &["rm", "-q", "--cached", "-r", "folder3"]);
                git(at, &["rm", "-q", "--cached", "folder0/file196"]);
                fs::write(at.join("folder1/file1"), "second\n").expect("a file");
                fs::write(at.join("a new one"), "new\n").expect("a file");
                git(at, &["add", "a new one", "folder1"]);
                let parts = files(at);
                assert_eq!(
                    held(&parts, id, &mut NAMES_BYTES_MAX.clone()),
                    Some(listed(at)),
                    "{label} changed"
                );
                let is_split = parts.iter().any(|part| part.name.starts_with(SHARED));
                assert_eq!(is_split, split, "{label}");
            }
        }
    }
}

/// The names of a split index do not tell which shared entry another one took the place of.
#[test]
fn a_link_to_another_commit_is_told_from_the_one_it_was_in_an_index_of_any_form() {
    for (ids, id, length) in [("sha1", 20, 40), ("sha256", 32, 64)] {
        for form in ["2", "4"] {
            for split in [false, true] {
                let label = format!("{ids} {form} {split}");
                let folder = repository(ids);
                let at = folder.path();
                git(at, &["config", "splitIndex.maxPercentChange", "100"]);
                git(at, &["update-index", "--index-version", form]);
                if split {
                    git(at, &["update-index", "--split-index"]);
                }
                let before = files(at);
                let alike = || {
                    let now = files(at);
                    let names = |of: &[Part]| held(of, id, &mut NAMES_BYTES_MAX.clone());
                    let (one, other) = (names(&before).expect("read"), names(&now).expect("read"));
                    links_alike((&before, &one), (&now, &other), id)
                };
                let replaces = || any(&files(at), id, |_, path| path.is_empty());
                let plain = |when: &str| {
                    let told = replaces().map(|replaces| !replaces);
                    assert_eq!(alike(), told, "{label} {when}");
                    assert!(split || told == Some(true), "{label} {when}");
                };
                plain("nothing");
                fs::write(at.join("a new one"), "new\n").expect("a file");
                git(at, &["add", "a new one"]);
                plain("a file");
                let link = format!("160000,{},other", "2".repeat(length));
                git(at, &["update-index", "--cacheinfo", &link]);
                assert_eq!(replaces(), Some(split), "{label}");
                assert_eq!(alike(), Some(false), "{label} another commit");
                git(at, &["update-index", "--force-remove", "other"]);
                assert_eq!(alike(), Some(false), "{label} no link");
            }
        }
    }
}

#[test]
fn a_copy_without_an_index_holds_nothing_and_a_broken_one_cannot_be_told() {
    assert_eq!(held(&[], 20, &mut 0), Some(Vec::new()));
    let folder = repository("sha1");
    git(folder.path(), &["update-index", "--split-index"]);
    git(folder.path(), &["rm", "-q", "--cached", "folder0/file0"]);
    let whole = files(folder.path());
    let known = held(&whole, 20, &mut NAMES_BYTES_MAX.clone());
    assert!(known.is_some());
    let without: Vec<Part> = whole
        .iter()
        .filter(|part| part.name == INDEX)
        .cloned()
        .collect();
    assert_eq!(
        held(&without, 20, &mut NAMES_BYTES_MAX.clone()),
        None,
        "its shared file is gone"
    );
    for at in 0..whole.len() {
        let bytes = whole[at].bytes.len();
        for cut in (0..bytes).step_by(13) {
            let mut broken = whole.clone();
            broken[at].bytes = whole[at].bytes[..cut].to_vec().into();
            let _any_answer = held(&broken, 20, &mut NAMES_BYTES_MAX.clone());
        }
        for byte in (0..bytes).step_by(7) {
            let mut broken = whole.clone();
            let mut other = whole[at].bytes.to_vec();
            other[byte] ^= 0xff;
            broken[at].bytes = other.into();
            let _any_answer = held(&broken, 20, &mut NAMES_BYTES_MAX.clone());
        }
    }
}

/// An index of the fourth version written by hand. Input: for each entry how many bytes of the name
/// before it it leaves out, and what it adds.
fn by_hand(entries: impl IntoIterator<Item = (usize, Vec<u8>)>) -> Vec<u8> {
    let mut index = b"DIRC\0\0\0\x04\0\0\0\0".to_vec();
    let mut count = 0_u32;
    for (less, added) in entries {
        let mut stat = [0; 40];
        stat[24..28].copy_from_slice(&0o100_644_u32.to_be_bytes());
        index.extend_from_slice(&stat);
        index.extend_from_slice(&[1; 20]);
        index.extend_from_slice(&0x0fff_u16.to_be_bytes());
        let mut number = vec![u8::try_from(less % 128).expect("seven bits")];
        let mut more = less >> 7;
        while more > 0 {
            more -= 1;
            number.insert(0, 0x80 | u8::try_from(more % 128).expect("seven bits"));
            more >>= 7;
        }
        index.extend(number);
        index.extend(added);
        index.push(0);
        count += 1;
    }
    index[8..12].copy_from_slice(&count.to_be_bytes());
    index
}

fn part(index: Vec<u8>) -> Part {
    Part {
        name: INDEX.to_vec(),
        bytes: Arc::new(index),
        at: SystemTime::UNIX_EPOCH,
    }
}

fn name(path: String) -> Name {
    Name {
        path: path.into_bytes(),
        link: None,
    }
}

/// A name of 4,000 bytes whose folders are no other one's.
fn deep(number: usize) -> String {
    format!("d{number:05}/{}f", "a/".repeat(1996))
}

#[test]
fn a_name_longer_than_a_disk_here_takes_is_refused() {
    for (length, read) in [(PATH_BYTES_MAX, true), (PATH_BYTES_MAX + 1, false)] {
        let index = by_hand([(0, vec![b'a'; length])]);
        assert_eq!(without_times(&index, 20).is_some(), read, "{length}");
        let names = held(&[part(index)], 20, &mut NAMES_BYTES_MAX.clone());
        assert_eq!(names.is_some(), read, "{length}");
    }
}

#[test]
fn names_that_grow_past_the_sum_given_are_not_collected() {
    let first = std::iter::once((0, vec![b'a'; PATH_BYTES_MAX]));
    let rest = (0..6300).map(|number| (4, format!("{number:04}").into_bytes()));
    let index = by_hand(first.chain(rest));
    assert!(index.len() < 512 << 10, "{}", index.len());
    assert!(without_times(&index, 20).is_some());
    let mut left = 1 << 20;
    let names = held(&[part(index)], 20, &mut left);
    let count = names.map(|names| names.len());
    assert_eq!(count, None, "names of 26 MB were collected out of 1 MB");
}

#[test]
fn a_large_honest_index_is_read_whole() {
    let file = |number: usize| format!("src/d{:03}/file{number:06}.rs", number / 1000);
    let mut before = String::new();
    let entries = (0..200_000).map(|number| {
        let path = file(number);
        let same = before.bytes().zip(path.bytes());
        let same = same.take_while(|(one, other)| one == other).count();
        let less = before.len() - same;
        before.clone_from(&path);
        (less, path.as_bytes()[same..].to_vec())
    });
    let index = by_hand(entries);
    let names = held(&[part(index)], 20, &mut NAMES_BYTES_MAX.clone()).expect("read");
    assert_eq!(names.len(), 200_000);
    assert_eq!(names[199_999], name(file(199_999)));
}

#[test]
fn the_folders_of_names_are_all_there_in_any_order_of_them() {
    let paths = [
        "a-b", "a/b/c", "a/b-d/e", "a/bc/d", "a/c", "ab/c", "b", "c/d/e/f",
    ];
    let mut names: Vec<Name> = paths.iter().map(|path| name((*path).into())).collect();
    let all: BTreeSet<Vec<u8>> = paths
        .iter()
        .flat_map(|path| folders_of(path.as_bytes()).map(<[u8]>::to_vec))
        .collect();
    for _order in 0..2 {
        let mut folders = BTreeSet::new();
        let added = add_folders(&mut folders, &names, &mut usize::MAX.clone());
        assert_eq!((added, &folders), (Some(()), &all));
        names.reverse();
    }
}

#[test]
fn a_folder_that_names_in_a_row_share_is_counted_once() {
    let shared = "a/".repeat(2000);
    let names: Vec<Name> = (0..50)
        .map(|number| name(format!("{shared}f{number:02}")))
        .collect();
    let once: usize = folders_of(&names[0].path)
        .map(|folder| size_of::<Vec<u8>>() + folder.len())
        .sum();
    let mut left = once;
    let mut folders = BTreeSet::new();
    assert_eq!(add_folders(&mut folders, &names, &mut left), Some(()));
    assert_eq!((left, folders.len()), (0, 2000));
}

#[test]
fn folders_past_the_sum_given_are_not_copied() {
    let names: Vec<Name> = (0..4).map(|number| name(deep(number))).collect();
    let mut folders = BTreeSet::new();
    let added = add_folders(&mut folders, &names, &mut (1 << 20));
    let held: usize = folders.iter().map(Vec::len).sum();
    assert_eq!(
        added, None,
        "folders of {held} bytes were copied out of 1 MB"
    );
    assert!(held <= 1 << 20, "{held}");
}

#[test]
fn the_folders_an_accept_asks_for_are_none_past_their_bound() {
    let case = Case::new();
    let of = |count: usize| {
        let entries = (0..count).map(|number| {
            let less = if number == 0 { 0 } else { deep(0).len() };
            (less, deep(number).into_bytes())
        });
        let git = case.caps.git(&case.project);
        git.look.replace(Some(Look {
            of: case.project.clone(),
            own: vec![part(by_hand(entries))],
            parts: Vec::new(),
            unborn: BTreeSet::new(),
            began: SystemTime::now(),
            number: None,
            from: None,
        }));
        git.staged_folders(20).map(|folders| folders.len())
    };
    assert_eq!(of(2), Some(2 * 1997));
    assert_eq!(of(70), None, "folders of 280 MB were copied");
}

/// Whether git itself lists a file as one it is told not to look at.
fn marked(at: &Path) -> bool {
    let listed = git(at, &["ls-files", "-v"]);
    listed.lines().any(|line| !line.starts_with("H "))
}

#[test]
fn an_index_of_any_form_tells_of_files_git_is_told_not_to_look_at() {
    const MARKS: [[&str; 2]; 2] = [
        ["--skip-worktree", "--no-skip-worktree"],
        ["--assume-unchanged", "--no-assume-unchanged"],
    ];
    for (ids, id) in [("sha1", 20), ("sha256", 32)] {
        for form in ["2", "4"] {
            for split in [None, Some(false), Some(true)] {
                for [mark, unmark] in MARKS {
                    let label = format!("{ids} {form} {split:?} {mark}");
                    let folder = repository(ids);
                    let at = folder.path();
                    let told = |has: bool, when: &str| {
                        assert_eq!(marked(at), has, "{label} {when}");
                        assert_eq!(is_marked(&files(at), id), Some(has), "{label} {when}");
                    };
                    fs::write(at.join("later"), "later\n").expect("a file");
                    git(at, &["add", "-N", "later"]);
                    git(at, &["config", "splitIndex.maxPercentChange", "100"]);
                    git(at, &["update-index", "--index-version", form]);
                    if split == Some(true) {
                        git(at, &["update-index", "--split-index"]);
                    }
                    told(false, "before");
                    git(at, &["update-index", mark, "folder3/file3"]);
                    if split == Some(false) {
                        git(at, &["update-index", "--split-index"]);
                    }
                    told(true, "marked");
                    if split.is_none() {
                        git(at, &["update-index", unmark, "folder3/file3"]);
                        told(false, "no more");
                    }
                }
            }
        }
    }
}
