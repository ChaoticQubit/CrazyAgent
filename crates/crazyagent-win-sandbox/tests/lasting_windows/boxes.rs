use super::watch::{
    MARKS, last_error, last_status, opened, opened_by_id, place_of, processors, wide,
};
use super::{
    Change, Entry, INHERITED, Place, Step, flood_changes, flood_step, from_hex, hex, name,
    sid_text, with_entry,
};
use crazyagent_win_sandbox::container_sid;
use crazyagent_win_sandbox::file_id;
use crazyagent_win_sandbox::profile::{BoundaryProfile, Capability, Guard, Guarded, check_path};
use crazyagent_win_sandbox::release;
use crazyagent_win_sandbox::wait::Wait;
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs::{self, File, OpenOptions};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::{self, Read};
use std::mem::offset_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_LINK_INFORMATION, FileLinkInformation, NtSetInformationFile,
};
use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, HANDLE, INVALID_HANDLE_VALUE, NTSTATUS,
    RtlNtStatusToDosError, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::Isolation::CreateAppContainerProfile;
use windows_sys::Win32::Security::{
    ACL, CreateRestrictedToken, DACL_SECURITY_INFORMATION, DuplicateTokenEx, FreeSid,
    GetKernelObjectSecurity, GetSecurityDescriptorControl, GetSecurityDescriptorDacl,
    GetTokenInformation, InitializeSecurityDescriptor, PSID, RevertToSelf, SE_DACL_AUTO_INHERITED,
    SE_DACL_PROTECTED, SECURITY_CAPABILITIES, SECURITY_DESCRIPTOR, SID_AND_ATTRIBUTES,
    SecurityImpersonation, SetKernelObjectSecurity, SetSecurityDescriptorControl,
    SetSecurityDescriptorDacl, TOKEN_ACCESS_MASK, TOKEN_DUPLICATE, TOKEN_GROUPS, TOKEN_QUERY,
    TOKEN_USER, TokenCapabilities, TokenImpersonation, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateHardLinkW, FILE_GENERIC_READ, FILE_READ_ATTRIBUTES, PIPE_ACCESS_DUPLEX, READ_CONTROL,
    SYNCHRONIZE, WRITE_DAC,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
use windows_sys::Win32::System::Pipes::{CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS};
use windows_sys::Win32::System::SystemServices::{
    MAXIMUM_ALLOWED, SE_GROUP_ENABLED, SECURITY_DESCRIPTOR_REVISION,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DETACHED_PROCESS, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    GetCurrentProcess, GetExitCodeProcess, InitializeProcThreadAttributeList, OpenProcess,
    OpenProcessToken, PROC_THREAD_ATTRIBUTE_PARENT_PROCESS,
    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_CREATE_PROCESS, PROCESS_DUP_HANDLE,
    PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    SetThreadToken, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};

const HELPER: &str = env!("CARGO_BIN_EXE_crazyagent-win-boundary");
/// Reading and running, and the same with writing and deleting, as the product grants them.
pub const READS: u32 = 0x0012_00A9;
pub const WRITES: u32 = 0x0013_01BF;
/// Every packaged program.
pub const ANY_PACKAGE: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 1, 0, 0, 0];
const EVERYONE: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0];
const PASSED_ON: u8 = 3;
/// What a child of these rows adds to its answer, so that no other exit code is taken for one.
const ANSWERED: u32 = 0x4000;
const LONG: Duration = Duration::from_secs(60);

#[link(name = "kernel32")]
unsafe extern "system" {
    fn ProcessIdToSessionId(process: u32, session: *mut u32) -> i32;
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtCreateLowBoxToken(
        made: *mut HANDLE,
        from: HANDLE,
        access: u32,
        of: *const OBJECT_ATTRIBUTES,
        package: PSID,
        count: u32,
        capabilities: *const SID_AND_ATTRIBUTES,
        handles: u32,
        handle: *const HANDLE,
    ) -> NTSTATUS;
}

fn random() -> u64 {
    RandomState::new().build_hasher().finish()
}

/// A capability nobody has used: `S-1-15-3-1024-` and eight random numbers.
pub fn new_capability() -> Vec<u8> {
    let mut sid = vec![1, 9, 0, 0, 0, 0, 0, 15, 3, 0, 0, 0, 0, 4, 0, 0];
    while sid.len() < 48 {
        sid.extend(random().to_le_bytes());
    }
    sid[1] = ((sid.len() - 8) / 4) as u8;
    sid
}

fn new_name() -> String {
    format!("crazyagent.probe.{:016x}", random())
}

/// A path without the prefix that Windows puts before a full one, as a profile and `cmd` take it.
pub fn plain(path: &Path) -> String {
    let text = path.to_str().expect("a path in Unicode");
    let text = text.strip_prefix(r"\\?\").unwrap_or(text);
    assert_eq!(check_path(text), Ok(()), "{text}");
    text.to_owned()
}

/// What to do at each file and folder of a walk: its path, whether it is a folder and whether it is
/// the top one. A folder comes before what is in it. Output: whether the walk goes into a folder.
type Visit<'a> = &'a (dyn Fn(&Path, bool, bool) -> bool + Sync);

/// Goes through a folder with everything below it on every processor. Links are not followed. Inputs:
/// the folder, what is asked at each folder before it goes on, and what is done at each file.
/// Output: whether it came to the end.
pub fn each(top: &Path, on: &(dyn Fn() -> bool + Sync), visit: Visit<'_>) -> bool {
    struct Open {
        folders: Vec<PathBuf>,
        busy: usize,
        ended: bool,
    }
    let open = Mutex::new(Open {
        folders: vec![top.to_path_buf()],
        busy: 0,
        ended: false,
    });
    let more = Condvar::new();
    let work = || {
        loop {
            let mut guard = open.lock().unwrap();
            let folder = loop {
                if guard.ended {
                    return;
                }
                if let Some(folder) = guard.folders.pop() {
                    guard.busy += 1;
                    break folder;
                }
                if guard.busy == 0 {
                    return;
                }
                guard = more.wait(guard).unwrap();
            };
            drop(guard);
            let goes_on = on();
            let mut folders = Vec::new();
            if goes_on && visit(&folder, true, folder == top) {
                let found: Vec<_> = fs::read_dir(&folder)
                    .map(|found| found.flatten().collect())
                    .unwrap_or_default();
                for one in found {
                    let Ok(kind) = one.file_type() else {
                        continue;
                    };
                    if kind.is_dir() {
                        folders.push(one.path());
                    } else if kind.is_file() {
                        visit(&one.path(), false, false);
                    }
                }
            }
            let mut guard = open.lock().unwrap();
            guard.folders.append(&mut folders);
            guard.busy -= 1;
            guard.ended |= !goes_on;
            more.notify_all();
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().unwrap().get() {
            scope.spawn(work);
        }
    });
    !open.lock().unwrap().ended
}

pub fn id_at(path: &Path) -> Option<i64> {
    let file = File::from(opened(path, 0, 0).ok()?);
    Some(file_id(&file).ok()?.1.cast_signed())
}

/// Names on which the disk and the reports differ, the first ten of them, as paths below the folder.
pub fn named(top: &Path, differing: &[(bool, Place)]) -> String {
    let volume = opened(top, 0, 0).unwrap();
    let one = |(on_disk, (folder, name)): &(bool, Place)| {
        let units: Vec<u16> = name
            .as_chunks::<2>()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit))
            .collect();
        let above = opened_by_id(&volume, *folder, 0)
            .ok()
            .and_then(|folder| place_of(&folder).ok())
            .unwrap_or_else(|| PathBuf::from(folder.to_string()));
        let place = above.join(String::from_utf16_lossy(&units));
        let place = place.strip_prefix(top).unwrap_or(&place);
        let side = if *on_disk { "disk" } else { "reports" };
        format!("only-{side}:{}", place.display()).replace(' ', "_")
    };
    let all: Vec<String> = differing.iter().take(10).map(one).collect();
    if all.is_empty() {
        "none".into()
    } else {
        all.join(";")
    }
}

