use super::*;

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
    assert_eq!(rollout(&file), Some(b"line\n".to_vec()));
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&file, &link).expect("a link");
    assert_eq!(rollout(&link), None);
    assert_eq!(rollout(dir.path()), None);
    assert_eq!(rollout(&dir.path().join("none")), None);
    fs::File::options()
        .write(true)
        .open(&file)
        .and_then(|long| long.set_len(ROLLOUT_BYTES_MAX + 9))
        .expect("a long file");
    let read = rollout(&file).map(|bytes| bytes.len() as u64);
    assert_eq!(read, Some(ROLLOUT_BYTES_MAX));
}
