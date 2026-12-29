//! Taking a project's files: the host opens each one itself, from an open folder, part by
//! part and never through a link, checks what it opened on the open handle, and writes its
//! bytes as they are into the stream git makes the commit from.

use std::fs::File;
use std::io::{BufWriter, Read as _, Write};
use std::os::fd::{AsFd as _, BorrowedFd, OwnedFd};
use std::os::unix::fs::MetadataExt as _;

use rustix::fs::{AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;
use sha2::{Digest as _, Sha256};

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
    bytes: u64,
}

/// One thing taken: a file, open, or the text of a link.
enum Taken {
    File { file: File, size: u64, runs: bool },
    Link(Vec<u8>),
}

/// What tells a file or link as it was taken from any other: its kind and its bytes.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Mark {
    pub mode: &'static str,
    pub hash: [u8; 32],
}

/// The kind of a file that does not run, as git writes it.
pub(super) const PLAIN: &str = "100644";

/// Passes bytes on and hashes what went through.
struct Hashed<'w, W> {
    to: &'w mut W,
    hash: Sha256,
}

impl<W: Write> Write for Hashed<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let Self { to, hash } = self;
        to.write(bytes)
            .inspect(|&taken| hash.update(&bytes[..taken]))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.to.flush()
    }
}

impl Taken {
    fn mode(&self) -> &'static str {
        match self {
            Taken::File { runs: true, .. } => "100755",
            Taken::File { .. } => PLAIN,
            Taken::Link(_) => "120000",
        }
    }

    fn size(&self) -> u64 {
        match self {
            Taken::File { size, .. } => *size,
            Taken::Link(text) => text.len() as u64,
        }
    }

    /// Writes the bytes to `to`. Output: the mark of what was written, or the refusal when
    /// there are fewer bytes than there were.
    fn pour(self, to: &mut impl Write) -> Result<Mark, &'static str> {
        let (mode, size) = (self.mode(), self.size());
        let mut to = Hashed {
            to,
            hash: Sha256::new(),
        };
        let copied = match self {
            Taken::File { file, .. } => {
                std::io::copy(&mut file.take(size), &mut to).map_err(|_| UNREADABLE)?
            }
            Taken::Link(text) => {
                to.write_all(&text).map_err(|_| FAILED)?;
                size
            }
        };
        let hash = to.hash.finalize().into();
        (copied == size)
            .then_some(Mark { mode, hash })
            .ok_or(CHANGED)
    }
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
            bytes: 0,
        }
    }

    /// Reads what is at a path and keeps nothing of it. Input: the path. Output: its mark, none
    /// when nothing is there, or the refusal.
    pub(super) fn mark(&mut self, path: &[u8]) -> Result<Option<Mark>, &'static str> {
        let taken = self.take(path)?;
        taken
            .map(|taken| taken.pour(&mut std::io::sink()))
            .transpose()
    }

    /// What is at a path, or none when nothing is. All that was taken together stays within
    /// what a publish may hold.
    fn take(&mut self, path: &[u8]) -> Result<Option<Taken>, &'static str> {
        let taken = self.opened(path)?;
        if let Some(taken) = &taken {
            self.bytes = self.bytes.saturating_add(taken.size());
            if self.bytes > BYTES_MAX {
                return Err(TOO_LARGE);
            }
        }
        Ok(taken)
    }

    fn opened(&mut self, path: &[u8]) -> Result<Option<Taken>, &'static str> {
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
        Ok(Self { to })
    }

    /// Adds the file or link at a path as it is now. The bytes added are those read from the
    /// one handle that was checked. Inputs: the folders and the path. Output: the mark of what
    /// was added, none when nothing is there, or the refusal.
    pub(super) fn add(
        &mut self,
        from: &mut Folders<'_>,
        path: &[u8],
    ) -> Result<Option<Mark>, &'static str> {
        let Some(taken) = from.take(path)? else {
            return Ok(None);
        };
        write!(self.to, "M {} inline ", taken.mode())
            .and_then(|()| self.to.write_all(&quoted(path)))
            .and_then(|()| write!(self.to, "\ndata {}\n", taken.size()))
            .map_err(|_| FAILED)?;
        let mark = taken.pour(&mut self.to)?;
        self.to.write_all(b"\n").map_err(|_| FAILED)?;
        Ok(Some(mark))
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
