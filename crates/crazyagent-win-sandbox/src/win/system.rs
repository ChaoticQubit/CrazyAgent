use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath};

const FOLDER_UNITS_START: usize = 260;
const FOLDER_UNITS_MAX: usize = 32768;
const VERSION_BYTES_MAX: u32 = 1 << 20;
const VERSION_SIGNATURE: u32 = 0xFEEF_04BD;
const _: () = assert!(FOLDER_UNITS_START >= 2 && FOLDER_UNITS_START <= FOLDER_UNITS_MAX);

/// The Windows system folder, such as `C:\Windows\system32`, as GetSystemDirectoryW names
/// it, never read from a variable the user's environment can set. Only administrators can
/// create a file in it. Output: the folder, or the I/O error.
pub fn system_folder() -> io::Result<PathBuf> {
    let mut units = vec![0u16; FOLDER_UNITS_START];
    for _ in 0..2 {
        assert!(units.len() <= FOLDER_UNITS_MAX);
        let wrote = unsafe { GetSystemDirectoryW(units.as_mut_ptr(), units.len() as u32) } as usize;
        if wrote == 0 {
            return Err(io::Error::last_os_error());
        }
        if wrote < units.len() {
            units.truncate(wrote);
            if units.contains(&0) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "system folder holds a zero",
                ));
            }
            return Ok(PathBuf::from(OsString::from_wide(&units)));
        }
        if wrote > FOLDER_UNITS_MAX {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "system folder too long",
            ));
        }
        units = vec![0u16; wrote];
    }
    Err(io::Error::other("system folder changed while it was read"))
}

/// The folder for programs as Windows itself names it, never read from a variable the user can
/// set. Output: the folder.
///
/// # Errors
///
/// The error Windows gives when it does not name the folder.
///
/// # Panics
///
/// Panics for a path longer than Windows holds.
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
            let length = (0..FOLDER_UNITS_MAX)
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

/// The version a program file carries in itself, read without starting it. Input: the file's
/// path. Output: its four numbers.
///
/// # Errors
///
/// The system's own for a file that is missing or carries no version,
/// [`io::ErrorKind::InvalidInput`] for a path with a zero in it, or
/// [`io::ErrorKind::InvalidData`] for a version that is not whole.
pub fn file_version(program: &Path) -> io::Result<[u16; 4]> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "no whole file version");
    let mut name: Vec<u16> = program.as_os_str().encode_wide().collect();
    if name.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    name.push(0);
    // SAFETY: the name ends with a zero, and no handle is asked for.
    let size = unsafe { GetFileVersionInfoSizeW(name.as_ptr(), std::ptr::null_mut()) };
    if size == 0 {
        return Err(io::Error::last_os_error());
    }
    if size > VERSION_BYTES_MAX {
        return Err(invalid());
    }
    let mut data = vec![0u8; size as usize];
    // SAFETY: the name ends with a zero and the block holds the bytes the call is told of.
    let read = unsafe { GetFileVersionInfoW(name.as_ptr(), 0, size, data.as_mut_ptr().cast()) };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    let root = [u16::from(b'\\'), 0];
    let mut at: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut length = 0;
    // SAFETY: the block is one the call above filled, and both answers outlive the call.
    let found =
        unsafe { VerQueryValueW(data.as_ptr().cast(), root.as_ptr(), &mut at, &mut length) };
    if found == 0 || at.is_null() || (length as usize) < size_of::<VS_FIXEDFILEINFO>() {
        return Err(invalid());
    }
    // SAFETY: Windows put the structure's whole length there, inside the block, which still lives.
    let fixed = unsafe { at.cast::<VS_FIXEDFILEINFO>().read_unaligned() };
    if fixed.dwSignature != VERSION_SIGNATURE {
        return Err(invalid());
    }
    let half = |both: u32| [(both >> 16) as u16, both as u16];
    let ([major, minor], [patch, build]) =
        (half(fixed.dwFileVersionMS), half(fixed.dwFileVersionLS));
    Ok([major, minor, patch, build])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// V244-WIN-GIT-SAFE-PROGRAM-PATH: the folder GetSystemDirectoryW names is absolute and
    /// holds kernel32.dll, so it is the system folder and not a guess.
    #[test]
    fn the_system_folder_is_the_absolute_folder_that_holds_kernel32() {
        let folder = system_folder().unwrap();
        assert!(folder.is_absolute(), "{}", folder.display());
        assert!(
            folder.join("kernel32.dll").is_file(),
            "{}",
            folder.display()
        );
    }

    /// The folder for programs is the one this process was told of too, and it is there.
    #[test]
    fn the_programs_folder_is_the_one_windows_sets_up() {
        let folder = program_files().unwrap();
        assert!(folder.is_absolute() && folder.is_dir(), "{folder:?}");
        let told = PathBuf::from(std::env::var_os("ProgramFiles").unwrap());
        assert_eq!(folder, told);
    }

    /// Windows' own library carries a version, which Windows gives as 6 to a program that does not
    /// say it knows a later one. An installed PowerShell 7 carries its own. A file of text and a
    /// missing one carry none.
    #[test]
    fn a_program_file_tells_its_version_without_being_started() {
        let folder = system_folder().unwrap();
        let [major, ..] = file_version(&folder.join("kernel32.dll")).unwrap();
        assert!(matches!(major, 6 | 10), "{major}");
        let powershell = program_files().unwrap().join(r"PowerShell\7\pwsh.exe");
        if powershell.is_file() {
            let [major, ..] = file_version(&powershell).unwrap();
            assert_eq!(major, 7);
        }
        let text = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(text.path(), b"7.6.11").unwrap();
        assert!(file_version(text.path()).is_err());
        assert!(file_version(&folder.join("no-such.exe")).is_err());
    }
}
