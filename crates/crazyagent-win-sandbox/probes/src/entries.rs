use crate::sys::{Handle, last, wide};
use crazyagent_win_sandbox::dacl::{
    ALL_APPLICATION_PACKAGES, DRIVE_ROOT_RIGHTS, with_allow, without_allow,
};
use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetKernelObjectSecurity, GetSecurityDescriptorControl,
    GetSecurityDescriptorDacl, InitializeSecurityDescriptor, LABEL_SECURITY_INFORMATION,
    OBJECT_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, SE_DACL_AUTO_INHERIT_REQ,
    SE_DACL_AUTO_INHERITED, SE_DACL_PROTECTED, SECURITY_DESCRIPTOR, SetKernelObjectSecurity,
    SetSecurityDescriptorControl, SetSecurityDescriptorDacl, SetSecurityDescriptorSacl,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    GetDriveTypeW, GetLogicalDrives, OPEN_EXISTING, READ_CONTROL, WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::SystemServices::SECURITY_DESCRIPTOR_REVISION;

const DRIVE_FIXED: u32 = 3;
/// Read and write as a whole for a file: what a boxed git needs on the null device.
const NULL_DEVICE_RIGHTS: u32 = 0x0012_019F;

/// One place an entry goes, for every app container or for one: on the object itself only,
/// inherited by nothing.
#[derive(Clone)]
pub struct Place {
    pub path: String,
    rights: u32,
    flags: u32,
    sid: Vec<u8>,
}

impl Place {
    /// Whether this thread may open the place with exactly the rights its entry gives.
    pub fn opens(&self) -> String {
        match open(&self.path, self.rights, self.flags) {
            Ok(_) => "yes".into(),
            Err(code) => format!("error-{code}"),
        }
    }

    /// The same place and rights with the entry naming another identifier.
    pub fn naming(self, sid: &[u8]) -> Self {
        Self {
            sid: sid.to_vec(),
            ..self
        }
    }
}

/// A folder and the rights on the folder itself for the app containers `sid` names.
pub fn folder(path: &str, rights: u32, sid: &[u8]) -> Place {
    Place {
        path: path.to_owned(),
        rights,
        flags: FILE_FLAG_BACKUP_SEMANTICS,
        sid: sid.to_vec(),
    }
}

/// The root of every fixed drive.
pub fn drive_roots() -> Vec<Place> {
    // SAFETY: the call takes nothing.
    let drives = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|at| drives & (1 << at) != 0)
        .map(|at| format!("{}:\\", char::from(b'A' + at)))
        .filter(|root| {
            // SAFETY: the root is zero-terminated and outlives the call.
            unsafe { GetDriveTypeW(wide(root).as_ptr()) == DRIVE_FIXED }
        })
        .map(|path| folder(&path, DRIVE_ROOT_RIGHTS, &ALL_APPLICATION_PACKAGES))
        .collect()
}

/// The null device: read and write.
pub fn null_device() -> Place {
    Place {
        path: r"\\.\NUL".into(),
        rights: NULL_DEVICE_RIGHTS,
        flags: 0,
        sid: ALL_APPLICATION_PACKAGES.to_vec(),
    }
}

/// The mount manager, which turns an open file into its drive letter path: read attributes and
/// synchronize.
pub fn mount_manager() -> Place {
    Place {
        path: r"\\.\MountPointManager".into(),
        rights: DRIVE_ROOT_RIGHTS,
        flags: 0,
        sid: ALL_APPLICATION_PACKAGES.to_vec(),
    }
}

fn open(path: &str, access: u32, flags: u32) -> Result<Handle, u32> {
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    // SAFETY: the path is zero-terminated and outlives the call; no template or attributes.
    let handle = unsafe {
        CreateFileW(
            wide(path).as_ptr(),
            access,
            share,
            std::ptr::null(),
            OPEN_EXISTING,
            flags,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(last());
    }
    Ok(Handle(handle))
}

fn read(object: &Handle, parts: OBJECT_SECURITY_INFORMATION) -> Result<Vec<usize>, u32> {
    let mut size = 0u32;
    // SAFETY: an empty buffer asks only for the size.
    unsafe { GetKernelObjectSecurity(object.0, parts, std::ptr::null_mut(), 0, &mut size) };
    if size == 0 {
        return Err(last());
    }
    let mut found = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    // SAFETY: the buffer holds the size Windows asked for, aligned for a descriptor.
    let done = unsafe {
        GetKernelObjectSecurity(object.0, parts, found.as_mut_ptr().cast(), size, &mut size)
    };
    if done == 0 { Err(last()) } else { Ok(found) }
}

fn printed(found: &mut [usize], parts: OBJECT_SECURITY_INFORMATION) -> Result<String, u32> {
    let mut line: *mut u16 = std::ptr::null_mut();
    let mut units = 0u32;
    // SAFETY: the descriptor is one Windows wrote whole, and both answers outlive the call.
    let done = unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            found.as_mut_ptr().cast(),
            SDDL_REVISION_1,
            parts,
            &mut line,
            &mut units,
        )
    };
    if done == 0 {
        return Err(last());
    }
    // SAFETY: Windows wrote that many units there and gave the block to this caller to free.
    let text = unsafe {
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(line, units as usize));
        LocalFree(line.cast());
        text
    };
    Ok(text.trim_end_matches('\0').to_owned())
}

