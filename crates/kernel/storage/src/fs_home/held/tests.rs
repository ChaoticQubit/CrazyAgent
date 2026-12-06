#[cfg(unix)]
use super::BETWEEN_SCOPE_CHAINS;
use super::{check_scope, hold};
use std::path::{Path, PathBuf};

/// An old home, a new home and a state root, each a separate folder with one marker file,
/// in a fresh canonical temp folder.
struct Case {
    _temp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    next: PathBuf,
    state: PathBuf,
}

impl Case {
    /// Makes the three folders under a fresh canonical temp folder. Output: the case.
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let case = Self {
            home: root.join("home"),
            next: root.join("next"),
            state: root.join("state"),
            root,
            _temp: temp,
        };
        for folder in [&case.home, &case.next, &case.state] {
            marked(folder);
        }
        case
    }
}

/// The last part of a folder's path. Input: the folder. Output: the name.
fn name_of(folder: &Path) -> String {
    folder.file_name().unwrap().to_string_lossy().into_owned()
}

/// Makes a folder holding one marker file whose text is the folder's name. Input: the
/// folder.
fn marked(folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(folder.join("marker"), name_of(folder)).unwrap();
}

/// Whether every folder is still there with its marker file. Input: the folders. Output:
/// the answer.
fn kept(folders: &[&Path]) -> bool {
    folders.iter().all(|folder| {
        std::fs::read_to_string(folder.join("marker")).is_ok_and(|text| text == name_of(folder))
    })
}

/// Holds both homes, then runs the scope check. Inputs: the old home, the new home and the
/// state root. Output: Ok, or the refusal code.
fn scope(home: &Path, next: &Path, state: &Path) -> Result<(), String> {
    let from = hold(home).unwrap();
    let to = hold(next).unwrap();
    check_scope(&from, &to, state).map_err(|error| error.0)
}

#[cfg(unix)]
#[test]
fn a_link_where_the_new_home_should_be_is_refused_when_it_is_held() {
    let case = Case::new();
    let elsewhere = case.root.join("elsewhere");
    marked(&elsewhere);
    std::fs::remove_dir_all(&case.next).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &case.next).unwrap();
    assert_eq!(hold(&case.next).unwrap_err().0, "fs_link");
    let below = case.root.join("through").join("home");
    std::os::unix::fs::symlink(&case.root, case.root.join("through")).unwrap();
    assert_eq!(
        hold(&below).unwrap_err().0,
        "fs_link",
        "a link at a part above the folder is refused too"
    );
    assert!(kept(&[&case.home, &case.state, &elsewhere]));
}

#[cfg(unix)]
#[test]
#[ignore = "needs passwordless sudo to give the folder to another user; farm ubuntu runs it"]
fn a_new_home_another_user_owns_is_refused_when_it_is_held() {
    assert_eq!(
        std::env::var("RUNNER_ENVIRONMENT").as_deref(),
        Ok("github-hosted"),
        "this row gives a folder to another user through sudo, so it runs only on a hosted farm runner"
    );
    let case = Case::new();
    assert!(case.next.starts_with(&case.root) && case.next != case.root);
    let set = std::process::Command::new("sudo")
        .args(["-n", "chown", "65534"])
        .arg(&case.next)
        .status()
        .unwrap();
    assert!(set.success());
    let refused = hold(&case.next).map(drop).map_err(|error| error.0);
    let back = std::process::Command::new("sudo")
        .args(["-n", "chown"])
        .arg(rustix::process::geteuid().as_raw().to_string())
        .arg(&case.next)
        .status()
        .unwrap();
    assert!(back.success());
    assert_eq!(refused, Err("fs_owner".to_owned()));
    assert!(kept(&[&case.home, &case.next, &case.state]));
}

