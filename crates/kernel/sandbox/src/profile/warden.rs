use std::io;
use std::process::{Child, Command};
use std::time::Duration;
#[cfg(target_os = "macos")]
use std::time::Instant;

/// The variable that hands the session shim the descriptor number of its warden's end.
pub const WARDEN_FD: &str = "CRAZYAGENT_WARDEN_FD";

/// The plain reason a run ends with when its warden did not confirm its sandbox empty.
pub const CLEANUP_UNCERTAIN: &str = "The agent's sandbox could not be confirmed empty";

/// How long [`Warden::fire`] waits for the warden to report that it stopped its run.
pub const FIRE_TIME: Duration = Duration::from_secs(2);

/// How long [`spawn`] waits for the warden's first report, which it sends once it has left
/// the harness group.
#[cfg(target_os = "macos")]
const ARM_TIME: Duration = Duration::from_secs(2);

#[cfg(target_os = "macos")]
const PROFILE_BYTES_MAX: u64 = 1024 * 1024;
#[cfg(target_os = "macos")]
const REPORT_BYTES_MAX: usize = 8;
/// The shim's word that it began and the warden's first report.
#[cfg(target_os = "macos")]
const FIRST_REPORT_BYTES: usize = 2;
#[cfg(target_os = "macos")]
const CONFINED_SIGNALS: &str = "(allow signal (target same-sandbox))";

#[cfg(all(test, target_os = "macos"))]
thread_local! {
    static HEARD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The engine's end of one run's warden: a process the session shim forks inside the run's
/// Seatbelt sandbox before it starts the harness. Once this end is shut, or closed, as the
/// kernel closes it when the engine dies, the warden sends SIGKILL to every process in that
/// sandbox, sessions that left the harness group included, and the profile keeps the signal
/// from every process outside it.
#[cfg(target_os = "macos")]
#[derive(Debug)]
pub struct Warden {
    engine: std::os::unix::net::UnixStream,
    report: Vec<u8>,
    process: Option<i32>,
}

/// No warden exists off macOS: Bubblewrap's PID namespace and the Windows job end a run's processes
/// themselves. Under the Linux Landlock helper alone the control group [`contained`] gives a run
/// ends them. Where this process may make no such group, a process in a session of its own can
/// outlive the run, so the engine trusts no path below a folder such a run could write: an agent
/// home's reset walks it through handles.
#[cfg(not(target_os = "macos"))]
#[derive(Debug)]
pub enum Warden {}

/// Starts an agent command, with a warden when the command runs the session or pane shim under
/// `sandbox-exec` with a profile that confines signals to its own sandbox, and waits for the
/// warden's first report, so no signal to the harness group sent after this returns can
/// reach the warden. Input: the command. Output: the child and its warden, or no warden for
/// any other command, inside which a sandbox-wide kill could reach the owner's own processes.
#[cfg(target_os = "macos")]
pub fn spawn(command: &mut Command) -> io::Result<(Child, Option<Warden>)> {
    use std::os::fd::{AsRawFd, OwnedFd};

    if !wardable(command)? {
        return kernel_processes::spawn_gate::spawn(command).map(|child| (child, None));
    }
    let (engine, warden) = kernel_processes::spawn_gate::unix_pair_std()?;
    let handed = OwnedFd::from(warden);
    command.env(WARDEN_FD, handed.as_raw_fd().to_string());
    let child = kernel_processes::spawn_gate::spawn_handing(command, handed)?;
    Ok((child, Some(Warden::reported(engine, ARM_TIME))))
}

/// Starts an agent command where no warden exists. Input: the command. Output: the child
/// and no warden.
#[cfg(not(target_os = "macos"))]
pub fn spawn(command: &mut Command) -> io::Result<(Child, Option<Warden>)> {
    kernel_processes::spawn_gate::spawn(command).map(|child| (child, None))
}

/// Tells whether a command starts the session or pane shim under `sandbox-exec -f <profile>` whose
/// profile denies by default and allows signals only inside its own sandbox, whether the
/// command starts `sandbox-exec` itself or through
/// [`kernel_processes::exec::TERMINAL_SHIM`]. Input: the command. Output: true only then,
/// or the error reading the profile.
#[cfg(target_os = "macos")]
fn wardable(command: &Command) -> io::Result<bool> {
    use std::io::Read;

    let mut argv: Vec<&std::ffi::OsStr> = std::iter::once(command.get_program())
        .chain(command.get_args())
        .collect();
    let terminal = kernel_processes::exec::TERMINAL_SHIM;
    if argv.len() > terminal.len() && argv.iter().zip(terminal).all(|(at, part)| *at == part) {
        argv.drain(..terminal.len());
    }
    let arguments = &argv[1..];
    let forks_warden = |shim: &[&str]| {
        arguments
            .get(2..2 + shim.len())
            .is_some_and(|words| words.iter().zip(shim).all(|(at, part)| *at == *part))
    };
    if argv[0] != crate::profile::command::SANDBOX_EXEC
        || arguments.first().copied() != Some(std::ffi::OsStr::new("-f"))
        || !(forks_warden(&crate::profile::command::SESSION_SHIM)
            || forks_warden(&crate::profile::command::PANE_SHIM))
    {
        return Ok(false);
    }
    let mut text = String::new();
    std::fs::File::open(arguments[1])?
        .take(PROFILE_BYTES_MAX + 1)
        .read_to_string(&mut text)?;
    Ok(
        u64::try_from(text.len()).is_ok_and(|length| length <= PROFILE_BYTES_MAX)
            && confines_signals(&text),
    )
}

/// Tells whether a Seatbelt profile denies by default and names signals only in the one rule
/// that keeps them inside the sandbox; a quoted name, such as a path, names nothing. Input: the profile text. Output: true only then.
#[cfg(target_os = "macos")]
fn confines_signals(profile: &str) -> bool {
    let lines: Vec<&str> = profile.lines().map(str::trim).collect();
    lines.contains(&"(deny default)")
        && !profile.contains("(allow default")
        && lines
            .iter()
            .filter(|line| {
                let escaped = line.contains("\\\"");
                line.split('"')
                    .step_by(if escaped { 1 } else { 2 })
                    .any(|named| named.contains("signal"))
            })
            .all(|line| *line == CONFINED_SIGNALS)
}

/// What one bounded wait on the engine's end of a warden found.
#[cfg(target_os = "macos")]
#[derive(Debug, PartialEq, Eq)]
enum Heard {
    Bytes(usize),
    Closed,
    Silent,
}

/// Waits until `deadline` for the warden to write or to close its end, reading the
/// nonblocking end each time poll(2) finds it ready, since macOS refuses a read timeout on a
/// socket whose peer has closed. Inputs: the nonblocking engine end, the buffer and the
/// deadline. Output: how many bytes came, that the warden closed its end, or silence until
/// the deadline or a read or poll error.
#[cfg(target_os = "macos")]
fn hear(
    mut engine: &std::os::unix::net::UnixStream,
    buffer: &mut [u8],
    deadline: Instant,
) -> Heard {
    use rustix::event::{PollFd, PollFlags};
    use std::io::Read;

    assert!(!buffer.is_empty());
    loop {
        #[cfg(test)]
        HEARD.set(HEARD.get() + 1);
        match engine.read(buffer) {
            Ok(0) => return Heard::Closed,
            Ok(count) => return Heard::Bytes(count),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                let mut fds = [PollFd::new(engine, PollFlags::IN)];
                if kernel_processes::fd_wait::ready(&mut fds, Some(deadline)).is_err() {
                    return Heard::Silent;
                }
            }
            Err(_) => return Heard::Silent,
        }
    }
}

