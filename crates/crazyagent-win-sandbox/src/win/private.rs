use super::acl::{ACL_BYTES_MAX, Local};
use super::bounded::{ANSWER_WAIT, BETWEEN, waits};
use super::file_id::id;
pub use super::file_id::same;
use super::owner::{sid_bytes, user_sid as token_user};
use super::{Words, final_name, last_error};
use crate::dacl::{inherited_label, label, trusted_owner};
use crate::private::{
    Facts, Store, judge, judge_folder, judge_store_before_label, label_list, list,
    secret_file_label, uninherited,
};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::Path;
use std::time::Instant;
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_COMPLETE_IF_OPLOCKED, FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE,
    FILE_OPEN, FILE_OPEN_FOR_BACKUP_INTENT, FILE_OPEN_NO_RECALL, FILE_OPEN_REPARSE_POINT,
    FILE_RENAME_INFORMATION, FILE_RENAME_POSIX_SEMANTICS, FILE_RENAME_REPLACE_IF_EXISTS,
    FILE_SYNCHRONOUS_IO_NONALERT, FileRenameInformationEx, NtCreateFile, NtSetInformationFile,
};
use windows_sys::Win32::Foundation::RtlNtStatusToDosError;
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_HANDLE_EOF, ERROR_LOCK_VIOLATION, ERROR_MORE_DATA,
    ERROR_NO_MORE_FILES, ERROR_SUCCESS, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE,
    NTSTATUS, OBJ_CASE_INSENSITIVE, STATUS_DELETE_PENDING, STATUS_FILE_DELETED,
    STATUS_OBJECT_NAME_NOT_FOUND, STATUS_OBJECT_PATH_NOT_FOUND, STATUS_OPLOCK_BREAK_IN_PROGRESS,
    STATUS_SHARING_VIOLATION, UNICODE_STRING,
};
use windows_sys::Win32::Security::Authorization::{
    GetSecurityInfo, SE_FILE_OBJECT, SetSecurityInfo,
};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, InitializeSecurityDescriptor, LABEL_SECURITY_INFORMATION,
    OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SE_DACL_PROTECTED, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, SetSecurityDescriptorControl,
    SetSecurityDescriptorDacl, SetSecurityDescriptorOwner, SetSecurityDescriptorSacl,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CREATE_NEW, CreateDirectoryW, CreateFileW, DELETE, FILE_ADD_FILE,
    FILE_ADD_SUBDIRECTORY, FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN,
    FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, FILE_ATTRIBUTE_OFFLINE,
    FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM, FILE_ATTRIBUTE_TAG_INFO, FILE_BASIC_INFO,
    FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO_EX,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_FULL_DIR_INFO,
    FILE_INFO_BY_HANDLE_CLASS, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_READ_DATA,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO, FILE_STREAM_INFO,
    FILE_TRAVERSE, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FileAttributeTagInfo, FileBasicInfo,
    FileDispositionInfoEx, FileFullDirectoryInfo, FileFullDirectoryRestartInfo, FileStandardInfo,
    FileStreamInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
    LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx, OPEN_EXISTING, READ_CONTROL,
    SYNCHRONIZE, SetFileInformationByHandle, UnlockFileEx, WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::IO::{IO_STATUS_BLOCK, OVERLAPPED};
use windows_sys::Win32::System::SystemServices::SECURITY_DESCRIPTOR_REVISION;

const REMOTE_PREFIX: &str = r"\Device\Mup\";

/// The engine's own user SID, read from its process token. Output: the SID bytes, or the
/// Windows error.
pub fn user_sid() -> io::Result<Vec<u8>> {
    token_user().map_err(code)
}

/// Opens the private folder at `path`, creating it first when it is missing with the user
/// as owner and the protected list of [`list`], so no entry from the folder above is ever on
/// it. The handle lists the folder, so Windows counts it in sharing, and does not share
/// delete, so the folder cannot be renamed while it is held. Input: the absolute path.
/// Output: the held folder, or why it is not private.
pub fn dir(path: &Path) -> io::Result<File> {
    made_dir(path, None, false, 0)
}

/// Makes the private folder at `path` as [`dir`] does, but only when nothing is there yet:
/// an entry already at the path is `AlreadyExists` and is never adopted, the twin of a Unix
/// `mkdirat` (rv-sec3 #716 C2). Input: the absolute path. Output: the held new folder, or
/// the error.
pub fn new_dir(path: &Path) -> io::Result<File> {
    made_dir(path, None, true, 0)
}

/// Opens the private folder at `path` as [`dir`] holds one, but never creates it: a missing
/// folder is `NotFound`, the twin of a Unix `open(O_DIRECTORY | O_NOFOLLOW)`, so a caller
/// that only opens never makes a folder in a race. Input: the absolute path. Output: the
/// held folder, or why it is missing or not private.
pub fn open_dir(path: &Path) -> io::Result<File> {
    opened_dir(path, 0)
}

/// The work of [`open_dir`] and of [`dir_deletable`] without `create`. Inputs: the absolute
/// path and the access added to listing, read-control and attributes. Output: the held
/// folder, or why it is missing or not private.
fn opened_dir(path: &Path, extra: u32) -> io::Result<File> {
    assert!(extra == 0 || extra == DELETE);
    let user = user_sid()?;
    let name = wide_path(path)?;
    let folder = open(
        &name,
        FILE_LIST_DIRECTORY | READ_CONTROL | FILE_READ_ATTRIBUTES | extra,
        OPEN_EXISTING,
        FILE_FLAG_BACKUP_SEMANTICS,
        None,
    )?;
    private_as(&folder, &user, true)?;
    Ok(folder)
}

/// Holds the private folder at `path` as [`new_dir`] makes one (`create`) or [`open_dir`]
/// opens one, its handle also carrying delete access, so the holder renames it through that
/// handle with [`rename`] (DESIGN-0601 R4); delete is never shared. Inputs: the absolute
/// path and whether to create. Output: the held folder, or the error.
pub fn dir_deletable(path: &Path, create: bool) -> io::Result<File> {
    if create {
        made_dir(path, None, true, DELETE)
    } else {
        opened_dir(path, DELETE)
    }
}

/// Opens a secret store folder or the database folder at `path` as [`dir`] does, with that
/// store's label of [`label_list`]: a new folder is made with it, and one already there
/// takes it once judged private, whatever made it first (#524 r3, leader 06:32), an earlier
/// build's weaker label included, and so do the files in it (V244-WIN-STORE-LABEL-NX).
/// Inputs: the absolute path and the store. Output: the held folder, or why it is not private.
pub fn store_dir(path: &Path, store: Store) -> io::Result<File> {
    made_dir(path, Some(store), false, 0)
}

