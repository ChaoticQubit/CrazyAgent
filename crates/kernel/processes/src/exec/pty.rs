use std::io::{self, PipeReader};
use std::os::fd::OwnedFd;
use std::process::{ChildStdin, Command, Stdio};

use rustix::fs::{Mode, OFlags};
use rustix::io::{FdFlags, fcntl_setfd};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{Winsize, tcsetwinsize};

use super::{SIZE_INVALID, Size};
use crate::spawn_gate;

#[cfg(target_os = "linux")]
macro_rules! take_request {
    () => {
        "0x540E"
    };
}
#[cfg(not(target_os = "linux"))]
macro_rules! take_request {
    () => {
        "0x20007461"
    };
}

/// The words a program on a terminal starts through, followed by the program and its
/// arguments. It takes the terminal on its input as its controlling terminal, first starting
/// a session of its own when it leads none, then replaces itself with the program, so the
/// terminal's signals and size changes reach it. One that leads a process group, which cannot
/// start a session, joins its parent's group first; any other never does, as a parent's group
/// reads as 0, the caller itself, in a process namespace that group is outside of. It works both
/// outside and inside a sandbox, after a launcher that already started a session.
pub const TERMINAL_SHIM: [&str; 5] = [
    "/usr/bin/perl",
    "-mPOSIX",
    "-e",
    concat!(
        "my $tries = 0; until (ioctl(STDIN, ",
        take_request!(),
        r#", 0)) { ++$tries < 200 or die "crazyagent: no terminal: $!\n"; POSIX::setsid() > 0 or (setpgrp(0, getpgrp(getppid())), POSIX::setsid()); select(undef, undef, undef, 0.005) } exec {$ARGV[0]} @ARGV or die "crazyagent: cannot start $ARGV[0]: $!\n""#
    ),
    "--",
];

/// The master side of one run's pseudo-terminal, kept to set its size.
pub(super) struct Terminal(OwnedFd);

impl Terminal {
    pub(super) fn resize(&self, size: Size) -> Result<(), &'static str> {
        sized(&self.0, size.checked()?).map_err(|_| SIZE_INVALID)
    }
}

/// The ends of a new pseudo-terminal that stay with the host.
pub(super) struct Pty {
    pub reader: PipeReader,
    pub writer: ChildStdin,
    pub terminal: Terminal,
}

fn sized(master: &OwnedFd, size: Size) -> io::Result<()> {
    let size = Winsize {
        ws_row: size.rows,
        ws_col: size.cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    Ok(tcsetwinsize(master, size)?)
}

/// Opens a pseudo-terminal of a size and gives the command its other side as input, output
/// and error. No end is inherited by another spawn. Inputs: the command
/// and the size. Output: the host's ends.
pub(super) fn open(command: &mut Command, size: Size) -> io::Result<Pty> {
    let (master, slave) = spawn_gate::guarded(|| {
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
        fcntl_setfd(&master, FdFlags::CLOEXEC)?;
        grantpt(&master)?;
        unlockpt(&master)?;
        let name = ptsname(&master, Vec::new())?;
        let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC;
        let slave = rustix::fs::open(name.as_c_str(), flags, Mode::empty())?;
        io::Result::Ok((master, slave))
    })?;
    sized(&master, size)?;
    let reader = PipeReader::from(master.try_clone()?);
    let writer = ChildStdin::from(master.try_clone()?);
    command
        .stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave));
    Ok(Pty {
        reader,
        writer,
        terminal: Terminal(master),
    })
}
