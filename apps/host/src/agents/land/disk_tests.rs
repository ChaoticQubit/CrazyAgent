use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use sdk::generated::agents::{Agent, Provide};

use super::moved_tests::stopped;
use super::putback_tests::{accept, code, finished, on_disk, put, undo};
use super::settle_tests::{head, leftovers};
use crate::agents::tests::{Case, PLUGIN, git};
use crate::own_lock::disk::plain;

const REFUSED: &str = "agents_disk_cannot_lock";

/// What takes the lock on a project's index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Accept,
    Undo,
    Commit,
}

const WAYS: [Way; 3] = [Way::Accept, Way::Undo, Way::Commit];

/// A project with a finished agent's work, accepted already where it is to be undone, and a file
/// of the owner's that is not committed.
fn ready(case: &Case, way: Way) -> Agent {
    let (agent, copy) = finished(case);
    put(&copy, "kept.txt", "the agent's\n");
    if way == Way::Undo {
        accept(case, &agent).expect("accepted");
    }
    put(&case.project, "mine.txt", "mine\n");
    agent
}

fn run(case: &Case, agent: &Agent, way: Way) -> Result<(), String> {
    let commit = || {
        let caps = &case.caps;
        caps.commit_owner_files(PLUGIN, "p1".into(), "mine".into())
    };
    match way {
        Way::Accept => accept(case, agent).map(drop),
        Way::Undo => undo(case, agent),
        Way::Commit => commit().map(drop).map_err(code),
    }
}

/// Checks that a change is refused for its disk with everything as it was, and that the owner's
/// own git commits right after.
fn refused_untouched(case: &Case, agent: &Agent, way: Way, told: &str) {
    let index = || fs::read(case.project.join(".git/index")).expect("the index");
    let before = (on_disk(&case.project), index(), head(case));
    let refused = run(case, agent, way);
    assert_eq!(leftovers(case), Vec::<PathBuf>::new(), "{told}");
    assert_eq!(refused, Err(REFUSED.into()), "{told}");
    let after = (on_disk(&case.project), index(), head(case));
    assert!(after == before, "{told}");
    git(&case.project, &["add", "-A"]);
    git(&case.project, &["commit", "-qm", "by hand"]);
}

/// Checks that the empty lock of another git stays, whatever a change says of it. What macOS
/// puts beside it on a disk that keeps no attributes is not looked at.
fn another_gits_lock_stays(case: &Case, agent: &Agent, way: Way, told: &str) {
    let lock = case.project.join(".git/index.lock");
    fs::write(&lock, "").expect("another git's lock");
    let refused = run(case, agent, way);
    assert!(refused.is_err(), "{told}");
    let mut left = leftovers(case);
    left.retain(|path| path.file_name() != Some("._index.lock".as_ref()));
    assert_eq!(left, std::slice::from_ref(&lock), "{told}");
    fs::remove_file(lock).expect("the other git is done");
}

#[test]
fn a_disk_a_lock_cannot_be_known_again_on_is_refused_before_anything_moves() {
    for way in WAYS {
        let case = Case::new();
        let agent = ready(&case, way);
        plain(|| refused_untouched(&case, &agent, way, &format!("{way:?}")));
    }
}

#[test]
fn a_change_leaves_another_gits_lock_on_a_disk_that_keeps_no_modes() {
    for way in WAYS {
        let case = Case::new();
        let agent = ready(&case, way);
        plain(|| another_gits_lock_stays(&case, &agent, way, &format!("{way:?}")));
    }
}

#[test]
fn a_stopped_change_leaves_another_gits_lock_on_a_disk_that_keeps_no_modes() {
    for undoing in [false, true] {
        let stopped = stopped(undoing, "noted");
        let lock = stopped.case.project.join(".git/index.lock");
        fs::write(&lock, "").expect("another git's lock");
        plain(|| drop(stopped.case.restarted()));
        assert_eq!(leftovers(&stopped.case), [lock], "undoing {undoing}");
    }
}

