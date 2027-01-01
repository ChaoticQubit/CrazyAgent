use super::list::{self, Fault};
use super::places::letter_of;
use super::private::{Kind, facts, open_at};
use super::{BoundaryError, Words, system_folder};
use crate::plan::same;
use crate::ways::{closed, everyones, left_to_administrators, opened};
use std::ffi::OsStr;
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_DIRECTORY, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, READ_CONTROL,
    WRITE_DAC,
};

const OPEN: &str = "open it";
const CHANGE: &str = "change its access list";
const UNCHANGEABLE: Blocked = Blocked::Windows {
    step: CHANGE,
    code: ERROR_ACCESS_DENIED,
};

/// Why a folder the agent must pass through was not opened to it: a failed Windows step, a folder
/// only Windows or an administrator may open, a link or junction in its place, an access list that
/// cannot be read, or one that something else kept changing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocked {
    Windows { step: &'static str, code: u32 },
    Administrators,
    Link,
    Cloud,
    Unreadable(&'static str),
    ChangedMeanwhile,
}

impl fmt::Display for Blocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Windows {
                step: CHANGE,
                code: ERROR_ACCESS_DENIED,
            } => write!(
                f,
                "which your account may not change (Windows error {ERROR_ACCESS_DENIED})"
            ),
            Self::Windows { step, code } => {
                write!(
                    f,
                    "but Windows did not let CrazyAgent {step} (error {code})"
                )
            }
            Self::Administrators => {
                write!(
                    f,
                    "which belongs to Windows or an administrator, not to you"
                )
            }
            Self::Link => write!(f, "which is a link or junction"),
            Self::Cloud => write!(f, "which is still in the cloud"),
            Self::Unreadable(why) => write!(f, "whose access list cannot be read ({why})"),
            Self::ChangedMeanwhile => write!(
                f,
                "whose access list changed while CrazyAgent wrote it; start the agent again"
            ),
        }
    }
}

impl From<Fault> for Blocked {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Windows { step, code } => Self::Windows { step, code },
            Fault::Unreadable(why) => Self::Unreadable(why),
            Fault::ChangedMeanwhile => Self::ChangedMeanwhile,
        }
    }
}

/// The folders no start changes: the ones an administrator opens once for every agent, on the
/// drive Windows runs from. Output: their paths, or the failed step.
pub(super) fn left_alone() -> Result<Vec<String>, BoundaryError> {
    const PLACES: [&str; 4] = ["Users", "Windows", "Program Files", "Program Files (x86)"];
    let system = system_folder().map_err(|error| BoundaryError::Windows {
        step: "find the drive Windows runs from",
        code: error.raw_os_error().map_or(0, i32::cast_unsigned),
    })?;
    let letter = letter_of(&system).ok_or(BoundaryError::Refused(
        "the drive Windows runs from has no letter",
    ))?;
    Ok(PLACES.map(|place| format!(r"{letter}:\{place}")).into())
}

/// Opens and closes ways for one container. It reaches a folder from the top of its drive, one
/// name at a time below a folder it holds, so a link put in the place of any of them is seen and
/// never followed. The folders it came through stay held, so each is opened once.
pub(super) struct Walk {
    container: Vec<u8>,
    passed: Vec<(String, File)>,
}

impl Walk {
    pub(super) fn new(container: &Words) -> Self {
        Self {
            container: container.bytes(),
            passed: Vec::new(),
        }
    }

    /// Looks whether the container needs an entry of its own to pass through one folder, and changes
    /// nothing. Input: the folder. Output: the folder, held for [`Self::open`]; none when every
    /// packaged program passes it or it has no list; or the refusal, which names the folder that
    /// stopped it.
    pub(super) fn needs(&mut self, path: &str) -> Result<Option<File>, BoundaryError> {
        let named = |why| blocked(path, why);
        let (held, may_change) = self.held(path)?;
        let found = list::read(&held).map_err(|fault| named(fault.into()))?;
        let Some(list) = found.list.filter(|list| !everyones(list)) else {
            return Ok(None);
        };
        let unreadable = |why| named(Blocked::Unreadable(why));
        if opened(&list, &self.container)
            .map_err(unreadable)?
            .is_none()
        {
            return Ok(Some(held));
        }
        let owner = facts(&held)
            .map_err(|error| named(failed(OPEN, &error)))?
            .owner;
        if left_to_administrators(&owner, &list).map_err(unreadable)? {
            return Err(named(Blocked::Administrators));
        }
        if !may_change {
            return Err(named(UNCHANGEABLE));
        }
        Ok(Some(held))
    }

    /// Lets the container pass through one folder ([`opened`]). A folder it passes already stays as
    /// it is. Inputs: the folder's path and the folder from [`Self::needs`]. Output: Ok, or the
    /// refusal, which names the folder.
    pub(super) fn open(&self, path: &str, held: &File) -> Result<(), BoundaryError> {
        change(held, |list| opened(list, &self.container)).map_err(|why| blocked(path, why))
    }

