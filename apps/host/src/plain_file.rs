//! Opens files that an agent may swap at any moment. What a file is gets judged on the open
//! handle, never on its path before, and no open waits for the other end of a pipe.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path};

use rustix::fs::{Mode, OFlags};

const FOLDER: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

const FILE: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

/// The flags of an open that refuses a link as the last part of a path and never waits, in
/// the form `OpenOptionsExt::custom_flags` takes.
pub(crate) fn unfollowed() -> i32 {
    OFlags::NOFOLLOW
        .union(OFlags::NONBLOCK)
        .bits()
        .cast_signed()
}

fn judged(file: File) -> io::Result<File> {
    match file.metadata()?.is_file() {
        true => Ok(file),
        false => Err(io::ErrorKind::InvalidData.into()),
    }
}

/// Opens a plain file to read it. Input: its path, whose last part may not be a link.
///
/// # Errors
///
/// When it cannot be opened or is anything but a plain file.
pub(crate) fn opened(file: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    judged(options.read(true).custom_flags(unfollowed()).open(file)?)
}

/// [`opened`] for a file that git itself would reach through links.
///
/// # Errors
///
/// When it cannot be opened or leads to anything but a plain file.
pub(crate) fn linked(file: &Path) -> io::Result<File> {
    let unwaiting = OFlags::NONBLOCK.bits().cast_signed();
    let mut options = OpenOptions::new();
    judged(options.read(true).custom_flags(unwaiting).open(file)?)
}

/// Opens a plain file with one name, one folder at a time, so that no part of its path below
/// a folder can be a link. Inputs: the folder and the file's path in it.
///
/// # Errors
///
/// When a part is a link or cannot be opened, the path leaves the folder, or the file is not
/// a plain one or has another name.
pub(crate) fn below(folder: &Path, file: &Path) -> io::Result<File> {
    let refused = || io::Error::from(io::ErrorKind::InvalidData);
    let mut held = rustix::fs::open(folder, FOLDER, Mode::empty())?;
    let mut parts = file.components().peekable();
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return Err(refused());
        };
        if parts.peek().is_some() {
            held = rustix::fs::openat(&held, name, FOLDER, Mode::empty())?;
            continue;
        }
        let file = judged(rustix::fs::openat(&held, name, FILE, Mode::empty())?.into())?;
        return match file.metadata()?.nlink() {
            1 => Ok(file),
            _ => Err(refused()),
        };
    }
    Err(refused())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{ErrorKind, Read};
    use std::os::unix::fs::symlink;
    use std::path::Path;
    use std::sync::mpsc;
    use std::time::Duration;

    use super::{below, linked, opened};

    fn soon(folder: &Path, name: &'static str) -> [Result<String, ErrorKind>; 3] {
        let folder = folder.to_owned();
        let (answer, answered) = mpsc::channel();
        std::thread::spawn(move || {
            let file = folder.join(name);
            let opens = [opened(&file), linked(&file), below(&folder, name.as_ref())];
            let texts = opens.map(|open| {
                let mut text = String::new();
                open.and_then(|mut file| file.read_to_string(&mut text))
                    .map(|_| text)
                    .map_err(|error| error.kind())
            });
            answer.send(texts)
        });
        let within = Duration::from_secs(20);
        answered.recv_timeout(within).expect("no open waits")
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
        let made = std::process::Command::new("mkfifo")
            .arg(at("pipe"))
            .status();
        assert!(made.expect("mkfifo").success());
        symlink("/dev/null", at("device")).expect("a link");
        for name in ["pipe", "in", "device", "../file", "", "gone"] {
            let read = soon(dir.path(), name);
            assert!(read.iter().all(Result::is_err), "{name}: {read:?}");
        }
    }
}
