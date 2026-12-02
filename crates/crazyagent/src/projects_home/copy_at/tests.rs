#[cfg(unix)]
use super::{SEAM, Seam, hold, move_folders, sweep_target};
use crate::engine::owner::OwnerMutation;
#[cfg(unix)]
use crate::projects_home::Tally;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

#[cfg(unix)]
const FOLDERS: [&str; 2] = ["alpha", "beta"];

/// An old home holding two project folders with one marker file each and an empty new
/// home beside it, in a fresh canonical temp folder.
#[cfg(unix)]
struct Case {
    _temp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    next: PathBuf,
}

#[cfg(unix)]
impl Case {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let home = root.join("home");
        let next = root.join("next");
        for name in FOLDERS {
            std::fs::create_dir_all(home.join(name)).unwrap();
            std::fs::write(home.join(name).join("marker"), name).unwrap();
        }
        std::fs::create_dir(&next).unwrap();
        Self {
            _temp: temp,
            root,
            home,
            next,
        }
    }

    fn folders() -> Vec<String> {
        FOLDERS.iter().map(|name| (*name).to_owned()).collect()
    }

    /// Whether every project folder is still whole in the old home. Output: the answer.
    fn untouched(&self) -> bool {
        FOLDERS.iter().all(|name| {
            std::fs::read_to_string(self.home.join(name).join("marker"))
                .is_ok_and(|text| text == *name)
        })
    }
}

/// The names in a folder, sorted. Input: the folder. Output: the names.
#[cfg(unix)]
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Runs `body` with the seam set on this thread, clearing it after, also on a panic.
/// Inputs: the seam and the body. Output: the body's result.
#[cfg(unix)]
fn with_seam<T>(seam: Seam, body: impl FnOnce() -> T) -> T {
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            SEAM.with(|cell| cell.set(None));
        }
    }
    SEAM.with(|cell| cell.set(Some(seam)));
    let _clear = Clear;
    body()
}

#[cfg(unix)]
#[test]
fn a_new_home_swapped_after_it_was_held_gets_nothing_and_the_held_folder_gets_every_folder() {
    let case = Case::new();
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    let held = case.root.join("held");
    std::fs::rename(&case.next, &held).unwrap();
    std::fs::create_dir(&case.next).unwrap();
    move_folders(&from, &to, &Case::folders(), &Tally::default()).unwrap();
    assert!(
        names(&case.next).is_empty(),
        "the swapped-in folder got nothing"
    );
    assert_eq!(
        names(&held),
        FOLDERS.to_vec(),
        "the held folder got every folder"
    );
}

#[cfg(unix)]
#[test]
fn a_new_home_swapped_after_it_was_held_gets_nothing_from_a_copy_either() {
    let case = Case::new();
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    let held = case.root.join("held");
    std::fs::rename(&case.next, &held).unwrap();
    std::fs::create_dir(&case.next).unwrap();
    with_seam(Seam::Copy, || {
        move_folders(&from, &to, &Case::folders(), &Tally::default())
    })
    .unwrap();
    assert!(
        names(&case.next).is_empty(),
        "the swapped-in folder got nothing"
    );
    assert_eq!(
        names(&held),
        FOLDERS.to_vec(),
        "the held folder got every copied folder"
    );
}

/// Moves the case's folders into its new home after that home was renamed away and an
/// empty folder put at its path, with the seam set when one is given. Input: the case and
/// the seam. Output: the move's code.
#[cfg(unix)]
fn move_after_rename(case: &Case, seam: Option<Seam>) -> Result<(), String> {
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    std::fs::rename(&case.next, case.root.join("held")).unwrap();
    std::fs::create_dir(&case.next).unwrap();
    let run = || move_folders(&from, &to, &Case::folders(), &Tally::default());
    match seam {
        Some(seam) => with_seam(seam, run),
        None => run(),
    }
    .map_err(|error| error.0)
}

#[cfg(unix)]
#[test]
fn a_new_home_renamed_after_it_was_held_is_refused_and_every_folder_returns() {
    let case = Case::new();
    assert_eq!(move_after_rename(&case, None), Err("fs_scope".to_owned()));
    assert!(case.untouched(), "every folder is back in the old home");
    assert!(names(&case.root.join("held")).is_empty());
    assert!(names(&case.next).is_empty());
}

