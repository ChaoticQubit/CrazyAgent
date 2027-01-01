use super::super::{CHILD, Case, agent, plain};
use crazyagent_win_sandbox::private;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{OpenOptionsExt, symlink_dir};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_OPEN, FILE_OPEN_FOR_BACKUP_INTENT, FILE_OPEN_REPARSE_POINT, NtCreateFile,
};
use windows_sys::Win32::Foundation::{
    INVALID_HANDLE_VALUE, LocalFree, OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError, UNICODE_STRING,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    DACL_SECURITY_INFORMATION, InitializeSecurityDescriptor, PSECURITY_DESCRIPTOR,
    SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, SetFileSecurityW, SetSecurityDescriptorDacl,
};
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateDirectoryW, CreateFileW, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FileCaseSensitiveInfo, READ_CONTROL,
    SetFileInformationByHandle,
};
use windows_sys::Win32::System::IO::{DeviceIoControl, IO_STATUS_BLOCK};
use windows_sys::Win32::System::SystemServices::SECURITY_DESCRIPTOR_REVISION;

/// The file that names the acts of [`acting_child`], one a line, its parts apart by `|`.
const ACTS: &str = "CRAZYAGENT_TEST_ACTS";
const WAIT: &str = "wait";

/// What Windows answers when an account may not do something.
pub(super) const DENIED: &str = "error 5";
pub(super) const DONE: &str = "done";

/// Does what its file names, in order and whatever fails, and prints each answer; without that
/// file, as in a normal test run, it does nothing. `wait` goes on once a line comes in.
#[test]
fn acting_child() {
    let Ok(acts) = std::env::var(ACTS) else {
        return;
    };
    for line in fs::read_to_string(acts).unwrap().lines() {
        let parts: Vec<&str> = line.split('|').collect();
        if parts == [WAIT] {
            println!("ACT waiting");
            io::stdin().read_line(&mut String::new()).unwrap();
            continue;
        }
        let answer = match act(&parts) {
            Ok(()) => DONE.to_owned(),
            Err(error) => format!("error {}", error.raw_os_error().unwrap_or(-1)),
        };
        println!("ACT {answer}");
    }
}

fn act(parts: &[&str]) -> io::Result<()> {
    match parts {
        ["write", path] => fs::write(path, "the agent's\r\n"),
        ["delete", path] => fs::remove_file(path),
        ["rename", from, to] => fs::rename(from, to),
        ["mkdir", path] => fs::create_dir(path),
        ["rmdir", path] => fs::remove_dir(path),
        ["hardlink", file, link] => fs::hard_link(file, link),
        ["symlink", target, link] => symlink_dir(target, link),
        ["junction", folder, target] => to_junction(Path::new(folder), target),
        ["file", path, list] => with_list(path, list, false),
        ["folder", path, list] => with_list(path, list, true),
        ["lists", folder, one, other] => lists(Path::new(folder), [one, other]),
        ["deep", folder, units] => deep(folder, units.parse().unwrap()).map(drop),
        _ => panic!("unknown act {parts:?}"),
    }
}

/// How many files [`lists`] makes and goes on with.
pub(super) const LISTED: usize = 200;

/// How many times [`lists`] says that it gave every file a list.
pub(super) const PASSES: usize = 3;

/// Makes files in a folder that have the first list and then gives each of them one list after the
/// other until the process is killed or may no longer, and says so after each of the first
/// [`PASSES`] times. Inputs: the folder and the lists.
fn lists(folder: &Path, lists: [&str; 2]) -> io::Result<()> {
    let files: Vec<PathBuf> = (0..LISTED)
        .map(|file| folder.join(file.to_string()))
        .collect();
    for file in &files {
        with_list(file.to_str().unwrap(), lists[0], false)?;
    }
    for (pass, list) in lists.iter().rev().cycle().enumerate() {
        for file in &files {
            super::super::write_raw(file, list);
        }
        if pass < PASSES {
            println!("ACT again");
        }
    }
    Ok(())
}

