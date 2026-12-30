use std::fs;
use std::os::fd::AsFd as _;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use kernel_processes::spawn_gate;
use rustix::fs::{Mode, fchmod};
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

use crate::layout::{HostLayout, LayoutScope, remove_cache_entry};

/// Set in the child that runs a row with few open files allowed.
const CHILD: &str = "CRAZYAGENT_REMOVAL_ROW";
const OPEN_FILES: u64 = 256;
/// The files the rest of the host holds at once while a tree is removed.
const HELD: usize = 200;

struct Caches {
    folder: PathBuf,
    open: fs::File,
    _scope: LayoutScope,
    _temp: tempfile::TempDir,
}

/// The tool cache folder of a host of its own.
fn caches() -> Caches {
    let temp = tempfile::tempdir().expect("a temp folder");
    let home = kernel_sandbox::paths::canonical(temp.path()).expect("the temp folder");
    let env = |name: &str| (name == "HOME").then(|| home.clone().into_os_string());
    let layout = HostLayout::from_env(env).expect("the layout");
    layout.prepare().expect("the host folders");
    let folder = kernel_sandbox::paths::canonical(layout.state_root())
        .expect("the state root")
        .join(kernel_sandbox::tool_cache::FOLDER);
    fs::create_dir_all(&folder).expect("the caches");
    Caches {
        open: fs::File::open(&folder).expect("the caches"),
        folder,
        _scope: LayoutScope::enter(&layout),
        _temp: temp,
    }
}

/// Makes a folder that holds `levels` folders one inside the other, a file in every tenth, and
/// shuts those at the places named against everyone. The innermost is made first and each is moved
/// into the next, since a folder made deep down takes longer the deeper it lies.
fn nested(top: &Path, levels: usize, shut: &[usize]) {
    let [inner, outer] = ["inner", "outer"].map(|name| top.with_file_name(name));
    let mut later = Vec::new();
    for level in (0..=levels).rev() {
        fs::create_dir(&outer).expect("a level");
        if level % 10 == 0 {
            fs::write(outer.join("file"), "").expect("a file");
        }
        if level < levels {
            fs::rename(&inner, outer.join("d")).expect("the levels below");
        }
        if shut.contains(&level) {
            later.push(fs::File::open(&outer).expect("a handle"));
        }
        fs::rename(&outer, &inner).expect("a level");
    }
    fs::rename(&inner, top).expect("the top");
    for folder in later {
        fchmod(&folder, Mode::empty()).expect("shut");
    }
}

/// Allows this process [`OPEN_FILES`] until dropped, and then enough to remove what a failed row
/// leaves.
struct Limited;

impl Limited {
    fn new() -> Self {
        Self::allow(OPEN_FILES);
        Self
    }

    fn allow(files: u64) {
        let limit = Rlimit {
            current: Some(files),
            ..getrlimit(Resource::Nofile)
        };
        setrlimit(Resource::Nofile, limit).expect("the limit");
    }
}

impl Drop for Limited {
    fn drop(&mut self) {
        Self::allow(4096);
    }
}

/// Runs a row in a process of its own, where few files may be open. Inputs: the row's name and
/// its body, given the tool caches.
fn with_few_open_files(row: &str, body: fn(&Caches)) {
    if std::env::var_os(CHILD).is_some() {
        let caches = caches();
        let _limited = Limited::new();
        return body(&caches);
    }
    let row = format!("layout::removal::tests::{row}");
    let mut child = Command::new(std::env::current_exe().expect("the test binary"));
    child
        .args([row.as_str(), "--exact", "--nocapture"])
        .env(CHILD, "1");
    let done = spawn_gate::collected(&mut child).expect("the child runs");
    let said = String::from_utf8_lossy(&done.stdout);
    let errors = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{said}{errors}");
    assert!(said.contains("1 passed"), "{said}");
}

/// A tree far deeper than the files the host may open, one with a shut folder deep in it, and
/// one that is both go, and nothing else in the host fails to open a file meanwhile.
#[test]
fn a_deep_or_shut_cache_goes_while_the_host_opens_files() {
    with_few_open_files(
        "a_deep_or_shut_cache_goes_while_the_host_opens_files",
        |caches| {
            let trees: [(usize, &[usize]); 3] = [(3000, &[]), (70, &[70]), (3000, &[70, 2999])];
            for (levels, shut) in trees {
                nested(&caches.folder.join("left"), levels, shut);
                let ended = AtomicBool::new(false);
                let (removed, refused) = std::thread::scope(|scope| {
                    let host = scope.spawn(|| {
                        let mut refused = 0;
                        while !ended.load(Ordering::Relaxed) {
                            let held: Vec<_> =
                                (0..HELD).map(|_| fs::File::open("/dev/null")).collect();
                            refused += held.iter().filter(|file| file.is_err()).count();
                        }
                        refused
                    });
                    let removed = remove_cache_entry(caches.open.as_fd(), "left", "no");
                    ended.store(true, Ordering::Relaxed);
                    (removed, host.join().expect("the host's files"))
                });
                assert_eq!((removed, refused), (Ok(()), 0), "{levels} {shut:?}");
                assert!(!caches.folder.join("left").exists(), "{levels} {shut:?}");
            }
        },
    );
}

