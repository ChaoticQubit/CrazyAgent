use super::*;

fn whole(record: &[u8]) -> Option<&[u8]> {
    Some(record)
}

fn git(root: &Path, arguments: &[&str]) {
    let done = std::process::Command::new("git")
        .args(arguments)
        .current_dir(root)
        .output()
        .expect("git runs");
    assert!(done.status.success(), "{arguments:?}");
}

#[cfg(unix)]
#[test]
fn a_listing_is_every_record_of_a_git_that_succeeds_and_nothing_otherwise() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = fs::canonicalize(dir.path()).expect("canonical");
    git(&root, &["init", "-q"]);
    fs::write(root.join("a"), b"a").expect("a file");
    fs::write(root.join("b c"), b"b").expect("a file");
    git(&root, &["add", "."]);
    let listed = listing(&root, &["ls-files", "-z"], 0, whole);
    assert_eq!(listed, Some(vec!["a".to_owned(), "b c".to_owned()]));
    let lines = listing(&root, &["ls-files"], b'\n', |one| {
        one.starts_with(b"b").then_some(one)
    });
    assert_eq!(lines, Some(vec!["b c".to_owned()]));
    assert_eq!(listing(&root, &["ls-files", "--no-such"], 0, whole), None);
    assert_eq!(listing(&root, &["log"], b'\n', whole), None);
    assert_eq!(listing(&root, &["ls-files"], 0, whole), None);
}