/// The work of [`dir`] and [`store_dir`]: creates the folder when missing, with the store's
/// label when one is named, then opens it. A store folder is judged by
/// [`judge_store_before_label`] and given its label before the full judge. Inputs: the
/// absolute path, the store, if any, whether an entry already there is refused, and the
/// access added to the held handle. Output: the held folder, or why it is not private.
fn made_dir(path: &Path, store: Option<Store>, fresh: bool, extra: u32) -> io::Result<File> {
    assert!(!fresh || store.is_none());
    assert!(extra == 0 || (extra == DELETE && fresh));
    let user = user_sid()?;
    let name = wide_path(path)?;
    let mut planned = Planned::new(&user, &list(&user, true), store.map(label_list))?;
    let attributes = planned.attributes();
    if unsafe { CreateDirectoryW(name.as_ptr(), &attributes) } == 0 {
        let error = last_error();
        if fresh || error != ERROR_ALREADY_EXISTS {
            return Err(code(error));
        }
    }
    let relabel = if store.is_some() { WRITE_OWNER } else { 0 };
    let folder = open(
        &name,
        FILE_LIST_DIRECTORY | READ_CONTROL | FILE_READ_ATTRIBUTES | relabel | extra,
        OPEN_EXISTING,
        FILE_FLAG_BACKUP_SEMANTICS,
        None,
    )?;
    if let Some(store) = store {
        judge_store_before_label(&shaped(&folder, true)?, &user).map_err(refused)?;
        store_labelled(&folder, store)?;
    }
    private_as(&folder, &user, true)?;
    Ok(folder)
}