    /// Takes the container's way through one folder back ([`closed`]). A folder that is gone, or
    /// has a link in its place, holds none. Input: the folder. Output: Ok, or the refusal, which
    /// names the folder that stopped it.
    pub(super) fn close(&mut self, path: &str) -> Result<(), BoundaryError> {
        let (held, may_change) = match self.held(path) {
            Err(BoundaryError::Way { why, .. }) if why.gone() => return Ok(()),
            held => held?,
        };
        let way = |list: &[u8]| closed(list, &self.container);
        if may_change {
            return change(&held, way).map_err(|why| blocked(path, why));
        }
        let found = list::read(&held).map_err(|fault| blocked(path, fault.into()))?;
        let left = found.list.map_or(Ok(None), |list| way(&list));
        match left.map_err(|why| blocked(path, Blocked::Unreadable(why)))? {
            None => Ok(()),
            Some(_) => Err(blocked(path, UNCHANGEABLE)),
        }
    }

    /// Holds the folder that a path is in. Input: the path, at least one folder below the top of a
    /// drive. Output: that folder and the last name in the path; none when it is gone, or a link
    /// stands on the way to it; or the refusal, which names the folder that stopped it.
    pub(super) fn beside<'a>(
        &mut self,
        path: &'a str,
    ) -> Result<Option<(&File, &'a str)>, BoundaryError> {
        match self.above(path) {
            Err(BoundaryError::Way { why, .. }) if why.gone() => Ok(None),
            held => held.map(Some),
        }
    }

    /// Opens the folder to read its list and, when this user may, to change it. Input: the folder.
    /// Output: the folder and whether its list may be changed, or the refusal, which names the
    /// folder that stopped it.
    fn held(&mut self, path: &str) -> Result<(File, bool), BoundaryError> {
        let (above, name) = self.above(path)?;
        let held = match step(above, name, READ_CONTROL | WRITE_DAC) {
            Err(Blocked::Windows {
                code: ERROR_ACCESS_DENIED,
                ..
            }) => step(above, name, READ_CONTROL).map(|held| (held, false)),
            held => held.map(|held| (held, true)),
        };
        held.map_err(|why| blocked(path, why))
    }

    /// Holds the folder above `path`, and those above that one. Input: the path, at least one
    /// folder below the top of a drive. Output: that folder and the last name in the path, or the
    /// refusal, which names the folder that stopped it.
    fn above<'a>(&mut self, path: &'a str) -> Result<(&File, &'a str), BoundaryError> {
        let parts: Vec<&str> = path.split('\\').collect();
        let (name, above) = parts.split_last().expect("a path has a last name");
        assert!(!above.is_empty(), "a way is below the top of its drive");
        let mut at = 0;
        for end in 1..=above.len() {
            let folder = above[..end].join("\\");
            let known = self.passed.iter().position(|(held, _)| same(held, &folder));
            at = match known {
                Some(known) => known,
                None => {
                    let held = if end == 1 {
                        drive(&folder)
                    } else {
                        step(&self.passed[at].1, above[end - 1], 0)
                    };
                    let held = held.map_err(|why| blocked(&folder, why))?;
                    self.passed.push((folder, held));
                    self.passed.len() - 1
                }
            };
        }
        Ok((&self.passed[at].1, name))
    }
}

impl Blocked {
    /// Whether this says the folder is not there: missing, or something else in its place.
    fn gone(&self) -> bool {
        const MISSING: [u32; 3] = [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_DIRECTORY];
        match self {
            Self::Link => true,
            Self::Windows { code, .. } => MISSING.contains(code),
            _ => false,
        }
    }
}

fn blocked(path: &str, why: Blocked) -> BoundaryError {
    let path = path.to_owned();
    BoundaryError::Way { path, why }
}

fn failed(step: &'static str, error: &io::Error) -> Blocked {
    match error.raw_os_error() {
        Some(code) => Blocked::Windows {
            step,
            code: code.cast_unsigned(),
        },
        None => Blocked::Cloud,
    }
}

/// Opens the top folder of a drive. Input: its letter and colon. Output: the folder, or why not.
fn drive(letter: &str) -> Result<File, Blocked> {
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(format!("{letter}\\"))
        .map_err(|error| failed(OPEN, &error))
}

/// Opens one folder in a held one as itself. Inputs: the held folder, the name and the access.
/// Output: the folder, or why not, which a link or junction always is.
fn step(above: &File, name: &str, access: u32) -> Result<File, Blocked> {
    let open = |error: io::Error| failed(OPEN, &error);
    let held = open_at(above, OsStr::new(name), access, Kind::Folder).map_err(open)?;
    let attributes = held.metadata().map_err(open)?.file_attributes();
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(Blocked::Link);
    }
    Ok(held)
}

fn change(
    held: &File,
    edit: impl Fn(&[u8]) -> Result<Option<Vec<u8>>, &'static str>,
) -> Result<(), Blocked> {
    list::change(held, edit).map(drop).map_err(Blocked::from)
}
