use crate::linux::launch::HELPER_NAME;
use crate::linux::nest_life;
use crate::profile::warden::FIRE_TIME;
use crate::run_group::{
    MEMBERS, MOUNT, Start, is_run_group, name, own, populated, reopened, start_of,
};
use kernel_processes::exec::Containment;
use kernel_processes::{fd_wait, spawn_gate};
use rustix::event::{PollFd, PollFlags};
use rustix::fs::{AtFlags, Mode, OFlags};
use rustix::io::Errno;
use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// The variable that names to the helper the control group folder of the run it starts. A launch
/// sets it empty where it may start only with such a group, and the helper refuses it empty.
pub(crate) const RUN_GROUP: &str = "CRAZYAGENT_RUN_GROUP";

/// The word a watcher writes once it holds its run's group and has left the engine's session.
pub(crate) const WATCHING: &[u8] = b"W";

/// How long a start waits for its watcher's word.
const WATCH_TIME: Duration = Duration::from_secs(2);

/// How long one try of a watcher to empty its run's group takes after the engine is gone.
pub(crate) const LAST_TIME: Duration = Duration::from_secs(30);

/// How long a watcher waits after a try that did not end its run's group.
pub(crate) const AGAIN_TIME: Duration = Duration::from_millis(200);

/// The most times one end kills a group that a process joined while it was removed.
const ROUNDS_MAX: usize = 16;

/// Why an agent's launch does not start: no control group can be made for its run.
const ABSENT: &str = "run_group_absent";

/// Why a stop is not confirmed: the group still held a process when the time was over.
const NOT_EMPTY: &str = "run_group_not_empty";

/// Why a stop is not confirmed: the group could not be told to end or to say what it holds.
const UNREADABLE: &str = "run_group_unreadable";

static RUNS: AtomicU64 = AtomicU64::new(0);

/// The control group of one run, held open, so a later group of the same name is never taken for
/// it. The kernel ends every process in it and below it on one write, whatever session, parent or
/// name the process has, and none outside it. What ends it and what says it is empty are open from
/// the start, so a later change of a file's mode or owner takes neither away.
#[derive(Debug)]
pub(crate) struct Group {
    folder: OwnedFd,
    kill: File,
    events: File,
    path: PathBuf,
}

impl Group {
    /// Opens the group a run was given. Input: its folder, which must be one [`name`] gives in the
    /// unified tree. Output: the group, or why it is none.
    pub(crate) fn opened(path: &Path) -> io::Result<Self> {
        if !is_run_group(path) {
            return Err(io::Error::other("not the control group of a run"));
        }
        let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY;
        let folder = rustix::fs::open(path, flags, Mode::empty())?;
        if rustix::fs::fstatfs(&folder)?.f_type != libc::CGROUP2_SUPER_MAGIC {
            return Err(io::Error::other("no unified control group tree"));
        }
        Ok(Self {
            kill: file(&folder, "cgroup.kill", OFlags::WRONLY)?,
            events: file(&folder, "cgroup.events", OFlags::RDONLY)?,
            folder,
            path: path.to_path_buf(),
        })
    }

    /// Makes an empty group for one run below another group, once this user has its own rights on
    /// that one ([`reopened`]). Input: that group's folder. Output: the group, or why this process
    /// may not make, fill and end one there.
    fn made(within: &Path) -> io::Result<Self> {
        let run = RUNS.fetch_add(1, Ordering::Relaxed);
        let path = within.join(name(std::process::id(), run));
        assert!(path.starts_with(MOUNT) && is_run_group(&path));
        reopened(Path::new(MOUNT), within)?;
        rustix::fs::mkdir(&path, Mode::RWXU)?;
        let group = Self::opened(&path).and_then(|group| {
            let moves = File::options().write(true).open(within.join(MEMBERS))?;
            drop(moves);
            Ok(group)
        });
        if group.is_err() {
            let _ = rustix::fs::rmdir(&path);
        }
        group
    }

    /// Moves this process, and with it every process it starts from now on, into the group.
    /// Output: Ok, or why not, as for a group its run's stop has removed.
    pub(crate) fn join(&self) -> io::Result<()> {
        file(&self.folder, MEMBERS, OFlags::WRONLY)?.write_all(b"0")
    }

    /// Ends every process in the group and removes it, so no process can join it afterwards.
    /// Input: how long to try. Output: Ok once the kernel says none is left, otherwise the cause.
    pub(crate) fn end(&self, wait: Duration) -> Result<(), &'static str> {
        let until = Instant::now() + wait;
        for _ in 0..ROUNDS_MAX {
            match (&self.kill).write_all(b"1") {
                Ok(()) => {}
                Err(error) if removed(&error) => return Ok(()),
                Err(_) => return Err(UNREADABLE),
            }
            self.emptied(until)?;
            match rustix::fs::unlinkat(rustix::fs::CWD, &self.path, AtFlags::REMOVEDIR) {
                Ok(()) | Err(Errno::NOENT) => return Ok(()),
                Err(Errno::BUSY) => {}
                Err(Errno::ACCESS) => {
                    let within = self.path.parent().ok_or(UNREADABLE)?;
                    reopened(Path::new(MOUNT), within).map_err(|_| UNREADABLE)?;
                }
                Err(_) => return Err(UNREADABLE),
            }
        }
        Err(NOT_EMPTY)
    }

    /// Waits for the kernel's word that the group holds no process. Input: until when. Output: Ok,
    /// or the cause.
    fn emptied(&self, until: Instant) -> Result<(), &'static str> {
        let mut events = &self.events;
        loop {
            let mut text = String::new();
            events.rewind().map_err(|_| UNREADABLE)?;
            match events.read_to_string(&mut text) {
                Ok(_) => {}
                Err(error) if removed(&error) => return Ok(()),
                Err(_) => return Err(UNREADABLE),
            }
            if !populated(&text).ok_or(UNREADABLE)? {
                return Ok(());
            }
            let mut changed = [PollFd::new(events, PollFlags::PRI)];
            match fd_wait::ready(&mut changed, Some(until)) {
                Ok(0) => return Err(NOT_EMPTY),
                Ok(_) => {}
                Err(_) => return Err(UNREADABLE),
            }
        }
    }
}