/// The owner, access list and label of a file, folder or device as Windows prints them.
pub fn shown(path: &str) -> String {
    let parts = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION;
    let flags = if path.starts_with(r"\\.\") {
        0
    } else {
        FILE_FLAG_BACKUP_SEMANTICS
    };
    open(path, READ_CONTROL, flags)
        .and_then(|object| read(&object, parts))
        .and_then(|mut found| printed(&mut found, parts))
        .unwrap_or_else(|code| format!("error-{code}"))
}

/// Changes one place's list with `edit`, which gives the new list or none for no change, and
/// writes it back on that object alone with its inheritance as it was.
fn change(
    place: &Place,
    edit: impl FnOnce(&[u8]) -> Result<Option<Vec<u8>>, &'static str>,
) -> Result<&'static str, String> {
    let failed = |step: &str| format!("{step}=error-{}", last());
    let object = open(&place.path, READ_CONTROL | WRITE_DAC, place.flags)
        .map_err(|code| format!("open=error-{code}"))?;
    let mut found =
        read(&object, DACL_SECURITY_INFORMATION).map_err(|code| format!("read=error-{code}"))?;
    let (mut present, mut defaulted) = (0, 0);
    let mut list: *mut ACL = std::ptr::null_mut();
    let (mut control, mut revision) = (0u16, 0u32);
    // SAFETY: the descriptor is one Windows wrote whole, and every answer outlives its call.
    let split = unsafe {
        let from = found.as_mut_ptr().cast();
        GetSecurityDescriptorDacl(from, &mut present, &mut list, &mut defaulted) != 0
            && GetSecurityDescriptorControl(from, &mut control, &mut revision) != 0
    };
    if !split {
        return Err(failed("split"));
    }
    if present == 0 || list.is_null() {
        return Ok("holds-no-list");
    }
    // SAFETY: the list lies whole inside the live descriptor, and its header gives its size.
    let old = unsafe {
        std::slice::from_raw_parts(list.cast_const().cast::<u8>(), usize::from((*list).AclSize))
    };
    let Some(new) = edit(old).map_err(str::to_owned)? else {
        return Ok("unchanged");
    };
    let new: Vec<u32> = new
        .chunks(4)
        .map(|part| {
            let mut four = [0u8; 4];
            four[..part.len()].copy_from_slice(part);
            u32::from_ne_bytes(four)
        })
        .collect();
    let mut fresh = SECURITY_DESCRIPTOR::default();
    let to = (&raw mut fresh).cast();
    let inherited = control & SE_DACL_AUTO_INHERITED;
    let asked = if inherited == 0 {
        0
    } else {
        SE_DACL_AUTO_INHERIT_REQ
    };
    let kept = SE_DACL_PROTECTED | SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ;
    let bits = (control & SE_DACL_PROTECTED) | inherited | asked;
    // SAFETY: the descriptor and the aligned list both outlive the calls, the object is live
    // and was opened with the right to change its list.
    let written = unsafe {
        InitializeSecurityDescriptor(to, SECURITY_DESCRIPTOR_REVISION) != 0
            && SetSecurityDescriptorDacl(to, 1, new.as_ptr().cast(), 0) != 0
            && SetSecurityDescriptorControl(to, kept, bits) != 0
            && SetKernelObjectSecurity(object.0, DACL_SECURITY_INFORMATION, to) != 0
    };
    if written {
        Ok("changed")
    } else {
        Err(failed("write"))
    }
}

/// Adds the place's entry. Output: what was done, or what failed.
pub fn add(place: &Place) -> String {
    change(place, |list| with_allow(list, &place.sid, place.rights)).map_or_else(
        |why| why,
        |done| format!("{done} rights=0x{:08X}", place.rights),
    )
}

/// Takes the place's entry back. Output: what was done, or what failed.
pub fn remove(place: &Place) -> String {
    change(place, |list| without_allow(list, &place.sid, place.rights))
        .map_or_else(|why| why, str::to_owned)
}

/// Takes the integrity label off a file or folder, so Windows counts it as an unlabelled one
/// again. Output: what was done, or what failed.
pub fn unlabel(path: &str) -> String {
    let object = match open(path, READ_CONTROL | WRITE_OWNER, FILE_FLAG_BACKUP_SEMANTICS) {
        Ok(object) => object,
        Err(code) => return format!("open=error-{code}"),
    };
    let empty = ACL {
        AclRevision: 2,
        Sbz1: 0,
        AclSize: size_of::<ACL>() as u16,
        AceCount: 0,
        Sbz2: 0,
    };
    let mut fresh = SECURITY_DESCRIPTOR::default();
    let to = (&raw mut fresh).cast();
    // SAFETY: the descriptor and the empty list outlive the calls, the object is live and was
    // opened with the right a label needs.
    let written = unsafe {
        InitializeSecurityDescriptor(to, SECURITY_DESCRIPTOR_REVISION) != 0
            && SetSecurityDescriptorSacl(to, 1, &raw const empty, 0) != 0
            && SetKernelObjectSecurity(object.0, LABEL_SECURITY_INFORMATION, to) != 0
    };
    if written {
        "done".into()
    } else {
        format!("write=error-{}", last())
    }
}
