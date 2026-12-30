use std::ffi::OsString;
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

/// The disks a list has room for beyond those counted, since more may be mounted meanwhile.
const SPARE: usize = 16;

/// The times the disks are listed again while more of them are mounted than were counted.
const TRIES_MAX: usize = 8;

/// Sets the whole flag word of the open entry `entry` itself via `fchflags`, so no name is looked
/// up. It needs ownership of the entry. Inputs: the entry's handle and the new flags.
///
/// # Errors
///
/// The system's, for an entry of another user or a flag only the system may take off.
#[allow(unsafe_code)]
pub fn set_flags(entry: BorrowedFd<'_>, flags: u32) -> io::Result<()> {
    // SAFETY: the handle is borrowed, so it stays open for the call, which takes no pointer.
    match unsafe { libc::fchflags(entry.as_raw_fd(), flags) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Where every disk is mounted, as the kernel keeps it, without asking any of the disks.
///
/// # Errors
///
/// The system's, or `ResourceBusy` while disks are mounted faster than they are listed.
#[allow(unsafe_code)]
pub fn mount_points() -> io::Result<Vec<PathBuf>> {
    for _ in 0..TRIES_MAX {
        // SAFETY: a null list of no bytes asks for the count alone, and nothing is written.
        let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
        let count = usize::try_from(count).map_err(|_| io::Error::last_os_error())?;
        let mut disks: Vec<libc::statfs> = Vec::with_capacity(count + SPARE);
        let bytes = disks.capacity() * size_of::<libc::statfs>();
        let bytes = i32::try_from(bytes).map_err(|_| io::ErrorKind::OutOfMemory)?;
        // SAFETY: the list has room for `bytes` bytes and outlives the call.
        let listed = unsafe { libc::getfsstat(disks.as_mut_ptr(), bytes, libc::MNT_NOWAIT) };
        let listed = usize::try_from(listed).map_err(|_| io::Error::last_os_error())?;
        if listed >= disks.capacity() {
            continue;
        }
        // SAFETY: the kernel filled the first `listed` records, fewer than the list has room for.
        unsafe { disks.set_len(listed) };
        return Ok(disks.iter().map(mounted_on).collect());
    }
    Err(io::ErrorKind::ResourceBusy.into())
}

fn mounted_on(disk: &libc::statfs) -> PathBuf {
    let name = disk.f_mntonname.iter().take_while(|byte| **byte != 0);
    PathBuf::from(OsString::from_vec(
        name.map(|byte| byte.cast_unsigned()).collect(),
    ))
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::os::fd::AsFd as _;
    use std::os::macos::fs::MetadataExt as _;
    use std::path::Path;

    use super::{mount_points, set_flags};

    #[test]
    fn the_first_disk_is_listed_and_no_place_is_empty() {
        let places = mount_points().expect("the disks");
        assert!(places.iter().any(|place| place == Path::new("/")));
        assert!(places.iter().all(|place| place.is_absolute()), "{places:?}");
    }

    #[test]
    fn a_lock_goes_on_and_off_the_open_file_alone() {
        let folder = tempfile::tempdir().expect("a folder");
        let [locked, other] = ["locked", "other"].map(|name| folder.path().join(name));
        std::fs::write(&other, "").expect("a file");
        let file = File::create(&locked).expect("a file");
        let flags = |path: &Path| std::fs::metadata(path).expect("a file").st_flags();
        set_flags(file.as_fd(), libc::UF_IMMUTABLE).expect("locked");
        assert_eq!(flags(&locked) & libc::UF_IMMUTABLE, libc::UF_IMMUTABLE);
        assert!(std::fs::remove_file(&locked).is_err());
        assert_eq!(flags(&other) & libc::UF_IMMUTABLE, 0);
        set_flags(file.as_fd(), 0).expect("unlocked");
        std::fs::remove_file(&locked).expect("removed");
    }
}
