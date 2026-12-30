use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateDirectoryW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ,
    FILE_GENERIC_WRITE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};
use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath};

const PATH_UNITS_MAX: usize = 32768;

/// Text as UTF-16 with its closing zero. Input: the text. Output: the units.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// A path as UTF-16 with its closing zero. Input: the path. Output: the units, or an error for
/// one that holds a zero.
pub fn wide_path(path: &Path) -> io::Result<Vec<u16>> {
    let mut units: Vec<u16> = path.as_os_str().encode_wide().collect();
    if units.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    units.push(0);
    Ok(units)
}

/// Lets this process load libraries from the Windows system folder only from now on, never
/// from the folder its own program lies in. Output: nothing, or the error.
pub fn only_system_libraries() -> io::Result<()> {
    // SAFETY: the call takes a plain value.
    if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The folder for programs as Windows itself names it, never read from a variable the user can
/// set. Output: the folder, or the error.
pub fn program_files() -> io::Result<PathBuf> {
    let mut found: *mut u16 = std::ptr::null_mut();
    // SAFETY: the identifier is a constant, no token is passed, and the answer outlives the call.
    let result = unsafe {
        SHGetKnownFolderPath(&FOLDERID_ProgramFiles, 0, std::ptr::null_mut(), &mut found)
    };
    let folder = if result < 0 || found.is_null() {
        Err(io::Error::from_raw_os_error(result))
    } else {
        // SAFETY: Windows wrote a zero-terminated path there, which lives until it is freed.
        let units = unsafe {
            let length = (0..PATH_UNITS_MAX)
                .find(|at| *found.add(*at) == 0)
                .expect("the path ends");
            std::slice::from_raw_parts(found, length)
        };
        Ok(PathBuf::from(OsString::from_wide(units)))
    };
    // SAFETY: the block, or none, was given to this caller to free, and nothing uses it now.
    unsafe { CoTaskMemFree(found.cast_const().cast()) };
    folder
}

/// Owner and access list for something this program makes, in Windows' own text form.
pub struct Security {
    descriptor: PSECURITY_DESCRIPTOR,
}

impl Security {
    /// Reads the text form. Input: a constant of this crate. Output: the owner and list, or
    /// the error.
    pub fn new(text: &'static str) -> io::Result<Self> {
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: the text is zero-terminated and the answer outlives the call.
        let read = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide(text).as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        };
        if read == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { descriptor })
    }

    /// The form Windows takes when something is made. It is valid while this value lives.
    /// Output: the attributes.
    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.descriptor,
            bInheritHandle: 0,
        }
    }
}

impl Drop for Security {
    fn drop(&mut self) {
        // SAFETY: Windows gave this block to this value alone to free.
        unsafe { LocalFree(self.descriptor) };
    }
}

/// Makes a folder with this owner and list; one that is there already is left as it is. Inputs:
/// the path and the security. Output: nothing, or the error.
pub fn make_folder(path: &Path, security: &Security) -> io::Result<()> {
    let name = wide_path(path)?;
    // SAFETY: the name is zero-terminated, and it and the attributes outlive the call.
    if unsafe { CreateDirectoryW(name.as_ptr(), &security.attributes()) } == 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error);
        }
    }
    Ok(())
}

/// Makes a new file with this owner and list, and refuses a name that is taken. Only the list
/// keeps others out while it is open. Inputs: the path and the security. Output: the file, open
/// to write, or the error.
pub fn make_file(path: &Path, security: &Security) -> io::Result<File> {
    let name = wide_path(path)?;
    // SAFETY: the name is zero-terminated, and it and the attributes outlive the call.
    let made = unsafe {
        CreateFileW(
            name.as_ptr(),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            &security.attributes(),
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    };
    if made == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call above gave this handle, and nothing else owns it.
    Ok(File::from(unsafe { OwnedHandle::from_raw_handle(made) }))
}

/// Has Windows remove a file, or a folder that is empty by then, at the next restart. Input: the
/// path. Output: nothing, or the error.
pub fn remove_at_restart(path: &Path) -> io::Result<()> {
    let name = wide_path(path)?;
    // SAFETY: the name is zero-terminated and outlives the call; no new name means removal.
    let noted =
        unsafe { MoveFileExW(name.as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT) };
    if noted == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