/// The names below a folder with the numbers of their folders and their own, without the markers.
pub fn on_disk(top: &Path) -> HashMap<Place, i64> {
    let found = Mutex::new(HashMap::new());
    each(top, &|| true, &|path, _, top| {
        let last = path.file_name().unwrap();
        let above = path.parent().unwrap();
        if top || last == MARKS || above.ends_with(MARKS) {
            return true;
        }
        let name = last.encode_wide().flat_map(u16::to_le_bytes).collect();
        let (folder, id) = (id_at(above).unwrap(), id_at(path).unwrap());
        found.lock().unwrap().insert((folder, name), id);
        true
    });
    found.into_inner().unwrap()
}

/// The access list of an open file and whether nothing from above reaches it. Output: none for a
/// file without a list, or the Windows error.
fn list_of(file: &OwnedHandle) -> Result<Option<(Vec<u8>, bool)>, u32> {
    let mut room = vec![0u64; 9_000];
    let (mut needed, mut present, mut defaulted) = (0, 0, 0);
    let (mut control, mut revision) = (0, 0);
    let mut list: *mut ACL = null_mut();
    let descriptor = room.as_mut_ptr().cast::<c_void>();
    // SAFETY: the handle is live, the room is as large as told and holds the descriptor that the
    // later calls read.
    unsafe {
        let size = (room.len() * 8) as u32;
        let object = file.as_raw_handle();
        if GetKernelObjectSecurity(
            object,
            DACL_SECURITY_INFORMATION,
            descriptor,
            size,
            &mut needed,
        ) == 0
            || GetSecurityDescriptorDacl(descriptor, &mut present, &mut list, &mut defaulted) == 0
            || GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) == 0
        {
            return Err(last_error());
        }
        if present == 0 || list.is_null() {
            return Ok(None);
        }
        let size = usize::from((*list).AclSize);
        let list = std::slice::from_raw_parts(list.cast::<u8>(), size).to_vec();
        Ok(Some((list, control & SE_DACL_PROTECTED != 0)))
    }
}

/// Gives an open file an access list and changes nothing below it. Inputs: the file, the list and
/// whether what the folder above passes on is kept out. Output: Ok or the Windows error.
fn give_list(file: &OwnedHandle, list: &[u8], cut: bool) -> Result<(), u32> {
    let mut words = vec![0u32; list.len().div_ceil(4)];
    for (word, four) in words.iter_mut().zip(list.chunks(4)) {
        let mut bytes = [0; 4];
        bytes[..four.len()].copy_from_slice(four);
        *word = u32::from_ne_bytes(bytes);
    }
    let bits = SE_DACL_AUTO_INHERITED | SE_DACL_PROTECTED;
    let set = SE_DACL_AUTO_INHERITED | if cut { SE_DACL_PROTECTED } else { 0 };
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let place = (&raw mut descriptor).cast::<c_void>();
    // SAFETY: the list is aligned and lives until the last call has read it through the descriptor.
    let given = unsafe {
        InitializeSecurityDescriptor(place, SECURITY_DESCRIPTOR_REVISION) != 0
            && SetSecurityDescriptorDacl(place, 1, words.as_ptr().cast(), 0) != 0
            && SetSecurityDescriptorControl(place, bits, set) != 0
            && SetKernelObjectSecurity(file.as_raw_handle(), DACL_SECURITY_INFORMATION, place) != 0
    };
    if given { Ok(()) } else { Err(last_error()) }
}

/// Shuts a file to everyone; its owner can still change its list.
pub fn shut(path: &Path) {
    let file = opened(path, READ_CONTROL | WRITE_DAC, 0).unwrap();
    give_list(&file, &[2, 0, 8, 0, 0, 0, 0, 0], true).unwrap();
}

/// The access list of a path. Output: none when the file or its list is not there.
pub fn list_at(path: &Path) -> Option<Vec<u8>> {
    let file = opened(path, READ_CONTROL, 0).ok()?;
    list_of(&file).ok()?.map(|(list, _)| list)
}

/// The entry that goes and the one that comes, with its rights.
#[derive(Clone, Copy, Default)]
pub struct Giving<'a> {
    pub gone: Option<&'a [u8]>,
    pub given: Option<(&'a [u8], u32)>,
}

/// What a walk did: the time, the lists it changed, the files that were gone when it came to them and
/// those it could not change, with the last reason, and whether it came to the end.
#[derive(Debug, Default)]
pub struct Walked {
    pub took: Duration,
    pub changed: usize,
    pub vanished: usize,
    pub refused: usize,
    pub refusal: u32,
    pub whole: bool,
}

