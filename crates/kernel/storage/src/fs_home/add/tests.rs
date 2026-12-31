use super::{check, copy_in, drop_place, keep, place, places};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

struct Case {
    _dir: tempfile::TempDir,
    base: PathBuf,
    home: PathBuf,
    data: PathBuf,
}

/// A new folder outside the user's own, whose hidden and application folders are refused; on
/// Windows the usual one for passing files is in there.
fn outside_the_users() -> tempfile::TempDir {
    if cfg!(windows) {
        tempfile::tempdir_in(std::env::var_os("PUBLIC").unwrap()).unwrap()
    } else {
        tempfile::tempdir().unwrap()
    }
}

fn case() -> Case {
    let dir = outside_the_users();
    let base = fs::canonicalize(dir.path()).unwrap();
    let (home, data) = (base.join("Projects"), base.join("data"));
    fs::create_dir(&home).unwrap();
    fs::create_dir(&data).unwrap();
    Case {
        _dir: dir,
        base,
        home,
        data,
    }
}

impl Case {
    fn folder(&self, name: &str) -> PathBuf {
        let folder = self.base.join(name);
        fs::create_dir_all(folder.join("src")).unwrap();
        fs::write(folder.join("src/main.rs"), "fn main() {}\n").unwrap();
        folder
    }

    fn refused(&self, picked: &Path) -> String {
        check(&self.home, &self.data, picked.to_str().unwrap())
            .expect_err("refused")
            .0
    }

    fn staging_left(&self) -> usize {
        fs::read_dir(&self.home)
            .unwrap()
            .filter(|entry| {
                let name = entry.as_ref().unwrap().file_name();
                name.to_string_lossy().starts_with(".crazyagent-adding-")
            })
            .count()
    }
}

/// Every entry below a folder with its bytes and change time.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    let mut held = BTreeMap::new();
    let mut left = vec![root.to_path_buf()];
    while let Some(folder) = left.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            let found = fs::symlink_metadata(&path).unwrap();
            let bytes = if found.is_dir() {
                left.push(path.clone());
                Vec::new()
            } else {
                fs::read(&path).unwrap_or_default()
            };
            held.insert(path, (bytes, found.modified().unwrap()));
        }
    }
    held
}

#[test]
fn a_copy_lands_under_its_name_and_leaves_the_original_as_it_was() {
    let case = case();
    let source = case.folder("elsewhere/Ledger");
    let before = snapshot(&source);
    let checked = check(&case.home, &case.data, source.to_str().unwrap()).unwrap();
    assert_eq!(checked.name, "Ledger");
    copy_in(&case.home, &checked).unwrap();
    assert_eq!(
        fs::read(case.home.join("Ledger/src/main.rs")).unwrap(),
        b"fn main() {}\n"
    );
    assert_eq!(snapshot(&source), before);
    assert_eq!(case.staging_left(), 0);
    assert_eq!(case.refused(&source), "home_destination_exists");
}

#[test]
fn a_folder_that_may_not_be_added_is_refused() {
    let case = case();
    let plain = case.folder("elsewhere/App");
    fs::write(case.base.join("file"), "x").unwrap();
    for (picked, code) in [
        (PathBuf::from("relative"), "home_source_invalid"),
        (case.base.join("gone"), "home_source_missing"),
        (case.base.join("file"), "home_source_not_folder"),
        (case.home.clone(), "home_source_in_home"),
        (case.base.clone(), "home_source_unsafe"),
        (case.data.clone(), "home_source_unsafe"),
        (case.folder(".secret"), "home_source_hidden"),
    ] {
        assert_eq!(case.refused(&picked), code, "{}", picked.display());
    }
    let owner = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap();
    assert_eq!(case.refused(Path::new(&owner)), "home_source_unsafe");
    #[cfg(unix)]
    {
        assert_eq!(case.refused(Path::new("/")), "home_source_unsafe");
        assert_eq!(case.refused(Path::new("/usr/bin")), "home_source_unsafe");
        std::os::unix::fs::symlink(&plain, case.base.join("link")).unwrap();
        assert_eq!(
            case.refused(&case.base.join("link")),
            "home_source_not_folder"
        );
    }
    assert!(plain.exists());
}

