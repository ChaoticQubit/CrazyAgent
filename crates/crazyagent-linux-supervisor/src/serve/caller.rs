use super::PATH_BYTES_MAX;
use crate::{rules, sys};
use rustix::io::Errno;
use std::fs::File;
use std::os::unix::fs::FileExt;

/// The thread that made a trapped call, by its id. What is read of it here may be another thread's
/// that got the id since, so nothing is done with it before [`super::Job::alive`], asked after
/// the read.
pub(super) struct Caller {
    pub(super) tid: i32,
}

impl Caller {
    /// Names who made a call. Input: the thread id from the notification. Output: the caller, or
    /// none for a thread this process has no id for.
    pub(super) fn of(tid: i32) -> Option<Self> {
        (tid > 0).then_some(Self { tid })
    }

    /// The text of the caller's status in procfs. Output: `ESRCH` when it is gone.
    fn status_text(&self) -> Result<String, Errno> {
        let status = std::fs::read(format!("{}/status", self.task())).map_err(|_| Errno::SRCH)?;
        Ok(String::from_utf8_lossy(&status).into_owned())
    }

    /// Reads what signals wait for the caller. Output: `ESRCH` when it is gone.
    pub(super) fn pending(&self) -> Result<rules::Pending, Errno> {
        rules::pending(&self.status_text()?).ok_or(Errno::SRCH)
    }

    /// Reads the caller's process id and file mode mask. Output: both, or `ESRCH` when it is gone.
    pub(super) fn status(&self) -> Result<(i32, u32), Errno> {
        let status = self.status_text()?;
        let tgid = rules::field(&status, "Tgid").and_then(|tgid| tgid.parse().ok());
        let read = tgid.zip(rules::umask(&status));
        read.filter(|(tgid, _)| *tgid > 0).ok_or(Errno::SRCH)
    }

    /// Opens the caller's memory. Output: `ESRCH` when it is gone or its memory may not be read.
    pub(super) fn memory(&self) -> Result<File, Errno> {
        File::open(format!("{}/mem", self.task())).map_err(|_| Errno::SRCH)
    }

    /// The caller's own thread in procfs, which is there by its id without its process's. Its
    /// `cwd`, `root` and `fd` are that thread's even when it unshared them or the first thread of
    /// its process ended. Output: the folder path.
    pub(super) fn task(&self) -> String {
        assert!(self.tid > 0);
        format!("/proc/{}", self.tid)
    }

    /// Copies what can be read of the caller's memory from an address on, in one call, or through
    /// [`Caller::memory`] where that call gives nothing. Inputs: the address and where to put it.
    /// Output: how many bytes came, at least one; `EFAULT`, or the error of that memory.
    fn peek(&self, at: u64, into: &mut [u8]) -> Result<usize, Errno> {
        let read = match sys::peek(self.tid, at, into) {
            Ok(read) if read > 0 => read,
            _ => self.memory()?.read_at(into, at).unwrap_or(0),
        };
        (read > 0).then_some(read).ok_or(Errno::FAULT)
    }

    /// Copies bytes from the caller's memory. Inputs: the address and the count. Output:
    /// exactly that many bytes, or the error of [`Caller::peek`].
    pub(super) fn bytes(&self, at: u64, len: usize) -> Result<Vec<u8>, Errno> {
        assert!(len <= PATH_BYTES_MAX);
        let mut bytes = vec![0u8; len];
        let mut filled = 0;
        while filled < len {
            let from = at.checked_add(filled as u64).ok_or(Errno::FAULT)?;
            filled += self.peek(from, &mut bytes[filled..])?;
        }
        Ok(bytes)
    }

    /// Copies a zero-ended text from the caller's memory. Input: the address. Output: the
    /// bytes before the zero; the error of [`Caller::peek`], or `ENAMETOOLONG` when no
    /// zero comes within a path's length.
    pub(super) fn text(&self, at: u64) -> Result<Vec<u8>, Errno> {
        let mut text = vec![0u8; PATH_BYTES_MAX];
        let mut filled = 0;
        while filled < text.len() {
            let from = at.checked_add(filled as u64).ok_or(Errno::FAULT)?;
            let read = self.peek(from, &mut text[filled..])?;
            if let Some(end) = text[filled..filled + read]
                .iter()
                .position(|byte| *byte == 0)
            {
                text.truncate(filled + end);
                return Ok(text);
            }
            filled += read;
        }
        Err(Errno::NAMETOOLONG)
    }
}
