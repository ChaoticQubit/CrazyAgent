//! What an agent makes itself, with lists no Windows tool writes, and what the helper does with them.
use super::super::{Case, agent, case, install, output, plain, ran};
use super::changed::starts;
use super::sid_of;
use crazyagent_win_sandbox::release;
use std::fs;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_WRITE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::{
    DACL_SECURITY_INFORMATION, GetFileSecurityW, InitializeSecurityDescriptor, SECURITY_ATTRIBUTES,
    SECURITY_DESCRIPTOR, SetSecurityDescriptorDacl,
};
use windows_sys::Win32::Storage::FileSystem::{CREATE_NEW, CreateFileW};

/// Names the folders the started program makes its files in and the SIDs their lists name, each after a bar.
const FOLDERS: &str = "CRAZYAGENT_TEST_MAKES_IN";
const SIDS: &str = "CRAZYAGENT_TEST_MAKES_FOR";
const CHILD: [&str; 5] = [
    "left_access::made::makes_what_it_is_told",
    "--exact",
    "--nocapture",
    "--test-threads",
    "1",
];
/// An allow, a deny, and the same two with a condition, which has its bytes after the SID.
const KINDS: [u8; 4] = [0, 1, 9, 10];
const FULL: u32 = 0x001f_01ff;
const EVERYONE: &str = "S-1-1-0";

/// The bytes of a SID. Input: its text.
fn bytes_of(sid: &str) -> Vec<u8> {
    let mut parts = sid.split('-').skip(2).map(|part| part.parse().unwrap());
    let authority: u32 = parts.next().unwrap();
    let parts: Vec<u32> = parts.collect();
    let head = [1, u8::try_from(parts.len()).unwrap(), 0, 0];
    let parts = parts.iter().flat_map(|part| part.to_le_bytes());
    let head = head.into_iter().chain(authority.to_be_bytes());
    head.chain(parts).collect()
}

/// A list that lets everybody in and has one more entry, with 60 bytes after its SID. Inputs: the type of that entry
/// and the SID. Output: the list, in words as Windows wants it.
fn list(kind: u8, sid: &str) -> Vec<u32> {
    let entry = |kind: u8, sid: &str, more: &[u8]| {
        let sid = bytes_of(sid);
        let size = u16::try_from(8 + sid.len() + more.len()).unwrap();
        let head = [&[kind, 0][..], &size.to_le_bytes(), &FULL.to_le_bytes()].concat();
        [&head[..], &sid, more].concat()
    };
    let more = [&b"artx"[..], &[0; 56]].concat();
    let entries = [entry(0, EVERYONE, &[]), entry(kind, sid, &more)].concat();
    let size = u16::try_from(8 + entries.len()).unwrap().to_le_bytes();
    let all = [&[2, 0, size[0], size[1], 2, 0, 0, 0][..], &entries].concat();
    let (words, rest) = all.as_chunks::<4>();
    assert!(rest.is_empty());
    words.iter().map(|word| u32::from_le_bytes(*word)).collect()
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Makes a file with a list of its own. Inputs: its path and the list.
fn make(path: &Path, list: &[u32]) -> io::Result<()> {
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let at = (&raw mut descriptor).cast();
    // SAFETY: the descriptor and the list live past the call that makes the file, and the list is as long as it says.
    let set = unsafe {
        InitializeSecurityDescriptor(at, 1) != 0
            && SetSecurityDescriptorDacl(at, 1, list.as_ptr().cast(), 0) != 0
    };
    if !set {
        return Err(io::Error::last_os_error());
    }
    let with = SECURITY_ATTRIBUTES {
        nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap(),
        lpSecurityDescriptor: at,
        bInheritHandle: 0,
    };
    let name = wide(path);
    // SAFETY: the name ends in a zero and what `with` points at is alive.
    let file = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_WRITE,
            0,
            &with,
            CREATE_NEW,
            0,
            std::ptr::null_mut(),
        )
    };
    if file == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle is open and nothing else has it.
    unsafe { CloseHandle(file) };
    Ok(())
}

