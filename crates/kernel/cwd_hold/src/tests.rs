use super::*;

/// A canonical scratch root holding `real/sub`, `other` and the link `alias` to `real`.
/// Output: the scratch guard and the canonical root.
fn scratch() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    std::fs::create_dir_all(root.join("real/sub")).unwrap();
    std::fs::create_dir_all(root.join("other")).unwrap();
    std::os::unix::fs::symlink(root.join("real"), root.join("alias")).unwrap();
    (temp, root)
}

/// The text `pwd -P` prints when started through the spawn gate with the hold applied.
/// Inputs: the folder the command names and the hold. Output: the trimmed output.
fn started_in(folder: &Path, held: Held) -> String {
    let mut pwd = Command::new("/bin/pwd");
    pwd.arg("-P")
        .current_dir(folder)
        .stdout(std::process::Stdio::piped());
    let mut pwd = apply(pwd, held);
    let out = kernel_processes::spawn_gate::spawn(&mut pwd)
        .unwrap()
        .wait_with_output()
        .unwrap();
    assert!(out.status.success(), "pwd ran: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// A held folder renamed and replaced by a link is still the folder the child starts in.
#[test]
fn a_held_folder_is_entered_after_a_rename_and_link_swap() {
    let (_temp, root) = scratch();
    let sub = root.join("real/sub");
    let moved = root.join("real/moved");
    let held = hold(&sub).unwrap();
    std::fs::rename(&sub, &moved).unwrap();
    std::os::unix::fs::symlink(root.join("other"), &sub).unwrap();
    assert_eq!(started_in(&sub, held), moved.to_str().unwrap());
}

/// A link as the last component of the held path is refused, so the hold never names the
/// folder a link points at.
#[test]
fn a_link_as_the_last_component_is_refused() {
    let (_temp, root) = scratch();
    assert!(hold(&root.join("alias")).is_err());
    assert!(hold(&root.join("real")).is_ok());
}

/// A path that reaches the folder through a link higher up is refused, since the open
/// folder's own path differs from the path given; the real spelling is held.
#[test]
fn the_held_path_must_equal_the_given_path() {
    let (_temp, root) = scratch();
    assert!(hold(&root.join("alias/sub")).is_err());
    assert!(hold(&root.join("real/sub")).is_ok());
}