/// Gives a store folder its store's label, which Windows passes to what it holds, when the one
/// it carries reads otherwise, as on a folder made before the store was labelled. Called only
/// on a folder [`judge_store_before_label`] passed; medium is the engine's own level, so no
/// privilege is needed, and only the label part of the system list changes. Inputs: the held
/// folder, opened with WRITE_OWNER, and the store. Output: Ok, or the Windows error.
fn store_labelled(folder: &File, store: Store) -> io::Result<()> {
    let wanted = label_list(store);
    let readings = |sacl: &[u8]| (label(sacl), inherited_label(sacl));
    let held = security(folder)?.label;
    if held.as_deref().map(readings) == Some(readings(wanted.as_slice())) {
        return Ok(());
    }
    let words = Words::from_bytes(&wanted);
    let status = unsafe {
        SetSecurityInfo(
            folder.as_raw_handle(),
            SE_FILE_OBJECT,
            LABEL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
            words.words.as_ptr().cast(),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(code(status));
    }
    Ok(())
}

/// Makes an empty folder of this user private again, the twin of a Unix chmod to 0700: opened
/// as itself, it must be local, trusted-owned and empty, as files in it would keep their own
/// lists; nothing changes unless it is. Its list becomes [`list`]'s, judged as [`dir`]
/// judges. Input: the absolute path. Output: the held folder, or why it was refused.
pub fn repair(path: &Path) -> io::Result<File> {
    let user = user_sid()?;
    let name = wide_path(path)?;
    let folder = open(
        &name,
        FILE_LIST_DIRECTORY | READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES,
        OPEN_EXISTING,
        FILE_FLAG_BACKUP_SEMANTICS,
        None,
    )?;
    let (facts, attributes) = read(&folder)?;
    if attributes & FILE_ATTRIBUTE_DIRECTORY == 0
        || facts.reparse
        || facts.remote
        || !trusted_owner(&facts.owner, &user)
    {
        return Err(refused("only a local folder of this user is made private"));
    }
    if holds_entries(&folder)? {
        return Err(refused(
            "a folder that already holds files is not made private, as they keep their own lists",
        ));
    }
    let wanted = Words::from_bytes(&list(&user, true));
    let status = unsafe {
        SetSecurityInfo(
            folder.as_raw_handle(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            wanted.words.as_ptr().cast(),
            std::ptr::null(),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(code(status));
    }
    private_as(&folder, &user, true)?;
    if holds_entries(&folder)? {
        return Err(refused(
            "a file appeared in a folder while it was made private",
        ));
    }
    Ok(folder)
}

/// Whether an open folder holds any entry other than `.` and `..`, listed from its handle so
/// no path is followed. Relies on the handle listing the folder and on Windows writing whole
/// records inside the buffer, each at an offset it names. Input: the folder. Output: the
/// answer, or the Windows error.
fn holds_entries(folder: &File) -> io::Result<bool> {
    const DOT: u16 = b'.' as u16;
    let mut buffer = vec![0u64; 1024];
    let bytes = buffer.len() * size_of::<u64>();
    let next_at = std::mem::offset_of!(FILE_FULL_DIR_INFO, NextEntryOffset);
    let length_at = std::mem::offset_of!(FILE_FULL_DIR_INFO, FileNameLength);
    let name_at = std::mem::offset_of!(FILE_FULL_DIR_INFO, FileName);
    let mut class = FileFullDirectoryRestartInfo;
    loop {
        let listed = unsafe {
            GetFileInformationByHandleEx(
                folder.as_raw_handle(),
                class,
                buffer.as_mut_ptr().cast(),
                bytes as u32,
            )
        };
        if listed == 0 {
            let error = last_error();
            return if error == ERROR_NO_MORE_FILES {
                Ok(false)
            } else {
                Err(code(error))
            };
        }
        class = FileFullDirectoryInfo;
        let base = buffer.as_ptr().cast::<u8>();
        let mut at = 0;
        loop {
            assert!(at + name_at <= bytes);
            let next = unsafe { base.add(at + next_at).cast::<u32>().read_unaligned() } as usize;
            let length = unsafe { base.add(at + length_at).cast::<u32>().read_unaligned() };
            let units = length as usize / 2;
            assert!(at + name_at + units * 2 <= bytes);
            let unit = |index: usize| unsafe {
                base.add(at + name_at + index * 2)
                    .cast::<u16>()
                    .read_unaligned()
            };
            if !matches!(units, 1 | 2) || (0..units).any(|index| unit(index) != DOT) {
                return Ok(true);
            }
            if next == 0 {
                break;
            }
            at += next;
        }
    }
}

/// Opens the private file at `path` for reading and writing, never following a link: with
/// `create` it must not exist yet and is made with the user as owner and the protected list
/// of [`list`]; without it, it must exist. Inputs: the absolute path and whether to create.
/// Output: the open file, `AlreadyExists` on a second create, or why it is not private.
pub fn file(path: &Path, create: bool) -> io::Result<File> {
    private_file(path, create, 0)
}

/// Opens the private file at `path` as [`file`] does, its handle also carrying delete access
/// from the first open, so the holder renames it through that handle with [`rename`]
/// (DESIGN-0601 R2, R3); delete is never shared, so no other open moves it. Inputs: the
/// absolute path and whether to create. Output: the open file, or the error.
pub fn file_deletable(path: &Path, create: bool) -> io::Result<File> {
    private_file(path, create, DELETE)
}

/// The work of [`file`] and [`file_deletable`]. Inputs: the absolute path, whether to create
/// and the access added to read, write and read-control. Output: the open file, or the error.
fn private_file(path: &Path, create: bool, extra: u32) -> io::Result<File> {
    assert!(extra == 0 || extra == DELETE);
    let user = user_sid()?;
    let name = wide_path(path)?;
    let mut planned = if create {
        Some(Planned::new(&user, &list(&user, false), None)?)
    } else {
        None
    };
    let disposition = if create { CREATE_NEW } else { OPEN_EXISTING };
    let opened = open(
        &name,
        GENERIC_READ | GENERIC_WRITE | READ_CONTROL | extra,
        disposition,
        0,
        planned.as_mut(),
    )?;
    private_as(&opened, &user, false)?;
    Ok(opened)
}

/// Creates the private file at `path` as [`file`] does with `create`, carrying from creation
/// the medium no-write-up, no-read-up and no-execute-up label of [`secret_file_label`] on the
/// file itself, so in any folder no lower integrity process opens or holds it (#555 N1, #562
/// F1). Input: the absolute path, which must not exist. Output: the open file, or the error.
pub fn secret_file(path: &Path) -> io::Result<File> {
    secret_made(path, 0)
}

/// Creates the private file at `path` as [`secret_file`] does, its handle also carrying
/// delete access, so the holder later removes it through that same handle with [`delete`],
/// never by path (DESIGN-0256 D12, W3 cap files). Holding it still blocks a rename: the
/// handle never shares delete. Input: the absolute path, which must not exist. Output: the
/// open file, or the error.
pub fn secret_file_deletable(path: &Path) -> io::Result<File> {
    secret_made(path, DELETE)
}

/// The work of [`secret_file`] and [`secret_file_deletable`]. Inputs: the absolute path and
/// the access added to read, write and read-control. Output: the open file, or the error.
fn secret_made(path: &Path, extra: u32) -> io::Result<File> {
    assert!(extra == 0 || extra == DELETE);
    let user = user_sid()?;
    let name = wide_path(path)?;
    let mut planned = Planned::new(&user, &list(&user, false), Some(secret_file_label()))?;
    let opened = open(
        &name,
        GENERIC_READ | GENERIC_WRITE | READ_CONTROL | extra,
        CREATE_NEW,
        0,
        Some(&mut planned),
    )?;
    private_as(&opened, &user, false)?;
    Ok(opened)
}

/// Opens the private file at `path` for reading only, as [`read_only`] does, but sharing
/// delete, so the read works while the file's maker holds it with delete access from
/// [`secret_file_deletable`]. The file can then be deleted under this reader, never renamed
/// while its maker holds it. Input: the absolute path. Output: the open file, or why it is
/// not private.
pub fn read_secret(path: &Path) -> io::Result<File> {
    let user = user_sid()?;
    let name = wide_path(path)?;
    let opened = open_sharing(
        &name,
        GENERIC_READ | READ_CONTROL,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        OPEN_EXISTING,
        0,
        None,
    )?;
    private_as(&opened, &user, false)?;
    Ok(opened)
}

/// Opens the private file at `path` for reading only, never following a link, and refuses it
/// unless [`judge`] finds it private. Like [`file`] it never shares delete, so the file
/// cannot be renamed or replaced while it is read. Input: the absolute path. Output: the open
/// file, or why it is not private.
pub fn read_only(path: &Path) -> io::Result<File> {
    let user = user_sid()?;
    let name = wide_path(path)?;
    let opened = open(&name, GENERIC_READ | READ_CONTROL, OPEN_EXISTING, 0, None)?;
    private_as(&opened, &user, false)?;
    Ok(opened)
}

/// Opens the private file at `path` for reading only, judged as [`read_only`] does, but
/// sharing delete, so a [`rename`] with [`Mode::Replace`] takes its name while this handle
/// keeps the old bytes (DESIGN-0601 R2; rv-sec3 #726 L2 names its only callers: custody's
/// `identity.json`, `config.json` and agent copy). Input: the absolute path. Output: the
/// open file, or why it is not private.
pub fn read_only_replaceable(path: &Path) -> io::Result<File> {
    let user = user_sid()?;
    let name = wide_path(path)?;
    let opened = open_sharing(
        &name,
        GENERIC_READ | READ_CONTROL,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        OPEN_EXISTING,
        0,
        None,
    )?;
    private_as(&opened, &user, false)?;
    Ok(opened)
}

/// The identity a store pins for an open private object: its volume serial number and its
/// 64-bit file id, the twin of Unix `(dev, ino)`. A file id that needs all 128 bits, as on
/// ReFS, is refused, so two files never share one identity. Input: the handle. Output: the
/// pair, or the error.
pub fn identity(object: &File) -> io::Result<(u64, u64)> {
    let (volume, id) = id(object)?;
    let (low, high) = id.split_at(8);
    if high.iter().any(|byte| *byte != 0) {
        return Err(refused("a private path's file id needs more than 64 bits"));
    }
    let mut bytes = [0; 8];
    bytes.copy_from_slice(low);
    Ok((volume, u64::from_le_bytes(bytes)))
}

/// Where an open private folder or file really is, as a drive path such as `\\?\C:\work`,
/// read from the handle with every junction and link resolved, so a caller compares it
/// with the path it spelled in one walk (rv-sec2 #708). Input: the handle. Output: the name
/// in UTF-16 units with no ending zero, or the Windows error.
pub fn place(object: &File) -> io::Result<Vec<u16>> {
    super::name::dos_name(object)
}

/// Deletes the file a held handle names, never by path (rv-sec2 #702 R7, leader 03:5x): the
/// handle must carry delete access, and POSIX semantics remove the name when that handle
/// closes, even while other handles to the file stay open. Input: the held handle. Output:
/// Ok, or the Windows error, access denied for a handle without delete access.
pub fn delete(file: &File) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
    };
    let marked = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfoEx,
            std::ptr::from_ref(&disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
        )
    };
    if marked == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Clears the read-only attribute of the object a held handle names, never by path, so a
/// following [`delete`] is not refused for it; every other attribute and every time stays.
/// The handle must carry write-attributes access. Input: the held handle. Output: Ok, or
/// the Windows error.
pub fn clear_read_only(file: &File) -> io::Result<()> {
    let mut basic = FILE_BASIC_INFO::default();
    let read = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileBasicInfo,
            std::ptr::from_mut(&mut basic).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    let attributes = basic.FileAttributes & !FILE_ATTRIBUTE_READONLY;
    let cleared = FILE_BASIC_INFO {
        FileAttributes: if attributes == 0 {
            FILE_ATTRIBUTE_NORMAL
        } else {
            attributes
        },
        ..FILE_BASIC_INFO::default()
    };
    assert_eq!(cleared.FileAttributes & FILE_ATTRIBUTE_READONLY, 0);
    let written = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileBasicInfo,
            std::ptr::from_ref(&cleared).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    if written == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// How [`rename`] meets an entry already at the destination name (DESIGN-0601 R2, R5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Refuses it with `ERROR_ALREADY_EXISTS`, the twin of `renameat2(.., RENAME_NOREPLACE)`.
    NoReplace,
    /// Takes its name with POSIX semantics, the twin of `renameat` over an existing name; an
    /// entry another handle holds without sharing delete refuses it.
    Replace,
}

/// Renames what a held handle names to `name` in the held folder `folder`, never by a path,
/// the twin of `renameat2` (rv-sec3 #716 C6, #726 L5), through `NtSetInformationFile`: the
/// kernel32 call refuses a held folder with error 87. The handle carries delete access from
/// its own open; no fallback. The name must be UTF-8 and pass [`crate::name::refused`].
/// Inputs: the handle, folder, one name and the [`Mode`]. Output: Ok, or the error.
pub fn rename(file: &File, folder: &File, name: &OsStr, mode: Mode) -> io::Result<()> {
    let units: Vec<u16> = name.encode_wide().collect();
    assert!(!units.is_empty());
    assert!(units.len() <= 255);
    let text = name.to_str();
    assert!(text.is_some(), "{name:?}");
    assert!(!text.is_some_and(crate::name::refused), "{name:?}");
    let flags = match mode {
        Mode::NoReplace => 0,
        Mode::Replace => FILE_RENAME_REPLACE_IF_EXISTS | FILE_RENAME_POSIX_SEMANTICS,
    };
    let length = size_of_val(units.as_slice());
    let size = size_of::<FILE_RENAME_INFORMATION>() + length;
    assert!(std::mem::offset_of!(FILE_RENAME_INFORMATION, FileName) + length < size);
    let mut words = vec![0u64; size.div_ceil(size_of::<u64>())];
    let info = words.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
    assert!(info.is_aligned());
    unsafe {
        (*info).Anonymous.Flags = flags;
        (*info).RootDirectory = folder.as_raw_handle();
        (*info).FileNameLength = u32::try_from(length).expect("a name fits");
        std::ptr::copy_nonoverlapping(
            units.as_ptr(),
            (&raw mut (*info).FileName).cast::<u16>(),
            units.len(),
        );
    }
    let mut status_block = IO_STATUS_BLOCK::default();
    let status = unsafe {
        NtSetInformationFile(
            file.as_raw_handle(),
            &mut status_block,
            info.cast(),
            u32::try_from(size).expect("a name fits"),
            FileRenameInformationEx,
        )
    };
    if status < 0 {
        return Err(code(unsafe { RtlNtStatusToDosError(status) }));
    }
    Ok(())
}

/// What an entry opened through [`open_at`] or [`create_at`] must be: a folder, anything
/// but a folder, or either.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A folder only.
    Folder,
    /// A file, or any other entry that is not a folder.
    NotFolder,
    /// Either.
    Any,
}

