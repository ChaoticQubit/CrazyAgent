use super::acl::Local;
use super::bounded::bounded;
use super::final_name;
use super::private::{
    Call, Kind, Planned, Security, code, copied, create_folder_at, facts, info, nt_create, nt_open,
    refused, security, segment, stat, user_sid,
};
use super::{Words, last_error};
use crate::dacl::{explicit, label, list_from};
use crate::name::{link_target, same_in_any_case};
use crate::private::{Facts, judge_handed_down, judge_home, list, uninherited};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_CREATE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_NO_RECALL,
    FILE_SYNCHRONOUS_IO_NONALERT,
};
use windows_sys::Win32::Foundation::{ERROR_NO_MORE_FILES, ERROR_SUCCESS, HANDLE};
use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
use windows_sys::Win32::Security::{
    ACL, CreatePrivateObjectSecurityEx, DACL_SECURITY_INFORMATION, DestroyPrivateObjectSecurity,
    GENERIC_MAPPING, GROUP_SECURITY_INFORMATION, GetSecurityDescriptorControl,
    GetSecurityDescriptorDacl, GetSecurityDescriptorGroup, GetSecurityDescriptorOwner,
    InitializeSecurityDescriptor, LABEL_SECURITY_INFORMATION, OBJECT_SECURITY_INFORMATION,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SE_DACL_AUTO_INHERIT_REQ,
    SE_DACL_AUTO_INHERITED, SE_DACL_PROTECTED, SECURITY_DESCRIPTOR, SEF_AVOID_OWNER_CHECK,
    SEF_AVOID_PRIVILEGE_CHECK, SEF_DACL_AUTO_INHERIT, SetKernelObjectSecurity,
    SetSecurityDescriptorControl, SetSecurityDescriptorDacl, SetSecurityDescriptorGroup,
    SetSecurityDescriptorOwner, SetSecurityDescriptorSacl, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ALL_ACCESS, FILE_APPEND_DATA, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_READONLY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_DISPOSITION_FLAG_DELETE,
    FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
    FILE_DISPOSITION_INFO_EX, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
    FILE_ID_BOTH_DIR_INFO, FILE_INFO_BY_HANDLE_CLASS, FILE_READ_ATTRIBUTES, FILE_READ_DATA,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO,
    FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FileAttributeTagInfo, FileDispositionInfoEx,
    FileIdBothDirectoryInfo, FileIdBothDirectoryRestartInfo, FileStandardInfo,
    GetFileInformationByHandleEx, GetVolumeInformationByHandleW, READ_CONTROL, SYNCHRONIZE,
    SetFileInformationByHandle, WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::SystemServices::SECURITY_DESCRIPTOR_REVISION;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// The control code that reads what a reparse point holds.
const FSCTL_GET_REPARSE_POINT: u32 = 0x0009_00a8;

/// The most bytes a reparse point holds.
const REPARSE_BYTES_MAX: usize = 16 * 1024;

/// The most entries one listing takes, so a folder that keeps growing cannot hold it without end.
const ENTRIES_MAX: usize = 1_048_576;

const REMOTE: &str = r"\Device\Mup\";
const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
const NO_ENTRIES: [u8; 8] = [2, 0, 0, 0, 0, 0, 0, 0];

/// One entry of a folder's listing, by the name the disk has for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub name: OsString,
    /// The file's number on an NTFS volume, the low half of the id [`stat`] reads.
    pub number: u64,
    pub attributes: u32,
}

/// Opens a held folder once more through its own handle, so the new handle has a listing of its
/// own and names the same folder wherever it is now. Inputs: the folder and the access. Output:
/// the handle, or the Windows error.
pub fn again(folder: &File, access: u32) -> io::Result<File> {
    nt_open(folder, &[], access, FILE_OPEN, Kind::Folder, None)
}

