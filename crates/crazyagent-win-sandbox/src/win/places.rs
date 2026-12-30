use super::{last_error, wide};
use crate::places::{Kind, is_volume_root, same_entries};
use std::fmt;
use std::fs::{File, OpenOptions};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, Prefix};
use windows_sys::Wdk::Foundation::{NtQueryObject, OBJECT_NAME_INFORMATION};
use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, STATUS_SUCCESS};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetKernelObjectSecurity, GetSecurityDescriptorControl,
    GetSecurityDescriptorDacl, InitializeSecurityDescriptor, SE_DACL_AUTO_INHERIT_REQ,
    SE_DACL_AUTO_INHERITED, SE_DACL_PROTECTED, SECURITY_DESCRIPTOR, SetKernelObjectSecurity,
    SetSecurityDescriptorControl, SetSecurityDescriptorDacl,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, GetDriveTypeW, GetLogicalDrives, OPEN_EXISTING, READ_CONTROL, WRITE_DAC,
};
use windows_sys::Win32::System::SystemServices::SECURITY_DESCRIPTOR_REVISION;

const DRIVE_FIXED: u32 = 3;
const LIST_BYTES_MAX: usize = 64 * 1024;
const OBJECT_NAME: i32 = 1;
const OBJECT_NAME_WORDS: usize = 256;
const KEPT_CONTROL: u16 = SE_DACL_PROTECTED | SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ;

/// One place on this computer that the administrator step opens: its kind, the name it is
/// opened by and the name its owner reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    kind: Kind,
    path: String,
    shown: String,
    letter: Option<char>,
}