/// What [`stat`] reads from one open handle: the volume serial number and 128-bit file id,
/// the attributes and reparse tag, the size, how many names it has, and the creation, last write
/// and change times in the 100-nanosecond units Windows counts from 1601.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stat {
    pub volume: u64,
    pub id: [u8; 16],
    pub attributes: u32,
    pub reparse_tag: u32,
    pub len: u64,
    pub links: u32,
    pub created: i64,
    pub written: i64,
    pub changed: i64,
}

/// The most entries [`names`] lists from one folder before it refuses the folder, so a
/// folder that keeps growing cannot hold a listing without end.
const NAMES_MAX: usize = 1_048_576;

/// The longest entry name, in UTF-16 units, one folder part holds.
const NAME_UNITS_MAX: usize = 255;

/// The largest buffer, in 8-byte words, [`has_named_stream`] grows to for one file's
/// stream list.
const STREAM_WORDS_MAX: usize = 131_072;

/// The attributes of an entry still in the cloud, whose data or listing an open would fetch.
const CLOUD_ATTRIBUTES: u32 =
    FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_OFFLINE;

/// The attributes [`set_basic`] may give an entry: the ones a copy keeps.
const KEPT_ATTRIBUTES: u32 = FILE_ATTRIBUTE_READONLY
    | FILE_ATTRIBUTE_HIDDEN
    | FILE_ATTRIBUTE_SYSTEM
    | FILE_ATTRIBUTE_ARCHIVE
    | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED;

/// Checks an entry name is one plain folder part before any call: not empty, not `.` or
/// `..`, at most 255 units, and holding no `\`, `/`, `:` or NUL, so no path, parent hop or
/// stream name passes. Input: the name. Output: its UTF-16 units, or `InvalidInput`.
pub(super) fn segment(name: &OsStr) -> io::Result<Vec<u16>> {
    const DOT: u16 = b'.' as u16;
    let units: Vec<u16> = name.encode_wide().collect();
    let plain = !units.is_empty()
        && units.len() <= NAME_UNITS_MAX
        && units != [DOT]
        && units != [DOT, DOT]
        && !units
            .iter()
            .any(|unit| [0, u16::from(b'\\'), u16::from(b'/'), u16::from(b':')].contains(unit));
    if plain {
        Ok(units)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "an entry name must be one plain folder part",
        ))
    }
}

/// Opens or creates the entry named by `units` relative to the held folder through
/// `NtCreateFile`, opening a reparse point as itself. A file opens with no recall, a flag
/// Windows refuses for a folder, so a folder still in the cloud is refused after its open.
/// Inputs: the folder, the checked name, the access, the disposition, the [`Kind`] and the
/// descriptor a create gives, if any. Output: the handle, or the error.
pub(super) fn nt_open(
    folder: &File,
    units: &[u16],
    access: u32,
    disposition: u32,
    kind: Kind,
    planned: Option<&Planned>,
) -> io::Result<File> {
    let (shape, recall, read) = match kind {
        Kind::Folder => (FILE_DIRECTORY_FILE, 0, FILE_READ_ATTRIBUTES),
        Kind::NotFolder => (FILE_NON_DIRECTORY_FILE, FILE_OPEN_NO_RECALL, 0),
        Kind::Any => (0, FILE_OPEN_NO_RECALL, 0),
    };
    let call = Call {
        access: access | read | SYNCHRONIZE,
        share: FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        disposition,
        options: FILE_SYNCHRONOUS_IO_NONALERT | shape | recall,
    };
    let opened = nt_create(folder, units, &call, planned)?;
    if kind == Kind::Folder {
        let basic: FILE_BASIC_INFO = info(&opened, FileBasicInfo)?;
        if basic.FileAttributes & CLOUD_ATTRIBUTES != 0 {
            return Err(refused("a folder still in the cloud is not opened"));
        }
    }
    Ok(opened)
}

/// What one [`nt_create`] asks Windows for.
pub(super) struct Call {
    pub(super) access: u32,
    pub(super) share: u32,
    pub(super) disposition: u32,
    pub(super) options: u32,
}

/// Opens or creates the entry named by `units` relative to the held folder, the folder itself
/// for no units, a reparse point always as itself. Inputs: the folder, the checked name, what
/// is asked for and the descriptor a create gives, if any. Output: the handle, or the error, a
/// sharing violation when another program has a lock on the entry and does not answer within
/// [`ANSWER_WAIT`] that it gives it back.
pub(super) fn nt_create(
    folder: &File,
    units: &[u16],
    call: &Call,
    planned: Option<&Planned>,
) -> io::Result<File> {
    nt_asked(folder, units, call, planned).map_err(told)
}