/// The command that has an agent do `acts` in its box, started from its project.
pub(super) fn acting(case: &Case, acts: &[String]) -> Command {
    let program = case.project.join("acting.exe");
    if !program.is_file() {
        fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    }
    let list = case.project.join("acts.txt");
    fs::write(&list, acts.join("\n")).unwrap();
    let mut command = agent(&case.profile, &case.project, &plain(&program));
    command
        .env(ACTS, &list)
        .arg("home_rows::probe::acting_child")
        .args(&CHILD[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// Has an agent do `acts` ([`acting`]) and runs `meanwhile` at the act `wait`, with the agent still
/// there. Output: one answer for every other act.
pub(super) fn acts(case: &Case, acts: &[String], meanwhile: impl FnOnce()) -> Vec<String> {
    let mut child = acting(case, acts).spawn().unwrap();
    let mut meanwhile = Some(meanwhile);
    let mut answers = Vec::new();
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line = line.unwrap();
        match line.split_once("ACT ") {
            Some((_, "waiting")) => {
                meanwhile.take().expect("one wait")();
                child.stdin.as_mut().unwrap().write_all(b"\n").unwrap();
            }
            Some((_, answer)) => answers.push(answer.to_owned()),
            None => {}
        }
    }
    let mut log = String::new();
    let mut errors = child.stderr.take().unwrap();
    errors.read_to_string(&mut log).unwrap();
    let ended = child.wait().unwrap();
    let wanted = acts.iter().filter(|act| *act != WAIT).count();
    assert!(
        ended.success() && answers.len() == wanted,
        "{ended:?}: {answers:?} for {acts:?}\n{log}"
    );
    answers
}

pub(super) fn wait() -> String {
    WAIT.to_owned()
}

/// The tag no program knows that a folder with files in it may have.
const FOLDER_TAG: u32 = 0x1000_0042;
const TAGGED_BY: [u8; 16] = *b"crazyagent rows ";

/// Gives a folder that may hold files a reparse tag of a folder, or takes it off again. Inputs: the
/// folder and whether to give it.
pub(super) fn tagged(folder: &Path, give: bool) -> io::Result<()> {
    const FSCTL_DELETE_REPARSE_POINT: u32 = 0x0009_00ac;
    let more: &[u8] = if give { b"row " } else { b"" };
    let length = u32::try_from(more.len()).unwrap();
    let head = [FOLDER_TAG.to_le_bytes(), length.to_le_bytes()].concat();
    let data = [&head, &TAGGED_BY[..], more].concat();
    let code = if give {
        FSCTL_SET_REPARSE_POINT
    } else {
        FSCTL_DELETE_REPARSE_POINT
    };
    controlled(folder, code, &data)
}

const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00a4;

/// Makes an empty folder a junction. Inputs: the folder and the drive path it leads to.
pub(in super::super) fn to_junction(folder: &Path, target: &str) -> io::Result<()> {
    const MOUNT_POINT: u32 = 0xa000_0003;
    let real: Vec<u8> = utf16(&format!(r"\??\{target}"));
    let shown: Vec<u8> = utf16(target);
    let length = |bytes: usize| u16::try_from(bytes).unwrap().to_le_bytes();
    let names = [
        length(0),
        length(real.len() - 2),
        length(real.len()),
        length(shown.len() - 2),
    ];
    let body = [names.concat(), real, shown].concat();
    let head = [
        MOUNT_POINT.to_le_bytes().to_vec(),
        length(body.len()).to_vec(),
    ]
    .concat();
    let data = [head, vec![0, 0], body].concat();
    controlled(folder, FSCTL_SET_REPARSE_POINT, &data)
}

/// Sends a folder itself one control code. Inputs: the folder, the code and its data.
fn controlled(folder: &Path, code: u32, data: &[u8]) -> io::Result<()> {
    let held = OpenOptions::new()
        .access_mode(FILE_GENERIC_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(folder)?;
    let mut given = 0;
    // SAFETY: the handle stays open for the call, `data` is readable for the bytes told, nothing is
    // written back, and no overlapped block is needed for a handle opened for synchronous use.
    let set = unsafe {
        DeviceIoControl(
            held.as_raw_handle(),
            code,
            data.as_ptr().cast(),
            u32::try_from(data.len()).unwrap(),
            std::ptr::null_mut(),
            0,
            &mut given,
            std::ptr::null_mut(),
        )
    };
    if set == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Has a folder tell apart names that differ only in letter case. Input: the folder, empty.
pub(super) fn tells_case(folder: &Path) -> io::Result<()> {
    const TELLS: u32 = 1;
    let held = OpenOptions::new()
        .access_mode(FILE_GENERIC_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(folder)?;
    // SAFETY: the handle stays open for the call, which reads the four bytes told.
    let set = unsafe {
        SetFileInformationByHandle(
            held.as_raw_handle(),
            FileCaseSensitiveInfo,
            std::ptr::from_ref(&TELLS).cast(),
            size_of::<u32>() as u32,
        )
    };
    if set == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Gives a file exactly the list whose bytes are told. Inputs: the file and the list.
pub(super) fn list_bytes(file: &Path, list: &[u8]) -> io::Result<()> {
    let words: Vec<u32> = list
        .chunks(4)
        .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
        .collect();
    let path = wide(file.as_os_str());
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let to: PSECURITY_DESCRIPTOR = (&raw mut descriptor).cast();
    // SAFETY: the path ends in a zero, and it, the descriptor and the aligned list outlive the
    // calls.
    let set = unsafe {
        InitializeSecurityDescriptor(to, SECURITY_DESCRIPTOR_REVISION) != 0
            && SetSecurityDescriptorDacl(to, 1, words.as_ptr().cast(), 0) != 0
            && SetFileSecurityW(path.as_ptr(), DACL_SECURITY_INFORMATION, to) != 0
    };
    if set {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// A text as the bytes of its UTF-16 units and the zero after them.
fn utf16(text: &str) -> Vec<u8> {
    let units = text.encode_utf16().chain([0]);
    units.flat_map(u16::to_le_bytes).collect()
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// Makes a file or folder that has an access list of the maker's choice from its first moment.
/// Inputs: the path, the list in SDDL and whether to make a folder.
fn with_list(path: &str, list: &str, folder: bool) -> io::Result<()> {
    let (path, list) = (wide(path.as_ref()), wide(list.as_ref()));
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: the text ends in a zero and outlives the call, which writes one descriptor.
    let read = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            list.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    };
    assert_ne!(read, 0, "{}", io::Error::last_os_error());
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let made = if folder {
        // SAFETY: the path ends in a zero, and it and the descriptor outlive the call.
        match unsafe { CreateDirectoryW(path.as_ptr(), &security) } {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    } else {
        // SAFETY: the path ends in a zero, and it and the descriptor outlive the call.
        let file = unsafe {
            CreateFileW(
                path.as_ptr(),
                FILE_GENERIC_WRITE,
                0,
                &security,
                CREATE_NEW,
                0,
                std::ptr::null_mut(),
            )
        };
        if file == INVALID_HANDLE_VALUE {
            Err(io::Error::last_os_error())
        } else {
            // SAFETY: the call above gave this handle, and nothing else owns it.
            drop(unsafe { OwnedHandle::from_raw_handle(file) });
            Ok(())
        }
    };
    // SAFETY: the descriptor came from the conversion above and is not used again.
    unsafe { LocalFree(descriptor) };
    made
}

/// Makes folders in one another below `folder` until the path of a file in the last one has about
/// `units` UTF-16 units, and that file. Output: every path made, in the form that has no shorter
/// limit.
pub(super) fn deep(folder: &str, units: usize) -> io::Result<Vec<PathBuf>> {
    const NAME: usize = 200;
    let mut path = format!(r"\\?\{folder}");
    let mut made = Vec::new();
    while path.len() + 2 * NAME < units {
        path = format!(r"{path}\{}", "d".repeat(NAME));
        fs::create_dir(&path)?;
        made.push(PathBuf::from(&path));
    }
    let name = "f".repeat((units - path.len() - 1).min(NAME));
    path = format!(r"{path}\{name}");
    fs::write(&path, "deep\r\n")?;
    made.push(PathBuf::from(path));
    Ok(made)
}

/// Whether the list of each path names a container. Each is opened as itself and for nothing but its
/// list, which its owner may read whatever the list says. Inputs: the paths and the container's SID
/// bytes. Output: the ones that do.
pub(in super::super) fn naming(paths: &[PathBuf], sid: &[u8]) -> Vec<PathBuf> {
    let names = |path: &&PathBuf| {
        let held = held(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let list = private::facts(&held).unwrap().list.expect("a list");
        list.windows(sid.len()).any(|bytes| bytes == sid)
    };
    paths.iter().filter(names).cloned().collect()
}

fn held(path: &Path) -> io::Result<File> {
    let plain = path.to_str().unwrap();
    let plain = plain.strip_prefix(r"\\?\").unwrap_or(plain);
    let units: Vec<u16> = format!(r"\??\{plain}").encode_utf16().collect();
    let length = u16::try_from(size_of_val(units.as_slice())).unwrap();
    let name = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: units.as_ptr().cast_mut(),
    };
    let asked = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: std::ptr::null_mut(),
        ObjectName: &raw const name,
        Attributes: OBJ_CASE_INSENSITIVE,
        SecurityDescriptor: std::ptr::null(),
        SecurityQualityOfService: std::ptr::null(),
    };
    let mut handle = std::ptr::null_mut();
    let mut answer = IO_STATUS_BLOCK::default();
    // SAFETY: the name and the attributes outlive the call, and both out places do too.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            READ_CONTROL | FILE_READ_ATTRIBUTES,
            &raw const asked,
            &mut answer,
            std::ptr::null(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_OPEN,
            FILE_OPEN_REPARSE_POINT | FILE_OPEN_FOR_BACKUP_INTENT,
            std::ptr::null(),
            0,
        )
    };
    if status < 0 {
        // SAFETY: the call takes and gives a plain number.
        let code = unsafe { RtlNtStatusToDosError(status) };
        return Err(io::Error::from_raw_os_error(code.cast_signed()));
    }
    // SAFETY: the call above gave this handle, and nothing else owns it.
    Ok(unsafe { File::from_raw_handle(handle) })
}