/// Whether the volume of an open file or folder is a local NTFS one, where one number names one
/// file for as long as it is there and every step of a landing is one rename. Input: the
/// handle. Output: the answer, no for FAT32, exFAT, ReFS and a network drive, or the Windows error.
pub fn local_ntfs(object: &File) -> io::Result<bool> {
    let mut name = [0_u16; 64];
    // SAFETY: the handle stays open for the call, `name` holds the units told, and every other
    // place is null, which the call allows.
    let read = unsafe {
        GetVolumeInformationByHandleW(
            object.as_raw_handle(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    if read == 0 {
        return Err(code(last_error()));
    }
    let length = name.iter().position(|unit| *unit == 0).unwrap_or(0);
    if !name[..length].iter().copied().eq("NTFS".encode_utf16()) {
        return Ok(false);
    }
    let place = String::from_utf16_lossy(&final_name(object)?);
    let remote = place
        .get(..REMOTE.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(REMOTE));
    Ok(!remote)
}

/// Lists a held folder from its start, `.` and `..` left out, each entry with its number and
/// attributes. Input: the folder, opened to be listed. Output: the entries, `InvalidData` for
/// more than one listing takes, or the Windows error.
pub fn listed(folder: &File) -> io::Result<Vec<Listed>> {
    let all = listed_first(folder, ENTRIES_MAX + 1)?;
    if all.len() > ENTRIES_MAX {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "a folder holds more entries than one listing takes",
        ));
    }
    Ok(all)
}

/// Lists a held folder as [`listed`] does, but only its first entries. Inputs: the folder, opened
/// to be listed, and how many entries are given at most. Output: the entries, or the Windows
/// error.
pub fn listed_first(folder: &File, most: usize) -> io::Result<Vec<Listed>> {
    let mut all = Vec::new();
    let mut listing = Listing::default();
    while all.len() < most
        && let Some(piece) = listing.piece(folder)?
    {
        all.extend(piece);
    }
    all.truncate(most);
    Ok(all)
}

/// The listing of one held folder, read piece by piece from its start, so a folder of any size takes
/// no more room than a piece.
#[derive(Default)]
pub(super) struct Listing {
    begun: bool,
}

impl Listing {
    /// The next entries, `.` and `..` left out: what fits in 64 KiB, which may be none. Input: the
    /// folder, opened to be listed, the same one at each call. Output: the entries, none after the
    /// last one, or the Windows error.
    pub(super) fn piece(&mut self, folder: &File) -> io::Result<Option<Vec<Listed>>> {
        let class = if self.begun {
            FileIdBothDirectoryInfo
        } else {
            FileIdBothDirectoryRestartInfo
        };
        self.begun = true;
        listed_once(folder, class)
    }
}

/// One call of [`Listing::piece`]. Inputs: the folder and whether the call begins or goes on.
fn listed_once(folder: &File, class: FILE_INFO_BY_HANDLE_CLASS) -> io::Result<Option<Vec<Listed>>> {
    const DOT: u16 = b'.' as u16;
    let mut buffer = vec![0_u64; 8192];
    let bytes = buffer.len() * size_of::<u64>();
    let next_at = std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, NextEntryOffset);
    let attributes_at = std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileAttributes);
    let length_at = std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileNameLength);
    let number_at = std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileId);
    let name_at = std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
    // SAFETY: the handle stays open for the call and `buffer` is writable for the bytes told.
    let read = unsafe {
        GetFileInformationByHandleEx(
            folder.as_raw_handle(),
            class,
            buffer.as_mut_ptr().cast(),
            bytes as u32,
        )
    };
    if read == 0 {
        return match last_error() {
            ERROR_NO_MORE_FILES => Ok(None),
            error => Err(code(error)),
        };
    }
    // SAFETY: the vector owns that many initialized bytes, any bytes are valid ones, and nothing
    // writes them while this borrow lives.
    let filled = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), bytes) };
    let word = |at: usize| u32::from_ne_bytes(filled[at..at + 4].try_into().expect("four"));
    let mut found = Vec::new();
    let mut at = 0;
    loop {
        let length = word(at + length_at) as usize;
        let (units, _) = filled[at + name_at..at + name_at + length].as_chunks::<2>();
        let name: Vec<u16> = units.iter().copied().map(u16::from_ne_bytes).collect();
        if name != [DOT] && name != [DOT, DOT] {
            let number = &filled[at + number_at..at + number_at + 8];
            found.push(Listed {
                name: OsString::from_wide(&name),
                number: u64::from_ne_bytes(number.try_into().expect("eight")),
                attributes: word(at + attributes_at),
            });
        }
        match word(at + next_at) as usize {
            0 => return Ok(Some(found)),
            next => at += next,
        }
    }
}

