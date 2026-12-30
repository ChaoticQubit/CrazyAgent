#![deny(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(any(unix, windows))]
use std::io;
#[cfg(unix)]
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(any(unix, windows))]
use std::path::{Path, PathBuf};
#[cfg(any(unix, windows))]
use std::process::Command;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{Held, apply, hold};

/// An open handle on a checked working folder. Only [`hold`] makes one, so the handle
/// names the folder whose path the caller checked, and [`apply`] starts a child in it.
#[cfg(unix)]
#[derive(Debug)]
pub struct Held {
    fd: OwnedFd,
}

/// Opens an absolute folder to hold it, refusing a link as its last component and a folder
/// whose open handle names another path, so a swap after the caller's check is refused.
/// Input: the folder as the caller checked it, every link followed. Output: the hold, or
/// the error.
#[cfg(unix)]
pub fn hold(real: &Path) -> io::Result<Held> {
    use rustix::fs::{Mode, OFlags};
    if !real.is_absolute() {
        return Err(io::Error::other("cwd_hold_not_absolute"));
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = rustix::fs::open(real, flags, Mode::empty())?;
    if handle_path(fd.as_fd())? != real {
        return Err(io::Error::other("cwd_hold_moved"));
    }
    Ok(Held { fd })
}

/// Makes the command's child enter the held folder by its handle, after the command's own
/// folder change and before its program starts. The step is one fchdir call whose error
/// becomes an io::Error without allocating, so it is safe between fork and exec, and the
/// handle closes at exec. Inputs: the command and the hold. Output: the command.
#[cfg(unix)]
#[allow(unsafe_code)]
pub fn apply(mut command: Command, held: Held) -> Command {
    let Held { fd } = held;
    let enter = move || rustix::process::fchdir(&fd).map_err(io::Error::from);
    unsafe { command.pre_exec(enter) };
    command
}

/// The path of the folder an open handle names. Input: the handle. Output: the path, or
/// the error, `Unsupported` where no path can be read back from a handle.
#[cfg(unix)]
fn handle_path(folder: BorrowedFd<'_>) -> io::Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let named = rustix::fs::getpath(folder)?;
        Ok(PathBuf::from(std::ffi::OsStr::from_bytes(named.to_bytes())))
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        std::fs::read_link(format!("/proc/self/fd/{}", folder.as_raw_fd()))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = folder;
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests;
