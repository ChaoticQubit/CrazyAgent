use super::*;

fn rollout(home: &Path, path: &Path) -> Option<Vec<u8>> {
    let mut patience = Patience::new();
    let read = super::rollout(home, path, &mut patience);
    assert_eq!(patience.unread, 0);
    read
}

fn found(folder: &Path) -> Vec<(String, u64)> {
    let mut found = Vec::new();
    rollouts(folder, ROLLOUT_DEPTH_MAX, &mut found);
    let mut names: Vec<(String, u64)> = found
        .into_iter()
        .map(|(path, size)| {
            let under = path.strip_prefix(folder).expect("under the folder");
            (under.display().to_string(), size)
        })
        .collect();
    names.sort();
    names
}

#[test]
fn rollouts_are_the_named_plain_files_a_few_folders_down() {
    let dir = tempfile::tempdir().expect("tempdir");
    let at = |name: &str| dir.path().join(name);
    fs::create_dir_all(at("1/2/3/4")).expect("folders");
    for name in [
        "rollout-a.jsonl",
        "rollout-.jsonl",
        "rollout-a.json",
        "other.jsonl",
        "1/2/3/rollout-d.jsonl",
        "1/2/3/4/rollout-e.jsonl",
    ] {
        fs::write(at(name), name).expect("a file");
    }
    fs::create_dir(at("rollout-f.jsonl")).expect("a folder");
    std::os::unix::fs::symlink(at("rollout-a.jsonl"), at("rollout-l.jsonl")).expect("a link");
    std::os::unix::fs::symlink(at("1"), at("linked")).expect("a linked folder");
    let names = |name: &str| (name.to_owned(), name.len() as u64);
    assert_eq!(
        found(dir.path()),
        [
            names("1/2/3/rollout-d.jsonl"),
            names("rollout-.jsonl"),
            names("rollout-a.jsonl"),
        ]
    );
    assert!(found(&at("nowhere")).is_empty());
}

#[test]
fn no_more_rollouts_are_listed_than_the_limit() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::create_dir(dir.path().join("in")).expect("a folder");
    for n in 0..ROLLOUTS_MAX {
        fs::write(dir.path().join(format!("rollout-{n}.jsonl")), b"x").expect("a file");
        fs::write(dir.path().join(format!("in/rollout-{n}.jsonl")), b"x").expect("a file");
    }
    assert_eq!(found(dir.path()).len(), ROLLOUTS_MAX);
}

#[test]
fn a_rollout_is_read_whole_up_to_its_limit_and_only_from_a_plain_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("rollout-a.jsonl");
    fs::write(&file, b"line\n").expect("a file");
    assert_eq!(rollout(dir.path(), &file), Some(b"line\n".to_vec()));
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&file, &link).expect("a link");
    assert_eq!(rollout(dir.path(), &link), None);
    assert_eq!(rollout(dir.path(), dir.path()), None);
    assert_eq!(rollout(dir.path(), &dir.path().join("none")), None);
    fs::File::options()
        .write(true)
        .open(&file)
        .and_then(|long| long.set_len(ROLLOUT_BYTES_MAX + 9))
        .expect("a long file");
    let read = rollout(dir.path(), &file).map(|bytes| bytes.len() as u64);
    assert_eq!(read, Some(ROLLOUT_BYTES_MAX));
}

/// What a read answers while it must not wait for the other end of a pipe.
fn soon<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (answer, answered) = std::sync::mpsc::channel();
    std::thread::spawn(move || answer.send(work()));
    let within = std::time::Duration::from_secs(20);
    answered
        .recv_timeout(within)
        .expect("the read does not wait")
}

#[test]
fn a_session_file_swapped_after_it_was_listed_is_not_read() {
    let dir = tempfile::tempdir().expect("tempdir");
    let home = fs::canonicalize(dir.path()).expect("its path");
    let day = home.join("sessions/2026");
    fs::create_dir_all(&day).expect("folders");
    let listed = day.join("rollout-a.jsonl");
    let read = |file: &Path| {
        let (home, file) = (home.clone(), file.to_owned());
        soon(move || rollout(&home, &file))
    };
    fs::write(&listed, "one\n").expect("a file");
    assert_eq!(read(&listed), Some(b"one\n".to_vec()));
    fs::remove_file(&listed).expect("removed");
    let made = std::process::Command::new("mkfifo").arg(&listed).status();
    assert!(made.expect("mkfifo").success());
    assert_eq!(read(&listed), None, "a pipe");
    let outside = home.join("outside");
    fs::create_dir(&outside).expect("a folder");
    fs::write(outside.join("rollout-a.jsonl"), "two\n").expect("a file");
    fs::remove_file(&listed).expect("removed");
    std::os::unix::fs::symlink(outside.join("rollout-a.jsonl"), &listed).expect("a link");
    assert_eq!(read(&listed), None, "a link");
    fs::remove_file(&listed).expect("removed");
    fs::hard_link(outside.join("rollout-a.jsonl"), &listed).expect("a second name");
    assert_eq!(read(&listed), None, "a file with another name");
    fs::remove_dir_all(&day).expect("removed");
    std::os::unix::fs::symlink(&outside, &day).expect("a link");
    assert_eq!(read(&listed), None, "a folder that is a link");
    let device = Path::new("/dev/null");
    assert_eq!(read(device), None, "a device");
}