/// What the link or junction an open handle names leads to, as the disk holds it. Input: the
/// handle, opened as the link itself. Output: the target in UTF-16 units, none for a reparse
/// point that is neither, or the Windows error.
pub fn link_of(link: &File) -> io::Result<Option<Vec<u16>>> {
    Ok(link_target(&reparse_data(link)?))
}

/// The bytes the reparse point of an open file or folder holds. Input: the handle, opened as the link itself
/// for synchronous use. Output: the bytes, or the Windows error.
pub(super) fn reparse_data(link: &File) -> io::Result<Vec<u8>> {
    let mut data = vec![0_u8; REPARSE_BYTES_MAX];
    let mut length = 0_u32;
    // SAFETY: the handle stays open for the call, `data` is writable for the bytes told, and no
    // overlapped block is needed for a handle opened for synchronous use.
    let read = unsafe {
        DeviceIoControl(
            link.as_raw_handle(),
            FSCTL_GET_REPARSE_POINT,
            std::ptr::null(),
            0,
            data.as_mut_ptr().cast(),
            data.len() as u32,
            &mut length,
            std::ptr::null_mut(),
        )
    };
    if read == 0 {
        return Err(code(last_error()));
    }
    data.truncate(length as usize);
    Ok(data)
}

/// Makes the new file `name` in a held folder with the user as owner and the private list from
/// its first moment. Inputs: the folder and one plain name. Output: the file, open to read and
/// write, `AlreadyExists` for a taken name, or the error.
pub fn create_private_file_at(folder: &File, name: &OsStr) -> io::Result<File> {
    private_file_at(folder, name, 0)
}

/// Makes the new file `name` as [`create_private_file_at`] does, for [`hand_down`]: its handle may
/// also change its list. Inputs: a folder in an agent's home and one plain name. Output: the
/// file, which only its owner has rights to yet, `AlreadyExists` for a taken name, or the error.
pub fn create_in_home_at(folder: &File, name: &OsStr) -> io::Result<File> {
    private_file_at(folder, name, WRITE_DAC)
}

/// The work of [`create_private_file_at`] and [`create_in_home_at`]. Inputs: the folder, the name
/// and the access added. Output: the file, or the error.
fn private_file_at(folder: &File, name: &OsStr, extra: u32) -> io::Result<File> {
    assert!(extra == 0 || extra == WRITE_DAC);
    let units = segment(name)?;
    let user = user_sid()?;
    let planned = Planned::new(&user, &list(&user, false), None)?;
    let access = FILE_READ_DATA
        | FILE_WRITE_DATA
        | FILE_READ_ATTRIBUTES
        | FILE_WRITE_ATTRIBUTES
        | READ_CONTROL
        | DELETE
        | extra;
    nt_open(
        folder,
        &units,
        access,
        FILE_CREATE,
        Kind::NotFolder,
        Some(&planned),
    )
}