/// The started half of the row below: makes a file for each type of entry and each SID in each folder it is told. In a
/// normal run it does nothing.
#[test]
fn makes_what_it_is_told() {
    let Ok(folders) = std::env::var(FOLDERS) else {
        return;
    };
    let sids = std::env::var(SIDS).unwrap();
    for folder in folders.split('|') {
        for (nth, sid) in sids.split('|').enumerate() {
            for kind in KINDS {
                let path = Path::new(folder).join(format!("{kind}-{nth}.txt"));
                let made = make(&path, &list(kind, sid));
                println!("\nMADE {}: {made:?}", path.display());
            }
        }
    }
}

/// Whether the list of a file names a SID anywhere.
fn names(path: &Path, sid: &str) -> bool {
    let (name, mut held, mut size) = (wide(path), vec![0u32; 1024], 0);
    let room = u32::try_from(size_of_val(held.as_slice())).unwrap();
    // SAFETY: the name ends in a zero and `held` has the room that is told.
    let read = unsafe {
        GetFileSecurityW(
            name.as_ptr(),
            DACL_SECURITY_INFORMATION,
            held.as_mut_ptr().cast(),
            room,
            &mut size,
        )
    };
    let error = io::Error::last_os_error();
    assert_ne!(read, 0, "{}: {error}", path.display());
    let held: Vec<u8> = held.iter().flat_map(|word| word.to_le_bytes()).collect();
    let sid = bytes_of(sid);
    held.windows(sid.len()).any(|bytes| bytes == sid)
}

/// Has an agent make its files. Output: the paths of those that name it and of those that name another one.
fn makes(case: &Case, folders: &[&Path], sids: [&str; 2]) -> [Vec<PathBuf>; 2] {
    let program = case.project.join("makes.exe");
    fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    let mut command = agent(&case.profile, &case.project, &plain(&program));
    let all: Vec<String> = folders.iter().map(|folder| plain(folder)).collect();
    command
        .env(FOLDERS, all.join("|"))
        .env(SIDS, sids.join("|"));
    let made = output(command, &CHILD);
    assert!(made.status.success(), "{}", ran(&made));
    println!("{}", ran(&made));
    [0, 1].map(|nth| {
        let of = |folder: &&Path| KINDS.map(|kind| folder.join(format!("{kind}-{nth}.txt")));
        folders.iter().flat_map(of).collect()
    })
}

/// An agent makes files whose lists have an entry with a lot after its SID, of each type that allows or denies, for
/// itself and for another agent. A start with fewer folders goes through and takes its access back in the folder it
/// lost, the release does in the others, and a start after that goes through. What names the other agent stays.
#[test]
fn a_file_an_agent_made_with_a_long_entry_is_cleared_with_the_rest() {
    const FIRST: &str = "crazyagent.test.made.first";
    const SECOND: &str = "crazyagent.test.made.second";
    let case = case(FIRST);
    let sids = [sid_of(FIRST), sid_of(SECOND)];
    let mut wide = case.base.clone();
    wide.write_roots.push(plain(&case.outside));
    install(&case, &wide);
    let folders = [case.outside.as_path(), case.project.as_path()];
    let [own, others] = makes(&case, &folders, [&sids[0], &sids[1]]);
    for path in &own {
        assert!(names(path, &sids[0]), "{}", path.display());
    }

    install(&case, &case.base);
    starts(&case.profile, &case);
    let (lost, kept) = own.split_at(KINDS.len());
    for path in lost {
        assert!(!names(path, &sids[0]), "{}", path.display());
    }
    release(&case.profile, FIRST).unwrap();
    for path in kept.iter().chain(&others) {
        assert!(!names(path, &sids[0]), "{}", path.display());
    }
    for path in &others {
        assert!(names(path, &sids[1]), "{}", path.display());
    }
    starts(&case.profile, &case);
    release(&case.profile, FIRST).unwrap();
}
