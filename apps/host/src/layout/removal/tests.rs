use std::cell::RefCell;
use std::fs;
use std::os::fd::AsFd as _;
#[cfg(target_os = "macos")]
use std::os::macos::fs::MetadataExt as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use kernel_processes::spawn_gate;
use rustix::fs::{Mode, fchmod};
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

use crate::layout::{HostLayout, LayoutScope, hook_layout};
#[cfg(target_os = "macos")]
use crate::layout::{move_folder, remove_cache_entry};

/// Set in the child that runs a row with few open files allowed.
const CHILD: &str = "CRAZYAGENT_REMOVAL_ROW";
const OPEN_FILES: u64 = 256;
/// The files the rest of the host holds at once while a tree is removed.
const HELD: usize = 200;
/// The name of the tool cache folder in the state root.
#[cfg(target_os = "macos")]
const CACHES: &str = kernel_sandbox::tool_cache::FOLDER;
/// A folder of the state root to remove entries of, where the host keeps no tool caches.
#[cfg(not(target_os = "macos"))]
const CACHES: &str = "removal-rows";

/// The host's tree removal, which only macOS also serves as a tool cache removal. Inputs: the
/// open folder, the entry and the code for a refusal. Output: done, or the code.
#[cfg(not(target_os = "macos"))]
fn remove_cache_entry(
    folder: std::os::fd::BorrowedFd<'_>,
    entry: &str,
    code: &'static str,
) -> Result<(), &'static str> {
    let name = std::ffi::CString::new(entry).expect("a name");
    super::remove_tree(folder, &name).map_err(|_| code)
}

/// What a row does at a moment of a removal.
type Act = Box<dyn FnMut(&str)>;

thread_local! {
    pub(super) static ACTING: RefCell<Option<Act>> = const { RefCell::new(None) };
}

/// Runs a removal while `act` is run at each of its moments.
fn acting<T>(act: impl FnMut(&str) + 'static, run: impl FnOnce() -> T) -> T {
    ACTING.set(Some(Box::new(act)));
    let done = run();
    ACTING.set(None);
    done
}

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
        .join(CACHES);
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

impl Mounted {
    /// Makes an image and mounts it at a folder, none where that cannot be done.
    fn at(folder: &Path, image: &Path) -> Option<Self> {
        let made = [
            "create", "-quiet", "-size", "8m", "-fs", "HFS+", "-volname", "CACHEROW", "-o",
        ];
        let attach = ["attach", "-quiet", "-nobrowse", "-noverify", "-mountpoint"];
        (hdiutil(&made, &[image]) && hdiutil(&attach, &[folder, image]))
            .then(|| Self(folder.to_owned()))
    }
}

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

/// A disk mounted deep in a cache keeps the folders that lead to it where they are, so it can
/// still be ejected, and the rest of the cache goes.
#[cfg(target_os = "macos")]
#[test]
fn a_disk_mounted_deep_in_a_cache_keeps_its_place_and_can_be_ejected() {
    let caches = caches();
    let left = caches.folder.join("left");
    let mount = left.join("a/b/mount");
    fs::create_dir_all(&mount).expect("folders");
    fs::create_dir_all(left.join("other/deep")).expect("folders");
    let Some(mounted) = Mounted::at(&mount, &caches.folder.with_file_name("disk.dmg")) else {
        return eprintln!("SKIP: hdiutil could not mount an image");
    };
    fs::write(mount.join("kept"), "value").expect("a file");

    let moved = move_folder(&left, &caches.folder.join("aside"));
    assert!(moved.is_err_and(|error| error.kind() == std::io::ErrorKind::ResourceBusy));
    let removed = remove_cache_entry(caches.open.as_fd(), "left", "no");

    assert_eq!(removed, Err("no"));
    assert_eq!(fs::read(mount.join("kept")).expect("kept"), b"value");
    assert!(!left.join("other").exists());
    drop(mounted);
    let removed = remove_cache_entry(caches.open.as_fd(), "left", "no");
    assert_eq!((removed, left.exists()), (Ok(()), false));
}

/// A tree that something adds a name to each time it is empty is given up on.
#[test]
fn a_cache_something_keeps_writing_to_is_given_up_on() {
    const ENOUGH: usize = 1000;
    let caches = caches();
    let left = caches.folder.join("left");
    fs::create_dir(&left).expect("a folder");
    fs::write(left.join("file"), "").expect("a file");
    let added = std::rc::Rc::new(std::cell::Cell::new(0));
    let (count, folder) = (added.clone(), left.clone());
    let adds = move |moment: &str| {
        if moment == "emptied" && count.get() < ENOUGH {
            count.set(count.get() + 1);
            fs::write(folder.join(format!("late-{}", count.get())), "").expect("a file");
        }
    };
    let removed = acting(adds, || {
        remove_cache_entry(caches.open.as_fd(), "left", "no")
    });
    assert_eq!((removed, added.get()), (Err("no"), super::ROUNDS_MAX));
    let removed = remove_cache_entry(caches.open.as_fd(), "left", "no");
    assert_eq!((removed, left.exists()), (Ok(()), false));
}