/// Makes the new folder `name` in a held folder an agent's home: the user as owner, the private
/// list from its first moment, and what is made in it marked as inherited, so that Windows takes
/// an entry off all of it once it is taken off the home. Inputs: the folder and one plain name.
/// Output: the home, `AlreadyExists` for a taken name, or the error.
pub fn make_home_at(folder: &File, name: &OsStr) -> io::Result<File> {
    let own = list(&user_sid()?, true);
    let home = create_folder_at(folder, name, &own)?;
    set_list(
        &again(&home, READ_CONTROL | WRITE_DAC)?,
        &own,
        SE_DACL_PROTECTED | SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ,
    )?;
    passed_on_by(&home, None)?;
    Ok(home)
}

/// The lists an agent's home passes on to a file and to a folder, worked out from one reading of its
/// own list that was judged.
#[derive(Debug)]
pub struct PassedOn {
    file: Vec<u8>,
    folder: Vec<u8>,
    agent: Option<Vec<u8>>,
}

/// Reads the list of an open folder once, refuses the folder when that list is no agent's home as
/// [`judge_home`] asks or takes changes from the folder it is in, and works out from the same reading
/// what the home passes on. Inputs: the handle, opened to read its list, and the SID of the agent's
/// container, or none before its start. Output: what it passes on, or `PermissionDenied` with the
/// reason.
pub fn passed_on_by(home: &File, agent: Option<&[u8]>) -> io::Result<PassedOn> {
    if !is_folder(home)? {
        return Err(refused("an agent's home is not a folder"));
    }
    let found = descriptor(home)?;
    // SAFETY: `found` keeps the whole descriptor until the copy is taken.
    let list = unsafe { list_in(found.0) }?;
    let read = Facts {
        list,
        ..facts(home)?
    };
    judge_home(&read, agent, &user_sid()?).map_err(refused)?;
    if !protects(&found)? {
        return Err(refused(
            "an agent's home takes rights from the folder it is in",
        ));
    }
    Ok(PassedOn {
        file: passed_on(&found, false)?,
        folder: passed_on(&found, true)?,
        agent: agent.map(<[u8]>::to_vec),
    })
}

/// Gives a file from [`create_in_home_at`] the list its home passes on to a file. Inputs: what the
/// home passes on and the file. Output: Ok, or the error.
pub fn hand_down(passed: &PassedOn, file: &File) -> io::Result<()> {
    let control = SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ;
    set_list(file, &passed.file, control)
}

/// Refuses an open file or folder in an agent's home whose list is not what the home passes on
/// ([`judge_handed_down`]), or that takes no changes from it. Inputs: what the home passes on and the
/// file or folder, opened to read its list. Output: Ok, or `PermissionDenied` with the reason.
pub fn check_handed_down(passed: &PassedOn, object: &File) -> io::Result<()> {
    let wanted = if is_folder(object)? {
        &passed.folder
    } else {
        &passed.file
    };
    judge_handed_down(
        &facts(object)?,
        wanted,
        passed.agent.as_deref(),
        &user_sid()?,
    )
    .map_err(refused)?;
    if is_protected(object)? {
        return Err(refused("a path in an agent's home takes no rights from it"));
    }
    Ok(())
}

/// Whether an open file or folder has exactly the list [`create_private_file_at`] or
/// [`super::private::create_folder_at`] with the private list gives, and nothing from the folder
/// it is in, which no other program gives a file by itself. Input: the handle, opened to read
/// its list. Output: the answer, or the error.
pub fn has_private_list(object: &File) -> io::Result<bool> {
    let Some(held) = security(object)?.list else {
        return Ok(false);
    };
    let planned = list(&user_sid()?, is_folder(object)?);
    let own = explicit(&held).map_err(refused)?;
    Ok(own == planned && uninherited(&held).map_err(refused)? == planned)
}