/// A host with no file left to open does not make a cache one that cannot be removed.
#[test]
fn a_removal_waits_for_a_host_that_is_short_of_files() {
    with_few_open_files(
        "a_removal_waits_for_a_host_that_is_short_of_files",
        |caches| {
            fs::create_dir_all(caches.folder.join("left/inner")).expect("folders");
            let held: Vec<_> = std::iter::from_fn(|| fs::File::open("/dev/null").ok()).collect();
            assert!(held.len() > HELD);
            let (_open, closed) = std::sync::mpsc::channel::<()>();
            let host = std::thread::spawn(move || {
                let _ = closed.recv_timeout(super::PAUSE * 10);
                drop(held);
            });
            let removed = remove_cache_entry(caches.open.as_fd(), "left", "no");
            host.join().expect("the host's files");
            assert_eq!(removed, Ok(()));
        },
    );
}

/// More names than one slice holds all go, the files of a folder and its folders alike.
#[test]
fn a_cache_wider_than_a_slice_is_removed_whole() {
    let caches = caches();
    let wide = caches.folder.join("left/wide");
    fs::create_dir_all(&wide).expect("a folder");
    for count in 0..super::SLICE_NAMES / 2 + 10 {
        fs::write(wide.join(format!("file-{count}")), "").expect("a file");
        fs::create_dir(wide.join(format!("folder-{count}"))).expect("a folder");
    }
    let removed = remove_cache_entry(caches.open.as_fd(), "left", "no");
    assert_eq!(removed, Ok(()));
    assert_eq!(fs::read_dir(&caches.folder).expect("the caches").count(), 0);
}

/// A disk image mounted for one row, detached when dropped.
struct Mounted(PathBuf);

impl Drop for Mounted {
    fn drop(&mut self) {
        let done = hdiutil(&["detach", "-quiet", "-force"], &[&self.0]);
        assert!(done, "detach {:?}", self.0);
    }
}

fn hdiutil(words: &[&str], paths: &[&Path]) -> bool {
    let mut command = Command::new("/usr/bin/hdiutil");
    spawn_gate::status(command.args(words).args(paths)).is_ok_and(|status| status.success())
}

/// What a link names and what is mounted in a cache stay as they are, while the rest of the
/// cache goes. A runner that cannot mount an image says SKIP and checks the link only.
#[test]
fn what_a_link_or_a_mount_point_in_a_cache_holds_stays() {
    let caches = caches();
    let outside = caches.folder.with_file_name("outside");
    fs::create_dir(&outside).expect("a folder");
    fs::write(outside.join("kept"), "value").expect("a file");
    let [left, mount] = ["left", "left/mount"].map(|name| caches.folder.join(name));
    fs::create_dir_all(left.join("a/b")).expect("folders");
    symlink(&outside, left.join("a/b/away")).expect("a link");
    symlink(&outside, left.join("away")).expect("a link");
    fs::create_dir(&mount).expect("a folder");
    let image = outside.join("disk.dmg");
    let made = [
        "create", "-quiet", "-size", "8m", "-fs", "HFS+", "-volname", "CACHEROW", "-o",
    ];
    let attach = ["attach", "-quiet", "-nobrowse", "-noverify", "-mountpoint"];
    let mounted = (hdiutil(&made, &[&image]) && hdiutil(&attach, &[&mount, &image]))
        .then(|| Mounted(mount.clone()));
    if mounted.is_some() {
        fs::write(mount.join("kept"), "value").expect("a file");
        fs::set_permissions(&mount, fs::Permissions::from_mode(0o500)).expect("shut");
    } else {
        eprintln!("SKIP: hdiutil could not mount an image");
    }

    let removed = remove_cache_entry(caches.open.as_fd(), "left", "no");

    if let Some(mounted) = mounted {
        assert_eq!(removed, Err("no"));
        assert_eq!(fs::read_dir(&left).expect("the cache").count(), 1);
        assert_eq!(fs::read(mount.join("kept")).expect("kept"), b"value");
        let mode = fs::metadata(&mount).expect("the mount").permissions();
        assert_eq!(mode.mode() & 0o777, 0o500);
        drop(mounted);
        eprintln!("RAN: an image was mounted in the cache");
        assert_eq!(
            remove_cache_entry(caches.open.as_fd(), "left", "no"),
            Ok(())
        );
    } else {
        assert_eq!(removed, Ok(()));
    }
    assert!(!left.exists());
    assert_eq!(fs::read(outside.join("kept")).expect("kept"), b"value");
}
