use crate::profile::warden::FIRE_TIME;
use crate::run_group::leads_namespace;
use kernel_processes::exec::Containment;
use kernel_processes::{fd_wait, spawn_gate};
use nix::sys::socket::{ControlMessage, MsgFlags, sendmsg};
use rustix::event::{PollFd, PollFlags};
use rustix::io::Errno;
use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg};
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};
use std::io::{self, IoSlice, IoSliceMut};
use std::mem::MaybeUninit;
use std::net::Shutdown;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

/// The variable that names to the helper the descriptor of the socket on which a nested run hands
/// its engine the first process of its process namespace.
pub(crate) const RUN_LIFE: &str = "CRAZYAGENT_RUN_LIFE";

/// The byte that carries the handle of that process.
const HANDED: &[u8] = b"N";

/// Why a stop is not confirmed: what the run handed over cannot be read, or cannot be ended.
const UNREADABLE: &str = "run_namespace_unreadable";

/// Why a stop is not confirmed: what the run handed over is not the first process of a process
/// namespace below this one, so its end would say nothing of the others.
const NOT_FIRST: &str = "run_namespace_not_its_first";

/// Why a stop is not confirmed: the namespace still held a process when the time was over.
const NOT_GONE: &str = "run_namespace_not_gone";

/// What ends a nested run whole: the engine's end of the socket the run hands the first process of
/// its namespace over, which it does before it starts its harness and without which it starts none.
struct NestLife {
    ours: UnixStream,
}

impl Containment for NestLife {
    /// Closes the socket, so a helper that has handed nothing over yet starts no harness any more,
    /// then ends the first process of the namespace and waits for its exit. The kernel lets that
    /// process exit only after it killed and released every other one of the namespace, whatever
    /// session, parent or name it has, and no process can leave the namespace it is in. Output: Ok
    /// once it is gone, or when no harness was started and none can be, otherwise the cause.
    fn end(self: Box<Self>) -> Result<(), &'static str> {
        self.ours.shutdown(Shutdown::Both).map_err(|_| UNREADABLE)?;
        match handed(&self.ours)? {
            Some(first) => ended(&first, FIRE_TIME),
            None => Ok(()),
        }
    }
}

/// Takes what a run handed over. Input: the engine's end, shut, so this never waits. Output: the
/// handle of a process, none when nothing was sent, or the cause when a message came without one.
fn handed(ours: &UnixStream) -> Result<Option<OwnedFd>, &'static str> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    let mut word = [0_u8; HANDED.len()];
    let read = rustix::io::retry_on_intr(|| {
        recvmsg(
            ours,
            &mut [IoSliceMut::new(&mut word)],
            &mut control,
            RecvFlags::CMSG_CLOEXEC,
        )
    })
    .map_err(|_| UNREADABLE)?;
    let first = control.drain().find_map(|message| match message {
        RecvAncillaryMessage::ScmRights(mut handles) => handles.next(),
        _ => None,
    });
    match first {
        None if read.bytes == 0 => Ok(None),
        Some(first) if word == *HANDED => Ok(Some(first)),
        _ => Err(UNREADABLE),
    }
}

/// Ends a process namespace through its first process. Inputs: the handle of that process and how
/// long to wait for its exit. Output: Ok once it exited, otherwise the cause.
fn ended(first: &OwnedFd, wait: Duration) -> Result<(), &'static str> {
    let told = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", first.as_raw_fd()))
        .map_err(|_| UNREADABLE)?;
    if !leads_namespace(&told) {
        return Err(NOT_FIRST);
    }
    match pidfd_send_signal(first, Signal::KILL) {
        Ok(()) | Err(Errno::SRCH) => {}
        Err(_) => return Err(UNREADABLE),
    }
    let mut exited = [PollFd::new(first, PollFlags::IN)];
    match fd_wait::ready(&mut exited, Some(Instant::now() + wait)) {
        Ok(0) => Err(NOT_GONE),
        Ok(_) if exited[0].revents().contains(PollFlags::IN) => Ok(()),
        _ => Err(UNREADABLE),
    }
}

/// Starts a command that nests its run in a process namespace, with a socket on which the run hands
/// over that namespace's first process ([`hand_over`]). Input: the command. Output: the child and
/// what ends its run, or the error, on which nothing was started.
pub(super) fn contained(
    command: &mut Command,
) -> io::Result<(Child, Option<Box<dyn Containment>>)> {
    let (child, life) = started(command)?;
    Ok((child, Some(Box::new(life))))
}

/// Starts a command as [`contained`] does. Output: the child and the engine's end of the socket.
fn started(command: &mut Command) -> io::Result<(Child, NestLife)> {
    let (ours, theirs) = spawn_gate::unix_pair_std()?;
    command.env(RUN_LIFE, theirs.as_raw_fd().to_string());
    let child = spawn_gate::spawn_handing(command, OwnedFd::from(theirs))?;
    Ok((child, NestLife { ours }))
}

/// Reads the descriptor [`RUN_LIFE`] names. Output: it, none when the variable is not set, or the
/// reason when it names none above the standard three.
pub(crate) fn socket() -> Result<Option<RawFd>, String> {
    let Some(named) = std::env::var_os(RUN_LIFE) else {
        return Ok(None);
    };
    named
        .to_str()
        .and_then(|text| text.parse::<RawFd>().ok())
        .filter(|fd| *fd > 2)
        .map(Some)
        .ok_or_else(|| format!("{RUN_LIFE} names no descriptor above 2"))
}

/// Hands the engine the first process of this process namespace, then closes the socket, so the
/// harness never holds it. Input: the socket. Output: done, or why not, as after the run's stop, on
/// which no harness may start.
pub(crate) fn hand_over(socket: RawFd) -> Result<(), String> {
    assert!(socket > 2);
    let failed =
        |error: String| format!("the run's process namespace was not handed over: {error}");
    let first =
        pidfd_open(Pid::INIT, PidfdFlags::empty()).map_err(|error| failed(error.to_string()))?;
    let sent = sendmsg::<()>(
        socket,
        &[IoSlice::new(HANDED)],
        &[ControlMessage::ScmRights(&[first.as_raw_fd()])],
        MsgFlags::MSG_NOSIGNAL,
        None,
    );
    let closed = nix::unistd::close(socket);
    match (sent, closed) {
        (Ok(1), Ok(())) => Ok(()),
        (Ok(sent), Ok(())) => Err(failed(format!("{sent} bytes sent"))),
        (Err(error), _) | (_, Err(error)) => Err(failed(error.to_string())),
    }
}

#[cfg(test)]
mod rows;