/// Why a place was left as it was, or is not known to hold what was written to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceError {
    shown: String,
    why: Why,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Why {
    Windows { step: &'static str, code: u32 },
    Another(&'static str),
    Unreadable(&'static str),
    ChangedMeanwhile,
}

impl fmt::Display for PlaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let shown = &self.shown;
        match &self.why {
            Why::Windows { step, code } => write!(
                f,
                "{shown} was left as it was: Windows did not let CrazyAgent {step} (error {code})"
            ),
            Why::Another(what) => write!(f, "{shown} was left as it was: {what}"),
            Why::Unreadable(why) => write!(
                f,
                "{shown} was left as it was: its access list cannot be read ({why})"
            ),
            Why::ChangedMeanwhile => write!(
                f,
                "the access list of {shown} changed while CrazyAgent wrote it; run this again"
            ),
        }
    }
}

impl std::error::Error for PlaceError {}

impl PlaceError {
    /// Whether the place is not on this computer any more, such as a drive that was taken out.
    /// Output: the answer.
    pub fn gone(&self) -> bool {
        use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
        matches!(
            self.why,
            Why::Windows {
                step: OPEN,
                code: ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND
            }
        )
    }
}

const OPEN: &str = "open it";

impl Place {
    /// The null device. Output: the place.
    pub fn null_device() -> Self {
        Self::named(Kind::NullDevice, r"\\.\NUL".into())
    }

    /// The service that knows which drive letter belongs to which disk. Output: the place.
    pub fn mount_manager() -> Self {
        Self::named(Kind::MountManager, r"\\.\MountPointManager".into())
    }

    /// The folder `Users` at the top of the drive Windows runs from. Output: the place, or why
    /// that drive is not known.
    pub fn users_folder() -> Result<Self, PlaceError> {
        let unknown = |code| PlaceError {
            shown: Kind::UsersFolder.opening().what.into(),
            why: Why::Windows {
                step: "find the drive it runs from",
                code,
            },
        };
        let system = super::system_folder()
            .map_err(|error| unknown(error.raw_os_error().map_or(0, i32::cast_unsigned)))?;
        let letter = letter_of(&system).ok_or_else(|| unknown(0))?;
        Ok(Self {
            kind: Kind::UsersFolder,
            path: format!(r"{letter}:\Users"),
            shown: format!(r"the folder {letter}:\Users itself"),
            letter: None,
        })
    }

    /// The top folder of the drive with this lasting name. Input: the name. Output: the place,
    /// none for another text.
    pub fn volume(name: &str) -> Option<Self> {
        is_volume_root(name).then(|| Self::named(Kind::DriveRoot, name.into()))
    }

    fn named(kind: Kind, path: String) -> Self {
        Self {
            kind,
            path,
            shown: kind.opening().what.into(),
            letter: None,
        }
    }

    /// The place's kind. Output: the kind.
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The name the place is opened by; for a drive its lasting name. Output: the name.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The letter a drive has now, for a place of [`fixed_drives`]. Output: the letter, in capitals,
    /// or none.
    pub fn letter(&self) -> Option<char> {
        self.letter
    }

    /// The name of the place its owner reads. Output: the name.
    pub fn shown(&self) -> &str {
        &self.shown
    }

    /// Whether agents are let in at this place now, read from its own access list. A place with
    /// no list lets everyone in. Output: the answer, or why the list cannot be read.
    pub fn is_open(&self) -> Result<bool, PlaceError> {
        let held = self.hold(READ_CONTROL)?;
        let found = self.read(&held)?;
        Ok(found.list.is_none_or(|list| self.kind.is_open(&list)))
    }

    /// Lets agents in at this place: adds the one entry to its access list, on the object that
    /// was opened and nothing below it. Output: whether anything had to be changed, or why the
    /// place was left as it was.
    pub fn open(&self) -> Result<bool, PlaceError> {
        self.change(|list| self.kind.opened(list))
    }

    /// Takes back what [`Self::open`] added. Output: whether anything had to be changed, or why
    /// the place was left as it was.
    pub fn close(&self) -> Result<bool, PlaceError> {
        self.change(|list| self.kind.closed(list))
    }

    fn failed(&self, why: Why) -> PlaceError {
        PlaceError {
            shown: self.shown.clone(),
            why,
        }
    }

    fn windows(&self, step: &'static str) -> impl Fn(u32) -> PlaceError + '_ {
        move |code| self.failed(Why::Windows { step, code })
    }

    /// Opens the object itself, never what a link there leads to, and refuses anything but the
    /// one the place names. Relies on the path being zero-terminated UTF-16 that outlives the
    /// call and on nothing else owning the new handle. Input: the access. Output: the object,
    /// or why it was left alone.
    fn hold(&self, access: u32) -> Result<File, PlaceError> {
        let flags = if self.kind.device() {
            0
        } else {
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT
        };
        let path = wide(&self.path);
        // SAFETY: the path is zero-terminated and outlives the call; no template or attributes.
        let opened = unsafe {
            CreateFileW(
                path.as_ptr(),
                access | FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                flags,
                std::ptr::null_mut(),
            )
        };
        if opened == INVALID_HANDLE_VALUE {
            return Err(self.windows(OPEN)(last_error()));
        }
        // SAFETY: the call above gave this handle, and nothing else owns it.
        let held = File::from(unsafe { OwnedHandle::from_raw_handle(opened) });
        self.is_the_one(&held)?;
        Ok(held)
    }

    /// Refuses an opened object that is not the one the place names: a device by the name
    /// Windows gives the object, a folder that is a link or lies elsewhere, a drive's top
    /// folder that is not the top. Input: the object. Output: nothing, or the refusal.
    fn is_the_one(&self, held: &File) -> Result<(), PlaceError> {
        let another = |what| self.failed(Why::Another(what));
        let device = match self.kind {
            Kind::NullDevice => Some(r"\Device\Null"),
            Kind::MountManager => Some(r"\Device\MountPointManager"),
            Kind::UsersFolder | Kind::DriveRoot => None,
        };
        if let Some(device) = device {
            let name = object_name(held).map_err(self.windows("read its name"))?;
            return if name.eq_ignore_ascii_case(device) {
                Ok(())
            } else {
                Err(another("another device has its name"))
            };
        }
        let failed = |error: std::io::Error| {
            self.windows("read what it is")(error.raw_os_error().map_or(0, i32::cast_unsigned))
        };
        let facts = held.metadata().map_err(failed)?;
        if !facts.is_dir() || facts.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(another("it is a link or not a folder"));
        }
        let (name, wanted) = if self.kind == Kind::UsersFolder {
            (super::name::dos_name(held), format!(r"\\?\{}", self.path))
        } else {
            (super::name::volume_name(held), self.path.clone())
        };
        let name = String::from_utf16_lossy(&name.map_err(failed)?);
        if name.eq_ignore_ascii_case(&wanted) {
            Ok(())
        } else {
            Err(another("another folder has its name"))
        }
    }

    /// Reads the object's access list and the bits that say how it inherits. Relies on the
    /// buffer holding the size Windows asked for, aligned for a descriptor, and on the list
    /// lying inside that live buffer until it is copied. Input: the object, opened to read its
    /// list. Output: both, or why they cannot be read.
    fn read(&self, held: &File) -> Result<Found, PlaceError> {
        let failed = self.windows("read its access list");
        let object = held.as_raw_handle();
        let mut size = 0_u32;
        // SAFETY: an empty buffer asks only for the size.
        unsafe {
            GetKernelObjectSecurity(
                object,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                0,
                &mut size,
            )
        };
        let bytes = size as usize;
        if bytes == 0 {
            return Err(failed(last_error()));
        }
        if bytes > 2 * LIST_BYTES_MAX {
            return Err(self.failed(Why::Unreadable("it is too long")));
        }
        let mut descriptor = vec![0_usize; bytes.div_ceil(size_of::<usize>())];
        let from = descriptor.as_mut_ptr().cast();
        let (mut present, mut defaulted) = (0, 0);
        let mut list: *mut ACL = std::ptr::null_mut();
        let (mut control, mut revision) = (0_u16, 0_u32);
        // SAFETY: the buffer holds the size passed, Windows writes the descriptor whole before
        // the next two calls read it, and every answer outlives its call.
        let read = unsafe {
            GetKernelObjectSecurity(object, DACL_SECURITY_INFORMATION, from, size, &mut size) != 0
                && GetSecurityDescriptorDacl(from, &mut present, &mut list, &mut defaulted) != 0
                && GetSecurityDescriptorControl(from, &mut control, &mut revision) != 0
        };
        if !read {
            return Err(failed(last_error()));
        }
        let list = if present == 0 || list.is_null() {
            None
        } else {
            // SAFETY: the list lies whole inside the live descriptor and its header gives its
            // size.
            Some(unsafe {
                let size = usize::from((*list).AclSize);
                std::slice::from_raw_parts(list.cast_const().cast::<u8>(), size).to_vec()
            })
        };
        Ok(Found { list, control })
    }

    /// Changes the object's access list with `edit` and reads it back. The owner, every other
    /// entry, their order and the way the list inherits stay as they are, and nothing below the
    /// object is touched. Input: the edit, which gives the new list, or none for no change.
    /// Output: whether the list was changed, or why the object was left as it was.
    fn change(
        &self,
        edit: impl Fn(&[u8]) -> Result<Option<Vec<u8>>, &'static str>,
    ) -> Result<bool, PlaceError> {
        let held = self.hold(READ_CONTROL | WRITE_DAC)?;
        let before = self.read(&held)?;
        let Some(list) = before.list else {
            return Ok(false);
        };
        let Some(wanted) = edit(&list).map_err(|why| self.failed(Why::Unreadable(why)))? else {
            return Ok(false);
        };
        self.write(&held, &wanted, before.control)?;
        let after = self.read(&held)?;
        let kept = after.control & KEPT_CONTROL == before.control & KEPT_CONTROL;
        if !kept || !after.list.is_some_and(|list| same_entries(&list, &wanted)) {
            return Err(self.failed(Why::ChangedMeanwhile));
        }
        Ok(true)
    }

    /// Writes a list to the opened object alone; this call, unlike those that take a path,
    /// passes nothing on to what is below. Relies on the descriptor and the aligned list
    /// outliving the calls and on the object being open with the right to change its list.
    /// Inputs: the object, the list and the inheritance bits it had. Output: nothing, or why it
    /// was not written.
    fn write(&self, held: &File, list: &[u8], control: u16) -> Result<(), PlaceError> {
        let list = super::Words::from_bytes(list);
        let mut fresh = SECURITY_DESCRIPTOR::default();
        let to = (&raw mut fresh).cast();
        let inherited = control & SE_DACL_AUTO_INHERITED;
        let asked = if inherited == 0 {
            0
        } else {
            SE_DACL_AUTO_INHERIT_REQ
        };
        let bits = (control & SE_DACL_PROTECTED) | inherited | asked;
        // SAFETY: the descriptor and the aligned list outlive the calls, and the object is live
        // and open with the right to change its list.
        let written = unsafe {
            InitializeSecurityDescriptor(to, SECURITY_DESCRIPTOR_REVISION) != 0
                && SetSecurityDescriptorDacl(to, 1, list.words.as_ptr().cast(), 0) != 0
                && SetSecurityDescriptorControl(to, KEPT_CONTROL, bits) != 0
                && SetKernelObjectSecurity(held.as_raw_handle(), DACL_SECURITY_INFORMATION, to) != 0
        };
        if written {
            Ok(())
        } else {
            Err(self.windows("change its access list")(last_error()))
        }
    }
}

struct Found {
    list: Option<Vec<u8>>,
    control: u16,
}

/// The top folder of every fixed drive that has a letter and keeps access lists; a letter that
/// stands for a folder is none. Output: the places, each by its drive's lasting name.
pub fn fixed_drives() -> Vec<Place> {
    // SAFETY: the call takes nothing.
    let drives = unsafe { GetLogicalDrives() };
    (0..26_u8)
        .filter(|at| drives & (1 << at) != 0)
        .filter_map(|at| fixed_drive(char::from(b'A' + at)))
        .collect()
}

/// The top folder of the drive with this letter when it is a fixed one that keeps access lists.
/// Input: the letter. Output: the place, or none.
fn fixed_drive(letter: char) -> Option<Place> {
    let root = format!(r"{letter}:\");
    // SAFETY: the root is zero-terminated and outlives the call.
    let kind = unsafe { GetDriveTypeW(wide(&root).as_ptr()) };
    if kind != DRIVE_FIXED || !super::owner::keeps_access_lists(Path::new(&root)) {
        return None;
    }
    let folder = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&root)
        .ok()?;
    let name = String::from_utf16(&super::name::volume_name(&folder).ok()?).ok()?;
    let mut place = Place::volume(&name)?;
    place.shown = format!(r"the top folder of drive {letter}: itself");
    place.letter = Some(letter);
    Some(place)
}

/// The first place agents are kept out of among those every start needs: both devices, the
/// `Users` folder, the drive Windows runs from and the fixed drives `paths` lie on. A place
/// whose list cannot be read counts as closed. Input: the folders a start uses. Output: that
/// place's name for its owner, or none when all are open.
pub fn closed_to_agents<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Option<String> {
    let users = match Place::users_folder() {
        Ok(users) => users,
        Err(error) => return Some(error.shown),
    };
    let mut letters: Vec<char> = users.path.chars().take(1).collect();
    for letter in paths.into_iter().filter_map(letter_of) {
        if !letters.contains(&letter) {
            letters.push(letter);
        }
    }
    let drives = letters.into_iter().filter_map(fixed_drive);
    [Place::null_device(), Place::mount_manager(), users]
        .into_iter()
        .chain(drives)
        .find(|place| !matches!(place.is_open(), Ok(true)))
        .map(|place| place.shown)
}

/// The letter of the drive a path is spelled on, in capitals. Input: the path. Output: the
/// letter, none for a share or a relative path.
fn letter_of(path: &Path) -> Option<char> {
    match path.components().next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                Some(char::from(letter.to_ascii_uppercase()))
            }
            _ => None,
        },
        _ => None,
    }
}

/// The name Windows gives an opened device, whatever name it was opened by. Relies on the
/// buffer holding the size passed, aligned for the answer, and on the text lying inside it.
/// Input: the device. Output: the name, or the Windows error.
fn object_name(held: &File) -> Result<String, u32> {
    let mut buffer = [0_u64; OBJECT_NAME_WORDS];
    let mut size = 0_u32;
    // SAFETY: the handle is live and the buffer is writable for the size passed.
    let status = unsafe {
        NtQueryObject(
            held.as_raw_handle(),
            OBJECT_NAME,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut size,
        )
    };
    if status != STATUS_SUCCESS {
        return Err(status.cast_unsigned());
    }
    // SAFETY: Windows wrote the structure at the start of the live buffer, and its text, when
    // there is one, lies inside that buffer for the length it names in bytes.
    let units = unsafe {
        let name = &(*buffer.as_ptr().cast::<OBJECT_NAME_INFORMATION>()).Name;
        if name.Buffer.is_null() {
            return Ok(String::new());
        }
        std::slice::from_raw_parts(name.Buffer.cast_const(), usize::from(name.Length) / 2)
    };
    Ok(String::from_utf16_lossy(units))
}