fn file(folder: &OwnedFd, name: &str, access: OFlags) -> io::Result<File> {
    let flags = access | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    Ok(rustix::fs::openat(folder, name, flags, Mode::empty()).map(File::from)?)
}

/// Whether an error of an open control group file says that the group was removed.
fn removed(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(libc::ENODEV | libc::ENOENT))
}

/// What ends one run whole: its control group, and a watcher outside it that ends the group when
/// this process is gone, or gave up, without having done so.
struct RunGroup {
    group: Group,
    watcher: Child,
    alive: UnixStream,
}

impl RunGroup {
    /// Starts the watcher of a group and waits for its word. Inputs: the group and the helper.
    /// Output: the two together, or why no watcher holds the group, which is then removed.
    fn watched(group: Group, helper: &Path) -> io::Result<Self> {
        let started = || {
            let (alive, theirs) = spawn_gate::unix_pair_std()?;
            let mut command = Command::new(helper);
            command
                .arg(crate::linux::helper::WATCH_GROUP)
                .arg(&group.path)
                .env_clear()
                .current_dir("/")
                .stdin(OwnedFd::from(theirs))
                .stdout(Stdio::null());
            let watcher = spawn_gate::spawn(&mut command)?;
            io::Result::Ok((alive, watcher))
        };
        let (mut alive, watcher) = match started() {
            Ok(started) => started,
            Err(error) => {
                let _ = group.end(FIRE_TIME);
                return Err(error);
            }
        };
        let mut word = [0_u8; WATCHING.len()];
        let said = alive
            .set_read_timeout(Some(WATCH_TIME))
            .and_then(|()| alive.read_exact(&mut word));
        let held = Self {
            group,
            watcher,
            alive,
        };
        if said.is_ok() && word == *WATCHING {
            return Ok(held);
        }
        let _ = Box::new(held).end();
        Err(io::Error::other(
            "the watcher of a run's control group did not start",
        ))
    }
}

impl Containment for RunGroup {
    /// Ends the group and then its watcher. Where the group's end is not confirmed the watcher
    /// stays and goes on trying, and a thread waits for it. Output: Ok, or the cause.
    fn end(self: Box<Self>) -> Result<(), &'static str> {
        let Self {
            group,
            mut watcher,
            alive,
        } = *self;
        let ended = group.end(FIRE_TIME);
        if ended.is_ok() {
            let _ = watcher.kill();
            let _ = watcher.wait();
            return ended;
        }
        drop(alive);
        let _ = std::thread::Builder::new().spawn(move || watcher.wait());
        ended
    }
}

/// The control group this process runs in, below which it makes the groups of its runs. Output:
/// its folder, or none where the unified tree does not place this process.
pub(crate) fn here() -> Option<PathBuf> {
    own(&std::fs::read_to_string("/proc/self/cgroup").ok()?)
}

/// Whether this process may make, end and remove a control group for a run, found by doing so with
/// an empty one. Output: the answer.
pub(crate) fn makes_groups() -> bool {
    here()
        .is_some_and(|within| Group::made(&within).is_ok_and(|group| group.end(FIRE_TIME).is_ok()))
}

/// Starts a command, one through the helper alone in a control group of its own that ends with the
/// run, and with this process if it goes first. Where this process may make no group an agent's
/// launch ([`RUN_GROUP`]) does not start, and any other starts without one. One the helper nests in
/// a process namespace ends through that ([`nest_life::contained`]). Input: the command. Output: the child and what ends its run, or the error, on which nothing was started.
pub(crate) fn contained(
    command: &mut Command,
) -> io::Result<(Child, Option<Box<dyn Containment>>)> {
    contained_below(command, here().as_deref())
}

/// [`contained`] with the group to make the run's own below, or none to make none.
pub(super) fn contained_below(
    command: &mut Command,
    within: Option<&Path>,
) -> io::Result<(Child, Option<Box<dyn Containment>>)> {
    let helper = match start_of(command, HELPER_NAME) {
        Start::Alone(helper) => helper,
        Start::Nested => return nest_life::contained(command),
        Start::Bare => return spawn_gate::spawn(command).map(|child| (child, None)),
    };
    let Some(group) = within.and_then(|within| Group::made(within).ok()) else {
        if command.get_envs().any(|(name, _)| name == RUN_GROUP) {
            return Err(io::Error::other(ABSENT));
        }
        return spawn_gate::spawn(command).map(|child| (child, None));
    };
    command.env(RUN_GROUP, &group.path);
    let held = Box::new(RunGroup::watched(group, &helper)?);
    match spawn_gate::spawn(command) {
        Ok(child) => Ok((child, Some(held))),
        Err(error) => {
            let _ = held.end();
            Err(error)
        }
    }
}

#[cfg(test)]
pub(super) mod rows;
