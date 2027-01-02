use super::{Base, Job, LINK_HOPS_MAX, kind_of, undone, writes};
use crate::rules;
use rustix::fd::{AsFd, AsRawFd, OwnedFd};
use rustix::fs::{AtFlags, CWD, FileType, Mode, OFlags};
use rustix::io::Errno;

/// What an open came to: the file, or the judged and pinned file whose open may wait.
pub(super) enum Opened {
    File(OwnedFd),
    Waits(OwnedFd),
}

/// Tells whether an open of a file may wait for another program or a device whatever the file system:
/// a named pipe and every device but memory ones (`/dev/null`), terminals and their masters.
fn may_wait(stat: &rustix::fs::Stat) -> bool {
    match kind_of(stat) {
        FileType::Fifo | FileType::BlockDevice => true,
        FileType::CharacterDevice => !matches!(rustix::fs::major(stat.st_rdev), 1 | 5 | 136..=143),
        _ => false,
    }
}

/// Opens a file so that the open never waits, as `O_NONBLOCK` has it, and gives the descriptor the
/// flags asked. Inputs: the flags asked and what opens the file with flags. Output: the file, none
/// where the open asked for would wait, or its error.
fn at_once(
    asked: OFlags,
    open: impl Fn(OFlags) -> Result<OwnedFd, Errno>,
) -> Result<Option<OwnedFd>, Errno> {
    if asked.contains(OFlags::NONBLOCK) {
        return open(asked).map(Some);
    }
    let file = match open(asked | OFlags::NONBLOCK) {
        Err(Errno::AGAIN | Errno::NXIO) => return Ok(None),
        opened => opened?,
    };
    let reads = asked & OFlags::ACCMODE == OFlags::RDONLY;
    if reads && kind_of(&rustix::fs::fstat(&file)?) == FileType::Fifo {
        return Ok(None);
    }
    rustix::fs::fcntl_setfl(&file, asked)?;
    Ok(Some(file))
}

/// Opens a file this process pinned with `O_PATH`, through its own procfs entry, so the file opened is
/// the pinned one. Inputs: the pin, which is no link, and the asked flags, of which create and not
/// following a link have no meaning here, so the file does not report `O_NOFOLLOW`. Output: the file.
pub(super) fn reopened(pin: &OwnedFd, asked: OFlags) -> Result<OwnedFd, Errno> {
    let named = OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW;
    let plain = (asked - named) | OFlags::CLOEXEC;
    let own = format!("/proc/self/fd/{}", pin.as_raw_fd());
    rustix::fs::openat(CWD, own.as_str(), plain, Mode::empty())
}

impl Job<'_> {
    /// Opens a pinned file for the caller, judged where it must be. Inputs: the pin, whether the held
    /// guard judges it ([`Job::kept_pin`]) and the flags asked. Output: the file, or the pin where the
    /// open may wait; `ELOOP` for a pinned link, which only an open that follows none comes to.
    fn open_pinned(&self, pin: OwnedFd, held: bool, asked: OFlags) -> Result<Opened, Errno> {
        let stat = rustix::fs::fstat(&pin)?;
        if kind_of(&stat) == FileType::Symlink {
            return Err(Errno::LOOP);
        }
        if held {
            self.kept_pin(pin.as_fd())?;
        }
        let waits = !asked.contains(OFlags::NONBLOCK) && may_wait(&stat);
        let file = match waits {
            true => None,
            false => at_once(asked, |flags| reopened(&pin, flags))?,
        };
        Ok(file.map_or(Opened::Waits(pin), Opened::File))
    }

    /// Opens a file that may be new for the caller: the last name is opened in its
    /// resolved folder without following a link, and a link there is followed by hand so
    /// every hop is judged. Under the held guard an open that may write is judged first
    /// ([`Job::kept`]). On procfs, and for a path-only open, nothing new can be made, so
    /// the open runs as asked, but a procfs open that may write under the held guard pins
    /// the file the kernel's link names and judges it first ([`Job::kept_pin`]). No open waits here:
    /// one that may is given back pinned, so that what is opened later is the file judged now. A name
    /// that became another file meanwhile is looked at again.
    /// Inputs: the folder register, the path, flags and mode. Output: the file, or its pin.
    pub(super) fn opened(
        &self,
        base: u64,
        path: Vec<u8>,
        asked: OFlags,
        mode: u64,
    ) -> Result<Opened, Errno> {
        if path.ends_with(b"/") && !asked.contains(OFlags::PATH) {
            return Err(Errno::ISDIR);
        }
        let umask = match asked.intersects(OFlags::CREATE | OFlags::TMPFILE) {
            true => self.caller.status()?.1,
            false => 0o777,
        };
        let mode = Mode::from_bits_truncate(rules::mode_under(mode as u32, umask));
        let follows = !asked.intersects(OFlags::NOFOLLOW | OFlags::EXCL);
        let made = asked.contains(OFlags::CREATE | OFlags::EXCL);
        let look = OFlags::PATH | OFlags::CLOEXEC;
        let (mut base, mut path) = (Base::of(base), path);
        for _ in 0..=LINK_HOPS_MAX {
            let found = self.place(&base, &path);
            let place = found.map_err(|errno| match errno {
                Errno::EXIST => Errno::ISDIR,
                errno => errno,
            })?;
            let (folder, name) = (&place.folder, place.name());
            let held = self.pins() && writes(asked);
            let opens = !asked.contains(OFlags::PATH);
            if place.proc && opens && (held || !made) {
                if made {
                    return Err(Errno::EXIST);
                }
                let last = look | (asked & OFlags::NOFOLLOW);
                let pin = rustix::fs::openat(folder, name, last, Mode::empty())?;
                return self.open_pinned(pin, held, asked);
            }
            if place.proc || !opens {
                let plain = asked | OFlags::CLOEXEC;
                return rustix::fs::openat(folder, name, plain, mode).map(Opened::File);
            }
            self.judged(&place)?;
            if held {
                self.kept(&place, false)?;
            }
            let there = rustix::fs::statat(folder, name, AtFlags::SYMLINK_NOFOLLOW).ok();
            if made || !there.as_ref().is_some_and(may_wait) {
                let kept = asked | OFlags::NOFOLLOW | OFlags::CLOEXEC;
                match at_once(kept, |flags| rustix::fs::openat(folder, name, flags, mode)) {
                    Ok(Some(_)) if there.is_none() && self.aliases(&place) => {
                        undone(rustix::fs::unlinkat(folder, name, AtFlags::empty()));
                        return Err(Errno::ACCESS);
                    }
                    Ok(Some(file)) => return Ok(Opened::File(file)),
                    Ok(None) => {}
                    Err(Errno::LOOP) if follows => {
                        match rustix::fs::readlinkat(folder, name, Vec::new()) {
                            Err(Errno::INVAL | Errno::NOENT) => {}
                            link => {
                                path = link?.into_bytes();
                                base = Base::Held(place.folder);
                                continue;
                            }
                        }
                    }
                    Err(errno) => return Err(errno),
                }
            }
            match rustix::fs::openat(folder, name, look | OFlags::NOFOLLOW, Mode::empty()) {
                Err(Errno::NOENT) => {}
                pin => {
                    let pin = pin?;
                    if kind_of(&rustix::fs::fstat(&pin)?) != FileType::Symlink {
                        return self.open_pinned(pin, held, asked);
                    }
                }
            }
        }
        Err(Errno::LOOP)
    }
}