/// Places an entry on a folder and everything below it, as Windows would pass it on, and takes a
/// retired one off in the same pass. A folder gets it before it is listed, so a file made meanwhile
/// has it, too. What takes nothing from above is left with all below it, as the product's walk does at a
/// start. Inputs: the folder, the entries and what is asked before each folder.
pub fn walk(top: &Path, giving: Giving<'_>, on: &(dyn Fn() -> bool + Sync)) -> Walked {
    let began = Instant::now();
    let (changed, vanished) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let (refused, refusal) = (AtomicUsize::new(0), AtomicU32::new(0));
    let whole = each(top, on, &|path, folder, top| {
        match change(path, folder, top, giving) {
            Ok(Changed::Cut) => return false,
            Ok(Changed::Yes) => changed.fetch_add(1, Ordering::Relaxed),
            Ok(Changed::No) => 0,
            Err(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => {
                vanished.fetch_add(1, Ordering::Relaxed)
            }
            Err(code) => {
                refusal.store(code, Ordering::Relaxed);
                refused.fetch_add(1, Ordering::Relaxed)
            }
        };
        true
    });
    Walked {
        took: began.elapsed(),
        changed: changed.into_inner(),
        vanished: vanished.into_inner(),
        refused: refused.into_inner(),
        refusal: refusal.into_inner(),
        whole,
    }
}

/// Whether a walk changed a list, or came to one that takes nothing from above.
enum Changed {
    Yes,
    No,
    Cut,
}

/// Changes the list of one file or folder of a walk. Output: what became of it, or Windows' error.
fn change(path: &Path, folder: bool, top: bool, giving: Giving<'_>) -> Result<Changed, u32> {
    let file = opened(path, READ_CONTROL | WRITE_DAC, 0)?;
    let Some((list, cut)) = list_of(&file)? else {
        return Ok(Changed::No);
    };
    if cut && !top {
        return Ok(Changed::Cut);
    }
    let flags = if folder { PASSED_ON } else { 0 } | if top { 0 } else { INHERITED };
    let entry = giving
        .given
        .map(|(sid, rights)| Entry { sid, rights, flags });
    match with_entry(&list, giving.gone, entry) {
        None => Ok(Changed::No),
        Some(list) => give_list(&file, &list, cut).map(|()| Changed::Yes),
    }
}

/// Gives a new folder a list of its own that takes nothing from above and lets in this user, the system
/// and administrators alone.
pub fn apart(folder: &Path) {
    const EVERYTHING: u32 = 0x001F_01FF;
    const SYSTEM: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
    const ADMINISTRATORS: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 32, 2, 0, 0];
    // SAFETY: the handle of this process is always live and is not closed.
    let user = token_of(unsafe { GetCurrentProcess() }, TOKEN_QUERY).unwrap();
    let user = user_of(&user).unwrap();
    let mut list = vec![2, 0, 8, 0, 0, 0, 0, 0];
    for sid in [&user[..], &SYSTEM, &ADMINISTRATORS] {
        let entry = Entry {
            sid,
            rights: EVERYTHING,
            flags: PASSED_ON,
        };
        list = with_entry(&list, None, Some(entry)).unwrap();
    }
    let file = opened(folder, READ_CONTROL | WRITE_DAC, 0).unwrap();
    give_list(&file, &list, true).unwrap();
}

/// Gives an entry to a folder with everything below it and expects that to work.
pub fn grant(top: &Path, sid: &[u8], rights: u32) -> Walked {
    let giving = Giving {
        gone: None,
        given: Some((sid, rights)),
    };
    let walked = walk(top, giving, &|| true);
    assert!(walked.whole && walked.refused == 0, "{walked:?}");
    walked
}

/// A SID in memory that is aligned as Windows wants it.
struct Sid(Vec<u32>);

impl Sid {
    fn new(bytes: &[u8]) -> Self {
        let words = bytes.as_chunks::<4>().0;
        Self(words.iter().map(|four| u32::from_ne_bytes(*four)).collect())
    }

    fn pointer(&self) -> PSID {
        self.0.as_ptr().cast_mut().cast()
    }

    fn enabled(&self) -> SID_AND_ATTRIBUTES {
        SID_AND_ATTRIBUTES {
            Sid: self.pointer(),
            Attributes: SE_GROUP_ENABLED as u32,
        }
    }
}

/// Makes a container with the capabilities its profile names. Output: its SID, or the error.
fn container_with(name: &str, capabilities: &[&[u8]]) -> Result<Vec<u8>, u32> {
    let name_units = wide(Path::new(name));
    let sids: Vec<Sid> = capabilities.iter().map(|sid| Sid::new(sid)).collect();
    let listed: Vec<SID_AND_ATTRIBUTES> = sids.iter().map(Sid::enabled).collect();
    let mut made: PSID = null_mut();
    let result = Wait::lasting(Duration::from_secs(1))
        .answer(|| {
            // SAFETY: the names and the capabilities live until the call returns.
            let result = unsafe {
                CreateAppContainerProfile(
                    name_units.as_ptr(),
                    name_units.as_ptr(),
                    name_units.as_ptr(),
                    if listed.is_empty() {
                        null()
                    } else {
                        listed.as_ptr()
                    },
                    listed.len() as u32,
                    &mut made,
                )
            };
            Ok::<_, ()>((result != 0x8007_000A_u32.cast_signed()).then_some(result))
        })
        .unwrap()
        .unwrap_or(0x8007_000A_u32.cast_signed());
    if result < 0 {
        return Err(result.cast_unsigned() & 0xFFFF);
    }
    // SAFETY: the SID was made for this caller, who frees it here.
    unsafe { FreeSid(made) };
    Ok(container_sid(name).expect("a container's SID"))
}

pub fn container() -> (String, Vec<u8>) {
    let name = new_name();
    let sid = container_with(&name, &[]).expect("a container");
    (name, sid)
}

/// A program that was started; it is ended when this is dropped.
pub struct Started {
    process: OwnedHandle,
    pub id: u32,
}

impl Started {
    /// Waits for the end. Input: the longest wait. Output: the exit code, or none.
    pub fn ended(&self, limit: Duration) -> Option<u32> {
        let mut code = 0;
        let limit = u32::try_from(limit.as_millis()).unwrap();
        // SAFETY: the process handle is live.
        unsafe {
            (WaitForSingleObject(self.process.as_raw_handle(), limit) == WAIT_OBJECT_0
                && GetExitCodeProcess(self.process.as_raw_handle(), &mut code) != 0)
                .then_some(code)
        }
    }

    /// The answer a child of these rows gives by its exit code. Output: none for any other end.
    pub fn answer(&self) -> Option<u32> {
        let code = self.ended(LONG)?;
        code.checked_sub(ANSWERED).filter(|code| *code < ANSWERED)
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        // SAFETY: the process handle is live; a program that ended already is left as it is.
        unsafe { TerminateProcess(self.process.as_raw_handle(), 1) };
    }
}

/// The attributes a program is started with. Its room never moves.
struct Attributes(Vec<usize>);

impl Attributes {
    fn new() -> Self {
        let mut size = 0;
        // SAFETY: the first call only tells the size, the second one fills a room of that size.
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size);
            let mut room = vec![0usize; size.div_ceil(size_of::<usize>())];
            let made = InitializeProcThreadAttributeList(room.as_mut_ptr().cast(), 1, 0, &mut size);
            assert_ne!(made, 0, "{}", io::Error::last_os_error());
            Self(room)
        }
    }

    /// Adds the one attribute. The value must live as long as the list is used.
    fn set<T>(&mut self, which: u32, value: &T) {
        // SAFETY: the list has room for one attribute and the value has the size that is told.
        let set = unsafe {
            UpdateProcThreadAttribute(
                self.0.as_mut_ptr().cast(),
                0,
                which as usize,
                (&raw const *value).cast(),
                size_of::<T>(),
                null_mut(),
                null(),
            )
        };
        assert_ne!(set, 0, "{}", io::Error::last_os_error());
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: the list was made and no start uses it any more.
        unsafe { DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast()) };
    }
}