/// Opens as [`nt_create`] does something that others may be deleting. Inputs: the folder, the
/// checked name and what is asked for. Output: the handle, none when nothing is there or what is
/// there is on its way out, or the error.
pub(super) fn nt_open_if_there(
    folder: &File,
    units: &[u16],
    call: &Call,
) -> io::Result<Option<File>> {
    assert_eq!(call.disposition, FILE_OPEN);
    there(nt_asked(folder, units, call, None))
}

/// Opens as [`nt_open_if_there`] does something to read or change its access list alone. What another
/// program keeps a lock on is opened, too: such a lock is on the content, which the handle does not reach.
/// Inputs: the folder, the checked name and the access, to the list and the attributes only.
pub(super) fn nt_open_list(folder: &File, units: &[u16], access: u32) -> io::Result<Option<File>> {
    const LIST_ONLY: u32 = READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES;
    assert!(access & !LIST_ONLY == 0, "no content is reached");
    let call = Call {
        access,
        share: FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        disposition: FILE_OPEN,
        options: FILE_OPEN_NO_RECALL,
    };
    there(nt_tried(folder, units, &call, None, true))
}

/// Tells something that is gone or on its way out from an error.
fn there(asked: Result<File, NTSTATUS>) -> io::Result<Option<File>> {
    const GONE: [NTSTATUS; 4] = [
        STATUS_OBJECT_NAME_NOT_FOUND,
        STATUS_OBJECT_PATH_NOT_FOUND,
        STATUS_DELETE_PENDING,
        STATUS_FILE_DELETED,
    ];
    match asked {
        Ok(opened) => Ok(Some(opened)),
        Err(status) if GONE.contains(&status) => Ok(None),
        Err(status) => Err(told(status)),
    }
}

pub(super) fn told(status: NTSTATUS) -> io::Error {
    // SAFETY: the call takes and gives a plain number.
    code(unsafe { RtlNtStatusToDosError(status) })
}

/// The work of [`nt_create`] and [`nt_open_if_there`]. Inputs: those of [`nt_create`]. Output: the
/// handle, or what Windows answered.
pub(super) fn nt_asked(
    folder: &File,
    units: &[u16],
    call: &Call,
    planned: Option<&Planned>,
) -> Result<File, NTSTATUS> {
    nt_tried(folder, units, call, planned, false)
}

/// The work of [`nt_asked`] and [`nt_open_list`]. Inputs: those of [`nt_asked`] and whether a handle to
/// what another program keeps a lock on may be used. Output: as [`nt_asked`].
fn nt_tried(
    folder: &File,
    units: &[u16],
    call: &Call,
    planned: Option<&Planned>,
    locked: bool,
) -> Result<File, NTSTATUS> {
    let length = u16::try_from(size_of_val(units)).expect("a checked name fits");
    let name = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: units.as_ptr().cast_mut(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: folder.as_raw_handle(),
        ObjectName: &raw const name,
        Attributes: OBJ_CASE_INSENSITIVE,
        SecurityDescriptor: planned.map_or(std::ptr::null(), |planned| {
            (&raw const planned.descriptor).cast()
        }),
        SecurityQualityOfService: std::ptr::null(),
    };
    let began = Instant::now();
    loop {
        // SAFETY: the name, the root folder and the descriptor in the attributes outlive the loop.
        let (opened, answered) = unsafe { nt_create_once(&attributes, call) }?;
        if answered || locked {
            return Ok(opened);
        }
        drop(opened);
        if began.elapsed() >= ANSWER_WAIT {
            return Err(STATUS_SHARING_VIOLATION);
        }
        std::thread::sleep(BETWEEN);
        waits(BETWEEN);
    }
}

/// One try of [`nt_create`], which never waits for another program. Inputs: the attributes and
/// what is asked for. Output: the handle and whether it may be used, which one to an entry
/// another program still has a lock on may not, or the status. An entry made by this call may,
/// since a lock is on the folder it is in then.
///
/// # Safety
///
/// The name, the root handle and the descriptor in the attributes must be alive for the call.
unsafe fn nt_create_once(
    attributes: &OBJECT_ATTRIBUTES,
    call: &Call,
) -> Result<(File, bool), NTSTATUS> {
    const MADE: usize = 2;
    let mut handle = std::ptr::null_mut();
    let mut status_block = IO_STATUS_BLOCK::default();
    // SAFETY: the caller keeps what the attributes name alive, and both out places outlive the
    // call.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            call.access,
            attributes,
            &mut status_block,
            std::ptr::null(),
            FILE_ATTRIBUTE_NORMAL,
            call.share,
            call.disposition,
            call.options
                | FILE_OPEN_REPARSE_POINT
                | FILE_OPEN_FOR_BACKUP_INTENT
                | FILE_COMPLETE_IF_OPLOCKED,
            std::ptr::null(),
            0,
        )
    };
    if status < 0 {
        return Err(status);
    }
    assert!(!handle.is_null() && handle != INVALID_HANDLE_VALUE);
    // SAFETY: the call above gave this handle, and nothing else owns it.
    let opened = unsafe { File::from_raw_handle(handle) };
    let answered = status != STATUS_OPLOCK_BREAK_IN_PROGRESS || status_block.Information == MADE;
    Ok((opened, answered))
}

/// Opens the entry `name` in the held folder `folder` as itself, never by a path and never
/// following a reparse point or recalling a cloud file. Inputs: the folder, one plain name,
/// the access wanted and the [`Kind`]. Output: the handle, `InvalidInput` for a name that is
/// not one plain segment, `PermissionDenied` for a folder still in the cloud, or the error.
pub fn open_at(folder: &File, name: &OsStr, access: u32, kind: Kind) -> io::Result<File> {
    let units = segment(name)?;
    nt_open(folder, &units, access, FILE_OPEN, kind, None)
}

/// Creates the new entry `name` in the held folder `folder`, never over an existing name and
/// with no security descriptor of its own, so it takes the folder's inherited access list.
/// Inputs: the folder, one plain name and the [`Kind`], a folder or a file. Output: the handle
/// open for writing, `InvalidInput`, `AlreadyExists` when the name is taken, or the error.
pub fn create_at(folder: &File, name: &OsStr, kind: Kind) -> io::Result<File> {
    let units = segment(name)?;
    let content = match kind {
        Kind::Folder => FILE_LIST_DIRECTORY | FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY | FILE_TRAVERSE,
        Kind::NotFolder => FILE_READ_DATA | FILE_WRITE_DATA,
        Kind::Any => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a new entry is a folder or a file",
            ));
        }
    };
    let access = content | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | READ_CONTROL | DELETE;
    nt_open(folder, &units, access, FILE_CREATE, kind, None)
}

