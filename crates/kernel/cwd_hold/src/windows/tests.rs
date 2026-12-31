use super::*;
use std::io::{Read, Write};
use std::os::windows::io::AsRawHandle;
use std::process::Stdio;

const FILE_WRITE_DATA: u32 = 0x2;
const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
const ERROR_DIR_NOT_EMPTY: i32 = 145;

/// The two rights that each let a handle make a junction of a folder: the first is one a share
/// mode refuses, the second is one no share mode covers.
const RIGHTS: [u32; 2] = [FILE_WRITE_DATA, FILE_WRITE_ATTRIBUTES];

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

/// Makes an existing folder a junction to another through a handle with one right. Inputs: the
/// folder, the target and the right. Output: none, or the code Windows refuses with.
#[allow(unsafe_code)]
fn turn(folder: &Path, target: &Path, right: u32) -> Result<(), i32> {
    let shown = on_drive(target).unwrap().to_str().unwrap().to_owned();
    let (real, shown): (Vec<u16>, Vec<u16>) = (
        format!(r"\??\{shown}").encode_utf16().collect(),
        shown.encode_utf16().collect(),
    );
    let bytes = |units: &[u16]| u16::try_from(units.len() * 2).unwrap();
    let names = [&real[..], &[0], &shown[..], &[0]].concat();
    let head = [0, bytes(&real), bytes(&real) + 2, bytes(&shown)];
    let mut data = IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes().to_vec();
    for unit in [bytes(&head) + bytes(&names), 0]
        .iter()
        .chain(&head)
        .chain(&names)
    {
        data.extend(unit.to_le_bytes());
    }
    let handle = OpenOptions::new()
        .access_mode(right)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(folder)
        .map_err(|error| error.raw_os_error().unwrap())?;
    let mut wrote = 0;
    // SAFETY: the handle and the buffer live for the whole call, the length is the buffer's own,
    // nothing is written back but the count, and the call is not overlapped.
    let set = unsafe {
        windows_sys::Win32::System::IO::DeviceIoControl(
            handle.as_raw_handle(),
            FSCTL_SET_REPARSE_POINT,
            data.as_ptr().cast(),
            u32::try_from(data.len()).unwrap(),
            std::ptr::null_mut(),
            0,
            &mut wrote,
            std::ptr::null_mut(),
        )
    };
    let error = io::Error::last_os_error();
    (set != 0)
        .then_some(())
        .ok_or(error.raw_os_error().unwrap())
}

/// Both answers of [`turn`], one for each of [`RIGHTS`].
fn turns(folder: &Path, target: &Path) -> [Result<(), i32>; 2] {
    RIGHTS.map(|right| turn(folder, target, right))
}

const REFUSED: [Result<(), i32>; 2] = [Err(ERROR_DIR_NOT_EMPTY); 2];

