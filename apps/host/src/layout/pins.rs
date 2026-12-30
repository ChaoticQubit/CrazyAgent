use super::{HOME_DEPTH_MAX, HOME_WALK_TOO_DEEP, HOME_WALK_TOO_LONG, HostLayout, INSTANCE_LOCK};
use super::{private_folder, remove_below, search};
use std::ffi::{CString, OsString};
use std::fs;
use std::os::fd::AsFd as _;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

fn scratch() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    (temp, root)
}

fn layout_at(base: &Path) -> HostLayout {
    let base = OsString::from(base);
    HostLayout::from_env(move |name| (name == "HOME").then(|| base.clone())).unwrap()
}

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn only_a_real_folder_of_this_users_alone_is_private() {
    let (_temp, root) = scratch();
    let folder = root.join("folder");
    fs::create_dir(&folder).unwrap();
    chmod(&folder, 0o700);
    assert!(private_folder(&folder).unwrap());
    for mode in [0o710, 0o701, 0o740, 0o704, 0o770] {
        chmod(&folder, mode);
        assert!(!private_folder(&folder).unwrap(), "{mode:o}");
    }
    chmod(&folder, 0o700);
    symlink(&folder, root.join("link")).unwrap();
    assert!(!private_folder(&root.join("link")).unwrap());
    fs::write(root.join("file"), "").unwrap();
    chmod(&root.join("file"), 0o700);
    assert!(!private_folder(&root.join("file")).unwrap());
    assert!(private_folder(&root.join("none")).is_err());
    assert!(!private_folder(Path::new("/")).unwrap());
}

#[test]
fn prepare_makes_private_folders_and_refuses_one_it_cannot_trust() {
    let (_temp, root) = scratch();
    let layout = layout_at(&root.join("base"));
    let folders = layout.host_folders();
    layout.prepare().unwrap();
    layout.prepare().unwrap();
    for folder in &folders {
        assert!(private_folder(folder).unwrap(), "{}", folder.display());
    }
    let victim = folders.last().unwrap();
    for spoil in ["shared", "link", "file"] {
        match spoil {
            "shared" => chmod(victim, 0o755),
            "link" => {
                fs::remove_dir(victim).unwrap();
                symlink(&root, victim).unwrap();
            }
            _ => {
                fs::remove_file(victim).unwrap();
                fs::write(victim, "").unwrap();
            }
        }
        assert_eq!(layout.prepare(), Err("layout_folder_unsafe"), "{spoil}");
    }
}

#[test]
fn the_instance_lock_is_a_private_file_of_one_name_in_a_private_root() {
    let (_temp, root) = scratch();
    let layout = layout_at(&root.join("base"));
    let held = layout.lock_instance().unwrap();
    let state = layout.state_root.clone();
    let lock = state.join(INSTANCE_LOCK);
    assert!(private_folder(&state).unwrap());
    assert_eq!(
        fs::metadata(&lock).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(layout.lock_instance().err(), Some("host_already_running"));
    drop(held);
    fs::write(&lock, "kept").unwrap();
    drop(layout.lock_instance().unwrap());
    assert_eq!(fs::read(&lock).unwrap(), b"kept");
    let failed = || layout.lock_instance().err();
    chmod(&lock, 0o640);
    assert_eq!(failed(), Some("host_lock_failed"), "shared");
    chmod(&lock, 0o600);
    fs::hard_link(&lock, root.join("second")).unwrap();
    assert_eq!(failed(), Some("host_lock_failed"), "two names");
    fs::remove_file(&lock).unwrap();
    symlink(root.join("second"), &lock).unwrap();
    assert_eq!(failed(), Some("host_lock_failed"), "link");
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();
    assert_eq!(failed(), Some("host_lock_failed"), "folder");
    chmod(&state, 0o750);
    assert_eq!(failed(), Some("layout_folder_unsafe"));
    fs::remove_dir(&lock).unwrap();
    fs::remove_dir_all(&state).unwrap();
    fs::write(&state, "").unwrap();
    assert_eq!(failed(), Some("layout_folder_unsafe"), "file");
}

fn remove(
    parent: &Path,
    name: &str,
    depth: usize,
    left: &mut usize,
) -> Result<(), Option<&'static str>> {
    let held = fs::File::open(parent).unwrap();
    remove_below(held.as_fd(), &CString::new(name).unwrap(), depth, left)
}

#[test]
fn a_removal_takes_links_as_links_and_stops_at_its_bounds() {
    let (_temp, root) = scratch();
    fs::create_dir_all(root.join("kept")).unwrap();
    fs::write(root.join("kept/file"), "x").unwrap();
    let tree = root.join("tree");
    fs::create_dir_all(tree.join("a/b")).unwrap();
    fs::write(tree.join("a/b/c"), "x").unwrap();
    symlink(root.join("kept"), tree.join("a/out")).unwrap();
    let mut left = 4;
    assert_eq!(remove(&root, "tree", 0, &mut left), Ok(()));
    assert_eq!(left, 0);
    assert!(!tree.exists() && root.join("kept/file").exists());
    assert_eq!(remove(&root, "tree", 0, &mut 0), Ok(()));
    symlink(root.join("kept"), &tree).unwrap();
    assert_eq!(remove(&root, "tree", 0, &mut 0), Ok(()));
    assert!(fs::symlink_metadata(&tree).is_err() && root.join("kept/file").exists());
    fs::create_dir_all(tree.join("a")).unwrap();
    assert_eq!(
        remove(&root, "tree", 0, &mut 0),
        Err(Some(HOME_WALK_TOO_LONG))
    );
    assert_eq!(
        remove(&root, "tree", HOME_DEPTH_MAX, &mut 9),
        Err(Some(HOME_WALK_TOO_DEEP))
    );
    assert_eq!(
        remove(&root, "tree", HOME_DEPTH_MAX + 1, &mut 9),
        Err(Some(HOME_WALK_TOO_DEEP))
    );
    assert!(tree.join("a").exists());
    chmod(&root, 0o500);
    assert_eq!(remove(&root, "tree", 0, &mut 9), Err(None));
    chmod(&root, 0o700);
    chmod(&tree, 0o500);
    assert_eq!(remove(&root, "tree", HOME_DEPTH_MAX - 1, &mut 9), Ok(()));
}

#[test]
fn a_version_manager_shim_is_known_by_its_place_or_its_program() {
    let (_temp, root) = scratch();
    let home = root.join("home");
    let shim = home.join(".volta/bin/node");
    let plain = home.join(".local/bin/node");
    for file in [&shim, &plain] {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "").unwrap();
    }
    fs::write(root.join("volta-shim"), "").unwrap();
    symlink(root.join("volta-shim"), root.join("node")).unwrap();
    symlink(&shim, root.join("into")).unwrap();
    symlink(&plain, home.join(".volta/bin/out")).unwrap();
    let asked = |path: &Path| search::is_shim(Some(&home), path);
    assert!(asked(&shim));
    assert!(asked(&root.join("into")));
    assert!(asked(&home.join(".volta/bin/out")));
    assert!(asked(&home.join(".volta/bin/not-there")));
    assert!(!asked(&plain));
    assert!(search::is_shim(None, &root.join("node")));
    assert!(!search::is_shim(None, &shim));
}