/// A tree of more names than one removal handles is given up on, and the next one goes on.
#[test]
fn a_removal_handles_so_many_names_and_no_more() {
    let caches = caches();
    let left = caches.folder.join("left");
    for name in 0..30 {
        fs::create_dir_all(left.join(format!("{name}/inner"))).expect("folders");
    }
    let remove = |names| super::remove_names(caches.open.as_fd(), c"left", names);
    assert_eq!(remove(40), Err(rustix::io::Errno::BUSY));
    assert!(left.exists());
    assert_eq!(remove(1000), Ok(()));
    assert!(!left.exists());
}

/// A folder that gives its name to a second name of a file outside, right after it was looked at,
/// does not have that file's mode changed.
#[test]
fn a_name_swapped_for_a_file_outside_changes_nothing_of_that_file() {
    for (mode, theirs) in [(0o000, 0o400), (0o500, 0o400), (0o000, 0o000)] {
        let caches = caches();
        let outside = caches.folder.with_file_name("outside");
        fs::write(&outside, "value").expect("a file");
        let set = |mode| fs::set_permissions(&outside, fs::Permissions::from_mode(mode));
        set(theirs).expect("a mode");
        let left = caches.folder.join("left");
        let [shut, away] = ["shut", "away"].map(|name| left.join(name));
        fs::create_dir_all(&shut).expect("folders");
        fs::set_permissions(&shut, fs::Permissions::from_mode(mode)).expect("a mode");
        let (file, mut swapped) = (outside.clone(), false);
        let swap = move |moment: &str| {
            if moment == "looked" && !std::mem::replace(&mut swapped, true) {
                fs::rename(&shut, &away).expect("moved away");
                fs::hard_link(&file, &shut).expect("a second name");
            }
        };
        let remove = || remove_cache_entry(caches.open.as_fd(), "left", "no");
        let theirs_now = || fs::metadata(&outside).expect("the file").mode() & 0o777;
        let _ = acting(swap, remove);
        assert_eq!(theirs_now(), theirs, "{mode:o}");
        assert_eq!(remove(), Ok(()), "{mode:o}");
        assert_eq!(theirs_now(), theirs, "{mode:o}");
        set(0o600).expect("a mode");
        assert_eq!(fs::read(&outside).expect("the file"), b"value");
    }
}

/// Runs one of the system's programs on a path.
#[cfg(target_os = "macos")]
fn ran(program: &str, words: &[&str], path: &Path) {
    let done = spawn_gate::status(Command::new(program).args(words).arg(path));
    assert!(
        done.is_ok_and(|status| status.success()),
        "{program} {path:?}"
    );
}

/// What an agent locked or listed as not to be removed goes, whatever it is, and a locked file
/// with a second name outside keeps its lock and its name.
#[cfg(target_os = "macos")]
#[test]
fn what_an_agent_locked_goes_but_a_file_with_another_name_keeps_its_lock() {
    const LOCKED: u32 = 0x2;
    let caches = caches();
    let left = caches.folder.join("left");
    let outside = caches.folder.with_file_name("outside");
    fs::create_dir(&outside).expect("a folder");
    fs::write(outside.join("kept"), "value").expect("a file");
    fs::create_dir_all(left.join("in/deep")).expect("folders");
    fs::write(left.join("in/deep/file"), "").expect("a file");
    fs::write(left.join("in/listed"), "").expect("a file");
    symlink(&outside, left.join("in/link")).expect("a link");
    ran("/usr/bin/mkfifo", &[], &left.join("in/pipe"));
    ran(
        "/bin/chmod",
        &["+a", "everyone deny delete"],
        &left.join("in/listed"),
    );
    ran(
        "/bin/chmod",
        &["+a", "everyone deny delete_child"],
        &left.join("in"),
    );
    for name in ["in/deep/file", "in/deep", "in/link", "in/pipe", "in", ""] {
        ran("/usr/bin/chflags", &["-h", "uchg"], &left.join(name));
    }
    assert_eq!(
        remove_cache_entry(caches.open.as_fd(), "left", "no"),
        Ok(())
    );
    assert!(!left.exists());
    assert_eq!(
        fs::metadata(&outside).expect("a folder").st_flags() & LOCKED,
        0
    );

    fs::create_dir(&left).expect("a folder");
    fs::write(left.join("goes"), "").expect("a file");
    fs::hard_link(outside.join("kept"), left.join("second")).expect("a second name");
    ran("/usr/bin/chflags", &["uchg"], &outside.join("kept"));
    let removed = remove_cache_entry(caches.open.as_fd(), "left", "no");
    let kept = fs::metadata(outside.join("kept")).expect("the file");
    ran("/usr/bin/chflags", &["nouchg"], &outside.join("kept"));
    assert_eq!((removed, kept.st_flags() & LOCKED), (Err("no"), LOCKED));
    assert!(!left.join("goes").exists() && left.join("second").exists());
}