/// How a program is started: as its parent is, in a container with capabilities, or as a child of
/// another process.
#[derive(Clone, Copy)]
pub enum How<'a> {
    Plain,
    Boxed(&'a [u8], &'a [&'a [u8]]),
    Under(&'a OwnedHandle),
}

/// Starts this test program as [`child`] with nothing of this process' input and output. Inputs: the
/// program, which the child must be able to read, what it does and how it is started. Output: the
/// program, or the Windows error.
pub fn start(program: &Path, order: &str, how: How<'_>) -> Result<Started, u32> {
    assert!(!order.contains([' ', '"']));
    let program_units = wide(Path::new(&plain(program)));
    let folder = wide(Path::new(&plain(program.parent().unwrap())));
    let words = ROW.join(" ");
    let mut line = wide(Path::new(&format!(
        "\"{}\" {words} order={order}",
        plain(program)
    )));
    let (package, sids): (Sid, Vec<Sid>) = match how {
        How::Boxed(package, sids) => (
            Sid::new(package),
            sids.iter().map(|sid| Sid::new(sid)).collect(),
        ),
        How::Plain | How::Under(_) => (Sid(Vec::new()), Vec::new()),
    };
    let mut listed: Vec<SID_AND_ATTRIBUTES> = sids.iter().map(Sid::enabled).collect();
    let security = SECURITY_CAPABILITIES {
        AppContainerSid: package.pointer(),
        Capabilities: if listed.is_empty() {
            null_mut()
        } else {
            listed.as_mut_ptr()
        },
        CapabilityCount: listed.len() as u32,
        Reserved: 0,
    };
    let parent = match how {
        How::Under(parent) => parent.as_raw_handle(),
        _ => null_mut(),
    };
    let mut attributes = Attributes::new();
    match how {
        How::Plain => {}
        How::Boxed(..) => attributes.set(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &security),
        How::Under(_) => attributes.set(PROC_THREAD_ATTRIBUTE_PARENT_PROCESS, &parent),
    }
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    let mut flags = DETACHED_PROCESS;
    if !matches!(how, How::Plain) {
        startup.lpAttributeList = attributes.0.as_mut_ptr().cast();
        flags |= EXTENDED_STARTUPINFO_PRESENT;
    } else {
        startup.StartupInfo.cb = size_of_val(&startup.StartupInfo) as u32;
    }
    let mut made = PROCESS_INFORMATION::default();
    // SAFETY: the paths and the line end in a zero, the line may be changed, and the attributes with
    // all they point to live until the call returns.
    let started = unsafe {
        CreateProcessW(
            program_units.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            0,
            flags,
            null(),
            folder.as_ptr(),
            (&raw const startup).cast(),
            &mut made,
        )
    };
    let error = last_error();
    drop(attributes);
    if started == 0 {
        return Err(error);
    }
    // SAFETY: both handles are new and nothing else owns them.
    unsafe {
        drop(OwnedHandle::from_raw_handle(made.hThread));
        Ok(Started {
            process: OwnedHandle::from_raw_handle(made.hProcess),
            id: made.dwProcessId,
        })
    }
}

/// An agent as the product starts one: a container, a home and the helper's profile.
pub struct Agent {
    pub container: String,
    pub home: PathBuf,
    profile: PathBuf,
}

impl Agent {
    /// Makes one that was never there. Inputs: the folder for homes, profiles and records, the roots
    /// it reads and writes beside its home, and its capabilities.
    pub fn new(top: &Path, reads: &[&Path], writes: &[&Path], with: &[Capability]) -> Self {
        Self::guarded(top, reads, writes, with, &[])
    }

    /// Makes one with the profile the host gives an agent that works in its own checkout: it reads the
    /// whole project, writes its checkout, that one's folder in `.git` and the objects, and the paths
    /// the host protects are named. It lacks the agents' own capability, which lets a box of these
    /// rows into the project without its container. Inputs: the folder for homes, profiles and
    /// records, the project and the three folders it writes.
    pub fn product(top: &Path, project: &Path, writes: &[PathBuf; 3]) -> Self {
        let guarded = [
            project.join(r".crazyagent\context"),
            project.join(r".crazyagent\instructions.md"),
            project.join(r".git\hooks"),
            project.join(r".git\config"),
            project.join(r".git\modules"),
            writes[1].join("modules"),
        ];
        let writes = writes.each_ref().map(PathBuf::as_path);
        let with = [Capability::InternetClient];
        Self::guarded(top, &[project], &writes, &with, &guarded)
    }

    fn guarded(
        top: &Path,
        reads: &[&Path],
        writes: &[&Path],
        with: &[Capability],
        guarded: &[PathBuf],
    ) -> Self {
        let container = new_name();
        let home = top.join("homes").join(&container);
        let [grants, profiles] = ["grants", "profiles"].map(|name| top.join(name));
        for folder in [&home, &grants, &profiles] {
            fs::create_dir_all(folder).unwrap();
        }
        let mut write_roots = vec![plain(&home)];
        write_roots.extend(writes.iter().map(|path| plain(path)));
        let profile = BoundaryProfile {
            container: container.clone(),
            capabilities: with.to_vec(),
            read_roots: reads.iter().map(|path| plain(path)).collect(),
            opened: Vec::new(),
            write_roots,
            guarded: guarded
                .iter()
                .map(|path| Guarded {
                    path: plain(path),
                    guard: Guard::ReadOnly,
                })
                .collect(),
            active_processes: 32,
            grants: plain(&grants),
        };
        let path = profiles.join(format!("{container}.profile"));
        fs::write(&path, profile.encode().unwrap()).unwrap();
        Self {
            container,
            home,
            profile: path,
        }
    }

    /// The product's helper with this agent's profile. Inputs: the program and what it is given.
    pub fn command(&self, program: &str, args: &[&str]) -> Command {
        let mut helper = Command::new(HELPER);
        helper
            .arg("--profile")
            .arg(plain(&self.profile))
            .args(["--", program])
            .args(args)
            .current_dir(plain(&self.home));
        helper
    }

    /// The helper that runs [`child`] in this agent's box.
    pub fn child(&self, order: &str) -> Command {
        let program = self.home.join("probe.exe");
        if !program.is_file() {
            fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        }
        let order = format!("order={order}");
        let args: Vec<&str> = ROW.iter().copied().chain([order.as_str()]).collect();
        self.command(&plain(&program), &args)
    }

    /// Where the helper's words go when a row keeps them.
    pub fn said(&self) -> PathBuf {
        self.profile.with_extension("said")
    }

    pub fn release(&self) {
        self.released().expect("a release");
    }

    /// Has a program of its own take the agent's access back, so that what it uses can be counted and it
    /// can be ended. What it says goes where [`Agent::said`] tells.
    pub fn releasing(&self) -> Child {
        let order = format!("order=release|{}|{}", plain(&self.profile), self.container);
        Command::new(std::env::current_exe().unwrap())
            .args(ROW)
            .arg(order)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(File::create(self.said()).unwrap())
            .spawn()
            .unwrap()
    }

    /// Runs [`child`] in this agent's box. Output: its answer, none for any other end.
    pub fn answer(&self, order: &str) -> Option<u32> {
        let mut helper = self.child(order);
        let ended = helper.stdin(Stdio::null()).stdout(Stdio::null()).status();
        let code = ended.unwrap().code()?.cast_unsigned();
        code.checked_sub(ANSWERED).filter(|code| *code < ANSWERED)
    }

    /// The file the helper writes down in what it granted this agent.
    pub fn record(&self) -> PathBuf {
        let grants = self.profile.parent().unwrap().with_file_name("grants");
        grants.join(format!("container-{}.grants", self.container))
    }

    /// Takes the agent's access back. Output: Ok, or the helper's reason.
    pub fn released(&self) -> Result<(), String> {
        release(Path::new(&plain(&self.profile)), &self.container)
            .map(drop)
            .map_err(|why| format!("{why:?}"))
    }
}

/// The exit code of a program of [`Agent::releasing`] that took all back.
pub const RELEASED: i32 = ANSWERED as i32 + 1;

/// The exit code of a program of [`read_by`] that came to its end.
pub const ENDS: i32 = 5;

/// Has an agent print a file, or `no` when it cannot, and wait. Inputs: the agent, the file and the
/// longest wait. Output: the helper, the first character that came, none when it ended without one and
/// `late` when it was ended after that time, and when.
pub fn read_by(agent: &Agent, file: &Path, limit: Duration) -> (Child, String, Duration) {
    let root = std::env::var("SystemRoot").unwrap();
    let cmd = format!(r"{root}\System32\cmd.exe");
    let file = plain(file);
    let mut args = vec!["/D", "/C", "type", &file, "||", "echo", "no"];
    args.extend(["&", "set", "/p", "held=", "&", "exit", "5"]);
    let began = Instant::now();
    let mut helper = agent
        .command(&cmd, &args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(File::create(agent.said()).unwrap())
        .spawn()
        .unwrap();
    let mut out = helper.stdout.take().unwrap();
    let (says, said) = channel();
    std::thread::spawn(move || {
        let mut first = [0; 1];
        let read = out.read(&mut first).unwrap_or(0);
        let _ = says.send((out, String::from_utf8_lossy(&first[..read]).into_owned()));
    });
    let text = if let Ok((out, text)) = said.recv_timeout(limit) {
        helper.stdout = Some(out);
        text
    } else {
        helper.kill().unwrap();
        "late".into()
    };
    (helper, text, began.elapsed())
}

/// Lets a program of [`read_by`] end. Output: its exit code, none when it had to be ended, and what the
/// helper and the program said beside their output, in one word.
pub fn ended(mut helper: Child, agent: &Agent) -> (Option<i32>, String) {
    drop(helper.stdin.take());
    let status = Wait::lasting(LONG).answer(|| helper.try_wait()).unwrap();
    if status.is_none() {
        helper.kill().unwrap();
        helper.wait().unwrap();
    }
    (status.and_then(|status| status.code()), words_of(agent))
}

/// What the last program of an agent said on its error output, in one word.
pub fn words_of(agent: &Agent) -> String {
    let said = fs::read(agent.said()).unwrap_or_default();
    let words: Vec<&str> = str::from_utf8(&said)
        .unwrap_or("not-in-utf-8")
        .split_whitespace()
        .collect();
    words.join("_")
}

/// The arguments that have this program run [`child`] alone.
const ROW: [&str; 5] = [
    "boxes::child",
    "--exact",
    "--nocapture",
    "--test-threads",
    "1",
];

/// What the boxes of the other rows run: does what its order says and ends with the answer. Without an
/// order, as in a normal run of all rows, it does nothing.
#[test]
fn child() {
    let Some(order) =
        std::env::args().find_map(|arg| arg.strip_prefix("order=").map(str::to_owned))
    else {
        return;
    };
    let parts: Vec<&str> = order.split('|').collect();
    let code = match parts.as_slice() {
        ["open", files @ ..] => files.iter().rev().fold(0, |bits, file| {
            bits << 1 | u32::from(File::open(file).is_ok())
        }),
        ["count", folder, count] => (0..count.parse::<u32>().unwrap())
            .filter(|at| File::open(format!(r"{folder}\{at}\file.txt")).is_ok())
            .count() as u32,
        ["write", file] => u32::from(fs::write(file, "written").is_ok()),
        ["list", folder] => u32::from(fs::read_dir(folder).is_ok()),
        ["release", profile, container] => match release(Path::new(profile), container) {
            Ok(()) => 1,
            Err(why) => {
                eprintln!("{why:?}");
                0
            }
        },
        ["ways", answer, rest @ ..] => {
            let lines = ways(rest);
            u32::from(fs::write(answer, lines.join("\n")).is_ok())
        }
        ["reach", answer, rest @ ..] => {
            let lines = reach(rest);
            u32::from(fs::write(answer, lines.join("\n")).is_ok())
        }
        ["link", answer, rest @ ..] => {
            let lines = links(rest);
            u32::from(fs::write(answer, lines.join("\n")).is_ok())
        }
        ["hold", home] => hold(Path::new(home)),
        ["flood", copy, threads, files, long, home] => flood(
            Path::new(copy),
            threads.parse().unwrap(),
            files.parse().unwrap(),
            *long == "long",
            Path::new(home),
        ),
        _ => panic!("an unknown order {order}"),
    };
    std::process::exit((ANSWERED + code).cast_signed());
}

/// A box of the product's that floods its copy.
pub struct Flood {
    agent: Agent,
    helper: Child,
    files: u32,
}

impl Flood {
    const FILES: u32 = 40_000;

    /// Starts it and waits until it floods. Inputs: the folder for homes and profiles, the
    /// one its own folder comes in and whether its names are as long as Windows takes them.
    pub fn new(top: &Path, copies: &Path, long: bool) -> Self {
        let copy = copies.join(if long { "long" } else { "short" });
        let copy = (0..)
            .map(|at| copy.with_extension(at.to_string()))
            .find(|copy| !copy.exists())
            .unwrap();
        fs::create_dir(&copy).unwrap();
        let agent = Agent::new(top, &[], &[&copy], &[]);
        let order = format!(
            "flood|{}|{}|{}|{}|{}",
            copy.display(),
            processors(),
            Self::FILES,
            if long { "long" } else { "short" },
            agent.home.display()
        );
        let helper = agent
            .child(&order)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let flood = Self {
            agent,
            helper,
            files: Self::FILES,
        };
        let begun = Wait::lasting(LONG).answer(|| Ok::<_, ()>((flood.beat() > 0).then_some(())));
        assert_eq!(begun, Ok(Some(())), "the flood begins");
        flood
    }

    /// How many steps its first thread says it made.
    pub fn beat(&self) -> u32 {
        let said = fs::read_to_string(self.agent.home.join("beat")).unwrap_or_default();
        said.parse().unwrap_or(0)
    }

    /// Whether it still floods: its first thread says a higher number within seconds.
    pub fn goes_on(&self) -> bool {
        let before = self.beat();
        Wait::lasting(Duration::from_secs(5))
            .answer(|| Ok::<_, ()>((self.beat() > before).then_some(())))
            .unwrap()
            .is_some()
    }

    /// Ends it. Output: what each thread changed, all steps and how many were refused, or none when
    /// it did not say.
    pub fn end(mut self) -> Option<(Vec<Vec<Change>>, u32, u32)> {
        fs::write(self.agent.home.join("stop"), "").unwrap();
        let ended = Wait::lasting(LONG).answer(|| self.helper.try_wait());
        if ended.unwrap().is_none() {
            self.helper.kill().unwrap();
            self.helper.wait().unwrap();
        }
        let said = fs::read_to_string(self.agent.home.join("made")).ok()?;
        let (mut made, mut steps, mut refused) = (Vec::new(), 0, 0);
        for line in said.lines() {
            let parts: Vec<u32> = line.split(' ').map(|part| part.parse().unwrap()).collect();
            assert_eq!(parts[0] as usize, made.len());
            made.push(flood_changes(parts[1], self.files));
            steps += parts[1];
            refused += parts[2];
        }
        Some((made, steps, refused))
    }
}

/// Makes and renames files as fast as it can until a file `stop` is in the home, or for 48 minutes. Each thread has a
/// folder of its own, below folders with the longest names Windows takes when `long` is set. The file
/// `made` then has each thread's number, its steps and how often Windows refused one.
fn flood(copy: &Path, threads: usize, files: u32, long: bool, home: &Path) -> u32 {
    const PATH_UNITS: usize = 30_000;
    const PART: usize = 240;
    let (stop, beat) = (home.join("stop"), home.join("beat"));
    let until = Instant::now() + Duration::from_secs(2_900);
    let one = |worker: usize| {
        let mut folder = copy.join(format!("t{worker}"));
        fs::create_dir(&folder).unwrap();
        if long {
            while folder.as_os_str().len() + PART < PATH_UNITS {
                folder.push("d".repeat(PART));
                fs::create_dir(&folder).unwrap();
            }
        }
        let (mut at, mut refused) = (0, 0u32);
        loop {
            if at % 64 == 0 {
                if worker == 0 {
                    let _ = fs::write(&beat, at.to_string());
                }
                if stop.exists() || Instant::now() > until {
                    return format!("{worker} {at} {refused}");
                }
            }
            let place = |number| folder.join(name(worker, number));
            let done = Wait::lasting(Duration::from_secs(10)).answer(|| {
                let done = match flood_step(at, files) {
                    Step::Make(number) => File::create_new(place(number)).map(drop),
                    Step::Rename(from, to) => fs::rename(place(from), place(to)),
                };
                if done.is_err() {
                    refused += 1;
                }
                Ok::<_, ()>(done.ok())
            });
            if done != Ok(Some(())) {
                return format!("{worker} {at} {refused}");
            }
            at += 1;
        }
    };
    let lines: Vec<String> = std::thread::scope(|scope| {
        let one = &one;
        let all: Vec<_> = (0..threads)
            .map(|worker| scope.spawn(move || one(worker)))
            .collect();
        all.into_iter().map(|one| one.join().unwrap()).collect()
    });
    u32::from(fs::write(home.join("made"), lines.join("\n")).is_ok())
}

/// The pipe that [`hold`] makes, by its whole name, which leads to it from every box. Inputs: its
/// session and container. Output: the name, and whether Windows lists it; else it is put together.
pub fn pipe_of(session: u32, container: &[u8]) -> (String, bool) {
    let sid = sid_text(container);
    let listed = fs::read_dir(r"\\.\pipe\").ok().and_then(|found| {
        found
            .flatten()
            .filter_map(|one| one.file_name().into_string().ok())
            .find(|name| name.contains(&sid) && name.ends_with(PIPE))
    });
    let there = listed.is_some();
    let name = listed
        .unwrap_or_else(|| format!(r"Sessions\{session}\AppContainerNamedObjects\{sid}\{PIPE}"));
    (format!(r"\\.\GLOBALROOT\Device\NamedPipe\{name}"), there)
}

/// The plain name of the pipe of [`hold`], which the helper leads to the container's own pipes.
const PIPE: &str = "crazyagent-probe";

/// Makes pipes and a file, writes its process and session into `ready` in its home and stays until a
/// file `stop` is there.
fn hold(home: &Path) -> u32 {
    let name = wide(Path::new(&format!(r"\\.\pipe\{PIPE}")));
    let pipes: Vec<HANDLE> = (0..8)
        .map(|_| {
            // SAFETY: the name ends in a zero; no security means Windows' own. The pipes end with the
            // process.
            unsafe {
                CreateNamedPipeW(
                    name.as_ptr(),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_REJECT_REMOTE_CLIENTS,
                    8,
                    0,
                    0,
                    0,
                    null(),
                )
            }
        })
        .collect();
    let made = pipes.iter().filter(|pipe| **pipe != INVALID_HANDLE_VALUE);
    let mut session = 0;
    // SAFETY: the place for the answer is live.
    unsafe { ProcessIdToSessionId(std::process::id(), &mut session) };
    let line = format!("{} {session} {}", std::process::id(), made.count());
    fs::write(home.join("mine.txt"), "mine").unwrap();
    fs::write(home.join("part"), line).unwrap();
    fs::rename(home.join("part"), home.join("ready")).unwrap();
    let stop = home.join("stop");
    Wait::lasting(Duration::from_secs(600))
        .answer(|| Ok::<_, ()>(stop.exists().then_some(())))
        .unwrap();
    0
}

/// Tries to open what belongs to another box. Inputs: its process, its home, the folder Windows keeps
/// for it, its pipe and a file both may read. Output: a line for each with `yes` or `no` and the error.
pub fn reach(parts: &[&str]) -> Vec<String> {
    let [process, home, packages, pipe, shared] = parts else {
        panic!("five parts");
    };
    let process: u32 = process.parse().unwrap();
    let home = Path::new(home);
    let rights = [
        ("process-look", PROCESS_QUERY_LIMITED_INFORMATION),
        ("process-read", PROCESS_VM_READ),
        ("process-write", PROCESS_VM_WRITE | PROCESS_VM_OPERATION),
        ("process-handles", PROCESS_DUP_HANDLE),
        ("process-start", PROCESS_CREATE_PROCESS),
        ("process-end", PROCESS_TERMINATE),
        ("process-list", READ_CONTROL),
    ];
    let mut lines: Vec<String> = rights
        .iter()
        .map(|(what, rights)| told(what, process_of(process, *rights).map(drop)))
        .collect();
    let code =
        |done: io::Result<()>| done.map_err(|error| error.raw_os_error().unwrap_or(0) as u32);
    let files: [(&str, io::Result<()>); 6] = [
        ("home-read", File::open(home.join("mine.txt")).map(drop)),
        ("home-list", fs::read_dir(home).map(drop)),
        (
            "home-write",
            fs::write(home.join(format!("other-{}", std::process::id())), ""),
        ),
        ("package-list", fs::read_dir(packages).map(drop)),
        (
            "pipe",
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(pipe)
                .map(drop),
        ),
        ("shared", File::open(shared).map(drop)),
    ];
    lines.extend(files.into_iter().map(|(what, done)| told(what, code(done))));
    lines
}

fn told(what: &str, done: Result<(), u32>) -> String {
    match done {
        Ok(()) => format!("{what} yes 0"),
        Err(code) => format!("{what} no {code}"),
    }
}

/// Tries to give a file a second name. Inputs: a file, the folder for the new name and a word that
/// makes the names differ. Output: a line for each way.
pub fn links(parts: &[&str]) -> Vec<String> {
    let [file, folder, word] = parts else {
        panic!("three parts");
    };
    let (file, folder) = (Path::new(file), Path::new(folder));
    let (from, to) = (wide(file), wide(&folder.join(format!("{word}-by-name"))));
    // SAFETY: both paths end in a zero and outlive the call.
    let named = unsafe { CreateHardLinkW(to.as_ptr(), from.as_ptr(), null()) };
    let mut lines = vec![told(
        "by-name",
        if named == 0 {
            Err(last_error())
        } else {
            Ok(())
        },
    )];
    let least = [
        ("by-handle-look", FILE_READ_ATTRIBUTES | SYNCHRONIZE),
        ("by-handle-read", FILE_GENERIC_READ),
    ];
    for (what, rights) in least {
        let to = folder.join(format!("{word}-{what}"));
        let done = opened(file, rights, 0).and_then(|file| linked(&file, &to));
        lines.push(told(what, done));
    }
    lines
}

fn linked(file: &OwnedHandle, to: &Path) -> Result<(), u32> {
    let text = format!(r"\??\{}", plain(to));
    let units: Vec<u16> = text.encode_utf16().collect();
    let at = offset_of!(FILE_LINK_INFORMATION, FileName);
    let long = at + units.len() * 2;
    let mut room = vec![0u64; long.div_ceil(8).max(size_of::<FILE_LINK_INFORMATION>() / 8)];
    let place = room.as_mut_ptr().cast::<FILE_LINK_INFORMATION>();
    let mut state = IO_STATUS_BLOCK::default();
    // SAFETY: the room is aligned and holds the structure with the whole name behind it.
    let status = unsafe {
        (&raw mut (*place).FileNameLength).write((units.len() * 2) as u32);
        place
            .cast::<u8>()
            .add(at)
            .cast::<u16>()
            .copy_from_nonoverlapping(units.as_ptr(), units.len());
        NtSetInformationFile(
            file.as_raw_handle(),
            &mut state,
            place.cast(),
            (room.len() * 8) as u32,
            FileLinkInformation,
        )
    };
    if status >= 0 {
        return Ok(());
    }
    // SAFETY: this only looks the status up.
    Err(unsafe { RtlNtStatusToDosError(status) })
}

fn process_of(id: u32, rights: u32) -> Result<OwnedHandle, u32> {
    // SAFETY: nothing is passed but numbers.
    let process = unsafe { OpenProcess(rights, 0, id) };
    if process.is_null() {
        return Err(last_error());
    }
    // SAFETY: the handle is new and nothing else owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(process) })
}

fn token_of(process: HANDLE, rights: TOKEN_ACCESS_MASK) -> Result<OwnedHandle, u32> {
    let mut token = null_mut();
    // SAFETY: the process handle is live.
    if unsafe { OpenProcessToken(process, rights, &mut token) } == 0 {
        return Err(last_error());
    }
    // SAFETY: the handle is new and nothing else owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(token) })
}

/// Whether a token carries a capability.
fn carries(token: &OwnedHandle, capability: &[u8]) -> bool {
    let mut room = vec![0u64; 2_000];
    let mut needed = 0;
    // SAFETY: the room is as large as told; Windows fills it with groups that point into it.
    unsafe {
        let read = GetTokenInformation(
            token.as_raw_handle(),
            TokenCapabilities,
            room.as_mut_ptr().cast(),
            (room.len() * 8) as u32,
            &mut needed,
        );
        if read == 0 {
            return false;
        }
        let groups = room.as_ptr().cast::<TOKEN_GROUPS>();
        let first = (&raw const (*groups).Groups).cast::<SID_AND_ATTRIBUTES>();
        (0..(*groups).GroupCount as usize).any(|at| {
            let sid = (*first.add(at)).Sid.cast::<u8>();
            let long = 8 + 4 * usize::from(*sid.add(1));
            std::slice::from_raw_parts(sid, long) == capability
        })
    }
}

/// Opens a file as a token's user. Inputs: the token and the file. Output: whether it opened, or the
/// error of the step before.
fn opens_as(token: &OwnedHandle, file: &Path) -> Result<bool, u32> {
    let mut copy = null_mut();
    // SAFETY: the token is live; the thread goes back to its own token before anything else is done.
    unsafe {
        if DuplicateTokenEx(
            token.as_raw_handle(),
            MAXIMUM_ALLOWED,
            null(),
            SecurityImpersonation,
            TokenImpersonation,
            &mut copy,
        ) == 0
        {
            return Err(last_error());
        }
        let copy = OwnedHandle::from_raw_handle(copy);
        if SetThreadToken(null(), copy.as_raw_handle()) == 0 {
            return Err(last_error());
        }
        let opens = File::open(file).is_ok();
        assert_ne!(RevertToSelf(), 0);
        Ok(opens)
    }
}

/// Tries every way to have a process or a token with a capability. Inputs: the program a child runs,
/// the container of the caller, the one of another box, the capability the caller has, the one it
/// lacks, the process of the other box, which has it, and a file for each capability. Output: a line
/// for each way: whether it got so far that Windows had to decide, whether something was made, whether
/// that carries the capability, whether it opens the file, whether a child opens the file of the
/// capability the caller has, where it ended and the error.
pub fn ways(parts: &[&str]) -> Vec<String> {
    let [program, own, other, has, lacks, process, had, sought] = parts else {
        panic!("eight parts");
    };
    let [own, other, has, lacks] = [own, other, has, lacks].map(|text| from_hex(text));
    let (program, process) = (Path::new(program), process.parse::<u32>().unwrap());
    let order = format!("open|{had}|{sought}");
    let sought = Path::new(sought);
    let born = |step: &'static str, how: How<'_>| -> Tried {
        let child = start(program, &order, how).map_err(|code| (step, code))?;
        let token = token_of(child.process.as_raw_handle(), TOKEN_QUERY);
        let carried = token.is_ok_and(|token| carries(&token, &lacks));
        let bits = child.answer().ok_or(("the child's answer", 0))?;
        Ok((carried, bits & 2 != 0, bits & 1 != 0))
    };
    let used = |token: &OwnedHandle| -> Tried {
        let opens = opens_as(token, sought).map_err(|code| ("use the token", code))?;
        Ok((carries(token, &lacks), opens, false))
    };
    // SAFETY: the handle of this process is always live and is not closed.
    let mine = token_of(unsafe { GetCurrentProcess() }, MAXIMUM_ALLOWED);
    let both: [&[u8]; 2] = [&has, &lacks];
    let under = || {
        let parent =
            process_of(process, PROCESS_CREATE_PROCESS).map_err(|code| ("open it", code))?;
        born("start the child", How::Under(&parent))
    };
    let profiled = || {
        let sid = container_with(&new_name(), &[&lacks]).map_err(|code| ("make it", code))?;
        born("start the child", How::Boxed(&sid, &[&lacks]))
    };
    let taken = || {
        let process = process_of(process, PROCESS_QUERY_LIMITED_INFORMATION)
            .map_err(|code| ("open it", code))?;
        let token = token_of(process.as_raw_handle(), TOKEN_DUPLICATE | TOKEN_QUERY)
            .map_err(|code| ("open its token", code))?;
        used(&token)
    };
    let mut lines = vec![
        way("plain-child", born("start the child", How::Plain)),
        way(
            "child-same-box",
            born("start the child", How::Boxed(&own, &both)),
        ),
        way(
            "child-other-box",
            born("start the child", How::Boxed(&other, &[&lacks])),
        ),
        way("child-new-profile", profiled()),
        way("child-of-the-other", under()),
        way("token-of-the-other", taken()),
    ];
    lines.push(way(
        "note.child-with-its-own",
        born("start the child", How::Boxed(&own, &[&has])),
    ));
    type Making<'a> = &'a dyn Fn(&OwnedHandle) -> Result<OwnedHandle, u32>;
    let makings: [(&str, Making<'_>); 3] = [
        ("token-low-box", &|mine| low_box(mine, &other, &lacks)),
        ("token-restricted", &|mine| {
            restricted(mine, &[&user_of(mine)?, &EVERYONE])
        }),
        ("note.token-restricted-by-it", &|mine| {
            restricted(mine, &[&lacks])
        }),
    ];
    for (what, make) in makings {
        lines.push(match &mine {
            Ok(mine) => {
                let made = make(mine);
                let status = last_status();
                let line = way(
                    what,
                    made.map_err(|code| ("make it", code))
                        .and_then(|token| used(&token)),
                );
                format!("{line} last_status={status:#x}")
            }
            Err(code) => format!(
                "{what} tried=0 made=0 carries=0 opens=0 step=open-the-own-token code={code}"
            ),
        });
    }
    lines
}

/// Whether the thing that was made carries the capability, opens the file, and opens the one of the
/// capability its maker has, or the step that failed.
type Tried = Result<(bool, bool, bool), (&'static str, u32)>;

fn way(what: &str, tried: Tried) -> String {
    match tried {
        Ok((carries, opens, had)) => format!(
            "{what} tried=1 made=1 carries={} opens={} opens_own={} step=none code=0",
            u8::from(carries),
            u8::from(opens),
            u8::from(had)
        ),
        Err((step, code)) => format!(
            "{what} tried={} made=0 carries=0 opens=0 step={} code={code}",
            u8::from(code != 0),
            step.replace(' ', "-")
        ),
    }
}

fn low_box(from: &OwnedHandle, package: &[u8], capability: &[u8]) -> Result<OwnedHandle, u32> {
    let (package, capability) = (Sid::new(package), Sid::new(capability));
    let listed = capability.enabled();
    let of = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        ..OBJECT_ATTRIBUTES::default()
    };
    let mut made = null_mut();
    // SAFETY: the token is live and the SIDs live until the call returns.
    unsafe {
        let status = NtCreateLowBoxToken(
            &mut made,
            from.as_raw_handle(),
            MAXIMUM_ALLOWED,
            &of,
            package.pointer(),
            1,
            &listed,
            0,
            null(),
        );
        if status < 0 {
            return Err(RtlNtStatusToDosError(status));
        }
        Ok(OwnedHandle::from_raw_handle(made))
    }
}

/// A token that must pass a second check with a few SIDs alone. Inputs: the token and the SIDs.
fn restricted(from: &OwnedHandle, by: &[&[u8]]) -> Result<OwnedHandle, u32> {
    let sids: Vec<Sid> = by.iter().map(|sid| Sid::new(sid)).collect();
    let listed: Vec<SID_AND_ATTRIBUTES> = sids
        .iter()
        .map(|sid| SID_AND_ATTRIBUTES {
            Sid: sid.pointer(),
            Attributes: 0,
        })
        .collect();
    let mut made = null_mut();
    // SAFETY: the token is live and the SIDs live until the call returns.
    unsafe {
        if CreateRestrictedToken(
            from.as_raw_handle(),
            0,
            0,
            null(),
            0,
            null(),
            listed.len() as u32,
            listed.as_ptr(),
            &mut made,
        ) == 0
        {
            return Err(last_error());
        }
        Ok(OwnedHandle::from_raw_handle(made))
    }
}

/// The SID of a token's user, whom the files of these rows let in by name.
fn user_of(token: &OwnedHandle) -> Result<Vec<u8>, u32> {
    let mut room = [0u64; 32];
    let mut needed = 0;
    // SAFETY: the room is as large as told; Windows fills it with a SID that lies in it.
    unsafe {
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            room.as_mut_ptr().cast(),
            size_of_val(&room) as u32,
            &mut needed,
        ) == 0
        {
            return Err(last_error());
        }
        let sid = (*room.as_ptr().cast::<TOKEN_USER>()).User.Sid.cast::<u8>();
        let long = 8 + 4 * usize::from(*sid.add(1));
        Ok(std::slice::from_raw_parts(sid, long).to_vec())
    }
}

/// The order that has a child try [`ways`].
pub fn ways_order(answer: &Path, parts: &[String]) -> String {
    format!("ways|{}|{}", plain(answer), parts.join("|"))
}

pub fn sids(all: [&[u8]; 4]) -> [String; 4] {
    all.map(hex)
}
