#![forbid(unsafe_code)]

use crate::acts;
use crate::climb;
use crate::filter::{self, Call, Calls, Guards};
use crate::pins;
use crate::rules::{self, Dest, GitOwn, Held, HeldNodes, Node, Reach, Stamps, Target};
use crate::sys::{self, Notice};
use crate::writes::{self, Writes};
use rustix::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use rustix::fs::{
    AtFlags, CWD, FileType, Mode, OFlags, RenameFlags, Timespec, Timestamps, UTIME_NOW, UTIME_OMIT,
};
use rustix::io::Errno;
use rustix::process::{
    DumpableBehavior, Gid, Pid, PidfdFlags, PidfdGetfdFlags, Signal, Uid, WaitOptions,
};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixStream;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, PoisonError, RwLock};

pub const WORKERS: usize = 8;
pub const STOPPED_EXIT: i32 = 125;
/// The exit code when an entry read as `.git` or a held name could not be taken back, so
/// the engine can say why the run stopped. It is not [`STOPPED_EXIT`], which a failed
/// listener and a worker that ends also use; the engine keeps the same value as
/// `kernel_sandbox::lines::HELD_NOT_PUT_BACK_EXIT`.
pub const NOT_PUT_BACK_EXIT: i32 = 122;
const PATH_BYTES_MAX: usize = 4096;

/// The most folders one of a trapped call is judged by lies below the root, which bounds the time
/// and the memory one call takes of the supervisor. A path Linux takes names no more.
const FOLDER_DEPTH_MAX: usize = PATH_BYTES_MAX / 2;

/// How many folders up one path of [`seen_above`] leads, so it stays within [`PATH_BYTES_MAX`].
const STEPS_MAX: usize = 1024;
const LINK_HOPS_MAX: usize = 40;
const SPOT_TRIES_MAX: usize = 4;
const AT_FDCWD: i32 = -100;
const F_OWNER_PID: i32 = 1;
const F_OWNER_PGRP: i32 = 2;
const CREAT_FLAGS: u64 = 0o1101;
const CGROUP2_SUPER_MAGIC: rustix::fs::FsWord = 0x6367_7270;

/// What one agent's supervisor holds: the ports it may reach and where, when its connects
/// are guarded; its own git folders, when new entries are guarded; whether its signals
/// stay inside the programs it started; the entries it may not change (DEC-185 S2); and the
/// places it may write, outside which it changes no file's mode, owner or times.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Supervised {
    pub reach: Option<Reach>,
    pub git: Option<GitOwn>,
    pub signals: bool,
    pub held: Option<Held>,
    pub writes: Option<Writes>,
}

impl Supervised {
    /// The guards the harness's filter carries for this agent. Output: one per rule set, and
    /// always the one over the limits and priorities of other processes.
    pub fn guards(&self) -> Guards {
        Guards {
            connect: self.reach.is_some(),
            create: self.git.is_some(),
            signal: self.signals,
            held: self.held.is_some(),
            steer: true,
            change: self.writes.is_some(),
        }
    }
}

