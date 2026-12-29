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