#[test]
fn a_refused_change_leaves_a_lock_that_looks_like_its_own() {
    for way in WAYS {
        let case = Case::new();
        let agent = ready(&case, way);
        let lock = case.project.join(".git/index.lock");
        fs::write(&lock, "").expect("another program's lock");
        fs::set_permissions(&lock, fs::Permissions::from_mode(0o700)).expect("its mode");
        let refused = run(&case, &agent, way);
        assert_eq!(refused, Err("agents_index_locked".into()), "{way:?}");
        assert_eq!(leftovers(&case), [lock], "{way:?}");
    }
}

/// Changes on disk images of the file systems themselves.
#[cfg(target_os = "macos")]
mod images {
    use std::ffi::OsStr;
    use std::process::{Command, Output};

    use super::*;

    fn hdiutil(args: &[&OsStr]) -> Output {
        let ran = Command::new("/usr/bin/hdiutil").args(args).output();
        ran.expect("hdiutil runs")
    }

    fn done(ran: &Output) {
        let said = String::from_utf8_lossy(&ran.stderr);
        assert!(ran.status.success(), "{said}");
    }

    /// A disk image in a folder of its own, attached below it and detached when dropped.
    struct Disk {
        folder: PathBuf,
        _held: tempfile::TempDir,
    }

    impl Disk {
        fn new(kind: &str) -> Self {
            let held = tempfile::tempdir().expect("a folder");
            let folder = kernel_sandbox::paths::canonical(held.path()).expect("resolves");
            let disk = Self {
                folder,
                _held: held,
            };
            let made = ["create", "-size", "200m", "-volname", "CADISK", "-fs", kind];
            let image = disk.image();
            let made = made.iter().map(OsStr::new).chain([image.as_os_str()]);
            done(&hdiutil(&made.collect::<Vec<_>>()));
            disk.attach();
            disk
        }

        fn image(&self) -> PathBuf {
            self.folder.join("disk.dmg")
        }

        fn top(&self) -> PathBuf {
            self.folder.join("disk")
        }

        fn attach(&self) {
            fs::create_dir(self.top()).expect("its place");
            let (top, image) = (self.top(), self.image());
            let args = ["attach", "-nobrowse", "-mountpoint"].map(OsStr::new);
            done(&hdiutil(
                &[&args[..], &[top.as_os_str(), image.as_os_str()]].concat(),
            ));
        }

        fn detach(&self) -> Output {
            let top = self.top();
            let ran = hdiutil(&["detach".as_ref(), "-force".as_ref(), top.as_os_str()]);
            let _ = fs::remove_dir(top);
            ran
        }
    }

    impl Drop for Disk {
        fn drop(&mut self) {
            self.detach();
        }
    }

    /// Checks an accept and the owner's commit on each file system that keeps no modes and gives
    /// an empty file another number at each look.
    fn on_each(check: fn(&Case, &Agent, Way, &str)) {
        for kind in ["ExFAT", "MS-DOS FAT32"] {
            for way in [Way::Accept, Way::Commit] {
                let disk = Disk::new(kind);
                let case = Case::within(Some(&disk.top()));
                let agent = ready(&case, way);
                check(&case, &agent, way, &format!("{kind} {way:?}"));
            }
        }
    }

    /// Ignored since it makes and attaches disk images, which takes seconds and which a hosted
    /// computer may refuse. The rows above hold the same on a disk that is made to look so.
    #[test]
    #[ignore = "attaches disk images"]
    fn exfat_and_fat32_are_refused_before_anything_moves() {
        on_each(refused_untouched);
    }

    /// Ignored as the row above is.
    #[test]
    #[ignore = "attaches disk images"]
    fn a_change_leaves_another_gits_lock_on_exfat_and_fat32() {
        on_each(another_gits_lock_stays);
    }
}