/// Refuses to supervise as root, where dumpability keeps no root agent from tracing the
/// supervisor or taking its listener (rv-sec3 linux-t4b N1, rv-code4 linux-t4c F1). Input:
/// the effective user. Output: Ok, or `PermissionDenied` for root.
fn may_serve(euid: Uid) -> io::Result<()> {
    if euid.is_root() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

/// Starts the harness with its guarded calls trapped and answers them until it ends. The
/// harness dies with the thread that started it, so that thread waits here. It refuses to
/// run as root and makes itself not dumpable, so no program of the agent can trace it or
/// take its listener; a worker that stops ends it with no call unanswered. Inputs: what to
/// hold and the harness command. Output: its exit code, 128 plus its signal, or why not.
pub fn run(config: Supervised, command: &mut Command) -> io::Result<i32> {
    let guards = config.guards();
    assert!(config != Supervised::default());
    may_serve(rustix::process::geteuid())?;
    let calls = Calls::host().ok_or(io::ErrorKind::Unsupported)?;
    sys::sizes_fit()?;
    let (limit, room) = pins::raised()?;
    let taken = config.held.as_ref().map(|held| pins::taken(held, room));
    let (nodes, pins) = taken.transpose()?.unzip();
    let program = sys::Program::new(&filter::program(&calls, guards));
    let own = rustix::process::getpid();
    rustix::process::set_child_subreaper(Some(own))?;
    rustix::process::set_dumpable_behavior(DumpableBehavior::NotDumpable)?;
    assert_eq!(
        rustix::process::dumpable_behavior(),
        Ok(DumpableBehavior::NotDumpable)
    );
    let (ours, theirs) = UnixStream::pair()?;
    let harness = sys::spawn_trapped(command, program, theirs.into(), limit)?.id();
    let listener = sys::take_listener(ours.as_fd())?;
    sys::wake_beside(listener.as_fd());
    rustix::process::umask(Mode::empty());
    let own = own.as_raw_nonzero().get();
    assert_eq!(nodes.is_some(), config.held.is_some());
    let server = Arc::new(Server {
        config,
        nodes,
        _pins: pins.unwrap_or_default(),
        calls,
        own,
        leads: place_of(own).is_some_and(|stat| stat.group == own),
        listener,
        names: RwLock::new(()),
    });
    for _ in 0..WORKERS {
        let server = Arc::clone(&server);
        let worker = move || {
            std::panic::catch_unwind(AssertUnwindSafe(|| server.serve())).ok();
            std::process::exit(STOPPED_EXIT)
        };
        std::thread::Builder::new().spawn(worker)?;
    }
    ended(harness)
}

/// Waits until the harness ends, reaping every orphan this process adopted meanwhile.
/// Input: the harness's process id. Output: its exit code, or 128 plus its last signal.
fn ended(harness: u32) -> io::Result<i32> {
    assert!(harness > 0);
    loop {
        match rustix::process::wait(WaitOptions::empty()) {
            Ok(Some((pid, status))) if pid.as_raw_nonzero().get().unsigned_abs() == harness => {
                let signalled = status.terminating_signal().map(|signal| 128 + signal);
                return Ok(status.exit_status().or(signalled).unwrap_or(1));
            }
            Ok(_) | Err(Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

/// Turns an I/O error into the error number a trapped call is answered with.
fn errno(error: io::Error) -> Errno {
    Errno::from_io_error(&error).unwrap_or(Errno::IO)
}

/// Tells whether a listener error only means the caller is gone or the wait was cut.
fn passing(error: &io::Error) -> bool {
    matches!(
        Errno::from_io_error(error),
        Some(Errno::INTR | Errno::NOENT)
    )
}

/// Reads a process's parent, group and session from `/proc`. Input: a process or thread
/// id. Output: the fields, or none when it is gone.
fn place_of(pid: i32) -> Option<rules::Stat> {
    let text = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    rules::stat(&String::from_utf8_lossy(&text))
}

/// Reads a process's parent from `/proc`, for [`rules::in_tree`].
fn parent_of(pid: i32) -> Option<i32> {
    place_of(pid).map(|stat| stat.parent)
}

/// The real path of a folder this process holds open. Input: the descriptor.
fn real_of(held: BorrowedFd<'_>) -> Result<PathBuf, Errno> {
    std::fs::read_link(format!("/proc/self/fd/{}", held.as_raw_fd())).map_err(errno)
}

/// What the kernel knows an entry as, whatever its name. Input: its stat. Output: its node.
fn node_of(stat: &rustix::fs::Stat) -> Node {
    (stat.st_dev, stat.st_ino)
}

/// Where a pinned file lies: its real path, its folder held open, and the nodes of that folder and
/// of each folder above it up to the root, nearest first.
struct Spot {
    real: PathBuf,
    folder: OwnedFd,
    chain: Vec<Node>,
}

/// Finds where a pinned file lies, from the folder its real path names once that folder is shown to
/// hold this very file; the path is read again a few times while something moves the file. Inputs:
/// the pin, its stat, its real path and whether a file with no name left is found by its folder
/// alone. Output: the spot, or `EACCES` where none is shown.
fn spot_of(
    pin: BorrowedFd<'_>,
    stat: &rustix::fs::Stat,
    mut real: PathBuf,
    nameless: bool,
) -> Result<Spot, Errno> {
    let up = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let nameless = nameless && stat.st_nlink == 0;
    for _ in 0..SPOT_TRIES_MAX {
        let (Some(folder), Some(name)) = (real.parent(), real.file_name()) else {
            return Err(Errno::ACCESS);
        };
        match rustix::fs::openat(CWD, folder, up, Mode::empty()) {
            Ok(folder) => {
                let named = rustix::fs::statat(&folder, name, AtFlags::SYMLINK_NOFOLLOW);
                if nameless || named.is_ok_and(|named| node_of(&named) == node_of(stat)) {
                    let chain = chain_of(folder.as_fd())?;
                    return Ok(Spot {
                        real,
                        folder,
                        chain,
                    });
                }
            }
            Err(Errno::NOENT | Errno::NOTDIR) => {}
            Err(errno) => return Err(errno),
        }
        real = real_of(pin)?;
    }
    Err(Errno::ACCESS)
}

/// Tells whether the held rules judge a pinned file: a regular file or a folder.
fn holdable(stat: &rustix::fs::Stat) -> bool {
    let kind = FileType::from_raw_mode(stat.st_mode);
    matches!(kind, FileType::RegularFile | FileType::Directory)
}

/// Refuses a pinned file that is held itself, by its real path, its node or another of its names
/// ([`linked`]). Inputs: the held places, their nodes, the file's stat and its real path. Output:
/// Ok, or `EACCES`.
fn free_itself(
    held: &Held,
    nodes: &HeldNodes,
    stat: &rustix::fs::Stat,
    real: &Path,
) -> Result<(), Errno> {
    let node = node_of(stat);
    let named = held.holds_as(real, &nodes.spelled);
    let kept = named || nodes.holds(Some(node), &[]) || linked(held, stat);
    (!kept).then_some(()).ok_or(Errno::ACCESS)
}

/// Refuses a pinned file that lies in a held tree, that a held name has come to be since the
/// nodes were taken, or that is held by the shape of its name. Inputs: the held places, their
/// nodes, the file's node and its spot. Output: Ok, or `EACCES`.
fn free_around(held: &Held, nodes: &HeldNodes, node: Node, spot: &Spot) -> Result<(), Errno> {
    let entered = nodes.entered(&spot.chain, &spot.real);
    let now = |up: usize, name: &OsStr| seen_above(spot.folder.as_fd(), up, name);
    let kept = nodes.holds(Some(node), &entered)
        || nodes.late(Some(node), &spot.chain, now)
        || nodes.shaped(held, &spot.chain, &spot.real, false);
    (!kept).then_some(()).ok_or(Errno::ACCESS)
}

/// Stats one held path without following a link, for [`Held::linked`]. Input: the
/// absolute path. Output: its node, none when it is not there, or the stat's error.
fn node_at_path(path: &Path) -> io::Result<Option<Node>> {
    match rustix::fs::statat(CWD, path, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => Ok(Some(node_of(&stat))),
        Err(Errno::NOENT) => Ok(None),
        Err(errno) => Err(errno.into()),
    }
}

/// The nodes of a folder and of each folder above it up to the root, nearest first, each
/// reached through `..` from a descriptor this process holds, so no name decides it.
/// Input: the folder. Output: the chain, or `ELOOP` past [`FOLDER_DEPTH_MAX`] folders.
fn chain_of(folder: BorrowedFd<'_>) -> Result<Vec<Node>, Errno> {
    let up = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let own = node_of(&rustix::fs::fstat(folder)?);
    let mut at: Option<OwnedFd> = None;
    let chain = climb::chain(own, FOLDER_DEPTH_MAX, || {
        let from = at.as_ref().map_or(folder, AsFd::as_fd);
        let next = rustix::fs::openat(from, "..", up, Mode::empty())?;
        let node = node_of(&rustix::fs::fstat(&next)?);
        at = Some(next);
        Ok(node)
    })?;
    chain.ok_or(Errno::LOOP)
}

/// The chain [`HeldNodes::holds`], [`HeldNodes::late`] and [`HeldNodes::stored`] need for a
/// folder: the whole walk when something held sits on the folder's device, else the folder alone,
/// since an agent under Landlock mounts nothing into any. Inputs: the nodes and the folder.
/// Output: the chain; `EACCES` for a folder on such a device that does not lead up to the root this
/// process sees ([`HeldNodes::leads_up`]), where nothing tells what lies above it.
fn chain_for(nodes: &HeldNodes, folder: BorrowedFd<'_>) -> Result<Vec<Node>, Errno> {
    let own = node_of(&rustix::fs::fstat(folder)?);
    if !reaches(nodes, own) {
        return Ok(vec![own]);
    }
    let chain = chain_of(folder)?;
    let up = nodes.leads_up(&chain);
    up.then_some(chain).ok_or(Errno::ACCESS)
}

/// Tells whether a held tree or store, or the folder of a held name or shape, sits on a node's device.
/// Inputs: the nodes and the node.
fn reaches(nodes: &HeldNodes, own: Node) -> bool {
    let folders = nodes.names.iter().map(|(folder, _)| folder);
    let shaped = nodes.shaped.iter().map(|(_, folder)| folder);
    let held = nodes.trees.iter().chain(&nodes.stores);
    let mut held = held.chain(folders).chain(shaped);
    held.any(|held| held.0 == own.0)
}

/// What a name in a folder above another is now, for [`HeldNodes::late`], reached through `..`
/// from a descriptor this process holds. Inputs: the folder, how many steps up the name lies and
/// the name. Output: its node, none when it is not there, or the stat's error.
fn seen_above(folder: BorrowedFd<'_>, up: usize, name: &OsStr) -> Result<Option<Node>, Errno> {
    assert!(up <= FOLDER_DEPTH_MAX);
    const { assert!(3 * STEPS_MAX + 256 < PATH_BYTES_MAX) };
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let mut near = None;
    for _ in 0..up / STEPS_MAX {
        let from = near.as_ref().map_or(folder, AsFd::as_fd);
        let steps = "../".repeat(STEPS_MAX);
        near = Some(rustix::fs::openat(from, steps, flags, Mode::empty())?);
    }
    let from = near.as_ref().map_or(folder, AsFd::as_fd);
    let path = [b"../".repeat(up % STEPS_MAX).as_slice(), name.as_bytes()].concat();
    let path = OsStr::from_bytes(&path);
    match rustix::fs::statat(from, path, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => Ok(Some(node_of(&stat))),
        Err(Errno::NOENT) => Ok(None),
        Err(errno) => Err(errno),
    }
}

/// Tells whether a file with more than one name is what a held path names now ([`Held::linked`]).
/// Inputs: the held places and the file's stat. Output: false for anything else than such a file.
fn linked(held: &Held, stat: &rustix::fs::Stat) -> bool {
    let file = FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile;
    file && stat.st_nlink > 1 && held.linked(node_of(stat), node_at_path)
}

/// Tells whether open flags may change a file: write, read and write, cut or create.
fn writes(asked: OFlags) -> bool {
    asked.bits() & filter::O_WRITES != 0
}

/// Tells whether a name is there, a link itself and not what it points at.
fn exists(place: &Place) -> bool {
    rustix::fs::statat(&place.folder, place.name(), AtFlags::SYMLINK_NOFOLLOW).is_ok()
}

/// Tells whether a held store refuses the entry at a place, read without following it:
/// a symlink or a folder ([`rules::store_takes`], DEC-185 S2b). Input: the entry's place.
/// Output: true for either kind, false for any other kind or no entry, or the read's error.
fn store_refuses(place: &Place) -> Result<bool, Errno> {
    match rustix::fs::statat(&place.folder, place.name(), AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => Ok(!rules::store_takes(stat.st_mode)),
        Err(Errno::NOENT) => Ok(false),
        Err(errno) => Err(errno),
    }
}

/// The kind of entry `mknod` makes for a mode: a regular file when the mode names none.
fn node_type(mode: u32) -> FileType {
    match FileType::from_raw_mode(mode) {
        FileType::Unknown => FileType::RegularFile,
        kind => kind,
    }
}

/// Checks that an entry the supervisor made was taken back after a filesystem read its name
/// as `.git` or as a held name. When it was not, the hold no longer holds, so the supervisor
/// stops with [`NOT_PUT_BACK_EXIT`] and the harness ends by its parent-death signal
/// (rv-sec3 F1). Input: the result of taking it back.
fn undone(taken_back: Result<(), Errno>) {
    if let Err(error) = taken_back {
        eprintln!(
            "crazyagent-landlock: an entry read as .git or a held name was not removed, so \
             the call supervisor stops: {error}"
        );
        std::process::exit(NOT_PUT_BACK_EXIT);
    }
}

/// What a trapped call is answered with: a return value, leave to run as the caller made
/// it, or nothing more because the answer went out with a descriptor.
enum Answer {
    Value(i64),
    Continue,
    Handed,
}

/// Where a relative path starts: the caller's working folder, one of its descriptors by
/// number, or a folder the supervisor already holds (a link's own folder).
enum Base {
    Here,
    Number(i32),
    Held(OwnedFd),
}

impl Base {
    /// Reads a folder-descriptor register as the kernel does, from its low 32 bits.
    fn of(register: u64) -> Self {
        match register as u32 as i32 {
            AT_FDCWD => Self::Here,
            number => Self::Number(number),
        }
    }
}

/// The folder a new entry goes into, held open, with the entry's name, the folder's real
/// path and whether the folder is on procfs, where nothing new can be made.
struct Place {
    folder: OwnedFd,
    name: OsString,
    real: PathBuf,
    proc: bool,
}

impl Place {
    /// The entry's name, one path component.
    fn name(&self) -> &OsStr {
        self.name.as_os_str()
    }

    /// The real path the entry has or would have.
    fn entry(&self) -> PathBuf {
        self.real.join(&self.name)
    }
}

/// What a single-path creating call makes: a folder with a mode, a node with a mode and
/// a device, or a link with its target text.
enum Make {
    Folder(u64),
    Node(u64, u64),
    Link(Vec<u8>),
}

/// What a mode, owner or time call changes: the mode register, the owner and group
/// registers, or the access and modification times as seconds and nanoseconds.
enum Change {
    Mode(u64),
    Owner(u64, u64),
    Times([(i64, i64); 2]),
}

/// What a two-path creating call does, with its flags register: a hard link or a rename.
enum Pair {
    Link(u64),
    Rename(u64),
}

/// The thread that made a trapped call: its ids, its file mode mask and its memory.
struct Caller {
    tid: i32,
    tgid: i32,
    umask: u32,
    memory: File,
}

impl Caller {
    /// Reads who made a call. Input: the thread id from the notification. Output: the
    /// caller, or none when it is gone or its memory may not be read.
    fn read(tid: i32) -> Option<Self> {
        let status = std::fs::read(format!("/proc/{tid}/status")).ok()?;
        let status = String::from_utf8_lossy(&status);
        let tgid: i32 = rules::field(&status, "Tgid")?.parse().ok()?;
        let umask = rules::umask(&status)?;
        let memory = File::open(format!("/proc/{tid}/mem")).ok()?;
        (tid > 0 && tgid > 0).then_some(Self {
            tid,
            tgid,
            umask,
            memory,
        })
    }

    /// The caller's own thread in procfs, whose `cwd`, `root` and `fd` are that thread's
    /// even when it unshared them or its first thread ended (rv-sec2 linux-t4b F1). Output:
    /// the folder path.
    fn task(&self) -> String {
        assert!(self.tid > 0);
        assert!(self.tgid > 0);
        format!("/proc/{}/task/{}", self.tgid, self.tid)
    }

    /// Copies bytes from the caller's memory. Inputs: the address and the count. Output:
    /// exactly that many bytes, or `EFAULT`.
    fn bytes(&self, at: u64, len: usize) -> Result<Vec<u8>, Errno> {
        assert!(len <= PATH_BYTES_MAX);
        let mut bytes = vec![0u8; len];
        let read = self.memory.read_exact_at(&mut bytes, at);
        read.map(|()| bytes).map_err(|_| Errno::FAULT)
    }

    /// Copies a zero-ended text from the caller's memory. Input: the address. Output: the
    /// bytes before the zero; `EFAULT` when it cannot be read, `ENAMETOOLONG` when no
    /// zero comes within a path's length.
    fn text(&self, at: u64) -> Result<Vec<u8>, Errno> {
        let mut text = vec![0u8; PATH_BYTES_MAX];
        let mut filled = 0;
        while filled < text.len() {
            let from = at.checked_add(filled as u64).ok_or(Errno::FAULT)?;
            let read = self.memory.read_at(&mut text[filled..], from);
            let read = read.ok().filter(|read| *read > 0).ok_or(Errno::FAULT)?;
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

/// One agent's supervisor: what it holds, the nodes of its held entries with the descriptors
/// that keep them theirs, the
/// architecture's call numbers, its own process id, whether it leads its process group,
/// the listener its workers share, and the names lock, which a move into a held store
/// takes alone and every other symlink, folder, node or link it makes shares; an open
/// makes only a plain file, which a store takes, so it never waits on it (DEC-185 S2b).
struct Server {
    config: Supervised,
    nodes: Option<HeldNodes>,
    _pins: Vec<OwnedFd>,
    calls: Calls,
    own: i32,
    leads: bool,
    listener: OwnedFd,
    names: RwLock<()>,
}

impl Server {
    /// Answers trapped calls one after another for as long as the process lives. A
    /// listener that fails ends the whole supervisor, and with it the harness.
    fn serve(&self) {
        let listener = self.listener.as_fd();
        loop {
            let notice = match sys::receive(listener) {
                Ok(notice) => notice,
                Err(error) if passing(&error) => continue,
                Err(error) => {
                    eprintln!("crazyagent-landlock: the call supervisor stopped: {error}");
                    std::process::exit(STOPPED_EXIT);
                }
            };
            let sent = match self.answer(&notice) {
                Ok(Answer::Value(value)) => sys::respond(listener, notice.id, Ok(value)),
                Ok(Answer::Continue) => sys::respond_continue(listener, notice.id),
                Ok(Answer::Handed) => Ok(()),
                Err(errno) => sys::respond(listener, notice.id, Err(errno.raw_os_error())),
            };
            if let Err(error) = sent
                && !passing(&error)
            {
                eprintln!("crazyagent-landlock: a trapped call got no answer: {error}");
            }
        }
    }

    /// Decides one trapped call. Input: the call. Output: the answer, or the error number
    /// the caller gets; a call the filter never traps is answered as missing.
    fn answer(&self, notice: &Notice) -> Result<Answer, Errno> {
        let number = u32::try_from(notice.nr).map_err(|_| Errno::NOSYS)?;
        let known = self.calls.call(number);
        let call = known.filter(|_| notice.arch == self.calls.arch);
        let call = call.ok_or(Errno::NOSYS)?;
        let caller = Caller::read(notice.tid).ok_or(Errno::SRCH)?;
        let job = Job {
            server: self,
            notice,
            caller: &caller,
        };
        match call {
            Call::Connect => job.connect(),
            Call::Fcntl | Call::Ioctl => job.owner(call == Call::Fcntl),
            call if filter::SIGNALLING.contains(&call) => job.signal(call),
            call if filter::STEERING.contains(&call) => job.steer(call),
            Call::Truncate => job.truncate(),
            call if filter::REMOVING.contains(&call) => job.remove(call),
            call if filter::CHANGING.contains(&call) => job.change(call),
            call => job.create(call),
        }
    }
}

/// One trapped call being answered: the supervisor, the call and who made it.
struct Job<'a> {
    server: &'a Server,
    notice: &'a Notice,
    caller: &'a Caller,
}

impl Job<'_> {
    /// Tells whether the call still waits. Asked after the caller's memory was read and
    /// after its process or folder is held here, so what was read and what is held are
    /// the caller's and not those of a process that took its id since.
    fn alive(&self) -> Result<(), Errno> {
        let listener = self.server.listener.as_fd();
        let waits = sys::still_valid(listener, self.notice.id);
        waits.then_some(()).ok_or(Errno::NOENT)
    }

    /// Takes a copy of one of the caller's descriptors, so what the supervisor acts on
    /// cannot be swapped under it. The call must still wait once the caller is held.
    /// Input: the descriptor register. Output: the copy.
    fn taken(&self, register: u64) -> Result<OwnedFd, Errno> {
        let number = i32::try_from(register as u32).map_err(|_| Errno::BADF)?;
        let held = self.held_thread()?;
        self.alive()?;
        rustix::process::pidfd_getfd(&held, number, PidfdGetfdFlags::empty())
    }

    /// Takes a copy of a caller's descriptor that a call acts on as an open file, refusing
    /// an `O_PATH` one with `EBADF` as the kernel's `fdget` does (LINUX-TEAM-TIME-CALLS,
    /// SUPERVISOR-OPATH-EBADF).
    /// Input: the descriptor register. Output: the copy, or the error.
    fn taken_open(&self, register: u64) -> Result<OwnedFd, Errno> {
        let file = self.taken(register)?;
        if rustix::fs::fcntl_getfl(&file)?.contains(OFlags::PATH) {
            return Err(Errno::BADF);
        }
        Ok(file)
    }

    /// A pidfd of the calling thread (`PIDFD_THREAD`, Linux 6.9), so `pidfd_getfd` reads
    /// that thread's descriptor table. An older kernel opens only a thread-group leader:
    /// there the leader's table is read, which every thread shares unless it unshared its
    /// own (DONE residual). Output: the pidfd.
    fn held_thread(&self) -> Result<OwnedFd, Errno> {
        let thread = Pid::from_raw(self.caller.tid).ok_or(Errno::SRCH)?;
        let per_thread = PidfdFlags::from_bits_retain(OFlags::EXCL.bits());
        match rustix::process::pidfd_open(thread, per_thread) {
            Err(Errno::INVAL) => {
                let leader = Pid::from_raw(self.caller.tgid).ok_or(Errno::SRCH)?;
                rustix::process::pidfd_open(leader, PidfdFlags::empty())
            }
            opened => opened,
        }
    }

    /// Connects for the caller: the address is copied, judged against the ports the agent
    /// may reach, and used on a copy of the caller's socket, so neither can change after
    /// the check. Output: zero, or the connect's own error; `EACCES` for a port the agent may not
    /// reach and for every Unix-domain address, as the agent's own `socket` call gives for one.
    fn connect(&self) -> Result<Answer, Errno> {
        let reach = self.server.config.reach.as_ref().ok_or(Errno::NOSYS)?;
        let [socket, at, len, ..] = self.notice.args;
        let len = len as u32 as usize;
        if len > rules::ADDRESS_BYTES_MAX {
            return Err(Errno::INVAL);
        }
        let bytes = self.caller.bytes(at, len)?;
        let socket = self.taken(socket)?;
        let connected = match rules::dest(&bytes) {
            Dest::Ip(_) if !reach.allows(&rules::address(&bytes)) => Err(Errno::ACCESS),
            Dest::Ip(to) => rustix::net::connect(&socket, &to),
            Dest::Unspec => rustix::net::connect_unspec(&socket),
            Dest::Unix => Err(Errno::ACCESS),
            Dest::Other => Err(Errno::AFNOSUPPORT),
        };
        connected.map(|()| Answer::Value(0))
    }

    /// Tells whether a signal's target is inside the agent: a program it started, the
    /// caller itself, or a process group led by one of them or by the supervisor when it
    /// leads the agent's own group. Input: the target. Output: true to let it through.
    fn inside(&self, target: Target) -> bool {
        let (own, caller) = (self.server.own, self.caller);
        let tree = |pid: i32| {
            pid == caller.tgid || pid == caller.tid || rules::in_tree(pid, own, parent_of)
        };
        let group = |group: i32| (self.server.leads && group == own) || tree(group);
        match target {
            Target::One(pid) => tree(pid),
            Target::Group(id) => group(id),
            Target::OwnGroup => place_of(caller.tid).is_some_and(|stat| group(stat.group)),
            Target::Everyone => false,
        }
    }

    /// Judges a signal call by its register arguments and lets the kernel run it when its
    /// target is inside the agent. Input: which call. Output: continue, or `EPERM`.
    fn signal(&self, call: Call) -> Result<Answer, Errno> {
        let first = self.notice.args[0] as i64;
        let target = match call {
            Call::PidfdSendSignal => return self.signal_held(),
            Call::Kill => rules::signal_target(first),
            _ if first as i32 > 0 => Target::One(first as i32),
            _ => Target::Everyone,
        };
        let inside = self.inside(target);
        inside.then_some(Answer::Continue).ok_or(Errno::PERM)
    }

    /// Judges a call that changes how a process runs by its registers and lets the kernel run it
    /// when it names the caller, a program the agent started or a process group one of them leads,
    /// never the group this process is in. Input: which call. Output: continue, or `EPERM`.
    fn steer(&self, call: Call) -> Result<Answer, Errno> {
        let group = |pid: i32| place_of(pid).map(|stat| stat.group);
        let target = match acts::steered(call, self.notice.args) {
            None => return Ok(Answer::Continue),
            Some(Target::OwnGroup) => Target::Group(group(self.caller.tid).ok_or(Errno::SRCH)?),
            Some(target) => target,
        };
        let shared = |id: i32| group(self.server.own).is_none_or(|own| own == id);
        let refused = matches!(target, Target::Group(id) if shared(id)) || !self.inside(target);
        (!refused).then_some(Answer::Continue).ok_or(Errno::PERM)
    }

    /// Sends a signal through a process descriptor for the caller: the descriptor is
    /// copied, the process it names is judged, and the signal goes out from here. A
    /// signal with made-up details or flags is refused. Output: zero, or the error.
    fn signal_held(&self) -> Result<Answer, Errno> {
        let [held, signal, details, flags, ..] = self.notice.args;
        if details != 0 {
            return Err(Errno::PERM);
        }
        if flags as u32 != 0 {
            return Err(Errno::INVAL);
        }
        let held = self.taken(held)?;
        let about = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", held.as_raw_fd()));
        let about = about.map_err(|_| Errno::BADF)?;
        let pid = rules::field(&about, "Pid").and_then(|pid| pid.parse::<i32>().ok());
        let pid = pid.ok_or(Errno::BADF)?;
        if pid <= 0 {
            return Err(Errno::SRCH);
        }
        if !self.inside(Target::One(pid)) {
            return Err(Errno::PERM);
        }
        if signal as i32 != 0 {
            let signal = Signal::from_named_raw(signal as i32).ok_or(Errno::INVAL)?;
            rustix::process::pidfd_send_signal(&held, signal)?;
        }
        Ok(Answer::Value(0))
    }

    /// Judges who a descriptor's signals are sent to. `F_SETOWN` names the owner in a
    /// register and runs as made; the forms that name it in memory are copied, judged and
    /// set from here on a copy of the descriptor. Input: whether the call is `fcntl`.
    fn owner(&self, fcntl: bool) -> Result<Answer, Errno> {
        let [file, command, value, ..] = self.notice.args;
        if fcntl && command as u32 == filter::F_SETOWN {
            let target = rules::owner_target(value as i64);
            let inside = target.is_none_or(|target| self.inside(target));
            return inside.then_some(Answer::Continue).ok_or(Errno::PERM);
        }
        let bytes = self.caller.bytes(value, if fcntl { 8 } else { 4 })?;
        let word = |at: usize| {
            let word = bytes.get(at..)?.first_chunk::<4>()?;
            Some(i32::from_ne_bytes(*word)).filter(|id| !fcntl || *id >= 0)
        };
        let owner = match (fcntl, word(0)) {
            (false, Some(owner)) => owner,
            (true, Some(F_OWNER_PID)) => word(4).ok_or(Errno::INVAL)?,
            (true, Some(F_OWNER_PGRP)) => -word(4).ok_or(Errno::INVAL)?,
            _ => return Err(Errno::INVAL),
        };
        let target = rules::owner_target(i64::from(owner));
        if target.is_some_and(|target| !self.inside(target)) {
            return Err(Errno::PERM);
        }
        let held = self.taken(file)?;
        sys::set_owner(held.as_fd(), owner).map_err(errno)?;
        Ok(Answer::Value(0))
    }

    /// Reads a creating call's paths from the caller's memory and makes the entry for it.
    /// Input: which call. Output: the call's own result, or `EACCES` for a refused entry.
    fn create(&self, call: Call) -> Result<Answer, Errno> {
        let a = self.notice.args;
        let here = AT_FDCWD as u32 as u64;
        let text = |at: u64| self.caller.text(at);
        match call {
            Call::Open => self.open(here, text(a[0])?, a[1], a[2]),
            Call::Creat => self.open(here, text(a[0])?, CREAT_FLAGS, a[1]),
            Call::Openat => self.open(a[0], text(a[1])?, a[2], a[3]),
            Call::Mkdir => self.make(here, text(a[0])?, Make::Folder(a[1])),
            Call::Mkdirat => self.make(a[0], text(a[1])?, Make::Folder(a[2])),
            Call::Mknod => self.make(here, text(a[0])?, Make::Node(a[1], a[2])),
            Call::Mknodat => self.make(a[0], text(a[1])?, Make::Node(a[2], a[3])),
            Call::Symlink => self.make(here, text(a[1])?, Make::Link(text(a[0])?)),
            Call::Symlinkat => self.make(a[1], text(a[2])?, Make::Link(text(a[0])?)),
            Call::Link => self.pair((here, text(a[0])?), (here, text(a[1])?), Pair::Link(0)),
            Call::Linkat => self.pair((a[0], text(a[1])?), (a[2], text(a[3])?), Pair::Link(a[4])),
            Call::Rename => self.pair((here, text(a[0])?), (here, text(a[1])?), Pair::Rename(0)),
            Call::Renameat => self.pair((a[0], text(a[1])?), (a[2], text(a[3])?), Pair::Rename(0)),
            Call::Renameat2 => {
                self.pair((a[0], text(a[1])?), (a[2], text(a[3])?), Pair::Rename(a[4]))
            }
            _ => Err(Errno::NOSYS),
        }
    }

    /// Resolves the folder a path's last name lies in, as the caller would: from its root,
    /// its working folder or its descriptor, with `/proc/self` read as the caller. The
    /// call must still wait once the folder is held. Inputs: where a relative path starts
    /// and the path. Output: the place; `EEXIST` when the path names no entry of its own
    /// (the root, `.` or `..`).
    fn place(&self, base: &Base, path: &[u8]) -> Result<Place, Errno> {
        if path.is_empty() {
            return Err(Errno::NOENT);
        }
        let (tgid, tid) = (self.caller.tgid, self.caller.tid);
        let path = rules::as_agent(path, tgid, tid);
        let (folder, name) = rules::split_last(&path).ok_or(Errno::EXIST)?;
        if name == b"." || name == b".." {
            return Err(Errno::EXIST);
        }
        let open = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
        let from =
            |start: String| OsString::from_vec([start.as_bytes(), &b"/"[..], folder].concat());
        let task = self.caller.task();
        let start = match base {
            _ if folder.first() == Some(&b'/') => Ok(from(format!("{task}/root"))),
            Base::Here => Ok(from(format!("{task}/cwd"))),
            Base::Number(number) if *number >= 0 => Ok(from(format!("{task}/fd/{number}"))),
            Base::Number(_) => return Err(Errno::BADF),
            Base::Held(held) if folder.is_empty() => Err((held, OsStr::new("."))),
            Base::Held(held) => Err((held, OsStr::from_bytes(folder))),
        };
        let mut held = match start {
            Ok(path) => rustix::fs::openat(CWD, path, open, Mode::empty())?,
            Err((held, path)) => rustix::fs::openat(held, path, open, Mode::empty())?,
        };
        let mut real = real_of(held.as_fd())?;
        let own = (
            self.server.own,
            rustix::thread::gettid().as_raw_nonzero().get(),
        );
        if let Some(agent) = rules::from_own(&real, own, (tgid, tid)) {
            held = rustix::fs::openat(CWD, agent.as_path(), open, Mode::empty())?;
            real = agent;
        }
        assert!(!name.is_empty() && !name.contains(&b'/'));
        self.alive()?;
        Ok(Place {
            proc: rustix::fs::fstatfs(&held)?.f_type == rustix::fs::PROC_SUPER_MAGIC,
            folder: held,
            name: OsString::from_vec(name.to_vec()),
            real,
        })
    }

    /// Refuses a new entry whose path holds a `.git` that is not one of the agent's own, with
    /// no git guard none, or whose name a case-folding folder could read as a held name not
    /// made yet ([`Job::named`]). Input: the place. Output: Ok, or `EACCES`.
    fn judged(&self, place: &Place) -> Result<(), Errno> {
        let git = self.server.config.git.as_ref();
        let allowed = place.proc || git.is_none_or(|git| git.allows(&place.entry()));
        allowed.then_some(()).ok_or(Errno::ACCESS)?;
        self.named(place)
    }

    /// Refuses, before anything is made, a name with a byte outside ASCII in a folder where
    /// one of its held names is not there ([`rules::plainly_named`], rv-sec3 F1); a read
    /// that fails counts as not there. Input: the place. Output: Ok, or `EACCES`; with no
    /// held guard, on procfs and for an ASCII name, Ok without a read.
    fn named(&self, place: &Place) -> Result<(), Errno> {
        let Some(nodes) = &self.server.nodes else {
            return Ok(());
        };
        if place.proc || place.name().is_ascii() {
            return Ok(());
        }
        let folder = node_of(&rustix::fs::fstat(&place.folder)?);
        let there = |name: &OsStr| {
            rustix::fs::statat(&place.folder, name, AtFlags::SYMLINK_NOFOLLOW).is_ok()
        };
        rules::plainly_named(place.name(), &nodes.names_in(folder), there)
            .then_some(())
            .ok_or(Errno::ACCESS)
    }

    /// Refuses what a whole git guard keeps where it is ([`GitOwn::leaves`]). Input: the real path.
    /// Output: Ok, or `EACCES`.
    fn left(&self, real: &Path) -> Result<(), Errno> {
        let git = self.server.config.git.as_ref();
        let allowed = git.is_none_or(|git| git.leaves(real));
        allowed.then_some(()).ok_or(Errno::ACCESS)
    }

    /// Tells whether a file reached through a link the kernel follows is pinned and judged first.
    fn pins(&self) -> bool {
        let whole = self.server.config.git.as_ref().is_some_and(|git| git.whole);
        whole || self.server.nodes.is_some()
    }

    /// Refuses to move away a folder that holds one of the agent's own git folders; with
    /// no git guard every move passes here.
    fn moved(&self, place: &Place) -> Result<(), Errno> {
        let git = self.server.config.git.as_ref();
        let allowed = place.proc || git.is_none_or(|git| git.moves(&place.entry()));
        allowed.then_some(()).ok_or(Errno::ACCESS)
    }

    /// Tells whether an entry lands in a held store (DEC-185 S2b): by its name, then by the
    /// nodes of its folder and of each folder above it. Input: the place. Output: true in a
    /// store, false with no held guard, or the error of the walk.
    fn stored(&self, place: &Place) -> Result<bool, Errno> {
        let (Some(held), Some(nodes)) = (&self.server.config.held, &self.server.nodes) else {
            return Ok(false);
        };
        if held.stored_as(&place.entry(), &nodes.spelled) {
            return Ok(true);
        }
        if nodes.stores.is_empty() {
            return Ok(false);
        }
        let chain = chain_for(nodes, place.folder.as_fd())?;
        Ok(nodes.stored(&chain))
    }

    /// Refuses a target the held guard keeps (DEC-185 S2a): by its path, by its folder and its
    /// name there, whether or not anything has the name yet ([`HeldNodes::named`],
    /// [`HeldNodes::shaped`]), then by what
    /// the kernel knows of it and of its folders, those a held name has come to be since the start
    /// included, so no spelling and no other view of a folder reaches a held entry. A file with
    /// another name that a held one is now ([`linked`]) is not written either, but that name may
    /// go. A held entry never gains or changes a name, so the target judged is the one acted on.
    /// Inputs: the place and whether the target is moved away or removed. Output: Ok, or `EACCES`.
    fn kept(&self, place: &Place, moves: bool) -> Result<(), Errno> {
        let (Some(held), Some(nodes)) = (&self.server.config.held, &self.server.nodes) else {
            return Ok(());
        };
        let entry = place.entry();
        let named = if moves {
            held.pins_as(&entry, &nodes.spelled)
        } else {
            held.holds_as(&entry, &nodes.spelled)
        };
        let found = match rustix::fs::statat(&place.folder, place.name(), AtFlags::SYMLINK_NOFOLLOW)
        {
            Ok(stat) => Some(stat),
            Err(Errno::NOENT) => None,
            Err(errno) => return Err(errno),
        };
        let target = found.as_ref().map(node_of);
        let chain = chain_for(nodes, place.folder.as_fd())?;
        let named = named
            || nodes.named(chain[0], place.name())
            || (!moves && found.is_some_and(|stat| linked(held, &stat)));
        let entered = nodes.entered(&chain, &entry);
        let known = if moves {
            nodes.pins(target, &entered)
        } else {
            nodes.holds(target, &entered)
        };
        let now = |up: usize, name: &OsStr| seen_above(place.folder.as_fd(), up, name);
        let shaped = nodes.shaped(held, &chain, &entry, moves && target.is_some());
        (!named && !known && !shaped && !nodes.late(target, &chain, now))
            .then_some(())
            .ok_or(Errno::ACCESS)
    }

    /// Refuses a file reached through a link the kernel follows itself, a procfs magic
    /// link or a followed link source, once pinned: a held node, a held name, or a file in
    /// a held tree, found from the folder its real path names once that folder is shown to
    /// hold this very node, or one a whole git guard keeps. Pipes, sockets and devices pass.
    /// Input: the pinned descriptor. Output: Ok, or `EACCES`.
    fn kept_pin(&self, pin: BorrowedFd<'_>) -> Result<(), Errno> {
        if !self.pins() {
            return Ok(());
        }
        let stat = rustix::fs::fstat(pin)?;
        if !holdable(&stat) {
            return Ok(());
        }
        let real = real_of(pin)?;
        self.left(&real)?;
        let (Some(held), Some(nodes)) = (&self.server.config.held, &self.server.nodes) else {
            return Ok(());
        };
        free_itself(held, nodes, &stat, &real)?;
        if !reaches(nodes, node_of(&stat)) {
            return Ok(());
        }
        let spot = spot_of(pin, &stat, real.clone(), false)?;
        if spot.real != real {
            self.left(&spot.real)?;
            free_itself(held, nodes, &stat, &spot.real)?;
        }
        free_around(held, nodes, node_of(&stat), &spot)
    }

    /// Refuses a change of a pinned file the agent may not write: one that neither is a writable
    /// place nor lies in one, or that the held guard keeps. Nothing of the path the call named
    /// decides it, only where the pinned file lies now. What lies in no folder passes
    /// ([`writes::lies_nowhere`]); a file with no name left is judged by the folder it was in.
    /// Input: the pinned descriptor. Output: Ok, or `EACCES`, as a refused write gives.
    fn changeable(&self, pin: BorrowedFd<'_>) -> Result<(), Errno> {
        let Some(places) = &self.server.config.writes else {
            return self.kept_pin(pin);
        };
        let stat = rustix::fs::fstat(pin)?;
        let real = real_of(pin)?;
        if writes::lies_nowhere(&real, stat.st_nlink == 0) {
            return Ok(());
        }
        let spot = spot_of(pin, &stat, real, true)?;
        if !places.covers(node_of(&stat), &spot.chain) {
            return Err(Errno::ACCESS);
        }
        self.left(&spot.real)?;
        match (&self.server.config.held, &self.server.nodes) {
            (Some(held), Some(nodes)) if holdable(&stat) => {
                free_itself(held, nodes, &stat, &spot.real)?;
                free_around(held, nodes, node_of(&stat), &spot)
            }
            _ => Ok(()),
        }
    }

    /// Tells whether the filesystem reads an entry just made as `.git` although its name
    /// is spelled otherwise, or as a held name that lives in the same folder: that name
    /// then is the same entry. A folder that cannot be stated counts as such a read.
    fn aliases(&self, place: &Place) -> bool {
        if place.proc {
            return false;
        }
        let seen = |name: &OsStr| {
            let stat = rustix::fs::statat(&place.folder, name, AtFlags::SYMLINK_NOFOLLOW);
            stat.ok().map(|stat| node_of(&stat))
        };
        let made = seen(place.name());
        if made.is_none() {
            return false;
        }
        let git = self.server.config.git.is_some()
            && place.name() != ".git"
            && made == seen(OsStr::new(".git"));
        let held = self.server.nodes.as_ref().is_some_and(|nodes| {
            match rustix::fs::fstat(&place.folder) {
                Ok(folder) => nodes
                    .names_in(node_of(&folder))
                    .into_iter()
                    .any(|name| name != place.name() && made == seen(name)),
                Err(_) => true,
            }
        });
        git || held
    }

    /// Answers an open with the file opened here, as a descriptor of the caller's own.
    fn hand(&self, file: OwnedFd, asked: OFlags) -> Result<Answer, Errno> {
        let listener = self.server.listener.as_fd();
        let cloexec = asked.contains(OFlags::CLOEXEC);
        let handed = sys::hand_descriptor(listener, self.notice.id, file.as_fd(), cloexec);
        handed.map(|()| Answer::Handed).map_err(errno)
    }

    /// Opens a file for the caller and answers with it as a descriptor of its own. Inputs:
    /// the folder register, the path, flags and mode.
    fn open(&self, base: u64, path: Vec<u8>, flags: u64, mode: u64) -> Result<Answer, Errno> {
        let asked = OFlags::from_bits_retain(flags as u32);
        let file = self.opened(base, path, asked, mode)?;
        self.hand(file, asked)
    }

    /// Cuts a file to a length for the caller: the file is opened for writing as an open
    /// would open it, every link hop judged, and cut through that descriptor. Output: zero,
    /// or the error.
    fn truncate(&self) -> Result<Answer, Errno> {
        let [path, length, ..] = self.notice.args;
        if (length as i64) < 0 {
            return Err(Errno::INVAL);
        }
        let path = self.caller.text(path)?;
        let here = AT_FDCWD as u32 as u64;
        let file = self.opened(here, path, OFlags::WRONLY | OFlags::NONBLOCK, 0)?;
        rustix::fs::ftruncate(&file, length)?;
        Ok(Answer::Value(0))
    }

    /// Removes an entry for the caller, as `unlink`, `rmdir` or `unlinkat`, once the held
    /// guard lets it go. `unlinkat` takes `AT_REMOVEDIR` and no other flag. Input: which
    /// call. Output: zero, or the error.
    fn remove(&self, call: Call) -> Result<Answer, Errno> {
        let a = self.notice.args;
        let here = AT_FDCWD as u32 as u64;
        let (base, path, how) = match call {
            Call::Unlink => (here, a[0], AtFlags::empty()),
            Call::Rmdir => (here, a[0], AtFlags::REMOVEDIR),
            Call::Unlinkat => {
                let how = AtFlags::from_bits_retain(a[2] as u32);
                if !(how - AtFlags::REMOVEDIR).is_empty() {
                    return Err(Errno::INVAL);
                }
                (a[0], a[1], how)
            }
            _ => return Err(Errno::NOSYS),
        };
        let folder = how.contains(AtFlags::REMOVEDIR);
        let path = self.caller.text(path)?;
        let place = self
            .place(&Base::of(base), &path)
            .map_err(|errno| match errno {
                Errno::EXIST if folder => Errno::INVAL,
                Errno::EXIST => Errno::ISDIR,
                errno => errno,
            })?;
        if path.ends_with(b"/") && !folder {
            let stat = rustix::fs::statat(&place.folder, place.name(), AtFlags::SYMLINK_NOFOLLOW)?;
            let kind = FileType::from_raw_mode(stat.st_mode);
            return Err(if kind == FileType::Directory {
                Errno::ISDIR
            } else {
                Errno::NOTDIR
            });
        }
        self.left(&place.entry())?;
        self.kept(&place, true)?;
        rustix::fs::unlinkat(&place.folder, place.name(), how)?;
        Ok(Answer::Value(0))
    }

    /// Changes a file's mode, owner or times for the caller where the caller may also write: a
    /// path form pins the file its call names ([`Job::pinned`]), a descriptor form (`fchmod`,
    /// `fchown`, a null path on a time call) takes a copy of the caller's descriptor, refused
    /// for an `O_PATH` one, the pin is judged ([`Job::changeable`]) and the change is made on it.
    /// Nothing of a control group is changed, which the engine ends the agent's run through.
    /// An owner or group of -1 stays as it is. Input: which call. Output: zero, or the error.
    fn change(&self, call: Call) -> Result<Answer, Errno> {
        let a = self.notice.args;
        let here = AT_FDCWD as u32 as u64;
        let text = |at: u64| self.caller.text(at);
        let (pin, change) = match call {
            Call::Fchmod => (self.taken_open(a[0])?, Change::Mode(a[1])),
            Call::Fchown => (self.taken_open(a[0])?, Change::Owner(a[1], a[2])),
            Call::Chmod => (self.pinned(here, text(a[0])?, true)?, Change::Mode(a[1])),
            Call::Fchmodat => (self.pinned(a[0], text(a[1])?, true)?, Change::Mode(a[2])),
            Call::Chown => (
                self.pinned(here, text(a[0])?, true)?,
                Change::Owner(a[1], a[2]),
            ),
            Call::Lchown => (
                self.pinned(here, text(a[0])?, false)?,
                Change::Owner(a[1], a[2]),
            ),
            Call::Fchownat => (self.owner_pin(a[0], a[1], a[4])?, Change::Owner(a[2], a[3])),
            Call::Utime => {
                let times = self.stamps(a[1], Stamps::Seconds)?;
                (self.pinned(here, text(a[0])?, true)?, Change::Times(times))
            }
            Call::Utimes => {
                let times = self.stamps(a[1], Stamps::Micros)?;
                (self.pinned(here, text(a[0])?, true)?, Change::Times(times))
            }
            Call::Futimesat => {
                let times = self.stamps(a[2], Stamps::Micros)?;
                let pin = match a[1] {
                    0 if !matches!(Base::of(a[0]), Base::Here) => self.taken_open(a[0])?,
                    _ => self.pinned(a[0], text(a[1])?, true)?,
                };
                (pin, Change::Times(times))
            }
            Call::Utimensat => {
                let times = self.stamps(a[2], Stamps::Nanos)?;
                if times.iter().all(|(_, nsec)| *nsec == UTIME_OMIT) {
                    return Ok(Answer::Value(0));
                }
                let pin = match a[1] {
                    0 if !matches!(Base::of(a[0]), Base::Here) => {
                        if a[3] as u32 != 0 {
                            return Err(Errno::INVAL);
                        }
                        self.taken_open(a[0])?
                    }
                    _ => self.owner_pin(a[0], a[1], a[3])?,
                };
                (pin, Change::Times(times))
            }
            _ => return Err(Errno::NOSYS),
        };
        self.changeable(pin.as_fd())?;
        if rustix::fs::fstatfs(&pin)?.f_type == CGROUP2_SUPER_MAGIC {
            return Err(Errno::ACCESS);
        }
        let id = |raw: u64| Some(raw as u32).filter(|raw| *raw != u32::MAX);
        match change {
            Change::Mode(mode) => {
                let mode = Mode::from_bits_truncate(mode as u32);
                let own = format!("/proc/self/fd/{}", pin.as_raw_fd());
                rustix::fs::chmodat(CWD, own.as_str(), mode, AtFlags::empty())?;
            }
            Change::Owner(owner, group) => {
                let owner = id(owner).map(Uid::from_raw);
                let group = id(group).map(Gid::from_raw);
                rustix::fs::chownat(&pin, "", owner, group, AtFlags::EMPTY_PATH)?;
            }
            Change::Times([access, modified]) => {
                let at = |(tv_sec, tv_nsec): (i64, i64)| Timespec { tv_sec, tv_nsec };
                let times = Timestamps {
                    last_access: at(access),
                    last_modification: at(modified),
                };
                rustix::fs::utimensat(&pin, "", &times, AtFlags::EMPTY_PATH)?;
            }
        }
        Ok(Answer::Value(0))
    }

    /// Reads the times a time-setting call names, before its path, as the kernel does.
    /// Inputs: the times register and their layout. Output: the access and modification
    /// times, now twice for a null register; `EFAULT` when they cannot be read, `EINVAL`
    /// for a microsecond count out of range.
    fn stamps(&self, at: u64, kind: Stamps) -> Result<[(i64, i64); 2], Errno> {
        if at == 0 {
            return Ok([(0, UTIME_NOW); 2]);
        }
        let bytes = self.caller.bytes(at, kind.size())?;
        kind.read(&bytes).ok_or(Errno::INVAL)
    }

    /// Pins the file `fchownat` or `utimensat` names: its flags take `AT_SYMLINK_NOFOLLOW`
    /// and `AT_EMPTY_PATH` and no other, and an empty path with `AT_EMPTY_PATH` names the
    /// folder descriptor itself, or the working folder. Inputs: the folder, path and flags
    /// registers. Output: the pin.
    fn owner_pin(&self, base: u64, at: u64, flags: u64) -> Result<OwnedFd, Errno> {
        let flags = AtFlags::from_bits_retain(flags as u32);
        if !(flags - (AtFlags::SYMLINK_NOFOLLOW | AtFlags::EMPTY_PATH)).is_empty() {
            return Err(Errno::INVAL);
        }
        let path = self.caller.text(at)?;
        if flags.contains(AtFlags::EMPTY_PATH) && path.is_empty() {
            return match Base::of(base) {
                Base::Here => self.pinned(base, b".".to_vec(), true),
                _ => self.taken(base),
            };
        }
        self.pinned(base, path, !flags.contains(AtFlags::SYMLINK_NOFOLLOW))
    }

    /// Pins the file a path names for a change, as the caller's call would name it: each
    /// link hop is judged by hand from the folder it lies in, the last link is followed
    /// only when asked, a procfs link is followed by the kernel, which reads it as the
    /// caller's, and a path that names no entry of its own (`.`, `..`, the root) is pinned
    /// as the folder it names. Inputs: the folder register, the path and whether to follow
    /// a last link. Output: an `O_PATH` descriptor of the file.
    fn pinned(&self, base: u64, path: Vec<u8>, follow: bool) -> Result<OwnedFd, Errno> {
        let up = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let (mut base, mut path) = (Base::of(base), path);
        for _ in 0..=LINK_HOPS_MAX {
            let place = match self.place(&base, &path) {
                Err(Errno::EXIST) => {
                    let named = [path.as_slice(), b"/x"].concat();
                    return Ok(self.place(&base, &named)?.folder);
                }
                found => found?,
            };
            if place.proc && follow {
                let magic = OFlags::PATH | OFlags::CLOEXEC;
                return rustix::fs::openat(&place.folder, place.name(), magic, Mode::empty());
            }
            let pin = rustix::fs::openat(&place.folder, place.name(), up, Mode::empty())?;
            let kind = FileType::from_raw_mode(rustix::fs::fstat(&pin)?.st_mode);
            if !follow || kind != FileType::Symlink {
                return Ok(pin);
            }
            path = rustix::fs::readlinkat(&place.folder, place.name(), Vec::new())?.into_bytes();
            base = Base::Held(place.folder);
        }
        Err(Errno::LOOP)
    }

    /// Reopens a file this process pinned with `O_PATH`, through its own procfs entry, so
    /// the file opened is the pinned one. Inputs: the pin and the asked flags, without
    /// create. Output: the file.
    fn reopened(pin: &OwnedFd, asked: OFlags) -> Result<OwnedFd, Errno> {
        let plain = (asked - OFlags::CREATE - OFlags::EXCL) | OFlags::CLOEXEC;
        let own = format!("/proc/self/fd/{}", pin.as_raw_fd());
        rustix::fs::openat(CWD, own.as_str(), plain, Mode::empty())
    }

    /// Opens a file that may be new for the caller: the last name is opened in its
    /// resolved folder without following a link, and a link there is followed by hand so
    /// every hop is judged. Under the held guard an open that may write is judged first
    /// ([`Job::kept`]). On procfs, and for a path-only open, nothing new can be made, so
    /// the open runs as asked, but a procfs open that may write under the held guard pins
    /// the file the kernel's link names and judges it first ([`Job::kept_pin`]). Inputs:
    /// the folder register, the path, flags and mode. Output: the file.
    fn opened(&self, base: u64, path: Vec<u8>, asked: OFlags, mode: u64) -> Result<OwnedFd, Errno> {
        if path.ends_with(b"/") && !asked.contains(OFlags::PATH) {
            return Err(Errno::ISDIR);
        }
        let mode = Mode::from_bits_truncate(rules::mode_under(mode as u32, self.caller.umask));
        let follows = !asked.intersects(OFlags::NOFOLLOW | OFlags::EXCL);
        let (mut base, mut path) = (Base::of(base), path);
        for _ in 0..=LINK_HOPS_MAX {
            let found = self.place(&base, &path);
            let place = found.map_err(|errno| match errno {
                Errno::EXIST => Errno::ISDIR,
                errno => errno,
            })?;
            let (folder, name) = (&place.folder, place.name());
            let held = self.pins() && writes(asked);
            if place.proc && held && !asked.contains(OFlags::PATH) {
                if asked.contains(OFlags::CREATE | OFlags::EXCL) {
                    return Err(Errno::EXIST);
                }
                let pin = OFlags::PATH | OFlags::CLOEXEC;
                let pin = rustix::fs::openat(folder, name, pin, Mode::empty())?;
                self.kept_pin(pin.as_fd())?;
                return Self::reopened(&pin, asked);
            }
            if place.proc || asked.contains(OFlags::PATH) {
                let plain = asked | OFlags::CLOEXEC;
                return rustix::fs::openat(folder, name, plain, mode);
            }
            self.judged(&place)?;
            if held {
                self.kept(&place, false)?;
            }
            let fresh = !exists(&place);
            let kept = asked | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            match rustix::fs::openat(folder, name, kept, mode) {
                Ok(_) if fresh && self.aliases(&place) => {
                    undone(rustix::fs::unlinkat(folder, name, AtFlags::empty()));
                    return Err(Errno::ACCESS);
                }
                Ok(file) => return Ok(file),
                Err(Errno::LOOP) if follows => {
                    path = rustix::fs::readlinkat(folder, name, Vec::new())?.into_bytes();
                    base = Base::Held(place.folder);
                }
                Err(errno) => return Err(errno),
            }
        }
        Err(Errno::LOOP)
    }

    /// Makes a folder, a node or a link for the caller in the resolved folder, with the
    /// caller's file mode mask, sharing the names lock; a symlink in a held store is
    /// refused (DEC-185 S2b), and a held name that is there already answers `EEXIST`, as
    /// every name that is there does. Inputs: the folder register, the path and what to make.
    fn make(&self, base: u64, path: Vec<u8>, make: Make) -> Result<Answer, Errno> {
        let place = self.place(&Base::of(base), &path)?;
        self.judged(&place)?;
        if let Err(refused) = self.kept(&place, false) {
            return Err(if exists(&place) {
                Errno::EXIST
            } else {
                refused
            });
        }
        let _names = self
            .server
            .names
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        if matches!(make, Make::Link(_)) && self.stored(&place)? {
            return Err(Errno::ACCESS);
        }
        let umask = self.caller.umask;
        let mode = |raw: u64| Mode::from_bits_truncate(rules::mode_under(raw as u32, umask));
        let (folder, name) = (&place.folder, place.name());
        let made = match &make {
            Make::Folder(raw) => rustix::fs::mkdirat(folder, name, mode(*raw)),
            Make::Node(raw, device) => {
                rustix::fs::mknodat(folder, name, node_type(*raw as u32), mode(*raw), *device)
            }
            Make::Link(target) => rustix::fs::symlinkat(OsStr::from_bytes(target), folder, name),
        };
        made?;
        if self.aliases(&place) {
            let how = match make {
                Make::Folder(_) => AtFlags::REMOVEDIR,
                _ => AtFlags::empty(),
            };
            undone(rustix::fs::unlinkat(folder, name, how));
            return Err(Errno::ACCESS);
        }
        Ok(Answer::Value(0))
    }

    /// Links or renames between two resolved folders, the new name judged as a new entry;
    /// under the held guard both sides of a rename as moved, a link's source as kept (by a
    /// pin when followed), and no symlink or folder put in a held store, read by name under
    /// the names lock alone or from the pin, which a symlink's descriptor can land on.
    /// Inputs: each path with its folder register, and which call with its flags.
    fn pair(&self, old: (u64, Vec<u8>), new: (u64, Vec<u8>), pair: Pair) -> Result<Answer, Errno> {
        let from = self.place(&Base::of(old.0), &old.1)?;
        let to = self.place(&Base::of(new.0), &new.1)?;
        self.judged(&to)?;
        self.left(&from.entry())?;
        let (follows, exchange) = match &pair {
            Pair::Link(flags) => {
                let flags = AtFlags::from_bits_retain(*flags as u32);
                (flags.contains(AtFlags::SYMLINK_FOLLOW), false)
            }
            Pair::Rename(flags) => {
                let flags = RenameFlags::from_bits_retain(*flags as u32);
                (false, flags.contains(RenameFlags::EXCHANGE))
            }
        };
        let (into, back) = (self.stored(&to)?, exchange && self.stored(&from)?);
        let names = &self.server.names;
        let alone = (into || back).then(|| names.write().unwrap_or_else(PoisonError::into_inner));
        let _shared = alone
            .is_none()
            .then(|| names.read().unwrap_or_else(PoisonError::into_inner));
        if (into && !follows && store_refuses(&from)?) || (back && store_refuses(&to)?) {
            return Err(Errno::ACCESS);
        }
        let fresh = !exists(&to);
        let (a, b) = ((&from.folder, from.name()), (&to.folder, to.name()));
        match pair {
            Pair::Link(flags) => {
                let follow = AtFlags::from_bits_retain(flags as u32) & AtFlags::SYMLINK_FOLLOW;
                self.kept(&to, false)?;
                if self.pins() && !follow.is_empty() {
                    let pin = OFlags::PATH | OFlags::CLOEXEC;
                    let pin = rustix::fs::openat(a.0, a.1, pin, Mode::empty())?;
                    self.kept_pin(pin.as_fd())?;
                    if into && !rules::store_takes(rustix::fs::fstat(&pin)?.st_mode) {
                        return Err(Errno::ACCESS);
                    }
                    let own = format!("/proc/self/fd/{}", pin.as_raw_fd());
                    rustix::fs::linkat(CWD, own.as_str(), b.0, b.1, AtFlags::SYMLINK_FOLLOW)?;
                } else {
                    self.kept(&from, false)?;
                    rustix::fs::linkat(a.0, a.1, b.0, b.1, follow)?;
                }
                if fresh && self.aliases(&to) {
                    undone(rustix::fs::unlinkat(b.0, b.1, AtFlags::empty()));
                    return Err(Errno::ACCESS);
                }
            }
            Pair::Rename(flags) => {
                let flags = RenameFlags::from_bits_retain(flags as u32);
                self.moved(&from)?;
                self.kept(&from, true)?;
                self.kept(&to, true)?;
                if flags.contains(RenameFlags::EXCHANGE) {
                    self.judged(&from)?;
                    self.moved(&to)?;
                }
                rustix::fs::renameat_with(a.0, a.1, b.0, b.1, flags)?;
                if fresh && self.aliases(&to) {
                    let back = RenameFlags::NOREPLACE;
                    undone(rustix::fs::renameat_with(b.0, b.1, a.0, a.1, back));
                    return Err(Errno::ACCESS);
                }
            }
        }
        Ok(Answer::Value(0))
    }
}

#[cfg(test)]
mod deep_rows;
#[cfg(test)]
mod tests {
    use super::*;

    /// The supervisor never serves as root, where dumpability keeps no root agent from
    /// tracing it, and serves the user these rows run as when that is not root (rv-code4
    /// linux-t4c F1).
    #[test]
    fn the_supervisor_refuses_to_serve_as_root_and_serves_another_user() {
        let refused = may_serve(Uid::ROOT).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        let own = rustix::process::geteuid();
        if !own.is_root() {
            assert!(may_serve(own).is_ok());
        }
    }
}