#[test]
fn a_new_home_at_or_inside_the_state_root_is_refused_fs_scope() {
    let case = Case::new();
    let inside = case.state.join("inside");
    marked(&inside);
    assert_eq!(
        scope(&case.home, &case.state, &case.state),
        Err("fs_scope".to_owned()),
        "the state root itself"
    );
    assert_eq!(
        scope(&case.home, &inside, &case.state),
        Err("fs_scope".to_owned()),
        "a folder inside the state root"
    );
    assert!(kept(&[&case.home, &case.next, &case.state, &inside]));
}

#[test]
fn a_new_home_inside_the_old_home_is_refused_fs_scope() {
    let case = Case::new();
    let inside = case.home.join("inside");
    marked(&inside);
    assert_eq!(
        scope(&case.home, &inside, &case.state),
        Err("fs_scope".to_owned())
    );
    assert!(kept(&[&case.home, &case.next, &case.state, &inside]));
}

#[test]
fn an_old_home_inside_the_new_home_is_refused_fs_scope() {
    let case = Case::new();
    let old = case.next.join("old");
    marked(&old);
    assert_eq!(
        scope(&old, &case.next, &case.state),
        Err("fs_scope".to_owned())
    );
    assert!(kept(&[&case.home, &case.next, &case.state, &old]));
}

#[test]
fn the_old_home_as_the_new_home_is_refused_fs_scope() {
    let case = Case::new();
    assert_eq!(
        scope(&case.home, &case.home, &case.state),
        Err("fs_scope".to_owned())
    );
    assert!(kept(&[&case.home, &case.next, &case.state]));
}

#[test]
fn a_sibling_new_home_outside_the_state_root_passes_the_scope_check() {
    let case = Case::new();
    assert_eq!(scope(&case.home, &case.next, &case.state), Ok(()));
    assert!(kept(&[&case.home, &case.next, &case.state]));
}

#[test]
fn a_held_folder_replaced_at_its_path_is_no_longer_in_place() {
    let case = Case::new();
    let held = hold(&case.next).unwrap();
    assert!(held.in_place(), "a folder just held is in place");
    let aside = case.root.join("aside");
    std::fs::rename(&case.next, &aside).unwrap();
    marked(&case.next);
    assert!(
        !held.in_place(),
        "a new folder at the held path is not the held folder"
    );
    assert_eq!(
        std::fs::read_to_string(aside.join("marker")).unwrap(),
        "next"
    );
    assert!(kept(&[&case.home, &case.next, &case.state]));
}

#[cfg(unix)]
#[test]
fn a_new_home_moved_into_the_old_home_after_it_was_held_is_refused_fs_scope() {
    let case = Case::new();
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    let moved = case.home.join("next");
    std::fs::rename(&case.next, &moved).unwrap();
    assert_eq!(
        check_scope(&from, &to, &case.state).map_err(|error| error.0),
        Err("fs_scope".to_owned()),
        "the check reads the held handles, not the paths"
    );
    assert!(kept(&[&case.home, &moved, &case.state]));
}

#[cfg(windows)]
#[test]
fn a_junction_where_the_new_home_should_be_is_refused_when_it_is_held() {
    let case = Case::new();
    let linked = case.root.join("linked");
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&linked)
        .arg(&case.next)
        .status()
        .unwrap();
    assert!(made.success());
    assert_eq!(hold(&linked).unwrap_err().0, "fs_link");
    assert!(kept(&[&case.home, &case.next, &case.state]));
}

/// Gives a case's new home to another account by its SID through `icacls`, which needs the
/// restore privilege, so only a hosted farm runner, an administrator, runs the rows that call
/// it. Inputs: the case and the SID. Output: the hold's result, or its refusal code.
#[cfg(windows)]
fn held_once_owned_by(case: &Case, sid: &str) -> Result<(), String> {
    assert_eq!(
        std::env::var("RUNNER_ENVIRONMENT").as_deref(),
        Ok("github-hosted"),
        "this row gives a folder to another account, so it runs only on a hosted farm runner"
    );
    assert!(case.next.starts_with(&case.root) && case.next != case.root);
    let set = std::process::Command::new("icacls")
        .arg(&case.next)
        .args(["/setowner", sid])
        .status()
        .unwrap();
    assert!(set.success());
    hold(&case.next).map(drop).map_err(|error| error.0)
}

