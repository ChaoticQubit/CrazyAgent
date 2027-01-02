//! Opens files that an agent may swap at any moment. What a file is gets judged on the open
//! handle, never on its path before, and no open waits for the other end of a pipe.

use std::fs::File;
use std::io::{self, Read as _};
use std::path::{Component, Path};

use kernel_storage::folder::{self, Below};

/// The flags of an open that refuses a link as the last part of a path and never waits, in
/// the form `OpenOptionsExt::custom_flags` takes.
#[cfg(unix)]
pub(crate) fn unfollowed() -> i32 {
    use rustix::fs::OFlags;
    OFlags::NOFOLLOW
        .union(OFlags::NONBLOCK)
        .bits()
        .cast_signed()
}

/// Opens a plain file to read it. Input: its path, whose last part may not be a link.
///
/// # Errors
///
/// When it cannot be opened or is anything but a plain file.
pub(crate) fn opened(file: &Path) -> io::Result<File> {
    folder::plain(file)
}

/// The bytes of a plain file, looked at and read by one open. Inputs: its path, whose last part may
/// not be a link, and the most bytes it may hold.
///
/// # Errors
///
/// As [`opened`], when it cannot be read, and [`io::ErrorKind::FileTooLarge`] for one that holds
/// more, of which one byte more than that is read.
pub(crate) fn bytes(file: &Path, most: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let file = opened(file)?;
    file.take(most.saturating_add(1)).read_to_end(&mut bytes)?;
    match bytes.len() as u64 > most {
        true => Err(io::ErrorKind::FileTooLarge.into()),
        false => Ok(bytes),
    }
}

/// [`opened`] for a file that git itself would reach through links.
///
/// # Errors
///
/// When it cannot be opened or leads to anything but a plain file.
pub(crate) fn linked(file: &Path) -> io::Result<File> {
    folder::linked(file)
}

/// Opens a plain file with one name, one folder at a time, so that no part of its path below
/// a folder can be a link. Inputs: the folder and the file's path in it.
///
/// # Errors
///
/// When a part is a link or cannot be opened, the path leaves the folder, or the file is not
/// a plain one or has another name.
pub(crate) fn below(folder: &Path, file: &Path) -> io::Result<File> {
    below_by(folder, file, Below::plain)
}

/// [`below`] that waits for no other program to let go of the file.
///
/// # Errors
///
/// As [`below`], with one that [`folder::is_held`] knows while another program keeps the file to itself.
pub(crate) fn below_now(folder: &Path, file: &Path) -> io::Result<File> {
    below_by(folder, file, Below::plain_now)
}

/// Opens the last part of a path below a folder by `open`, and the folders it is in as [`below`] does.
fn below_by(
    folder: &Path,
    file: &Path,
    open: fn(&Below, &[u8]) -> io::Result<Option<File>>,
) -> io::Result<File> {
    let refused = || io::Error::from(io::ErrorKind::InvalidData);
    let absent = || io::Error::from(io::ErrorKind::NotFound);
    let mut held = Below::open(folder)?;
    let mut parts = file.components().peekable();
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return Err(refused());
        };
        let name = name.as_encoded_bytes();
        if parts.peek().is_some() {
            held = held.inside(name)?.ok_or_else(absent)?;
            continue;
        }
        let file = open(&held, name)?.ok_or_else(absent)?;
        return match folder::about(&file)?.names {
            1 => Ok(file),
            _ => Err(refused()),
        };
    }
    Err(refused())
}

/// What the rows about a named pipe in the place of a file share.
#[cfg(all(test, unix))]
pub(crate) mod pipes {
    use std::path::Path;
    use std::sync::mpsc;
    use std::time::Duration;

    /// Makes a named pipe that no program has open. Input: its path, where nothing is.
    pub(crate) fn pipe(at: &Path) {
        let made = std::process::Command::new("mkfifo").arg(at).status();
        assert!(made.expect("mkfifo").success());
    }

    /// What some work answers, which fails the row when the work still waits after 20 seconds.
    pub(crate) fn soon<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
        let (answer, answered) = mpsc::channel();
        std::thread::spawn(move || answer.send(work()));
        let within = Duration::from_secs(20);
        answered
            .recv_timeout(within)
            .expect("nothing waits for the other end of a pipe")
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{ErrorKind, Read};
    use std::os::unix::fs::symlink;
    use std::path::Path;

    use super::{below, bytes, linked, opened, pipes};

    fn soon(folder: &Path, name: &'static str) -> [Result<String, ErrorKind>; 3] {
        let folder = folder.to_owned();
        pipes::soon(move || {
            let file = folder.join(name);
            let opens = [opened(&file), linked(&file), below(&folder, name.as_ref())];
            opens.map(|open| {
                let mut text = String::new();
                open.and_then(|mut file| file.read_to_string(&mut text))
                    .map(|_| text)
                    .map_err(|error| error.kind())
            })
        })
    }

    #[test]
    fn only_a_plain_file_is_opened_and_no_open_waits() {
        let dir = tempfile::tempdir().expect("a folder");
        let at = |name: &str| dir.path().join(name);
        fs::create_dir(at("in")).expect("a folder");
        fs::write(at("in/file"), "text").expect("a file");
        let text = || Ok("text".to_owned());
        assert_eq!(soon(dir.path(), "in/file"), [text(), text(), text()]);
        symlink(at("in/file"), at("link")).expect("a link");
        let [unfollowed, through, no_part] = soon(dir.path(), "link");
        assert!(unfollowed.is_err() && no_part.is_err());
        assert_eq!(through, text());
        symlink(at("in"), at("to")).expect("a link");
        assert!(soon(dir.path(), "to/file")[2].is_err());
        fs::hard_link(at("in/file"), at("second")).expect("a second name");
        assert!(soon(dir.path(), "second")[2].is_err());
        pipes::pipe(&at("pipe"));
        symlink("/dev/null", at("device")).expect("a link");
        for name in ["pipe", "in", "device", "../file", "", "gone"] {
            let read = soon(dir.path(), name);
            assert!(read.iter().all(Result::is_err), "{name}: {read:?}");
        }
    }

    #[test]
    fn a_read_gives_a_whole_plain_file_up_to_its_bound_and_never_waits() {
        let dir = tempfile::tempdir().expect("a folder");
        let at = |name: &str| dir.path().join(name);
        fs::write(at("file"), "text").expect("a file");
        let read = |name: &str, most| {
            let file = at(name);
            pipes::soon(move || bytes(&file, most).map_err(|error| error.kind()))
        };
        assert_eq!(read("file", 4), Ok(b"text".to_vec()));
        assert_eq!(read("file", u64::MAX), Ok(b"text".to_vec()));
        assert_eq!(read("file", 3), Err(ErrorKind::FileTooLarge));
        symlink(at("file"), at("link")).expect("a link");
        pipes::pipe(&at("pipe"));
        for name in ["link", "pipe", ".", "gone"] {
            assert!(read(name, 4).is_err(), "{name}");
        }
    }
}