/// Whether an open folder has access entries of its own, or none at all, so a new folder in its
/// place would not have the same list. Entries Windows does not mark as inherited count as its
/// own unless the list is, entry for entry, what a new folder there gets and takes changes from
/// the folder above. Inputs: the folder and the one it is in, both opened to read their lists.
/// Output: the answer, or the error.
pub fn has_own_list(object: &File, above: &File) -> io::Result<bool> {
    let Some(held) = security(object)?.list else {
        return Ok(true);
    };
    let all = uninherited(&held).map_err(refused)?;
    if all.len() == NO_ENTRIES.len() {
        return Ok(true);
    }
    if explicit(&held).map_err(refused)?.len() == NO_ENTRIES.len() {
        return Ok(false);
    }
    if is_protected(object)? {
        return Ok(true);
    }
    Ok(all != uninherited(&passed_on(&descriptor(above)?, true)?).map_err(refused)?)
}

/// Deletes what a held handle names, never by a path, a read-only one too and without changing
/// its attributes, which another name of the file would share. Its name goes when the handle is
/// closed. Input: the handle, opened with delete access. Output: Ok, or the Windows error, a
/// sharing violation when another program does not give back its lock in time.
pub fn delete_read_only(object: &File) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE
            | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
            | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    bounded(|| {
        // SAFETY: the handle stays open for the call, which reads one whole record from
        // `disposition`.
        let marked = unsafe {
            SetFileInformationByHandle(
                object.as_raw_handle(),
                FileDispositionInfoEx,
                std::ptr::from_ref(&disposition).cast(),
                size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
            )
        };
        if marked == 0 {
            return Err(code(last_error()));
        }
        Ok(())
    })
}

/// How often a file follows its folder's list while that one changes.
const FOLLOWS_MAX: usize = 16;

/// Gives the file `name` in a held folder the list a new file there gets, and takes its integrity
/// label off, so what an agent's box could do with it ends. In between it has the private list,
/// is opened with nobody else able to write, move or remove it, and is written to the disk. Both are
/// read back, and so is the folder's list, which the file follows once more when it changed: a helper
/// that takes an agent off the folder meanwhile comes to the file after the folder, so either it or this
/// call sees the other's change. A stop part way leaves a file its owner can use, and the same call finishes it.
/// A program that already holds a right to change the file's list keeps it. Inputs: the folder,
/// opened to read its list, one plain name and the file's volume and id. Output: Ok, or the
/// error: a sharing violation while another program could change the file, `PermissionDenied`
/// for a link, for another file, for one with a second name, or for a list that did not hold.
pub fn list_again(folder: &File, name: &OsStr, id: (u64, [u8; 16])) -> io::Result<()> {
    let units = segment(name)?;
    let rights = nt_create(
        folder,
        &units,
        &Call {
            access: READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES,
            share: SHARE_ALL,
            disposition: FILE_OPEN,
            options: FILE_NON_DIRECTORY_FILE | FILE_OPEN_NO_RECALL,
        },
        None,
    )?;
    let attributes = only_file(&rights, id)?;
    set_list(&rights, &list(&user_sid()?, false), SE_DACL_PROTECTED)?;
    let flushed = if attributes & FILE_ATTRIBUTE_READONLY == 0 {
        FILE_APPEND_DATA
    } else {
        0
    };
    let alone = nt_create(
        folder,
        &units,
        &Call {
            access: FILE_READ_DATA
                | flushed
                | FILE_READ_ATTRIBUTES
                | READ_CONTROL
                | WRITE_OWNER
                | SYNCHRONIZE,
            share: FILE_SHARE_READ,
            disposition: FILE_OPEN,
            options: FILE_NON_DIRECTORY_FILE | FILE_OPEN_NO_RECALL | FILE_SYNCHRONOUS_IO_NONALERT,
        },
        None,
    )?;
    only_file(&alone, id)?;
    if security(&alone)?.label.is_some() {
        take_label_off(&alone)?;
    }
    if flushed != 0 {
        alone.sync_all()?;
    }
    for _ in 0..FOLLOWS_MAX {
        let from = security(folder)?.list;
        follow(folder, &rights, &alone)?;
        if security(folder)?.list == from {
            return Ok(());
        }
    }
    Err(refused("a folder's access list kept changing"))
}