#[cfg(unix)]
#[test]
fn another_users_folder_is_refused() {
    if rustix::process::geteuid().is_root() {
        return;
    }
    let case = case();
    let theirs = if cfg!(target_os = "macos") {
        "/private/tmp"
    } else {
        "/var/tmp"
    };
    assert_eq!(case.refused(Path::new(theirs)), "home_source_owner");
}

#[test]
fn a_linked_checkout_is_not_copied() {
    let case = case();
    let source = case.folder("elsewhere/Tree");
    fs::write(source.join(".git"), "gitdir: /somewhere\n").unwrap();
    let checked = check(&case.home, &case.data, source.to_str().unwrap()).unwrap();
    let refusal = copy_in(&case.home, &checked).unwrap_err();
    assert_eq!(refusal.0, "home_copy_linked_checkout");
    assert!(!case.home.join("Tree").exists());
}

#[cfg(unix)]
#[test]
fn a_checkout_whose_git_entry_is_a_link_is_not_copied() {
    let case = case();
    let outside = case.base.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::create_dir(outside.join("folder")).unwrap();
    fs::write(outside.join("file"), "gitdir: /somewhere\n").unwrap();
    for to in ["file", "folder", "gone"] {
        let source = case.folder(&format!("elsewhere/{to}"));
        std::os::unix::fs::symlink(outside.join(to), source.join(".git")).unwrap();
        let checked = check(&case.home, &case.data, source.to_str().unwrap()).unwrap();
        let refused = copy_in(&case.home, &checked).map_err(|refusal| refusal.0);
        assert_eq!(refused, Err("home_copy_linked_checkout".into()), "{to}");
        assert!(!case.home.join(to).exists(), "{to}");
    }
}

#[test]
fn a_folder_kept_where_it_is_stands_only_while_it_is_that_folder() {
    let case = case();
    let db = rusqlite::Connection::open_in_memory().unwrap();
    crate::fs_home::home::initialize(&db).unwrap();
    let source = case.folder("elsewhere/Ledger");
    let checked = check(&case.home, &case.data, source.to_str().unwrap()).unwrap();
    keep(&db, &checked).unwrap();
    assert_eq!(place(&db, "Ledger").unwrap(), Some(source.clone()));
    assert_eq!(place(&db, "ledger").unwrap(), None);
    assert_eq!(places(&db).unwrap(), ["Ledger"]);
    assert_eq!(
        keep(&db, &checked).unwrap_err().0,
        "home_destination_exists"
    );
    let inner = check(&case.home, &case.data, source.join("src").to_str().unwrap()).unwrap();
    assert_eq!(keep(&db, &inner).unwrap_err().0, "home_source_added");
    let moved = case.base.join("elsewhere/Moved");
    fs::rename(&source, &moved).unwrap();
    assert_eq!(place(&db, "Ledger").unwrap_err().0, "home_source_missing");
    assert!(places(&db).unwrap().is_empty());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&moved, &source).unwrap();
        assert_eq!(
            place(&db, "Ledger").unwrap_err().0,
            "home_source_not_folder"
        );
    }
}

#[test]
fn a_dropped_place_is_no_longer_kept_and_the_folder_stays() {
    let case = case();
    let db = rusqlite::Connection::open_in_memory().unwrap();
    crate::fs_home::home::initialize(&db).unwrap();
    let source = case.folder("elsewhere/Ledger");
    let checked = check(&case.home, &case.data, source.to_str().unwrap()).unwrap();
    keep(&db, &checked).unwrap();
    drop_place(&db, &source).unwrap();
    drop_place(&db, &source).unwrap();
    assert!(places(&db).unwrap().is_empty());
    assert!(source.is_dir());
}