#[cfg(unix)]
#[test]
fn a_new_home_renamed_after_it_was_held_is_refused_and_every_copied_folder_returns() {
    let case = Case::new();
    assert_eq!(
        move_after_rename(&case, Some(Seam::Copy)),
        Err("fs_scope".to_owned())
    );
    assert!(case.untouched(), "every folder is back in the old home");
    assert!(names(&case.root.join("held")).is_empty());
    assert!(names(&case.next).is_empty());
}

/// Holds both homes, swaps the new home for a fresh folder holding `sentinel/keep`, puts a
/// `beta` in the held folder and runs the copy. Inputs: the case and the sentinel's name.
/// Output: the held folder's path and the move's result.
#[cfg(unix)]
fn copy_into_swapped(case: &Case, sentinel: &str) -> (PathBuf, Result<(), String>) {
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    let held = case.root.join("held");
    std::fs::rename(&case.next, &held).unwrap();
    std::fs::create_dir_all(case.next.join(sentinel)).unwrap();
    std::fs::write(case.next.join(sentinel).join("keep"), "keep").unwrap();
    std::fs::create_dir(held.join("beta")).unwrap();
    let moved = with_seam(Seam::Copy, || {
        move_folders(&from, &to, &Case::folders(), &Tally::default())
    });
    (held, moved.map_err(|failure| failure.0.to_owned()))
}

#[cfg(unix)]
#[test]
fn a_copy_refused_in_the_held_new_home_rolls_back_without_touching_the_swapped_in_folder() {
    let case = Case::new();
    let (held, moved) = copy_into_swapped(&case, "gamma");
    assert_eq!(moved.unwrap_err(), "home_destination_exists");
    assert!(case.untouched(), "the old home is whole again");
    assert_eq!(names(&held), vec!["beta".to_owned()]);
    assert_eq!(names(&case.next), vec!["gamma".to_owned()]);
    assert_eq!(
        std::fs::read_to_string(case.next.join("gamma").join("keep")).unwrap(),
        "keep"
    );
}

#[cfg(unix)]
#[test]
fn a_rollback_never_removes_a_folder_of_the_same_name_in_the_swapped_in_folder() {
    let case = Case::new();
    let (held, moved) = copy_into_swapped(&case, "beta");
    assert_eq!(moved.unwrap_err(), "home_destination_exists");
    assert!(case.untouched(), "the old home is whole again");
    assert_eq!(names(&held), vec!["beta".to_owned()]);
    assert_eq!(names(&case.next), vec!["beta".to_owned()]);
    assert_eq!(
        std::fs::read_to_string(case.next.join("beta").join("keep")).unwrap(),
        "keep"
    );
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
    let set = kernel_processes::spawn_gate::status(
        std::process::Command::new("sudo")
            .args(["-n", "chown", "65534"])
            .arg(&case.next),
    )
    .unwrap();
    assert!(set.success());
    assert_eq!(hold(&case.next).unwrap_err().0, "fs_owner");
    assert!(names(&case.next).is_empty());
    assert!(case.untouched());
}

#[cfg(unix)]
#[test]
fn a_link_where_the_new_home_should_be_is_refused_when_it_is_held() {
    let case = Case::new();
    let elsewhere = case.root.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::remove_dir(&case.next).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &case.next).unwrap();
    assert_eq!(hold(&case.next).unwrap_err().0, "fs_link");
    let below = case.root.join("through").join("next");
    std::os::unix::fs::symlink(&case.root, case.root.join("through")).unwrap();
    assert_eq!(
        hold(&below).unwrap_err().0,
        "fs_link",
        "a link at a part above the folder is refused too"
    );
}

#[cfg(unix)]
#[test]
fn a_copy_whose_check_fails_leaves_the_old_home_whole_and_no_staging() {
    let case = Case::new();
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    let moved = with_seam(Seam::FailCheck, || {
        move_folders(&from, &to, &Case::folders(), &Tally::default())
    });
    assert_eq!(moved.unwrap_err().0, "home_copy_unverified");
    assert!(case.untouched());
    assert!(
        names(&case.next).is_empty(),
        "no folder and no staging shows"
    );
}

#[cfg(unix)]
#[test]
fn a_copy_lands_every_folder_and_clears_the_old_home_only_after_its_check() {
    let case = Case::new();
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    with_seam(Seam::Copy, || {
        move_folders(&from, &to, &Case::folders(), &Tally::default())
    })
    .unwrap();
    assert_eq!(names(&case.next), FOLDERS.to_vec());
    for name in FOLDERS {
        assert_eq!(
            std::fs::read_to_string(case.next.join(name).join("marker")).unwrap(),
            name
        );
    }
    assert!(names(&case.home).is_empty());
}