/// Creates the new folder `name` in the held folder `folder`, never over an existing name,
/// with the user as owner and `wanted` as its own protected list from its first moment.
/// Inputs: the folder, one plain name and the list. Output: the handle, open to list it and
/// set its attributes, `InvalidInput`, `AlreadyExists`, `PermissionDenied` for a malformed
/// list, or the error.
pub fn create_folder_at(folder: &File, name: &OsStr, wanted: &[u8]) -> io::Result<File> {
    let units = segment(name)?;
    let own = uninherited(wanted).map_err(refused)?;
    let planned = Planned::new(&user_sid()?, &own, None)?;
    let access = FILE_LIST_DIRECTORY
        | FILE_TRAVERSE
        | FILE_READ_ATTRIBUTES
        | FILE_WRITE_ATTRIBUTES
        | READ_CONTROL;
    nt_open(
        folder,
        &units,
        access,
        FILE_CREATE,
        Kind::Folder,
        Some(&planned),
    )
}

/// Reads one fixed-size information class of an open entry through its handle. Relies on
/// `class` naming the record `T` lays out. Inputs: the handle and the class. Output: the
/// record, or the Windows error.
pub(super) fn info<T: Default>(object: &File, class: FILE_INFO_BY_HANDLE_CLASS) -> io::Result<T> {
    let mut record = T::default();
    let read = unsafe {
        GetFileInformationByHandleEx(
            object.as_raw_handle(),
            class,
            (&raw mut record).cast(),
            size_of::<T>() as u32,
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(record)
}

/// Reads the identity, attributes, reparse tag, size, names and times of an open entry. Relies on
/// the handle staying open for the call. Input: the handle. Output: the [`Stat`], or the
/// Windows error.
pub fn stat(object: &File) -> io::Result<Stat> {
    let (volume, id) = id(object)?;
    let basic: FILE_BASIC_INFO = info(object, FileBasicInfo)?;
    let standard: FILE_STANDARD_INFO = info(object, FileStandardInfo)?;
    let tag: FILE_ATTRIBUTE_TAG_INFO = info(object, FileAttributeTagInfo)?;
    let len = u64::try_from(standard.EndOfFile)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "a negative file size"))?;
    Ok(Stat {
        volume,
        id,
        attributes: basic.FileAttributes,
        reparse_tag: tag.ReparseTag,
        len,
        links: standard.NumberOfLinks,
        created: basic.CreationTime,
        written: basic.LastWriteTime,
        changed: basic.ChangeTime,
    })
}

/// Gives an open entry the attributes and the creation and last write times a copy keeps,
/// through its handle. Only readonly, hidden, system, archive and not-content-indexed may be
/// set. Inputs: the handle, the attributes and both times. Output: Ok, `InvalidInput` for any
/// other attribute, or the Windows error.
pub fn set_basic(object: &File, attributes: u32, created: i64, written: i64) -> io::Result<()> {
    if attributes & !KEPT_ATTRIBUTES != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "only the attributes a copy keeps may be set",
        ));
    }
    let basic = FILE_BASIC_INFO {
        CreationTime: created,
        LastWriteTime: written,
        FileAttributes: if attributes == 0 {
            FILE_ATTRIBUTE_NORMAL
        } else {
            attributes
        },
        ..FILE_BASIC_INFO::default()
    };
    let set = unsafe {
        SetFileInformationByHandle(
            object.as_raw_handle(),
            FileBasicInfo,
            (&raw const basic).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    if set == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Lists the entries of a held folder with their attributes, read from the folder's handle,
/// `.` and `..` left out. Relies on Windows writing whole records inside the buffer, each at
/// an offset it names. Input: the folder. Output: each name and its attributes, or the
/// Windows error, `InvalidData` past [`NAMES_MAX`] entries.
pub fn names(folder: &File) -> io::Result<Vec<(OsString, u32)>> {
    const DOT: u16 = b'.' as u16;
    let mut buffer = vec![0u64; 8192];
    let bytes = buffer.len() * size_of::<u64>();
    let next_at = std::mem::offset_of!(FILE_FULL_DIR_INFO, NextEntryOffset);
    let attributes_at = std::mem::offset_of!(FILE_FULL_DIR_INFO, FileAttributes);
    let length_at = std::mem::offset_of!(FILE_FULL_DIR_INFO, FileNameLength);
    let name_at = std::mem::offset_of!(FILE_FULL_DIR_INFO, FileName);
    let mut listed = Vec::new();
    let mut class = FileFullDirectoryRestartInfo;
    loop {
        let read = unsafe {
            GetFileInformationByHandleEx(
                folder.as_raw_handle(),
                class,
                buffer.as_mut_ptr().cast(),
                bytes as u32,
            )
        };
        if read == 0 {
            let error = last_error();
            return if error == ERROR_NO_MORE_FILES {
                Ok(listed)
            } else {
                Err(code(error))
            };
        }
        class = FileFullDirectoryInfo;
        let base = buffer.as_ptr().cast::<u8>();
        let mut at = 0;
        loop {
            assert!(at + name_at <= bytes);
            let field =
                |offset: usize| unsafe { base.add(at + offset).cast::<u32>().read_unaligned() };
            let (next, attributes) = (field(next_at) as usize, field(attributes_at));
            let units = field(length_at) as usize / 2;
            assert!(at + name_at + units * 2 <= bytes);
            let name: Vec<u16> = (0..units)
                .map(|index| unsafe {
                    base.add(at + name_at + index * 2)
                        .cast::<u16>()
                        .read_unaligned()
                })
                .collect();
            if name != [DOT] && name != [DOT, DOT] {
                if listed.len() == NAMES_MAX {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "a folder holds more entries than one listing takes",
                    ));
                }
                listed.push((OsString::from_wide(&name), attributes));
            }
            if next == 0 {
                break;
            }
            at += next;
        }
    }
}

/// Says whether an open file holds a named data stream besides its main one, which a copy
/// would otherwise lose, read from the handle's stream list. Input: the handle. Output: the
/// answer, or the Windows error, `InvalidData` for a list past its buffer bound.
pub fn has_named_stream(file: &File) -> io::Result<bool> {
    let main: Vec<u16> = "::$DATA".encode_utf16().collect();
    let next_at = std::mem::offset_of!(FILE_STREAM_INFO, NextEntryOffset);
    let length_at = std::mem::offset_of!(FILE_STREAM_INFO, StreamNameLength);
    let name_at = std::mem::offset_of!(FILE_STREAM_INFO, StreamName);
    let mut words = 8192;
    loop {
        let mut buffer = vec![0u64; words];
        let bytes = words * size_of::<u64>();
        let read = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileStreamInfo,
                buffer.as_mut_ptr().cast(),
                bytes as u32,
            )
        };
        if read == 0 {
            let error = last_error();
            if error == ERROR_HANDLE_EOF {
                return Ok(false);
            }
            if error == ERROR_MORE_DATA && words < STREAM_WORDS_MAX {
                words *= 2;
                continue;
            }
            if error == ERROR_MORE_DATA {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "a file's stream list is past its bound",
                ));
            }
            return Err(code(error));
        }
        let base = buffer.as_ptr().cast::<u8>();
        let mut at = 0;
        loop {
            assert!(at + name_at <= bytes);
            let field =
                |offset: usize| unsafe { base.add(at + offset).cast::<u32>().read_unaligned() };
            let next = field(next_at) as usize;
            let units = field(length_at) as usize / 2;
            assert!(at + name_at + units * 2 <= bytes);
            let named = units != main.len()
                || (0..units).any(|index| {
                    let unit = unsafe {
                        base.add(at + name_at + index * 2)
                            .cast::<u16>()
                            .read_unaligned()
                    };
                    unit != main[index]
                });
            if named {
                return Ok(true);
            }
            if next == 0 {
                return Ok(false);
            }
            at += next;
        }
    }
}