#[cfg(target_os = "macos")]
impl Warden {
    /// Waits up to `wait` for the warden's first report, which it writes only after it has
    /// started its own session. Inputs: the engine's end and the wait. Output: the warden
    /// holding that report and the process number of its last writer, or no report when it did
    /// not come in time, which [`Warden::fire`] then reports as unconfirmed.
    fn reported(engine: std::os::unix::net::UnixStream, wait: Duration) -> Self {
        use nix::sys::socket::{getsockopt, sockopt};

        let mut report = Vec::new();
        let mut next = [0_u8; 1];
        let deadline = Instant::now() + wait;
        if engine.set_nonblocking(true).is_ok() {
            while report.len() < FIRST_REPORT_BYTES
                && hear(&engine, &mut next, deadline) == Heard::Bytes(1)
            {
                report.push(next[0]);
            }
        }
        assert!(report.len() <= FIRST_REPORT_BYTES);
        let process = getsockopt(&engine, sockopt::LocalPeerPid).ok();
        Self {
            engine,
            report,
            process,
        }
    }

    /// What the warden has done so far with its end still open, without waiting: its process
    /// number, `unknown` when it could not be read, and `waiting`, `line_ended` or
    /// `line_failed errno=N` when it killed its sandbox by itself, or its raw report. Output:
    /// the words, after a space.
    pub fn told(&mut self) -> String {
        let mut buffer = [0_u8; REPORT_BYTES_MAX];
        let room = REPORT_BYTES_MAX.saturating_sub(self.report.len()).max(1);
        if let Heard::Bytes(count) = hear(&self.engine, &mut buffer[..room], Instant::now()) {
            self.report.extend_from_slice(&buffer[..count]);
        }
        let process = self
            .process
            .map_or_else(|| "unknown".to_owned(), |process| process.to_string());
        let did = match self.report.as_slice() {
            b"BA" => "waiting".to_owned(),
            b"BAF" => "line_ended".to_owned(),
            [b'B', b'A', b'R', errno] => format!("line_failed errno={errno}"),
            other => format!("report={}", other.escape_ascii()),
        };
        format!(" own_warden={process} {did}")
    }

