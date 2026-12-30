use super::*;
use std::process::Stdio;

/// A scratch root, resolved, holding `real/sub`, `other` and the junction `alias` to `real`.
fn scratch() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    std::fs::create_dir_all(root.join("real").join("sub")).unwrap();
    std::fs::create_dir(root.join("other")).unwrap();
    junction(&root.join("alias"), &root.join("real"));
    (temp, root)
}

fn junction(link: &Path, target: &Path) {
    let made = Command::new("cmd")
        .args(["/D", "/C", "mklink", "/J"])
        .args([on_drive(link).unwrap(), on_drive(target).unwrap()])
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
}

/// The folder a command says it started in.
fn started_in(held: &Held) -> String {
    let mut cmd = Command::new(std::env::var("ComSpec").unwrap());
    cmd.args(["/D", "/C", "cd"]).stdout(Stdio::piped());
    let mut cmd = apply(cmd, held);
    let child = kernel_processes::spawn_gate::spawn(&mut cmd).unwrap();
    let said = child.wait_with_output().unwrap();
    assert!(said.status.success(), "{said:?}");
    String::from_utf8(said.stdout).unwrap().trim().to_owned()
}

#[test]
fn a_held_folder_and_the_ones_above_it_cannot_be_moved_until_the_hold_ends() {
    let (_temp, root) = scratch();
    let (real, sub) = (root.join("real"), root.join("real").join("sub"));
    let held = hold(&sub).unwrap();
    assert!(std::fs::rename(&sub, real.join("moved")).is_err());
    assert!(std::fs::rename(&real, root.join("moved")).is_err());
    assert!(std::fs::remove_dir(&sub).is_err());
    std::fs::write(sub.join("note.txt"), "work goes on").unwrap();
    assert_eq!(started_in(&held), on_drive(&sub).unwrap().to_str().unwrap());
    drop(held);
    std::fs::rename(&real, root.join("moved")).unwrap();
}

#[test]
fn a_link_on_the_way_a_file_and_a_relative_path_are_refused() {
    let (_temp, root) = scratch();
    assert!(hold(&root.join("alias")).is_err());
    assert!(hold(&root.join("alias").join("sub")).is_err());
    let file = root.join("file.txt");
    std::fs::write(&file, "text").unwrap();
    assert!(hold(&file).is_err());
    assert!(hold(&root.join("missing")).is_err());
    assert!(hold(Path::new("src")).is_err());
    assert!(hold(&root.join("real")).is_ok());
    assert!(hold(&on_drive(&root.join("real")).unwrap()).is_ok());
}

#[test]
fn a_name_the_drive_path_reads_as_another_folder_is_refused() {
    let (_temp, root) = scratch();
    let real = root.join("real");
    for name in ["sub.", "sub ", "alone."] {
        let odd = real.join(name);
        std::fs::create_dir(&odd).unwrap();
        assert!(hold(&odd).is_err(), "{name:?}");
        std::fs::remove_dir(&odd).unwrap();
    }
    assert!(hold(&real.join("sub")).is_ok());
}

#[test]
fn a_folder_on_no_drive_letter_is_not_a_drive_path() {
    let plain = |text: &str| on_drive(Path::new(text));
    assert_eq!(plain(r"\\?\C:\work"), Some(PathBuf::from(r"C:\work")));
    assert_eq!(plain(r"C:\work"), Some(PathBuf::from(r"C:\work")));
    assert_eq!(plain(r"\\?\UNC\host\share"), None);
    assert_eq!(plain(r"\\host\share"), None);
}