#[cfg(unix)]
#[test]
fn a_moves_copy_names_its_folder_before_that_takes_the_name() {
    use super::{FolderMark, copy_for_move, refused};
    let case = case();
    let source = case.folder("elsewhere/Ledger");
    let checked = check(&case.home, &case.data, source.to_str().unwrap()).unwrap();
    let target = case.home.join("Ledger");
    let refusal = copy_for_move(&case.home, &checked, 7, &|_| Err(refused("told"))).unwrap_err();
    assert_eq!(refusal.0, "told");
    assert!(!target.exists() && case.staging_left() == 0);

    let told = std::cell::RefCell::new(Vec::new());
    copy_for_move(&case.home, &checked, 7, &|mark| {
        assert!(!target.exists());
        let hidden = fs::read_dir(&case.home).unwrap().next().unwrap().unwrap();
        let empty = fs::read_dir(hidden.path()).unwrap().next().is_none();
        told.borrow_mut().push((mark, empty));
        Ok(())
    })
    .unwrap();
    let told = told.into_inner();
    assert!(told[0].1, "on record before anything is in it");
    let (mark, empty) = told.last().unwrap();
    assert!(!empty);
    assert!(mark.same(&FolderMark::of(&target).unwrap()));
    assert!(!mark.same(&FolderMark::of(&source).unwrap()));
}

#[cfg(unix)]
#[test]
fn only_the_staging_of_the_named_move_is_removed() {
    let case = case();
    let mine = ".crazyagent-adding-p0000000000000007-0123456789abcdef";
    let kept = [
        ".crazyagent-adding-0123456789abcdef",
        ".crazyagent-adding-p0000000000000008-0123456789abcdef",
        ".crazyagent-adding-p0000000000000007-notes",
        ".crazyagent-adding-h0000000000000007-0123456789abcdef",
        "project",
    ];
    for name in kept.iter().chain([&mine]) {
        fs::create_dir(case.home.join(name)).unwrap();
        fs::write(case.home.join(name).join("file"), "x").unwrap();
    }
    let mark = |name| super::FolderMark::of(&case.home.join(name)).unwrap();
    let other = mark("project");
    assert_eq!(super::sweep_move(&case.home, 7, &other), 0);
    assert!(case.home.join(mine).join("file").is_file());
    assert_eq!(super::sweep_move(&case.home, 7, &mark(mine)), 1);
    assert!(!case.home.join(mine).exists());
    for name in kept {
        assert!(case.home.join(name).join("file").is_file(), "{name}");
    }
}

#[test]
fn a_found_project_passes_under_its_own_name_or_outside_the_projects_folder() {
    let case = case();
    let db = rusqlite::Connection::open_in_memory().unwrap();
    super::super::home::initialize(&db).unwrap();
    let outside = case.folder("restored");
    let own = case.home.join("project");
    let other = case.home.join("other");
    for folder in [&own, &other] {
        fs::create_dir_all(folder).unwrap();
    }
    let at = |home: &Path, picked: &Path| {
        super::check_found(&db, (home, &case.data), picked.to_str().unwrap(), "project")
            .map_err(|refusal| refusal.0)
    };
    assert_eq!(at(&case.home, &outside), Ok(outside.clone()));
    assert_eq!(at(&case.home, &own), Ok(own.clone()));
    assert_eq!(
        at(&case.home, &other),
        Err("projects_folder_renamed".into())
    );
    let away = case.base.join("away");
    assert_eq!(at(&away, &outside), Ok(outside.clone()), "its disk is gone");
    assert_eq!(at(&case.home, &case.data), Err("home_source_unsafe".into()));
}

#[test]
fn a_projects_place_is_replaced_or_dropped_by_name() {
    let case = case();
    let mut db = rusqlite::Connection::open_in_memory().unwrap();
    super::super::home::initialize(&db).unwrap();
    let (first, second) = (case.folder("first"), case.folder("second"));
    for (path, kept) in [
        (Some(&first), Some(&first)),
        (Some(&second), Some(&second)),
        (None, None),
    ] {
        let tx = db.transaction().unwrap();
        super::set_place(&tx, "project", path.map(PathBuf::as_path)).unwrap();
        tx.commit().unwrap();
        assert_eq!(place(&db, "project").unwrap().as_ref(), kept);
    }
}
