use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::Barrier;

use super::below::Below;
use super::putback_tests::{accept, finished, on_disk, put, undo};
use super::settle_tests::leftovers;
use super::steps::Step::{Link, RenameNew};
use super::steps::{Step, lacking};
use crate::agents::tests::{Case, git};

const DISKS: [&[Step]; 3] = [&[], &[RenameNew], &[RenameNew, Link]];
const ROUNDS: usize = 3_000;

#[test]
fn a_rename_replaces_nothing_on_any_disk() {
    for disk in DISKS {
        let folder = tempfile::tempdir().expect("a folder");
        let root = folder.path();
        let below = Below::open(root).expect("open");
        for (name, text) in [("one", "first\n"), ("two", "second\n")] {
            put(root, name, text);
        }
        symlink("nowhere", root.join("link")).expect("a link");
        lacking(disk, || {
            let taken = below.rename(b"one", &below, b"two").expect_err("taken");
            assert_eq!(taken.kind(), std::io::ErrorKind::AlreadyExists);
            below.rename(b"one", &below, b"moved").expect("moved");
            below.rename(b"link", &below, b"moved link").expect("moved");
            assert!(below.rename(b"none", &below, b"nothing").is_err());
        });
        let text = |name| fs::read_to_string(root.join(name)).expect("a file");
        assert_eq!(text("moved"), "first\n");
        assert_eq!(text("two"), "second\n");
        let link = fs::read_link(root.join("moved link")).expect("a link");
        assert_eq!(link, Path::new("nowhere"));
        assert_eq!(fs::read_dir(root).expect("the folder").count(), 3);
    }
}

/// Renames a file to a name that another thread makes a file at, both at one moment and many
/// times. Output: how often both had it.
fn both_had_it(disk: &'static [Step]) -> usize {
    let folder = tempfile::tempdir().expect("a folder");
    let below = Below::open(folder.path()).expect("open");
    let lock = folder.path().join("index.lock");
    let (start, end) = (Barrier::new(2), Barrier::new(2));
    let mut both = 0;
    std::thread::scope(|scope| {
        let other = scope.spawn(|| {
            let mut made = Vec::new();
            for _ in 0..ROUNDS {
                start.wait();
                made.push(fs::File::create_new(&lock).is_ok());
                end.wait();
                end.wait();
            }
            made
        });
        let mut moved = Vec::new();
        for _ in 0..ROUNDS {
            put(folder.path(), "own", "ours\n");
            start.wait();
            let renamed = lacking(disk, || below.rename(b"own", &below, b"index.lock"));
            moved.push(renamed.is_ok());
            end.wait();
            fs::remove_file(&lock).expect("one of them");
            end.wait();
        }
        let made = other.join().expect("the other thread");
        both = moved
            .iter()
            .zip(&made)
            .filter(|(one, other)| **one && **other)
            .count();
        assert!(moved.iter().zip(&made).all(|(one, other)| *one || *other));
    });
    both
}

#[test]
fn a_lock_another_program_makes_at_that_moment_is_never_replaced() {
    for disk in DISKS {
        assert_eq!(both_had_it(disk), 0);
    }
}

#[test]
fn a_change_lands_and_is_undone_on_a_disk_that_only_gives_second_names() {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    let before = on_disk(&case.project);
    lacking(&[RenameNew], || {
        accept(&case, &agent).expect("accepted");
        undo(&case, &agent).expect("undone");
    });
    assert_eq!(on_disk(&case.project), before);
    assert!(leftovers(&case).is_empty());
}

#[test]
fn a_disk_that_cannot_lock_the_index_safely_is_refused_before_anything_moves() {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    let before = on_disk(&case.project);
    let refused = lacking(&[RenameNew, Link], || accept(&case, &agent));
    assert_eq!(refused, Err("agents_disk_cannot_lock".into()));
    assert_eq!(on_disk(&case.project), before);
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
    assert!(leftovers(&case).is_empty());
    accept(&case, &agent).expect("accepted on a disk that can");
}
