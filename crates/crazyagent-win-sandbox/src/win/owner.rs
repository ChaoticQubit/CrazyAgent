use super::acl::{ACL_BYTES_MAX, Local};
use super::container::sid;
use super::{BoundaryError, last_error, windows};
use crate::dacl::{
    ALL_APPLICATION_PACKAGES, ANCESTOR_CHANGES, DENY_TYPES, DRIVE_ROOT_RIGHTS, FILE_CHANGES,
    OWN_FOLDER_CHANGES, Part, SID_BYTES_MAX, SYSTEM, first_changeable_part, held_only_by,
    holds_allow, read_root_refused,
};
use crate::plan::granted_read_roots;
use crate::profile::BoundaryProfile;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_INVALID_NAME, ERROR_INVALID_SID,
    ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, GENERIC_ALL, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetLengthSid, GetTokenInformation, IsValidSid,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, TOKEN_ELEVATION, TOKEN_ELEVATION_TYPE,
    TOKEN_INFORMATION_CLASS, TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenElevationType,
    TokenElevationTypeFull, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, DELETE, FILE_APPEND_DATA, FILE_DELETE_CHILD, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA, GetVolumeInformationW, OPEN_EXISTING,
    READ_CONTROL, WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::SystemServices::{
    ACCESS_DENIED_ACE_TYPE, ACCESS_DENIED_CALLBACK_ACE_TYPE,
    ACCESS_DENIED_CALLBACK_OBJECT_ACE_TYPE, ACCESS_DENIED_OBJECT_ACE_TYPE,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::UI::Shell::GetUserProfileDirectoryW;

const TOKEN_USER_BYTES_MAX: usize = 256;
const FILE_PERSISTENT_ACLS: u32 = 0x0000_0008;
const FOLDERS_MAX: usize = 128;
const HOME_UNITS_MAX: usize = 32768;

const _: () = assert!(
    FILE_CHANGES
        == FILE_WRITE_DATA
            | FILE_APPEND_DATA
            | FILE_WRITE_EA
            | FILE_WRITE_ATTRIBUTES
            | DELETE
            | WRITE_DAC
            | WRITE_OWNER
            | GENERIC_WRITE
            | GENERIC_ALL
);
const _: () = assert!(OWN_FOLDER_CHANGES == FILE_CHANGES | FILE_DELETE_CHILD);
const _: () = assert!(
    ANCESTOR_CHANGES
        == FILE_DELETE_CHILD | DELETE | WRITE_DAC | WRITE_OWNER | GENERIC_WRITE | GENERIC_ALL
);
const _: () = assert!(size_of::<TOKEN_USER>() < TOKEN_USER_BYTES_MAX);
const _: () = assert!(
    DENY_TYPES[0] as u32 == ACCESS_DENIED_ACE_TYPE
        && DENY_TYPES[1] as u32 == ACCESS_DENIED_OBJECT_ACE_TYPE
        && DENY_TYPES[2] as u32 == ACCESS_DENIED_CALLBACK_ACE_TYPE
        && DENY_TYPES[3] as u32 == ACCESS_DENIED_CALLBACK_OBJECT_ACE_TYPE
);

/// Refuses a program the engine would start with its own rights unless only SYSTEM, the
/// administrators, TrustedInstaller and the engine's own user can change it, the Windows twin
/// of the Unix owner and mode check: the file, its folder and every folder above it as
/// written, each read where it sits without following a link, owned by one of them and with
/// no other SID given a right that changes it there ([`crate::dacl::other_writer`]). Input: the
/// absolute program path. Output: Ok, or the refusal or the failed step.
pub fn owner_only(program: &Path) -> Result<(), BoundaryError> {
    if !program.is_absolute() {
        return Err(BoundaryError::Refused("a program path is not absolute"));
    }
    let user = user_sid().map_err(windows("read the engine's user"))?;
    held_by(program, &user)
}

/// Refuses a program that anyone but SYSTEM, the administrators and TrustedInstaller can
/// change, this user too: the check of [`owner_only`] with no one else let through. A program
/// that passes may be started with an administrator's rights. Input: the absolute program
/// path. Output: Ok, or the refusal or the failed step.
pub fn administrators_only(program: &Path) -> Result<(), BoundaryError> {
    if !program.is_absolute() {
        return Err(BoundaryError::Refused("a program path is not absolute"));
    }
    held_by(program, &SYSTEM)
}

/// Refuses a program unless it, its folder and every folder above can be changed only by
/// SYSTEM, the administrators, TrustedInstaller and `user`. Inputs: the absolute program path
/// and that account's SID. Output: Ok, or the refusal or the failed step.
fn held_by(program: &Path, user: &[u8]) -> Result<(), BoundaryError> {
    let mut folders = program.ancestors().skip(1);
    let own = folders
        .next()
        .ok_or(BoundaryError::Refused("a program has no folder"))?;
    changed_only_by(program, user, FILE_CHANGES)?;
    changed_only_by(own, user, OWN_FOLDER_CHANGES)?;
    let mut checked = 0;
    for folder in folders {
        checked += 1;
        if checked > FOLDERS_MAX {
            return Err(BoundaryError::Refused("a program sits too deep"));
        }
        changed_only_by(folder, user, ANCESTOR_CHANGES)?;
    }
    assert!(checked <= FOLDERS_MAX);
    Ok(())
}

/// Refuses a program the engine would start with its own rights to install or update a
/// harness unless its real file, opened without following a link, passes
/// [`crate::private::judge_program`] and [`owner_only`] passes it both as written and at its
/// real place. Input: the absolute program path. Output: Ok, or the refusal with its reason
/// or the failed step.
pub fn program_trusted(program: &Path) -> Result<(), BoundaryError> {
    use std::os::windows::fs::OpenOptionsExt;
    if !program.is_absolute() {
        return Err(BoundaryError::Refused("a program path is not absolute"));
    }
    let failed = |step: &'static str| {
        move |error: std::io::Error| BoundaryError::Windows {
            step,
            code: error.raw_os_error().map_or(0, i32::cast_unsigned),
        }
    };
    let real = std::fs::canonicalize(program).map_err(failed("resolve a program"))?;
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&real)
        .map_err(failed("open a program"))?;
    if !held.metadata().map_err(failed("read a program"))?.is_file() {
        return Err(BoundaryError::Refused("a program is not a file"));
    }
    let facts = super::private::facts(&held).map_err(failed("read a program's owner and lists"))?;
    let user = user_sid().map_err(windows("read the engine's user"))?;
    crate::private::judge_program(&facts, &user).map_err(BoundaryError::Refused)?;
    drop(held);
    owner_only(program)?;
    owner_only(&real)
}