/// Deletes the private file at `path` only while it is still the object a caller pinned
/// (R7): opened with delete access without following a link, judged private, its
/// [`identity`] compared, then [`delete`]d through that handle. Another handle without
/// delete sharing makes the open fail, and the file stays. Inputs: the absolute path and the
/// pinned identity. Output: Ok, or the error.
pub fn remove(path: &Path, expected: (u64, u64)) -> io::Result<()> {
    let user = user_sid()?;
    let name = wide_path(path)?;
    let opened = open(
        &name,
        DELETE | READ_CONTROL | FILE_READ_ATTRIBUTES,
        OPEN_EXISTING,
        0,
        None,
    )?;
    private_as(&opened, &user, false)?;
    if identity(&opened)? != expected {
        return Err(refused("a private file changed before its delete"));
    }
    delete(&opened)
}

/// Writes a private folder's entries to disk after a create, rename or delete in it, the
/// twin of `sync_all` on a Unix folder: the folder is opened for writing, never following a
/// link, and flushed. Input: the absolute folder path. Output: Ok, or the Windows error.
pub fn sync_folder(path: &Path) -> io::Result<()> {
    let name = wide_path(path)?;
    open(
        &name,
        GENERIC_WRITE,
        OPEN_EXISTING,
        FILE_FLAG_BACKUP_SEMANTICS,
        None,
    )?
    .sync_all()
}

/// Reads what W1's check judges from an open folder or file. Input: the handle. Output: the
/// facts, or the Windows error.
pub fn facts(object: &File) -> io::Result<Facts> {
    read(object).map(|(facts, _)| facts)
}

/// Refuses an open folder or file that is not private to the engine's user ([`judge`], and
/// [`judge_folder`] for a folder), the check every store runs on what it opens. Input: the
/// handle. Output: Ok, or a `PermissionDenied` error with the reason.
pub fn check(object: &File) -> io::Result<()> {
    let user = user_sid()?;
    let (facts, attributes) = read(object)?;
    judged(&facts, &user, attributes & FILE_ATTRIBUTE_DIRECTORY != 0)
}

/// Takes the exclusive lock on the whole of an open file at once, or fails at once when any
/// other handle holds a lock on it, the twin of a non-blocking exclusive `flock`. Input: the
/// file. Output: Ok, or the Windows error (`ERROR_LOCK_VIOLATION` while another holds it).
pub fn lock(file: &File) -> io::Result<()> {
    take(file, LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY)
}