fn names(folder: &Path) -> Vec<String> {
    let listed = std::fs::read_dir(folder).unwrap();
    let mut names: Vec<String> = listed
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Starts `cmd` with one line in a folder given by path, as [`apply`] does.
fn started(line: &str, folder: &Path) -> std::process::Child {
    let mut cmd = Command::new(std::env::var("ComSpec").unwrap());
    cmd.args(["/D", "/C", line])
        .current_dir(on_drive(folder).unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    kernel_processes::spawn_gate::spawn(&mut cmd).unwrap()
}

/// Whether a program started by the path of `folder` writes its file into `other`.
fn writes_into(folder: &Path, other: &Path) -> bool {
    let done = started("echo x> here.txt", folder)
        .wait_with_output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
    assert!(folder.join("here.txt").exists());
    other.join("here.txt").exists()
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

#[test]
fn a_folder_only_kept_open_becomes_a_junction_and_a_program_starts_in_its_target() {
    for right in RIGHTS {
        let (_temp, root) = scratch();
        let (sub, other) = (root.join("real").join("sub"), root.join("other"));
        let _open = kept(&sub, FILE_LIST_DIRECTORY, 0).unwrap();
        assert!(!writes_into(&sub, &other));
        std::fs::remove_file(sub.join("here.txt")).unwrap();
        assert_eq!(turn(&sub, &other, right), Ok(()), "{right:#x}");
        assert!(writes_into(&sub, &other), "{right:#x}");
    }
}

#[test]
fn an_empty_held_folder_stays_a_folder_and_is_empty_again_after_the_hold() {
    let (_temp, root) = scratch();
    let (sub, other) = (root.join("real").join("sub"), root.join("other"));
    let held = hold(&sub).unwrap();
    let inside = names(&sub);
    assert_eq!(inside.len(), 1, "{inside:?}");
    assert!(std::fs::remove_dir(sub.join(&inside[0])).is_err());
    assert!(std::fs::rename(sub.join(&inside[0]), root.join("out")).is_err());
    assert_eq!(turns(&sub, &other), REFUSED);
    assert!(!writes_into(&sub, &other));
    drop(held);
    assert_eq!(names(&sub), ["here.txt"]);
    std::fs::remove_file(sub.join("here.txt")).unwrap();
    assert_eq!(turn(&sub, &other, FILE_WRITE_ATTRIBUTES), Ok(()));
}

#[test]
fn a_held_folder_whose_last_file_goes_stays_a_folder() {
    let (_temp, root) = scratch();
    let (sub, other) = (root.join("real").join("sub"), root.join("other"));
    std::fs::write(sub.join("note.txt"), "text").unwrap();
    let _held = hold(&sub).unwrap();
    std::fs::remove_file(sub.join("note.txt")).unwrap();
    assert_eq!(turns(&sub, &other), REFUSED);
    assert!(!writes_into(&sub, &other));
}

#[test]
fn a_folder_with_git_is_held_by_it_and_gets_no_entry() {
    for file in [true, false] {
        let (_temp, root) = scratch();
        let (sub, other) = (root.join("real").join("sub"), root.join("other"));
        let git = sub.join(".git");
        if file {
            std::fs::write(&git, "gitdir: elsewhere").unwrap();
        } else {
            std::fs::create_dir(&git).unwrap();
        }
        let held = hold(&sub).unwrap();
        assert_eq!(names(&sub), [".git"]);
        assert!(std::fs::rename(&git, root.join("out")).is_err());
        assert!(std::fs::remove_file(&git).is_err() && std::fs::remove_dir(&git).is_err());
        assert_eq!(turns(&sub, &other), REFUSED);
        assert!(!writes_into(&sub, &other));
        drop(held);
        std::fs::rename(&git, root.join("out")).unwrap();
    }
}

#[test]
fn a_folder_above_a_held_one_stays_a_folder() {
    let (_temp, root) = scratch();
    let (real, other) = (root.join("real"), root.join("other"));
    let _held = hold(&real.join("sub")).unwrap();
    assert_eq!(turns(&real, &other), REFUSED);
}

#[test]
fn a_program_that_runs_in_a_held_folder_starts_the_next_one_there_too() {
    let (_temp, root) = scratch();
    let (sub, other) = (root.join("real").join("sub"), root.join("other"));
    let held = hold(&sub).unwrap();
    let line = "set /p word=ready& cmd /D /C echo x^> here.txt";
    let mut child = started(line, &sub);
    let mut said = [0; 5];
    child
        .stdout
        .as_mut()
        .unwrap()
        .read_exact(&mut said)
        .unwrap();
    assert_eq!(&said, b"ready");
    assert_eq!(turns(&sub, &other), REFUSED);
    child.stdin.take().unwrap().write_all(b"go\r\n").unwrap();
    assert!(child.wait().unwrap().success());
    assert!(sub.join("here.txt").exists() && !other.join("here.txt").exists());
    drop(held);
}

#[test]
fn a_folder_held_twice_stays_a_folder_until_both_ended() {
    let (_temp, root) = scratch();
    let (sub, other) = (root.join("real").join("sub"), root.join("other"));
    let (first, second) = (hold(&sub).unwrap(), hold(&sub).unwrap());
    drop(first);
    assert_eq!(turns(&sub, &other), REFUSED);
    drop(second);
    assert!(names(&sub).is_empty());
}

#[test]
fn git_sees_nothing_new_in_a_held_folder() {
    let (_temp, root) = scratch();
    let git = |words: &[&str]| {
        let mut git = Command::new("git");
        git.args(words)
            .current_dir(on_drive(&root.join("real")).unwrap());
        let done = git.output().unwrap();
        assert!(done.status.success(), "{done:?}");
        String::from_utf8(done.stdout).unwrap()
    };
    git(&["init", "--quiet"]);
    let sub = root.join("real").join("sub");
    std::fs::write(sub.join("note.txt"), "text").unwrap();
    let _held = hold(&sub).unwrap();
    assert_eq!(names(&sub).len(), 2);
    let changes = ["status", "--porcelain", "--untracked-files=all"];
    assert_eq!(git(&changes).trim(), "?? sub/note.txt");
    git(&["add", "--all"]);
    assert_eq!(git(&changes).trim(), "A  sub/note.txt");
}