/// Gives a file the list its folder passes on right now. Inputs: the folder, the file as it was opened to
/// change its list and as it is held alone. Output: Ok once both are read back, or the error.
fn follow(folder: &File, rights: &File, alone: &File) -> io::Result<()> {
    let wanted = passed_on(&descriptor(folder)?, false)?;
    set_list(
        rights,
        &wanted,
        SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ,
    )?;
    let Security {
        list: Some(held),
        label: left,
        ..
    } = security(alone)?
    else {
        return Err(refused("a file has no access list after it took one"));
    };
    let held = uninherited(&held).map_err(refused)?;
    if held != uninherited(&wanted).map_err(refused)? {
        return Err(refused("a file did not take the access list of its folder"));
    }
    match left.as_deref().map(label).transpose().map_err(refused)? {
        None | Some(None) => Ok(()),
        Some(Some(_)) => Err(refused("a file kept its integrity label")),
    }
}

/// Gives the entry `name` in a held folder the private list, whatever rights to it there are, so
/// its owner can remove it. Inputs: the folder and one plain name. Output: Ok,
/// `PermissionDenied` with nothing changed for a name that is not the disk's own for the entry,
/// such as a short one, and for a file with a second name, which would lose its rights too, or
/// the Windows error.
pub fn open_up_at(folder: &File, name: &OsStr) -> io::Result<()> {
    let call = Call {
        access: READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES,
        share: SHARE_ALL,
        disposition: FILE_OPEN,
        options: FILE_OPEN_NO_RECALL,
    };
    let units = segment(name)?;
    let opened = nt_create(folder, &units, &call, None)?;
    let place = final_name(&opened)?;
    let own = place.rsplit(|unit| *unit == u16::from(b'\\')).next();
    if !own.is_some_and(|own| same_in_any_case(own, &units)) {
        return Err(refused("the disk lists this entry under another name"));
    }
    let folder = is_folder(&opened)?;
    let standard: FILE_STANDARD_INFO = info(&opened, FileStandardInfo)?;
    if !folder && standard.NumberOfLinks != 1 {
        return Err(refused("a file with a second name keeps its rights"));
    }
    set_list(&opened, &list(&user_sid()?, folder), SE_DACL_PROTECTED)
}

/// Whether an open handle names a real folder, a junction or link to one never.
fn is_folder(object: &File) -> io::Result<bool> {
    let tag: FILE_ATTRIBUTE_TAG_INFO = info(object, FileAttributeTagInfo)?;
    let shape = FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT;
    Ok(tag.FileAttributes & shape == FILE_ATTRIBUTE_DIRECTORY)
}

/// Refuses an open file that is a link, is not the one of an id, or has a second name, under
/// which its list could be changed again. Output: its attributes, or the refusal.
fn only_file(file: &File, id: (u64, [u8; 16])) -> io::Result<u32> {
    let found = stat(file)?;
    if (found.volume, found.id) != id {
        return Err(refused("another file stands where one was placed"));
    }
    if found.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(refused(
            "a link does not take the access list of its folder",
        ));
    }
    let standard: FILE_STANDARD_INFO = info(file, FileStandardInfo)?;
    if standard.NumberOfLinks != 1 {
        return Err(refused("a placed file has a second name on the disk"));
    }
    Ok(found.attributes)
}