/// Refuses a file or folder unless one of the trusted owners owns it and no other SID holds
/// any of `rights` on it. Inputs: the path, the engine's user SID and the rights that count
/// here. Output: Ok, or the refusal or the failed step.
fn changed_only_by(path: &Path, user: &[u8], rights: u32) -> Result<(), BoundaryError> {
    let (owner, dacl) =
        security(path).map_err(windows("read a program's owner and access list"))?;
    held_only_by(&owner, dacl.as_deref(), user, rights).map_err(BoundaryError::Refused)
}

/// The first part of `path`, the entry first, that an account other than SYSTEM, the
/// administrators, TrustedInstaller and the engine's own user can change, each part read
/// where it sits without following a link ([`crate::dacl::first_changeable_part`]). A
/// relative or too deep path, or an unread user, names the path itself. Input: the path.
/// Output: the part, or none.
pub fn changeable_part(path: &Path) -> Option<PathBuf> {
    let Ok(user) = user_sid() else {
        return Some(path.to_path_buf());
    };
    if !path.is_absolute() || path.ancestors().nth(FOLDERS_MAX + 1).is_some() {
        return Some(path.to_path_buf());
    }
    let parts: Vec<Part> = path.ancestors().map(read_part).collect();
    assert!(!parts.is_empty() && parts.len() <= FOLDERS_MAX + 1);
    first_changeable_part(&parts, &user)
        .and_then(|depth| path.ancestors().nth(depth))
        .map(Path::to_path_buf)
}