    /// Shuts the engine's end so the warden stops every process left in its run's sandbox,
    /// then waits up to `wait` for its report: begun, armed, then fired, then closed as the kill
    /// reaches the warden too; a warden that already closed its end leaves its report to
    /// decide. Input: the wait. Output: Ok, `warden_unarmed` when the warden found signals
    /// not confined at start, or `warden_unconfirmed` otherwise.
    pub fn fire(self, wait: Duration) -> Result<(), &'static str> {
        let deadline = Instant::now() + wait;
        let Self {
            engine, mut report, ..
        } = self;
        if engine.set_nonblocking(true).is_err() {
            return Err("warden_unconfirmed");
        }
        match engine.shutdown(std::net::Shutdown::Write) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotConnected => {}
            Err(_) => return Err("warden_unconfirmed"),
        }
        let mut buffer = [0_u8; REPORT_BYTES_MAX];
        loop {
            match hear(&engine, &mut buffer, deadline) {
                Heard::Closed => break,
                Heard::Bytes(count) if report.len() + count <= REPORT_BYTES_MAX => {
                    report.extend_from_slice(&buffer[..count]);
                }
                Heard::Bytes(_) | Heard::Silent => return Err("warden_unconfirmed"),
            }
        }
        match report.as_slice() {
            b"BAF" | [b'B', b'A', b'R', _] => Ok(()),
            b"BU" => Err("warden_unarmed"),
            _ => Err("warden_unconfirmed"),
        }
    }
}

#[cfg(not(target_os = "macos"))]
impl Warden {
    /// Cannot be called: no warden exists here. Input: the wait, unused.
    pub fn fire(self, _wait: Duration) -> Result<(), &'static str> {
        match self {}
    }
}

impl kernel_processes::exec::Containment for Warden {
    fn end(self: Box<Self>) -> Result<(), &'static str> {
        (*self).fire(FIRE_TIME)
    }

    #[cfg(target_os = "macos")]
    fn told(&mut self) -> String {
        Warden::told(self)
    }
}

/// [`spawn`] as a process table's [`kernel_processes::exec::Spawn`]: ending the run then
/// fires its warden, or on Linux ends the control group of a run under the Landlock helper alone.
/// Input: the command. Output: the child and what ends its run, or none.
#[cfg(target_os = "linux")]
pub fn contained(
    command: &mut Command,
) -> io::Result<(Child, Option<Box<dyn kernel_processes::exec::Containment>>)> {
    crate::linux::cgroup::contained(command)
}

/// [`spawn`] as a process table's [`kernel_processes::exec::Spawn`]: ending the run then
/// fires its warden. Input: the command. Output: the child and its warden, or none.
#[cfg(not(target_os = "linux"))]
pub fn contained(
    command: &mut Command,
) -> io::Result<(Child, Option<Box<dyn kernel_processes::exec::Containment>>)> {
    let (child, warden) = spawn(command)?;
    let held =
        warden.map(|warden| Box::new(warden) as Box<dyn kernel_processes::exec::Containment>);
    Ok((child, held))
}

/// [`contained`] for a run nothing may outlive, as an agent and a project's editor: ending one that
/// has no warden ends what it started, also what left its group
/// ([`kernel_processes::exec::followed`]). Never for what the owner starts, which may outlive its
/// shell. Input: the command. Output: the child and what ends its run.
#[cfg(target_os = "macos")]
pub fn followed(
    command: &mut Command,
) -> io::Result<(Child, Option<Box<dyn kernel_processes::exec::Containment>>)> {
    if wardable(command)? {
        return contained(command);
    }
    kernel_processes::exec::followed(command)
}

/// [`contained`] for an agent, as nothing here follows what a run without a sandbox starts. Input:
/// the command. Output: the child and what ends its run, or none.
#[cfg(not(target_os = "macos"))]
pub fn followed(
    command: &mut Command,
) -> io::Result<(Child, Option<Box<dyn kernel_processes::exec::Containment>>)> {
    contained(command)
}

/// Fires a run's warden, when it has one, for up to [`FIRE_TIME`] and reports on stderr when
/// the warden does not confirm that it stopped the run's sandbox, as when a process of the
/// run killed it first. Inputs: the warden and the label of the run's owner, such as
/// `harness`. Output: Ok with no warden or a confirmed stop, otherwise the warden's code, for
/// the owner to keep what the run used as its cleanup is uncertain.
pub fn fire_reported(warden: Option<Warden>, owner: &str) -> Result<(), &'static str> {
    let Some(warden) = warden else {
        return Ok(());
    };
    let fired = warden.fire(FIRE_TIME);
    if let Err(code) = fired {
        eprintln!("{owner}_warden_unconfirmed cause={code}");
    }
    fired
}

#[cfg(all(target_os = "macos", any(test, feature = "test-support")))]
pub mod fixture;
#[cfg(all(test, target_os = "macos"))]
mod tests;
#[cfg(all(test, target_os = "macos"))]
mod unconfined_tests;