#[cfg(windows)]
#[test]
#[ignore = "needs admin rights to give the folder to another account; hosted windows runs it"]
fn a_new_home_another_account_owns_is_refused_when_it_is_held() {
    let case = Case::new();
    let held = held_once_owned_by(&case, "*S-1-5-32-545");
    assert_eq!(held, Err("fs_owner".to_owned()));
    assert!(kept(&[&case.home, &case.next, &case.state]));
}

#[cfg(windows)]
#[test]
#[ignore = "needs admin rights to give the folder to another account; hosted windows runs it"]
fn a_new_home_the_administrators_own_is_held() {
    let case = Case::new();
    let held = held_once_owned_by(&case, "*S-1-5-32-544");
    assert_eq!(held, Ok(()));
    assert!(kept(&[&case.home, &case.next, &case.state]));
}

#[cfg(windows)]
#[test]
#[ignore = "needs the hosted runner's second drive; hosted windows runs it"]
fn a_new_home_on_another_drive_passes_the_scope_check() {
    assert_eq!(
        std::env::var("RUNNER_ENVIRONMENT").as_deref(),
        Ok("github-hosted"),
        "this row needs the hosted runner's second drive"
    );
    let runner_temp =
        std::env::var_os("RUNNER_TEMP").expect("RUNNER_TEMP is set on a hosted runner");
    let far = tempfile::tempdir_in(runner_temp).unwrap();
    let near = tempfile::tempdir().unwrap();
    let far_root = std::fs::canonicalize(far.path()).unwrap();
    let near_root = std::fs::canonicalize(near.path()).unwrap();
    assert_ne!(
        far_root.components().next(),
        near_root.components().next(),
        "the two temp folders sit on different drives"
    );
    let home = far_root.join("home");
    let next = near_root.join("next");
    let state = near_root.join("state");
    for folder in [&home, &next, &state] {
        marked(folder);
    }
    assert_eq!(
        scope(&home, &next, &state),
        Ok(()),
        "a new home on another drive passes the scope check"
    );
    assert!(kept(&[&home, &next, &state]));
}

#[cfg(unix)]
#[test]
fn a_new_home_moved_into_the_old_home_between_the_scope_walks_is_refused_fs_scope() {
    let case = Case::new();
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    let moved = case.home.join("inner");
    let (next, inside) = (case.next.clone(), moved.clone());
    BETWEEN_SCOPE_CHAINS.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || std::fs::rename(&next, &inside).unwrap()));
    });
    assert_eq!(
        check_scope(&from, &to, &case.state).map_err(|error| error.0),
        Err("fs_scope".to_owned()),
        "a target moved between the scope walks is refused"
    );
    assert!(kept(&[&case.home, &case.state]));
    assert_eq!(
        std::fs::read_to_string(moved.join("marker")).unwrap(),
        "next",
        "the moved new home kept its marker"
    );
}

#[cfg(windows)]
#[test]
fn a_new_home_inside_the_state_root_given_by_another_case_is_refused_fs_scope() {
    let case = Case::new();
    let inner = case.state.join("inner");
    marked(&inner);
    let spelled = case.root.join("STATE").join("inner");
    assert_ne!(
        spelled, inner,
        "the spelling differs from the folder's own by case"
    );
    let from = hold(&case.home).unwrap();
    let to = hold(&spelled).unwrap();
    assert_eq!(
        check_scope(&from, &to, &case.state).map_err(|error| error.0),
        Err("fs_scope".to_owned()),
        "a new home inside the state root given by another case is refused"
    );
    assert!(kept(&[&case.home, &inner, &case.state]));
}
