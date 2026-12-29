//! Taking a project's files: the host opens each one itself, from an open folder, part by
//! part and never through a link, checks what it opened on the open handle, and writes its
//! bytes as they are into the stream git makes the commit from.

use std::fs::File;
use std::io::{BufWriter, Read as _, Write};
use std::os::fd::{AsFd as _, BorrowedFd, OwnedFd};
use std::os::unix::fs::MetadataExt as _;

use rustix::fs::{AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;

use super::FAILED;
use super::files;
use super::scan::{BYTES_MAX, TOO_LARGE};

/// A file the project gave when it was listed is gone, or is no longer a file or a link.
pub(super) const CHANGED: &str = "github_publish_file_changed";
pub(super) const UNREADABLE: &str = "github_publish_unreadable_file";

const FILE: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

/// The project's folders while its files are taken: those on the way to the last file stay
/// open, so files listed in order open each folder once.
pub(super) struct Folders<'a> {
    top: BorrowedFd<'a>,
    open: Vec<(Vec<u8>, OwnedFd)>,
}

/// One thing taken: a file, open, or the text of a link.
enum Taken {
    File { file: File, size: u64, runs: bool },
    Link(Vec<u8>),
}

fn refusal(error: Errno) -> &'static str {
    match error {
        Errno::ACCESS | Errno::PERM => UNREADABLE,
        _ => CHANGED,
    }
}

fn plain_part(part: &[u8]) -> bool {
    !part.is_empty() && part != b"." && part != b".." && !part.eq_ignore_ascii_case(b".git")
}

impl<'a> Folders<'a> {
    pub(super) fn new(top: BorrowedFd<'a>) -> Self {
        Self {
            top,
            open: Vec::new(),
        }
    }

    /// What is at a path, or none when nothing is.
    fn take(&mut self, path: &[u8]) -> Result<Option<Taken>, &'static str> {
        let mut parts: Vec<&[u8]> = path.split(|byte| *byte == b'/').collect();
        if !parts.iter().all(|part| plain_part(part)) {
            return Err(CHANGED);
        }
        let name = parts.pop().ok_or(CHANGED)?;
        let same = self
            .open
            .iter()
            .zip(&parts)
            .take_while(|((held, _), part)| held == *part)
            .count();
        self.open.truncate(same);
        for part in &parts[same..] {
            let at = self.open.last().map_or(self.top, |(_, at)| at.as_fd());
            let next = match rustix::fs::openat(at, *part, files::DIR, Mode::empty()) {
                Err(Errno::NOENT) => return Ok(None),
                next => next.map_err(refusal)?,
            };
            self.open.push((part.to_vec(), next));
        }
        let at = self.open.last().map_or(self.top, |(_, at)| at.as_fd());
        let found = match rustix::fs::statat(at, name, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::NOENT) => return Ok(None),
            found => found.map_err(refusal)?,
        };
        if FileType::from_raw_mode(found.st_mode) == FileType::Symlink {
            let text = rustix::fs::readlinkat(at, name, Vec::new()).map_err(refusal)?;
            return Ok(Some(Taken::Link(text.into_bytes())));
        }
        let file = File::from(rustix::fs::openat(at, name, FILE, Mode::empty()).map_err(refusal)?);
        let found = file.metadata().map_err(|_| UNREADABLE)?;
        if !found.is_file() {
            return Err(CHANGED);
        }
        Ok(Some(Taken::File {
            size: found.len(),
            runs: found.mode() & 0o100 != 0,
            file,
        }))
    }
}

/// The stream one commit is made from.
pub(super) struct Stream {
    to: BufWriter<File>,
    bytes: u64,
}

impl Stream {
    /// Starts the commit `reference` is put at. Inputs: the file, the author and committer,
    /// the message and the commit it follows, if any.
    pub(super) fn new(
        to: File,
        reference: &str,
        (name, email): (&str, &str),
        message: &str,
        base: Option<&str>,
    ) -> Result<Self, &'static str> {
        let mut to = BufWriter::with_capacity(1 << 16, to);
        let from = base.map_or(String::new(), |base| format!("from {base}\n"));
        write!(
            to,
            "commit {reference}\ncommitter {name} <{email}> now\ndata {}\n{message}\n{from}",
            message.len()
        )
        .map_err(|_| FAILED)?;
        Ok(Self { to, bytes: 0 })
    }

    /// Adds the file or link at a path as it is now. The bytes added are those read from the
    /// one handle that was checked. Inputs: the folders and the path. Output: false when
    /// nothing is there, or the refusal.
    pub(super) fn add(
        &mut self,
        from: &mut Folders<'_>,
        path: &[u8],
    ) -> Result<bool, &'static str> {
        let Some(taken) = from.take(path)? else {
            return Ok(false);
        };
        let (mode, size) = match &taken {
            Taken::File {
                size, runs: true, ..
            } => ("100755", *size),
            Taken::File { size, .. } => ("100644", *size),
            Taken::Link(text) => ("120000", text.len() as u64),
        };
        self.bytes = self.bytes.saturating_add(size);
        if self.bytes > BYTES_MAX {
            return Err(TOO_LARGE);
        }
        write!(self.to, "M {mode} inline ")
            .and_then(|()| self.to.write_all(&quoted(path)))
            .and_then(|()| write!(self.to, "\ndata {size}\n"))
            .map_err(|_| FAILED)?;
        let copied = match taken {
            Taken::File { file, .. } => {
                std::io::copy(&mut file.take(size), &mut self.to).map_err(|_| UNREADABLE)?
            }
            Taken::Link(text) => {
                self.to.write_all(&text).map_err(|_| FAILED)?;
                size
            }
        };
        if copied != size {
            return Err(CHANGED);
        }
        self.to.write_all(b"\n").map_err(|_| FAILED)?;
        Ok(true)
    }

    pub(super) fn end(mut self) -> Result<(), &'static str> {
        self.to
            .write_all(b"done\n")
            .and_then(|()| self.to.flush())
            .map_err(|_| FAILED)
    }
}

/// A path as the stream spells it, so no byte of a name is read as a command.
fn quoted(path: &[u8]) -> Vec<u8> {
    let mut text = vec![b'"'];
    for byte in path {
        match byte {
            b'"' | b'\\' => text.extend([b'\\', *byte]),
            0..0x20 | 0x7f => text.extend(format!("\\{byte:03o}").into_bytes()),
            _ => text.push(*byte),
        }
    }
    text.push(b'"');
    text
}