#[cfg(unix)]
#[test]
fn a_copy_stopped_before_its_place_leaves_the_old_home_whole_and_the_sweep_takes_only_staging() {
    let case = Case::new();
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    let stopped = with_seam(Seam::StopBeforePlace, || {
        move_folders(&from, &to, &Case::folders(), &Tally::default())
    });
    assert!(stopped.is_err());
    assert!(case.untouched(), "nothing was taken from the old home");
    let staging: Vec<String> = names(&case.next)
        .into_iter()
        .filter(|name| name.starts_with(".crazyagent-adding-"))
        .collect();
    assert_eq!(staging.len(), 1, "the stop left its staging folder");
    let elsewhere = case.root.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("kept"), "kept").unwrap();
    std::os::unix::fs::symlink(&elsewhere, case.next.join(".crazyagent-adding-link")).unwrap();
    std::fs::create_dir(case.next.join("owner-folder")).unwrap();
    assert_eq!(sweep_target(&to), 1);
    assert_eq!(
        names(&case.next),
        vec![
            ".crazyagent-adding-link".to_owned(),
            "owner-folder".to_owned()
        ],
        "only the staging folder went; the link and the owner's folder stay"
    );
    assert_eq!(
        std::fs::read_to_string(elsewhere.join("kept")).unwrap(),
        "kept",
        "nothing was removed through the link"
    );
}

#[test]
fn the_windows_refusal_of_another_drive_reads_the_owner_line() {
    assert_eq!(
        crate::projects_home::plain_problem("home_move_other_drive"),
        Some("Moving the projects home to another drive is not available on Windows yet.")
    );
}

#[test]
fn each_refusal_of_a_picked_folder_reads_its_owner_line() {
    for (code, line) in [
        (
            "fs_link",
            "The folder you picked is a link to another place, so nothing was moved. Pick the real folder instead.",
        ),
        (
            "fs_owner",
            "The folder you picked belongs to another user on this computer, so nothing was moved. Pick a folder you own.",
        ),
        (
            "fs_scope",
            "The folder you picked is inside your projects folder or CrazyAgent's own data, or holds your projects folder, so nothing was moved. Pick a folder outside them.",
        ),
        (
            "fs_pick_refused",
            "That folder choice has expired, so nothing was moved. Pick the folder again.",
        ),
        (
            "fs_picks_full",
            "CrazyAgent is handling too many folder choices right now, so nothing was moved. Wait a moment, then try again.",
        ),
    ] {
        assert_eq!(
            crate::projects_home::plain_problem(code),
            Some(line),
            "{code}"
        );
    }
}

#[test]
fn only_the_owner_transport_mints_a_pick() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut pending = vec![root.clone()];
    let mut minting = Vec::new();
    while let Some(folder) = pending.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            let relative = path
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let test = name == "tests.rs"
                || name.ends_with("_tests.rs")
                || relative.split(['/', '\\']).any(|part| part == "tests");
            if test || path.extension().is_none_or(|ext| ext != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for _ in 0..text.matches(".mint(").count() {
                minting.push(relative.replace('\\', "/"));
            }
        }
    }
    assert_eq!(
        minting,
        vec!["engine/owner/transport/projects_home.rs".to_owned()],
        "one mint, in the owner transport"
    );
}

#[test]
fn a_home_move_request_carries_no_field_that_could_set_a_pick_kind() {
    let sent = OwnerMutation::MoveProjectsHome {
        path: "/picked/home".to_owned(),
        move_projects: true,
    };
    let mut value = serde_json::to_value(&sent).unwrap();
    assert_eq!(
        serde_json::from_value::<OwnerMutation>(value.clone()).unwrap(),
        sent
    );
    for field in ["pick_kind", "purpose"] {
        let mut extra = value.clone();
        extra
            .as_object_mut()
            .unwrap()
            .insert(field.to_owned(), serde_json::json!("home_target"));
        assert!(
            serde_json::from_value::<OwnerMutation>(extra).is_err(),
            "{field} is refused"
        );
    }
    value.as_object_mut().unwrap().remove("path");
    assert!(serde_json::from_value::<OwnerMutation>(value).is_err());
}