/// Releases a lock this handle took on the whole file, so it ends now and not when Windows
/// gets round to it after the handle closes. Input: the file. Output: Ok, or the Windows
/// error.
pub fn unlock(file: &File) -> io::Result<()> {
    let mut overlapped = OVERLAPPED::default();
    let released =
        unsafe { UnlockFileEx(file.as_raw_handle(), 0, u32::MAX, u32::MAX, &mut overlapped) };
    if released == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Takes the lock on one byte of an open file at once, or fails at once when another handle's lock is
/// in its way. The byte need not be in the file. Inputs: the file, the byte's place and whether
/// nobody else may hold it. Output: Ok, or the Windows error.
pub(super) fn lock_at(file: &File, place: u64, alone: bool) -> io::Result<()> {
    let exclusive = if alone { LOCKFILE_EXCLUSIVE_LOCK } else { 0 };
    let mut overlapped = at(place);
    // SAFETY: the handle stays open for the call and the block, which outlives it, names the place.
    let taken = unsafe {
        LockFileEx(
            file.as_raw_handle(),
            exclusive | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            1,
            0,
            &mut overlapped,
        )
    };
    if taken == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Releases what [`lock_at`] took through this handle. Inputs: the file and the byte's place.
pub(super) fn unlock_at(file: &File, place: u64) -> io::Result<()> {
    let mut overlapped = at(place);
    // SAFETY: as in [`lock_at`].
    if unsafe { UnlockFileEx(file.as_raw_handle(), 0, 1, 0, &mut overlapped) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The block that names a place in a file opened for synchronous use.
fn at(place: u64) -> OVERLAPPED {
    let mut block = OVERLAPPED::default();
    block.Anonymous.Anonymous.Offset = place as u32;
    block.Anonymous.Anonymous.OffsetHigh = (place >> 32) as u32;
    block
}

/// Says whether no handle holds an exclusive lock on the file, the twin of the shared probe
/// `engine_lock_released` takes: a shared lock taken at once and released at once, so the
/// probe never keeps a lock of its own. Input: the file. Output: the answer, or the error.
pub fn free(file: &File) -> io::Result<bool> {
    match take(file, LOCKFILE_FAIL_IMMEDIATELY) {
        Ok(()) => unlock(file).map(|()| true),
        Err(error) if error.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Locks the whole file with `flags`. Relies on the handle staying open for the call and on
/// the zeroed overlapped block naming offset 0 for this synchronous handle. Inputs: the file
/// and the lock flags. Output: Ok, or the Windows error.
fn take(file: &File, flags: u32) -> io::Result<()> {
    let mut overlapped = OVERLAPPED::default();
    let taken = unsafe {
        LockFileEx(
            file.as_raw_handle(),
            flags,
            0,
            u32::MAX,
            u32::MAX,
            &mut overlapped,
        )
    };
    if taken == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Refuses an opened object that is a folder where a file is wanted or the reverse, or that
/// [`judged`] does not find private. Inputs: the handle, the user's SID and whether a folder
/// is wanted. Output: Ok, or a `PermissionDenied` error with the reason.
fn private_as(object: &File, user: &[u8], folder: bool) -> io::Result<()> {
    judged(&shaped(object, folder)?, user, folder)
}

/// Reads an opened object's facts, refusing a folder where a file is wanted or the reverse.
/// Inputs: the handle and whether a folder is wanted. Output: the facts, or a
/// `PermissionDenied` error with the reason.
fn shaped(object: &File, folder: bool) -> io::Result<Facts> {
    let (facts, attributes) = read(object)?;
    if (attributes & FILE_ATTRIBUTE_DIRECTORY != 0) != folder {
        return Err(refused(if folder {
            "a private folder is not a folder"
        } else {
            "a private file is a folder"
        }));
    }
    Ok(facts)
}

/// Judges an object's facts as a folder ([`judge_folder`]) or a file ([`judge`]).
/// Inputs: the facts, the user's SID and whether the object is a folder. Output: Ok, or a
/// `PermissionDenied` error with the reason.
fn judged(facts: &Facts, user: &[u8], folder: bool) -> io::Result<()> {
    let verdict = if folder {
        judge_folder(facts, user)
    } else {
        judge(facts, user)
    };
    verdict.map_err(refused)
}

/// Reads an open object's owner, lists, attributes, link count and real place. Relies on the
/// handle staying open for every call. Input: the handle. Output: the facts and the raw
/// attributes, or the Windows error.
fn read(object: &File) -> io::Result<(Facts, u32)> {
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(object.as_raw_handle(), &mut information) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let Security { owner, list, label } = security(object)?;
    let place = String::from_utf16_lossy(&final_name(object)?);
    let remote = place
        .get(..REMOTE_PREFIX.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(REMOTE_PREFIX));
    let attributes = information.dwFileAttributes;
    let facts = Facts {
        owner,
        list,
        label,
        reparse: attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0,
        links: information.nNumberOfLinks,
        remote,
    };
    Ok((facts, attributes))
}

/// What [`security`] reads from one object: its owner SID, its access list and its system
/// list holding the mandatory label, each list None when the object has none.
pub(super) struct Security {
    owner: Vec<u8>,
    pub(super) list: Option<Vec<u8>>,
    pub(super) label: Option<Vec<u8>>,
}

/// Reads the owner SID, the access list and the mandatory label list of an open object.
/// Relies on the handle staying open for the call, and on the owner and lists pointing into
/// the descriptor the call allocated, which stays alive until all three are copied. Input:
/// the handle. Output: what was read, or the error.
pub(super) fn security(object: &File) -> io::Result<Security> {
    let mut owner: PSID = std::ptr::null_mut();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            object.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            &mut dacl,
            &mut sacl,
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(code(status));
    }
    let descriptor = Local(descriptor);
    let owner = sid_bytes(owner).map_err(code)?;
    let list = unsafe { copied(dacl) };
    let label = unsafe { copied(sacl) };
    drop(descriptor);
    Ok(Security { owner, list, label })
}

/// Copies an access list Windows returned, or none for a null pointer.
/// Safety: `list`, when not null, must point at a list whose size field is right, inside
/// memory that stays alive for the call.
pub(super) unsafe fn copied(list: *const ACL) -> Option<Vec<u8>> {
    if list.is_null() {
        return None;
    }
    let size = usize::from(unsafe { (*list).AclSize });
    assert!((8..=ACL_BYTES_MAX).contains(&size));
    Some(unsafe { std::slice::from_raw_parts(list.cast::<u8>(), size) }.to_vec())
}

/// Opens `name` with a share mode that never includes delete and the link flag, so a link
/// or junction there is opened itself, never what it leads to. Relies on `name` being
/// NUL-terminated UTF-16 and the descriptor, when given, outliving the call. Inputs: the
/// name, access, disposition, extra flags and the descriptor to create with.
fn open(
    name: &[u16],
    access: u32,
    disposition: u32,
    flags: u32,
    planned: Option<&mut Planned>,
) -> io::Result<File> {
    open_sharing(
        name,
        access,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
        disposition,
        flags,
        planned,
    )
}

/// [`open`] with the share mode named, for the one reader that must share delete
/// ([`read_secret`]). Inputs: the name, access, share mode, disposition, extra flags and
/// the descriptor to create with. Output: the open handle, or the Windows error.
fn open_sharing(
    name: &[u16],
    access: u32,
    share: u32,
    disposition: u32,
    flags: u32,
    planned: Option<&mut Planned>,
) -> io::Result<File> {
    assert_eq!(name.last(), Some(&0));
    assert_eq!(
        share & !(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE),
        0
    );
    let attributes = planned.map(Planned::attributes);
    let pointer = attributes
        .as_ref()
        .map_or(std::ptr::null(), std::ptr::from_ref);
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            access,
            share,
            pointer,
            disposition,
            flags | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_handle(handle) })
}

/// The security descriptor a folder or file is created with: the user as owner, a protected
/// access list and, when one is named, a label in an unprotected system list, as a protected
/// one needs SeSecurityPrivilege (error 1314). The buffers do not move when this value does,
/// so the descriptor's pointers stay valid.
pub(super) struct Planned {
    owner: Words,
    list: Words,
    label: Option<Words>,
    descriptor: SECURITY_DESCRIPTOR,
}

impl Planned {
    /// Builds the descriptor. Inputs: the user's SID, the access list and the system list
    /// holding its label, if any. Output: the descriptor, or the Windows error.
    pub(super) fn new(user: &[u8], list: &[u8], label: Option<Vec<u8>>) -> io::Result<Self> {
        assert!(list.len() >= 8);
        assert!(label.as_ref().is_none_or(|sacl| sacl.len() > 8));
        let mut planned = Self {
            owner: Words::from_bytes(user),
            list: Words::from_bytes(list),
            label: label.map(|sacl| Words::from_bytes(&sacl)),
            descriptor: SECURITY_DESCRIPTOR::default(),
        };
        let descriptor: PSECURITY_DESCRIPTOR = (&raw mut planned.descriptor).cast();
        let owner: PSID = planned.owner.words.as_mut_ptr().cast();
        let dacl: *const ACL = planned.list.words.as_ptr().cast();
        let sacl: Option<*const ACL> = planned
            .label
            .as_ref()
            .map(|label| label.words.as_ptr().cast());
        let protected = SE_DACL_PROTECTED;
        let built = unsafe {
            InitializeSecurityDescriptor(descriptor, SECURITY_DESCRIPTOR_REVISION) != 0
                && SetSecurityDescriptorOwner(descriptor, owner, 0) != 0
                && SetSecurityDescriptorDacl(descriptor, 1, dacl, 0) != 0
                && sacl.is_none_or(|sacl| SetSecurityDescriptorSacl(descriptor, 1, sacl, 0) != 0)
                && SetSecurityDescriptorControl(descriptor, protected, protected) != 0
        };
        if !built {
            return Err(io::Error::last_os_error());
        }
        Ok(planned)
    }

    /// The attributes that hand this descriptor to a create call, with no handle
    /// inheritance. The value points into `self`, which must not move until the call ends.
    fn attributes(&mut self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: (&raw mut self.descriptor).cast(),
            bInheritHandle: 0,
        }
    }
}

/// The path as NUL-terminated UTF-16, refused unless it is absolute with no zero inside, so
/// a root-relative or drive-relative name never resolves against the current drive or
/// folder. Input: the path. Output: the units, or `InvalidInput`.
fn wide_path(path: &Path) -> io::Result<Vec<u16>> {
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    if !path.is_absolute() || wide[..wide.len() - 1].contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a private path must be absolute",
        ));
    }
    Ok(wide)
}

pub(super) fn code(error: u32) -> io::Error {
    io::Error::from_raw_os_error(error as i32)
}

pub(super) fn refused(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, reason)
}
