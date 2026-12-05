use std::path::Path;

/// Why [`move_into`] left a folder where it was: a name that is not one plain path part
/// (`Scope`), a link or reparse point where the folder should be (`Link`), a folder another
/// user owns (`Owner`), an entry already at the target name (`Exists`), a source on another
/// volume (`CrossVolume`), or the failed step (`Failed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveRefusal {
    Scope,
    Link,
    Owner,
    Exists,
    CrossVolume,
    Failed(&'static str),
}

#[cfg(all(test, unix))]
thread_local! {
    pub(crate) static BEFORE_RENAME: std::cell::Cell<Option<fn(&Path)>> =
        const { std::cell::Cell::new(None) };
    /// Whether the read of the entry that landed fails on this thread, for a row whose
    /// verify after the rename must fail.
    pub(crate) static VERIFY_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Moves the folder `source` into the projects home as `home/name` by one rename on its
/// volume, never through a link and never over an entry already there. Inputs: the saved
/// home, the project's registered folder and the target name. Output: Ok once the folder is
/// at `home/name`, or the refusal with the folder left where it was.
pub fn move_into(home: &Path, source: &Path, name: &str) -> Result<(), MoveRefusal> {
    if !super::watch::plain_name(name) {
        return Err(MoveRefusal::Scope);
    }
    let Some(entry) = source.file_name() else {
        return Err(MoveRefusal::Scope);
    };
    let Some(parent) = source.parent() else {
        return Err(MoveRefusal::Scope);
    };
    platform::move_into(home, parent, entry, source, name)
}

#[cfg(unix)]
mod platform {
    use super::MoveRefusal;
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, RenameFlags, Stat};
    use rustix::io::Errno;
    use std::ffi::OsStr;
    use std::os::fd::OwnedFd;
    use std::path::Path;

    /// Opens a folder for the `*at` calls, never through a link at its last part. Inputs:
    /// the path and the step named on failure. Output: the descriptor, or the refusal.
    fn folder(path: &Path, step: &'static str) -> Result<OwnedFd, MoveRefusal> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
        rustix::fs::open(path, flags, Mode::empty()).map_err(|_| MoveRefusal::Failed(step))
    }

    /// Reads an entry of an open folder as itself, never its link's target. Inputs: the
    /// folder and the entry name. Output: the entry's facts, or the error.
    fn entry(dir: &OwnedFd, name: &OsStr) -> Result<Stat, Errno> {
        rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)
    }

    /// The Unix move: refuses a source entry or open home this user does not own, renames the entry
    /// with no replace from its open parent into the home, then checks what landed is the entry
    /// checked, renaming it back as `Link` when not, `Failed("verify")` when unreadable, or
    /// `Failed("swap_left")` when it cannot go back. Inputs: the home, the source's parent, entry
    /// name and path, and the target name. Output: Ok, or the refusal.
    pub(super) fn move_into(
        home: &Path,
        parent: &Path,
        source_name: &OsStr,
        source: &Path,
        name: &str,
    ) -> Result<(), MoveRefusal> {
        let home_dir = folder(home, "home")?;
        let parent_dir = folder(parent, "parent")?;
        let checked = entry(&parent_dir, source_name).map_err(|_| MoveRefusal::Failed("source"))?;
        match FileType::from_raw_mode(checked.st_mode) {
            FileType::Directory => {}
            FileType::Symlink => return Err(MoveRefusal::Link),
            _ => return Err(MoveRefusal::Failed("source")),
        }
        if checked.st_uid != rustix::process::getuid().as_raw() {
            return Err(MoveRefusal::Owner);
        }
        let home_stat = rustix::fs::fstat(&home_dir).map_err(|_| MoveRefusal::Failed("home"))?;
        if home_stat.st_uid != rustix::process::getuid().as_raw() {
            return Err(MoveRefusal::Owner);
        }
        if home_stat.st_dev != checked.st_dev {
            return Err(MoveRefusal::CrossVolume);
        }
        let target = OsStr::new(name);
        match entry(&home_dir, target) {
            Ok(_) => return Err(MoveRefusal::Exists),
            Err(Errno::NOENT) => {}
            Err(_) => return Err(MoveRefusal::Failed("target")),
        }
        #[cfg(test)]
        super::BEFORE_RENAME.with(|hook| {
            if let Some(hook) = hook.get() {
                hook(source);
            }
        });
        #[cfg(not(test))]
        let _ = source;
        rustix::fs::renameat_with(
            &parent_dir,
            source_name,
            &home_dir,
            target,
            RenameFlags::NOREPLACE,
        )
        .map_err(|errno| match errno {
            Errno::EXIST | Errno::NOTEMPTY => MoveRefusal::Exists,
            Errno::XDEV | Errno::DEADLK => MoveRefusal::CrossVolume,
            _ => MoveRefusal::Failed("rename"),
        })?;
        #[cfg(test)]
        let landed = if super::VERIFY_FAILS.with(std::cell::Cell::get) {
            Err(Errno::IO)
        } else {
            entry(&home_dir, target)
        };
        #[cfg(not(test))]
        let landed = entry(&home_dir, target);
        let back = || {
            rustix::fs::renameat_with(
                &home_dir,
                target,
                &parent_dir,
                source_name,
                RenameFlags::NOREPLACE,
            )
            .map_err(|_| MoveRefusal::Failed("swap_left"))
        };
        let Ok(landed) = landed else {
            back()?;
            return Err(MoveRefusal::Failed("verify"));
        };
        if (landed.st_dev, landed.st_ino) == (checked.st_dev, checked.st_ino) {
            return Ok(());
        }
        back()?;
        Err(MoveRefusal::Link)
    }
}