/// Reads one part of a path where it sits, without following a link: missing when Windows
/// finds no file or folder there, unreadable on any other failure. Input: the part.
/// Output: the read.
fn read_part(part: &Path) -> Part {
    match security(part) {
        Ok((owner, list)) => Part::Found {
            owner,
            list,
            folder: std::fs::symlink_metadata(part).is_ok_and(|metadata| metadata.is_dir()),
        },
        Err(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => Part::Missing,
        Err(_) => Part::Unreadable,
    }
}

/// Whether the boundary refuses `path` as a read root of `container` before its helper runs
/// ([`crate::dacl::read_root_refused`]): its list is read where it sits, and only when neither
/// every app container nor this one reads it ([`crate::dacl::reads_root`]) is it opened for
/// `WRITE_DAC`, the right the helper's write takes; anything it cannot read is left to the
/// helper, which names it. Inputs: the read root and the container name. Output: true to refuse.
pub fn unreadable_root(path: &Path, container: &str) -> bool {
    let (Ok((_, Some(list))), Ok(own)) = (security(path), sid(container)) else {
        return false;
    };
    let folder = std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    read_root_refused(&list, &own.bytes(), folder, || {
        !matches!(opened(path, WRITE_DAC), Err(ERROR_ACCESS_DENIED))
    })
}

/// The first read root of `profile` the boundary refuses before its helper runs
/// ([`unreadable_root`]), among those the helper grants ([`crate::plan::granted_read_roots`]).
/// Input: the profile. Output: that root, or none.
pub fn unreadable_read_root(profile: &BoundaryProfile) -> Option<&str> {
    granted_read_roots(profile)
        .into_iter()
        .find(|root| unreadable_root(Path::new(root), &profile.container))
}

/// The root of the drive or share an absolute path sits on, its last ancestor in the same
/// form: `C:\` for `C:\x`, `\\?\C:\` for `\\?\C:\x`. Input: the path. Output: the root, or
/// none for a relative path.
fn drive_root(path: &Path) -> Option<&Path> {
    if !path.is_absolute() {
        return None;
    }
    let root = path.ancestors().last()?;
    assert!(root.parent().is_none());
    assert!(path.starts_with(root));
    Some(root)
}

/// Whether the volume whose root is `root` keeps access lists (`FILE_PERSISTENT_ACLS`); FAT
/// and exFAT do not, so no list there keeps a container out. Input: the root, with its
/// trailing separator. Output: the answer, false too when Windows cannot say.
pub(super) fn keeps_access_lists(root: &Path) -> bool {
    let wide: Vec<u16> = root
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    if wide[..wide.len() - 1].contains(&0) {
        return false;
    }
    let mut flags = 0_u32;
    let read = unsafe {
        GetVolumeInformationW(
            wide.as_ptr(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut flags,
            std::ptr::null_mut(),
            0,
        )
    };
    read != 0 && flags & FILE_PERSISTENT_ACLS != 0
}

/// Whether the list of `path` itself, read where it sits, keeps every app container from
/// reading its attributes: no plain allow gives ALL APPLICATION PACKAGES
/// [`DRIVE_ROOT_RIGHTS`] on it ([`holds_allow`]). A path with no list grants everyone, and
/// one whose list cannot be read is left to the launch. Input: the path. Output: true to
/// refuse.
fn attributes_unreadable(path: &Path) -> bool {
    matches!(
        security(path),
        Ok((_, Some(list))) if !holds_allow(&list, &ALL_APPLICATION_PACKAGES, DRIVE_ROOT_RIGHTS)
    )
}

/// The first drive root among `paths`' roots ([`drive_root`]) on a volume that keeps access
/// lists ([`keeps_access_lists`]) whose list keeps every app container from reading its
/// attributes ([`attributes_unreadable`]), each root asked once: a boxed Node.js fails to
/// resolve a path there (V244-WIN-ADMIN-STEP). Input: the paths. Output: that root, or none.
pub fn unreadable_drive_root<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Option<PathBuf> {
    let mut asked: Vec<&Path> = Vec::new();
    for root in paths.into_iter().filter_map(drive_root) {
        if asked.contains(&root) {
            continue;
        }
        asked.push(root);
        if keeps_access_lists(root) && attributes_unreadable(root) {
            return Some(root.to_path_buf());
        }
    }
    None
}

/// Opens the file or folder at `path` itself for `access`, with the link flag so a link or
/// junction there is opened, never what it leads to, sharing every kind of access. Inputs:
/// the path and the access. Output: the handle, or the Windows error.
fn opened(path: &Path, access: u32) -> Result<OwnedHandle, u32> {
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    if wide[..wide.len() - 1].contains(&0) {
        return Err(ERROR_INVALID_NAME);
    }
    let opened = unsafe {
        CreateFileW(
            wide.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if opened == INVALID_HANDLE_VALUE {
        return Err(last_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(opened) })
}

/// Reads the owner SID and a copy of the access list of the file or folder at `path` itself,
/// opened with the link flag so a link or junction there is read, never what it leads to.
/// Relies on the handle staying open for the call, on the owner and list pointing into the
/// descriptor the call allocated, and on that descriptor staying alive until both are copied.
/// Input: the path. Output: the owner and the list (None when it has none), or the error.
fn security(path: &Path) -> Result<(Vec<u8>, Option<Vec<u8>>), u32> {
    let handle = opened(path, READ_CONTROL)?;
    let mut owner: PSID = std::ptr::null_mut();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            handle.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(status);
    }
    let descriptor = Local(descriptor);
    let owner = sid_bytes(owner)?;
    let list = if dacl.is_null() {
        None
    } else {
        let size = usize::from(unsafe { (*dacl).AclSize });
        assert!((8..=ACL_BYTES_MAX).contains(&size));
        Some(unsafe { std::slice::from_raw_parts(dacl.cast::<u8>(), size) }.to_vec())
    };
    drop(descriptor);
    drop(handle);
    Ok((owner, list))
}

/// The engine's own user SID, read from its process token. Output: the SID bytes, or the
/// Windows error.
pub(super) fn user_sid() -> Result<Vec<u8>, u32> {
    token_user(&process_token()?)
}

/// This account's own folder, such as `C:\Users\mira`, from the list Windows keeps of its accounts
/// and never from a variable, which another folder may be put in. Output: the folder, or the
/// Windows error.
pub(super) fn user_home() -> Result<PathBuf, u32> {
    let token = process_token()?;
    let mut units = vec![0_u16; HOME_UNITS_MAX];
    let mut size = HOME_UNITS_MAX as u32;
    // SAFETY: the token is open, and the buffer is writable for the size passed.
    let found =
        unsafe { GetUserProfileDirectoryW(token.as_raw_handle(), units.as_mut_ptr(), &mut size) };
    if found == 0 {
        return Err(last_error());
    }
    let end = units.iter().position(|unit| *unit == 0);
    units.truncate(end.expect("the name ends in a zero"));
    Ok(PathBuf::from(OsString::from_wide(&units)))
}

/// Opens this process's token to read it. Output: the token, or the Windows error.
fn process_token() -> Result<OwnedHandle, u32> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: `token` outlives the call, which writes one handle to it.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(last_error());
    }
    // SAFETY: the call above gave this handle, and nothing else owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(token) })
}

/// Tells whether the engine runs with an elevated token, as an administrator who accepted
/// the elevation prompt does, so a harness install or update can be refused as the Windows
/// twin of running as root. Output: the answer, or the failed step with its Windows error.
pub fn elevated() -> Result<bool, BoundaryError> {
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    own_token(TokenElevation, &mut elevation)
        .map_err(windows("read the engine's token elevation"))?;
    Ok(elevation.TokenIsElevated != 0)
}

/// Tells whether an elevated engine has a twin without an administrator's rights, as one the
/// user started with "Run as administrator" does. An elevated engine without one belongs to
/// an account whose every program is elevated: the built-in Administrator, or any
/// administrator while User Account Control is off. Output: the answer, or the failed step.
pub fn elevated_on_request() -> Result<bool, BoundaryError> {
    let mut kind: TOKEN_ELEVATION_TYPE = 0;
    own_token(TokenElevationType, &mut kind)
        .map_err(windows("read the engine's token elevation type"))?;
    Ok(kind == TokenElevationTypeFull)
}

/// Reads one plain value of the engine's own token. Relies on `T` being the type Windows
/// writes for `class`, which every caller here pairs. Inputs: the class and the value's
/// place. Output: nothing, or the Windows error.
pub(super) fn own_token<T>(class: TOKEN_INFORMATION_CLASS, value: &mut T) -> Result<(), u32> {
    let bytes = size_of::<T>() as u32;
    let token = process_token()?;
    let mut written = 0_u32;
    // SAFETY: `value` is writable for the `bytes` told, and both outlive the call.
    let read = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            class,
            std::ptr::from_mut(value).cast(),
            bytes,
            &mut written,
        )
    };
    if read == 0 {
        return Err(last_error());
    }
    assert_eq!(written, bytes);
    Ok(())
}