/// The descriptor of an open object with its owner, group and access list. Input: the handle,
/// opened to read its list. Output: the descriptor, or the error.
pub(super) fn descriptor(object: &File) -> io::Result<Local> {
    let mut found: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: the handle stays open for the call, which writes one descriptor it allocates.
    let status = unsafe {
        GetSecurityInfo(
            object.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut found,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(code(status));
    }
    Ok(Local(found))
}

/// Whether an open object's list takes no changes from the folder it is in. Input: the handle,
/// opened to read its list. Output: the answer, or the error.
fn is_protected(object: &File) -> io::Result<bool> {
    protects(&descriptor(object)?)
}

/// Whether the list of a descriptor that was read takes no changes from the folder above. Input: the
/// descriptor. Output: the answer, or the error.
fn protects(found: &Local) -> io::Result<bool> {
    let (mut control, mut revision) = (0, 0);
    // SAFETY: `found` keeps the whole descriptor for the call, and both out places outlive it.
    if unsafe { GetSecurityDescriptorControl(found.0, &mut control, &mut revision) } == 0 {
        return Err(code(last_error()));
    }
    Ok(control & SE_DACL_PROTECTED != 0)
}

/// A copy of the access list in a descriptor. Input: the descriptor. Output: the list, none when it
/// has none, or the error.
///
/// # Safety
///
/// `descriptor` must be a whole one that stays as it is for the call.
unsafe fn list_in(descriptor: PSECURITY_DESCRIPTOR) -> io::Result<Option<Vec<u8>>> {
    let (mut present, mut defaulted) = (0, 0);
    let mut dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: the caller gives a whole descriptor, and each out place outlives the call.
    let read =
        unsafe { GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) };
    if read == 0 {
        return Err(code(last_error()));
    }
    // SAFETY: the list lies in the descriptor, which the caller keeps until the copy is taken.
    let list = unsafe { copied(dacl) };
    Ok(list.filter(|_| present != 0))
}

/// The list Windows gives a new file or folder in a folder, worked out from the folder's own by the
/// system and not by a path. Inputs: the folder's descriptor and whether the new entry is a folder.
/// Output: the list, or the error.
pub(super) fn passed_on(parent: &Local, to_folder: bool) -> io::Result<Vec<u8>> {
    passed_to(parent, std::ptr::null_mut(), to_folder)
}

/// The list Windows gives a file or folder that is in a folder already when it passes its own one on:
/// what the folder has for whoever creates something is for the owner and the group of the file. Inputs:
/// both descriptors and whether the one below is a folder. Output: the list, or the error.
pub(super) fn passed_on_to(parent: &Local, object: &Local, is_folder: bool) -> io::Result<Vec<u8>> {
    let (mut owner, mut group) = (std::ptr::null_mut(), std::ptr::null_mut());
    let (mut defaulted, mut descriptor) = (0, SECURITY_DESCRIPTOR::default());
    let named: PSECURITY_DESCRIPTOR = (&raw mut descriptor).cast();
    // SAFETY: `object` keeps the whole descriptor, and the owner and group in it, for these calls and the
    // one below, each out place outlives its call and `named` is one descriptor this frame owns.
    let built = unsafe {
        GetSecurityDescriptorOwner(object.0, &mut owner, &mut defaulted) != 0
            && GetSecurityDescriptorGroup(object.0, &mut group, &mut defaulted) != 0
            && InitializeSecurityDescriptor(named, SECURITY_DESCRIPTOR_REVISION) != 0
            && SetSecurityDescriptorOwner(named, owner, 0) != 0
            && SetSecurityDescriptorGroup(named, group, 0) != 0
    };
    if !built {
        return Err(code(last_error()));
    }
    passed_to(parent, named, is_folder)
}

