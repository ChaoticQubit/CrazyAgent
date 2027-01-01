use super::{Below, ENTRIES_MAX, Patience, list};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::symlink;
use std::path::Path;

use super::{Transcripts, WINDOW_BYTES};

fn all(_: &[u8]) -> bool {
    true
}

fn home() -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("a folder");
    fs::create_dir_all(home.path().join("projects/p/s/subagents")).expect("folders");
    home
}

fn append(path: &Path, text: &[u8]) {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| file.write_all(text))
        .expect("written");
}

fn read(follower: &mut Transcripts) -> String {
    String::from_utf8_lossy(&follower.look(usize::MAX, all).lines).into_owned()
}

#[test]
fn only_new_whole_lines_are_taken() {
    let home = home();
    let file = home.path().join("projects/p/s.jsonl");
    let mut follower = Transcripts::new(home.path().to_path_buf());
    append(&file, b"one\ntw");
    assert_eq!(read(&mut follower), "one\n");
    assert_eq!(read(&mut follower), "");
    append(&file, b"o\n");
    append(
        &home.path().join("projects/p/s/subagents/agent-a.jsonl"),
        b"sub\n",
    );
    let mut lines: Vec<String> = read(&mut follower).lines().map(str::to_owned).collect();
    lines.sort();
    assert_eq!(lines, ["sub", "two"]);
    fs::write(&file, b"new\n").expect("shortened");
    assert_eq!(read(&mut follower), "new\n");
}

#[test]
fn no_link_and_nothing_but_a_plain_file_is_read() {
    let outside = tempfile::tempdir().expect("a folder");
    fs::write(outside.path().join("secret.jsonl"), b"secret\n").expect("written");
    let home = home();
    let at = |name: &str| home.path().join("projects").join(name);
    symlink(outside.path().join("secret.jsonl"), at("p/linked.jsonl")).expect("a link");
    symlink(outside.path(), at("folder")).expect("a link");
    fs::hard_link(outside.path().join("secret.jsonl"), at("p/hard.jsonl")).expect("a link");
    let fifo = std::process::Command::new("mkfifo")
        .arg(at("p/pipe.jsonl"))
        .status()
        .expect("mkfifo");
    assert!(fifo.success());
    fs::write(at("p/other.txt"), b"other\n").expect("written");
    assert_eq!(read(&mut Transcripts::new(home.path().to_path_buf())), "");

    let linked = tempfile::tempdir().expect("a folder");
    symlink(outside.path(), linked.path().join("projects")).expect("a link");
    assert_eq!(read(&mut Transcripts::new(linked.path().to_path_buf())), "");
}

#[test]
fn an_overlong_line_is_passed_over_and_a_small_budget_reaches_the_end() {
    let home = home();
    let file = home.path().join("projects/p/s.jsonl");
    append(&file, &vec![b'x'; 3 * WINDOW_BYTES]);
    append(&file, b"\nafter\n");
    let mut follower = Transcripts::new(home.path().to_path_buf());
    let mut lines = Vec::new();
    for turn in 0.. {
        assert!(turn < 16, "it never ends");
        let look = follower.look(1, all);
        lines.extend(look.lines);
        if !look.more {
            break;
        }
    }
    assert!(lines.ends_with(b"after\n"));
    assert!(lines.len() < WINDOW_BYTES, "{}", lines.len());
}

fn listed(home: &Path) -> (Vec<String>, usize) {
    let folder = Below::open(home).expect("opened");
    let (mut path, mut examined, mut found) = (Vec::new(), 0, Vec::new());
    let mut patience = Patience::new();
    list(&folder, &mut path, &mut examined, &mut found, &mut patience);
    assert_eq!(patience.unread, 0);
    assert!(path.is_empty());
    let mut names: Vec<String> = found
        .iter()
        .map(|one| {
            let parts: Vec<_> = one
                .path
                .iter()
                .map(|part| String::from_utf8_lossy(part))
                .collect();
            assert_eq!(
                one.size,
                fs::metadata(home.join(parts.join("/")))
                    .expect("found")
                    .len()
            );
            parts.join("/")
        })
        .collect();
    names.sort();
    (names, examined)
}

#[test]
fn transcripts_are_listed_to_a_depth_and_nothing_else_is() {
    let home = tempfile::tempdir().expect("a folder");
    let at = |name: &str| home.path().join(name);
    fs::create_dir_all(at("1/2/3/4/5/6")).expect("folders");
    for name in [
        "a.jsonl",
        "a.json",
        ".jsonl",
        "1/2/3/4/5/b.jsonl",
        "1/2/3/4/5/6/c.jsonl",
    ] {
        fs::write(at(name), name).expect("a file");
    }
    fs::create_dir(at("d.jsonl")).expect("a folder");
    fs::write(at("d.jsonl/e.jsonl"), b"e").expect("below it");
    std::os::unix::fs::symlink(at("a.jsonl"), at("linked.jsonl")).expect("a link");
    std::os::unix::fs::symlink(at("1"), at("loop")).expect("a linked folder");
    fs::write(at("twice.jsonl"), b"t").expect("a file");
    fs::hard_link(at("twice.jsonl"), at("again")).expect("a second name");
    let (names, examined) = listed(home.path());
    assert_eq!(
        names,
        [".jsonl", "1/2/3/4/5/b.jsonl", "a.jsonl", "d.jsonl/e.jsonl"]
    );
    assert_eq!(examined, 16);
}

#[test]
fn one_look_examines_a_bounded_number_of_entries() {
    let home = tempfile::tempdir().expect("a folder");
    for n in 0..ENTRIES_MAX + 5 {
        fs::write(home.path().join(format!("{n}.jsonl")), b"").expect("a file");
    }
    let (names, examined) = listed(home.path());
    assert_eq!((names.len(), examined), (ENTRIES_MAX, ENTRIES_MAX));
}