/// What an access list can deny an agent's own user of a folder, and of a file.
#[cfg(target_os = "macos")]
const FOLDER_DENIED: &str = "everyone deny list,search,add_file,add_subdirectory,delete_child,delete,readattr,writeattr,readextattr,writeextattr,readsecurity,writesecurity,chown";
#[cfg(target_os = "macos")]
const FILE_DENIED: &str = "everyone deny read,write,append,execute,delete,readattr,writeattr,readextattr,writeextattr,readsecurity,writesecurity,chown";

/// Gives an entry an access list, no mode and a lock, each where asked for, through a handle
/// opened before, since each may refuse what comes after it.
#[cfg(target_os = "macos")]
fn shut(path: &Path, list: Option<&str>, no_mode: bool, lock: bool) {
    let open = fs::File::open(path).expect("a handle");
    if let Some(list) = list {
        ran("/bin/chmod", &["+a", list], path);
    }
    if no_mode {
        fchmod(&open, Mode::empty()).expect("a mode");
    }
    if lock {
        crazyagent_macos_fs::set_flags(open.as_fd(), 0x2).expect("a lock");
    }
}

/// Files and folders with no mode, a list that denies some or all of it, a lock, or all of them
/// go, as the folder that is removed and deep in it.
#[cfg(target_os = "macos")]
#[test]
fn what_an_agent_shut_goes_whatever_it_shut_it_with() {
    let lists = [
        (None, None),
        (Some("everyone deny delete"), Some("everyone deny delete")),
        (Some("everyone deny search"), Some("everyone deny read")),
        (Some("everyone deny list,delete_child"), None),
        (
            Some("everyone deny readattr"),
            Some("everyone deny readattr"),
        ),
        (Some(FOLDER_DENIED), Some(FILE_DENIED)),
    ];
    let mut stay = Vec::new();
    for (folders, files) in lists {
        for (no_mode, lock) in [(false, false), (true, false), (false, true), (true, true)] {
            let caches = caches();
            let left = caches.folder.join("left");
            fs::create_dir_all(left.join("in/deep/er")).expect("folders");
            for file in ["in/one", "in/two", "in/deep/three", "in/deep/er/four"] {
                fs::write(left.join(file), "").expect("a file");
                shut(&left.join(file), files, no_mode, lock);
            }
            for folder in ["in/deep/er", "in/deep", "in", ""] {
                shut(&left.join(folder), folders, no_mode, lock);
            }
            let removed = remove_cache_entry(caches.open.as_fd(), "left", "no");
            let gone = fs::read_dir(&caches.folder).expect("the caches").count() == 0;
            if removed.is_err() || !gone {
                stay.push(format!("{folders:?} {no_mode} {lock}"));
            }
        }
    }
    assert_eq!(stay, Vec::<String>::new());
}

/// A file with a second name outside keeps its list, its mode and its lock, whichever of them
/// keep it from being removed, and what is beside it goes.
#[cfg(target_os = "macos")]
#[test]
fn a_shut_file_with_another_name_is_left_as_it_is() {
    for list in ["everyone deny delete", FILE_DENIED] {
        let caches = caches();
        let left = caches.folder.join("left");
        let outside = caches.folder.with_file_name("outside");
        fs::create_dir(&left).expect("a folder");
        fs::write(&outside, "value").expect("a file");
        fs::hard_link(&outside, left.join("second")).expect("a second name");
        fs::write(left.join("goes"), "").expect("a file");
        shut(&left.join("goes"), Some(FILE_DENIED), true, true);
        let theirs = fs::File::open(&outside).expect("a handle");
        shut(&outside, Some(list), true, true);
        let removed = remove_cache_entry(caches.open.as_fd(), "left", "no");
        let now = theirs.metadata().expect("the file");
        let read = fs::read(&outside);
        crazyagent_macos_fs::set_flags(theirs.as_fd(), 0).expect("unlocked");
        crazyagent_macos_fs::clear_acl(theirs.as_fd()).expect("no list");
        fchmod(&theirs, Mode::RUSR | Mode::WUSR).expect("a mode");
        assert_eq!(removed, Err("no"), "{list}");
        assert_eq!(
            (now.mode() & 0o777, now.st_flags() & 0x2),
            (0, 0x2),
            "{list}"
        );
        assert!(read.is_err(), "{list}");
        assert_eq!(names(&left), ["second"], "{list}");
        assert_eq!(
            remove_cache_entry(caches.open.as_fd(), "left", "no"),
            Ok(())
        );
    }
}