#[cfg(windows)]
pub(super) mod platform {
    use super::MoveRefusal;
    use crazyagent_win_sandbox::{dacl, private};
    use std::ffi::OsStr;
    use std::fs::{File, OpenOptions};
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::Path;

    const DELETE: u32 = 0x0001_0000;
    pub(in crate::fs_home) const READ_CONTROL: u32 = 0x0002_0000;
    const FILE_LIST_DIRECTORY: u32 = 0x0000_0001;
    pub(in crate::fs_home) const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
    const FILE_SHARE_ALL: u32 = 0x0000_0007;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const ERROR_NOT_SAME_DEVICE: i32 = 17;
    const ERROR_FILE_EXISTS: i32 = 80;
    const ERROR_ALREADY_EXISTS: i32 = 183;

    /// Opens a folder or a reparse point as itself with `access`. Inputs: the path, the
    /// access and the step named on failure. Output: the handle, or the refusal.
    pub(in crate::fs_home) fn opened(
        path: &Path,
        access: u32,
        step: &'static str,
    ) -> Result<File, MoveRefusal> {
        OpenOptions::new()
            .access_mode(access)
            .share_mode(FILE_SHARE_ALL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|_| MoveRefusal::Failed(step))
    }

    /// The Windows move: refuses a name Windows would change or refuse, opens the home and the
    /// source as themselves, checks each has a trusted owner and is no reparse point and the
    /// source is a folder, then renames the source's handle with no replace into the open
    /// home, so a swap of either path cannot change what moves. Inputs: the home, the source's
    /// parent, entry name and path, and the target name. Output: Ok, or the refusal.
    pub(super) fn move_into(
        home: &Path,
        _: &Path,
        _: &OsStr,
        source: &Path,
        name: &str,
    ) -> Result<(), MoveRefusal> {
        if crazyagent_win_sandbox::name::refused(name) {
            return Err(MoveRefusal::Scope);
        }
        let home_dir = opened(
            home,
            FILE_LIST_DIRECTORY | READ_CONTROL | FILE_READ_ATTRIBUTES,
            "home",
        )?;
        let home_facts = private::facts(&home_dir).map_err(|_| MoveRefusal::Failed("home"))?;
        if home_facts.reparse {
            return Err(MoveRefusal::Failed("home"));
        }
        let user = private::user_sid().map_err(|_| MoveRefusal::Failed("owner"))?;
        if !dacl::trusted_owner(&home_facts.owner, &user) {
            return Err(MoveRefusal::Owner);
        }
        let folder = opened(
            source,
            DELETE | READ_CONTROL | FILE_READ_ATTRIBUTES,
            "source",
        )?;
        let facts = private::facts(&folder).map_err(|_| MoveRefusal::Failed("source"))?;
        if facts.reparse {
            return Err(MoveRefusal::Link);
        }
        let metadata = folder
            .metadata()
            .map_err(|_| MoveRefusal::Failed("source"))?;
        if !metadata.is_dir() {
            return Err(MoveRefusal::Failed("source"));
        }
        if !dacl::trusted_owner(&facts.owner, &user) {
            return Err(MoveRefusal::Owner);
        }
        if std::fs::symlink_metadata(home.join(name)).is_ok() {
            return Err(MoveRefusal::Exists);
        }
        private::rename(
            &folder,
            &home_dir,
            OsStr::new(name),
            private::Mode::NoReplace,
        )
        .map_err(|error| match error.raw_os_error() {
            Some(ERROR_FILE_EXISTS | ERROR_ALREADY_EXISTS) => MoveRefusal::Exists,
            Some(ERROR_NOT_SAME_DEVICE) => MoveRefusal::CrossVolume,
            _ => MoveRefusal::Failed("rename"),
        })
    }
}

#[cfg(test)]
mod tests;