/// The user SID a token names. Relies on the buffer, aligned for `TOKEN_USER` and as long
/// as Windows asked for, outliving the read of the SID it holds. Input: a token opened with
/// `TOKEN_QUERY`. Output: the SID bytes, or the Windows error.
pub(super) fn token_user(token: &OwnedHandle) -> Result<Vec<u8>, u32> {
    let mut needed = 0_u32;
    unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            std::ptr::null_mut(),
            0,
            &mut needed,
        )
    };
    let bytes = needed as usize;
    if !(size_of::<TOKEN_USER>()..=TOKEN_USER_BYTES_MAX).contains(&bytes) {
        return Err(last_error());
    }
    let mut buffer = vec![0_u64; bytes.div_ceil(size_of::<u64>())];
    let read = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    };
    if read == 0 {
        return Err(last_error());
    }
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    sid_bytes(user.User.Sid)
}

/// Copies a SID Windows returned. Relies on `sid`, when not null, pointing at memory that
/// stays alive for the call. Input: the SID. Output: its bytes, or `ERROR_INVALID_SID`.
pub(super) fn sid_bytes(sid: PSID) -> Result<Vec<u8>, u32> {
    if sid.is_null() || unsafe { IsValidSid(sid) } == 0 {
        return Err(ERROR_INVALID_SID);
    }
    let size = unsafe { GetLengthSid(sid) } as usize;
    assert!((8..=SID_BYTES_MAX).contains(&size));
    Ok(unsafe { std::slice::from_raw_parts(sid.cast::<u8>(), size) }.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    fn users(path: &Path, change: &[&str]) {
        let changed = Command::new("icacls")
            .arg(path)
            .args(change)
            .output()
            .unwrap();
        assert!(
            changed.status.success(),
            "{}",
            String::from_utf8_lossy(&changed.stderr)
        );
    }

    fn refused(program: &Path) -> bool {
        matches!(owner_only(program), Err(BoundaryError::Refused(_)))
    }

    /// #306 r2: the curl Windows ships passes and a relative path is refused. A program in a
    /// folder of this user's passes until Users may write it, add a file or a folder beside
    /// it, or delete a child of a folder above it; adding a folder above it, as Authenticated
    /// Users may at `C:\`, still passes.
    #[test]
    fn only_the_system_and_this_user_may_change_a_program_or_the_folders_above_it() {
        let shipped = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32")
            .join("curl.exe");
        owner_only(&shipped).unwrap();
        assert!(refused(Path::new("curl.exe")));

        let directory = tempfile::tempdir_in(std::env::var_os("USERPROFILE").unwrap()).unwrap();
        let above = directory.path().join("above");
        let own = above.join("own");
        fs::create_dir_all(&own).unwrap();
        let program = own.join("tool.exe");
        fs::write(&program, "").unwrap();
        owner_only(&program).unwrap();

        let remove = ["/remove:g", "*S-1-5-32-545"];
        users(&above, &["/grant", "*S-1-5-32-545:(AD)"]);
        owner_only(&program).unwrap();
        for (path, right) in [
            (&above, "(DC)"),
            (&own, "(AD)"),
            (&own, "(WD)"),
            (&program, "(W)"),
        ] {
            users(&above, &remove);
            users(path, &["/grant", &format!("*S-1-5-32-545:{right}")]);
            assert!(refused(&program), "{path:?} {right}");
            users(path, &remove);
        }
        users(&above, &remove);
        owner_only(&program).unwrap();
    }

    /// V244-WIN-ADMIN-STEP: a path's drive root is its last ancestor, the verbatim form kept;
    /// a relative path, or one relative to a drive, has none.
    #[test]
    fn a_paths_drive_root_is_its_last_ancestor_in_the_same_form() {
        assert_eq!(
            drive_root(Path::new(r"C:\Users\x")),
            Some(Path::new(r"C:\"))
        );
        assert_eq!(
            drive_root(Path::new(r"\\?\C:\Users\x")),
            Some(Path::new(r"\\?\C:\"))
        );
        assert_eq!(drive_root(Path::new(r"C:\")), Some(Path::new(r"C:\")));
        assert_eq!(drive_root(Path::new(r"Users\x")), None);
        assert_eq!(drive_root(Path::new(r"C:Users")), None);
    }

    /// V244-WIN-ADMIN-STEP: the system drive keeps access lists, asked by its plain and its
    /// verbatim root; a folder that is no volume root gets no answer, so it counts as none.
    #[test]
    fn the_system_drive_keeps_access_lists_asked_by_either_root() {
        let drive = std::env::var("SystemDrive").unwrap();
        assert!(keeps_access_lists(Path::new(&format!(r"{drive}\"))));
        assert!(keeps_access_lists(Path::new(&format!(r"\\?\{drive}\"))));
        let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        assert!(!keeps_access_lists(&windows));
    }

    /// V244-WIN-ADMIN-STEP: a folder whose own list gives every app container read attributes
    /// and synchronize, or more, on the folder itself keeps none out; one without such an
    /// entry, with read attributes alone, or with one only what it holds inherits, does. A
    /// path whose list cannot be read is left to the launch.
    #[test]
    fn a_list_without_read_attributes_for_every_app_container_keeps_them_out() {
        let directory = tempfile::tempdir_in(std::env::var_os("USERPROFILE").unwrap()).unwrap();
        let root = directory.path().join("root");
        fs::create_dir(&root).unwrap();
        let user = std::env::var("USERNAME").unwrap();
        users(
            &root,
            &["/inheritance:r", "/grant:r", &format!("{user}:(OI)(CI)(F)")],
        );
        assert!(attributes_unreadable(&root), "no entry");
        let package = "*S-1-15-2-1";
        for (rights, refused) in [
            ("(RA,S)", false),
            ("(RX)", false),
            ("(RA)", true),
            ("(OI)(CI)(IO)(RA,S)", true),
        ] {
            users(&root, &["/grant", &format!("{package}:{rights}")]);
            assert_eq!(attributes_unreadable(&root), refused, "{rights}");
            users(&root, &["/remove:g", package]);
        }
        assert!(attributes_unreadable(&root));
        assert!(!attributes_unreadable(&directory.path().join("missing")));
    }

    /// V244-WIN-ADMIN-STEP: the drive-root check skips a relative path and, on the system
    /// drive, agrees with that root's own list, asked once for many paths on it.
    #[test]
    fn the_drive_root_check_names_a_root_whose_list_keeps_app_containers_out() {
        let drive = PathBuf::from(format!(r"{}\", std::env::var("SystemDrive").unwrap()));
        let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let system = windows.join("System32");
        let expected = attributes_unreadable(&drive).then(|| drive.clone());
        eprintln!(
            "system drive root keeps app containers out: {}",
            expected.is_some()
        );
        assert_eq!(
            unreadable_drive_root([Path::new("relative"), windows.as_path(), system.as_path()]),
            expected
        );
        assert_eq!(unreadable_drive_root([Path::new("relative")]), None);
    }
}