#[cfg(target_os = "macos")]
fn names(folder: &Path) -> Vec<String> {
    let found = fs::read_dir(folder).expect("a folder");
    let names = found.map(|entry| entry.expect("an entry").file_name());
    names
        .map(|name| name.into_string().expect("text"))
        .collect()
}

#[test]
fn a_place_is_read_as_the_kernel_writes_it() {
    let read = |written: &str| super::unescaped(written.as_bytes());
    assert_eq!(read("/plain"), Path::new("/plain"));
    assert_eq!(read("/a\\040b\\134\\012c"), Path::new("/a b\\\nc"));
}

/// The folder of a run goes as a tool cache does: as deep as an agent made it, with few files to
/// open, and with the disk mounted in it and what a link or a second name leads to left alone.
#[test]
fn a_run_folder_goes_whatever_its_depth_and_what_is_mounted_in_it_stays() {
    with_few_open_files(
        "a_run_folder_goes_whatever_its_depth_and_what_is_mounted_in_it_stays",
        |caches| {
            let layout = hook_layout().expect("the layout");
            let run = layout.agents().join("run");
            let profile = layout.profiles().join("run");
            let gone = || crate::sdk_exec::torn_down(&run, &profile);
            let outside = caches.folder.with_file_name("outside");
            fs::write(&outside, "value").expect("a file");
            fs::create_dir(&run).expect("a folder");
            nested(&run.join("home"), 3000, &[70, 2999]);
            symlink(&outside, run.join("link")).expect("a link");
            fs::hard_link(&outside, run.join("second")).expect("a second name");
            assert!(gone());
            assert!(!run.exists());
            assert_eq!(fs::read(&outside).expect("the file"), b"value");

            let image = caches.folder.with_file_name("disk.dmg");
            for place in ["mount", "home/a/b/mount"] {
                let mount = run.join(place);
                fs::create_dir_all(&mount).expect("folders");
                let Some(mounted) = Mounted::at(&mount, &image) else {
                    return eprintln!("SKIP: hdiutil could not mount an image");
                };
                fs::write(mount.join("kept"), "value").expect("a file");
                assert!(!gone(), "{place}");
                assert_eq!(fs::read(mount.join("kept")).expect(place), b"value");
                drop(mounted);
                assert!(gone(), "{place}");
                fs::remove_file(&image).expect("the image");
                assert!(!run.exists(), "{place}");
            }
        },
    );
}

/// A folder of a run that gives its name to a link right after it was looked at goes as that link,
/// and what the link leads to stays.
#[test]
fn a_folder_swapped_for_a_link_while_its_run_goes_is_not_followed() {
    let caches = caches();
    let layout = hook_layout().expect("the layout");
    let (run, profile) = (layout.agents().join("run"), layout.profiles().join("run"));
    let outside = caches.folder.with_file_name("outside");
    fs::create_dir(&outside).expect("a folder");
    fs::write(outside.join("kept"), "value").expect("a file");
    let [inner, away] = ["home/inner", "home/away"].map(|name| run.join(name));
    fs::create_dir_all(inner.join("deep")).expect("folders");
    let (to, mut looks) = (outside.clone(), 0);
    let swap = move |moment: &str| {
        looks += usize::from(moment == "looked");
        let home = inner.parent().expect("a folder");
        if looks == 2 && moment == "looked" {
            let home = fs::read_dir(home.parent().expect("the run"));
            let home = home.expect("the run").next().expect("the home");
            let home = home.expect("the home").path();
            fs::rename(home.join("inner"), home.join("away")).expect("moved away");
            symlink(&to, home.join("inner")).expect("a link");
        }
    };
    let gone = acting(swap, || crate::sdk_exec::torn_down(&run, &profile));
    assert!(gone && !run.exists() && !away.exists());
    assert_eq!(fs::read(outside.join("kept")).expect("kept"), b"value");
}