/// The work of [`passed_on`] and [`passed_on_to`], whose `creator` is null or a whole descriptor with an
/// owner and a group that outlives the call.
fn passed_to(
    parent: &Local,
    creator: PSECURITY_DESCRIPTOR,
    to_folder: bool,
) -> io::Result<Vec<u8>> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: `token` outlives the call, which writes one handle to it.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(code(last_error()));
    }
    // SAFETY: the call above gave this handle, and nothing else owns it.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mapping = GENERIC_MAPPING {
        GenericRead: FILE_GENERIC_READ,
        GenericWrite: FILE_GENERIC_WRITE,
        GenericExecute: FILE_GENERIC_EXECUTE,
        GenericAll: FILE_ALL_ACCESS,
    };
    let flags = if creator.is_null() {
        SEF_DACL_AUTO_INHERIT
    } else {
        SEF_DACL_AUTO_INHERIT | SEF_AVOID_OWNER_CHECK | SEF_AVOID_PRIVILEGE_CHECK
    };
    let mut made: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: the parent's descriptor, the creator's, the token and the mapping outlive the call, a new
    // object without a descriptor or a type of its own is allowed, and `made` takes one descriptor.
    let worked_out = unsafe {
        CreatePrivateObjectSecurityEx(
            parent.0,
            creator,
            &mut made,
            std::ptr::null(),
            i32::from(to_folder),
            flags,
            token.as_raw_handle(),
            &mapping,
        )
    };
    if worked_out == 0 {
        return Err(code(last_error()));
    }
    let made = Worked(made);
    // SAFETY: the descriptor is the whole one made above, which `made` keeps until the copy is taken.
    let list = unsafe { list_in(made.0) }?;
    list.ok_or_else(|| refused("a folder passes no access list on"))
}

/// A descriptor [`CreatePrivateObjectSecurityEx`] made, given back when dropped.
struct Worked(PSECURITY_DESCRIPTOR);

impl Drop for Worked {
    fn drop(&mut self) {
        // SAFETY: the descriptor came from the call this one undoes, and only this value has it.
        unsafe { DestroyPrivateObjectSecurity(&self.0) };
    }
}

/// Sets the access list of an open object as it is given, with nothing worked out from the folder
/// it is in. Inputs: the handle, opened to change its list, the list and the control bits.
/// Output: Ok, or the Windows error.
fn set_list(object: &File, wanted: &[u8], control: u16) -> io::Result<()> {
    let list = Words::from_bytes(wanted);
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let place: PSECURITY_DESCRIPTOR = (&raw mut descriptor).cast();
    // SAFETY: `place` is one descriptor this frame owns, and the list it points to outlives it.
    let built = unsafe {
        InitializeSecurityDescriptor(place, SECURITY_DESCRIPTOR_REVISION) != 0
            && SetSecurityDescriptorDacl(place, 1, list.words.as_ptr().cast(), 0) != 0
            && SetSecurityDescriptorControl(place, control, control) != 0
    };
    if !built {
        return Err(code(last_error()));
    }
    set_security(object, DACL_SECURITY_INFORMATION, place)
}

/// Takes the integrity label off an open object, which then has the usual level. Input: the
/// handle, opened to change its owner, the right Windows asks for this. Output: Ok, or the
/// Windows error.
fn take_label_off(object: &File) -> io::Result<()> {
    let none = Words::from_bytes(&list_from(&NO_ENTRIES, &[]).map_err(refused)?);
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let place: PSECURITY_DESCRIPTOR = (&raw mut descriptor).cast();
    // SAFETY: `place` is one descriptor this frame owns, and the list it points to outlives it.
    let built = unsafe {
        InitializeSecurityDescriptor(place, SECURITY_DESCRIPTOR_REVISION) != 0
            && SetSecurityDescriptorSacl(place, 1, none.words.as_ptr().cast(), 0) != 0
    };
    if !built {
        return Err(code(last_error()));
    }
    set_security(object, LABEL_SECURITY_INFORMATION, place)
}

fn set_security(
    object: &File,
    part: OBJECT_SECURITY_INFORMATION,
    descriptor: PSECURITY_DESCRIPTOR,
) -> io::Result<()> {
    bounded(|| {
        // SAFETY: the handle stays open for the call, and both callers pass a descriptor that is
        // whole and outlives it.
        if unsafe { SetKernelObjectSecurity(object.as_raw_handle(), part, descriptor) } == 0 {
            return Err(code(last_error()));
        }
        Ok(())
    })
}
