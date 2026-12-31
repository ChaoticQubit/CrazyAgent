use crate::policy::{AgentAccess, ToolCacheScope};
use rustix::fs::{AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const FOLDER: &str = "tool-cache";
pub const UV: &str = "uv";
pub const PNPM: &str = "pnpm-store";
/// Where pnpm keeps the locks of the store beside it.
pub const LOCKS: &str = "locks";
pub const MARKER: &str = ".git";
pub const MARKER_TARGET: &str = "/dev/null";
const BUCKETS_MAX: usize = 16;
const NAME_BYTES_MAX: usize = 64;
const RECORD_BYTES_MAX: u64 = 4096;
const PRIMING_TIME: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(20);
/// The priming record of the host's uv, in the tool cache folder.
const RECORD: &str = "uv.primed";
/// What a cache set aside for removal is named with, in the tool cache folder.
const REMOVED: &str = ".removed-";
/// The most caches one key may have: its own and the fresh ones beside it.
const CACHES_PER_KEY_MAX: usize = 4;

/// Held while uv is primed, so launches starting at once prime it once.
static PRIMING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A count of this process's own, which names each staging file and each cache set aside.
static STAGING: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub(crate) const OPEN_FOLDER: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// The names the priming process's environment holds, and no other: its own home and cache in the
/// priming folder, no uv config file, no network, the system PATH and the C locale.
pub const PRIMING_ENV: [&str; 6] = [
    "HOME",
    "UV_CACHE_DIR",
    "UV_NO_CONFIG",
    "UV_OFFLINE",
    "PATH",
    "LC_ALL",
];

/// Where a confined agent writes, which decides who may share its tool cache: the project folder,
/// which is the owner's checkout, a linked worktree, an own clone or a clone teammate. A tool can
/// link a cache file into the tree it installs into, so no cache is shared between a profile that
/// can write the owner's checkout and one that cannot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheShape {
    ProjectRoot,
    Worktree,
    Clone,
    Teammate,
}

impl CacheShape {
    /// Every shape.
    pub const ALL: [Self; 4] = [
        Self::ProjectRoot,
        Self::Worktree,
        Self::Clone,
        Self::Teammate,
    ];

    /// The shape's stable id, part of a shared cache's folder name.
    pub fn id(self) -> &'static str {
        match self {
            Self::ProjectRoot => "root",
            Self::Worktree => "worktree",
            Self::Clone => "clone",
            Self::Teammate => "teammate",
        }
    }
}

/// A tool cache ready for one launch: its folder, and whether uv's markers are in place
/// there, so the launch sets `UV_CACHE_DIR`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub root: PathBuf,
    pub uv: bool,
}

/// The folder name of one launch's tool cache inside its project's folder: none at Full
/// access, which gets no cache; under Shared the level and the shape; under One per agent
/// the level and the agent, so an agent's cache does not follow it to a wider level. Each also
/// holds a digest of what the run is given, so runs given different things have different names.
/// Inputs: the setting, the level, the shape, the agent's id and all that decides what the run
/// can reach, as text. Output: a plain name, or None.
pub fn key(
    scope: ToolCacheScope,
    access: AgentAccess,
    shape: CacheShape,
    agent: &str,
    given: &str,
) -> Option<String> {
    let start = match (access, scope) {
        (AgentAccess::Full, _) => return None,
        (_, ToolCacheScope::Shared) => format!("{}-{}", level(access), shape.id()),
        (_, ToolCacheScope::PerAgent) => own_name(access, agent),
    };
    let key = format!("{start}-{}", digest(given, 16));
    assert!(plain_name(&key) && key.len() + "-0".len() <= NAME_BYTES_MAX);
    Some(key)
}

/// A level as a part of a folder name.
fn level(access: AgentAccess) -> String {
    access.id().replace('_', "-")
}

/// What the name of every cache One per agent gives an agent at one level starts with.
fn own_name(access: AgentAccess, agent: &str) -> String {
    format!("{}-agent-{}", level(access), digest(agent, 16))
}

/// The folder holding one project's tool caches and their priming records,
/// `<runtime>/tool-cache/<digest of the project>`, the project named by its canonical folder
/// path, which the master and the team name alike. Inputs: the engine runtime folder and
/// the project. Output: the path.
pub fn project_folder(runtime: &Path, project: &str) -> PathBuf {
    runtime.join(FOLDER).join(digest(project, 32))
}

/// The first `length` hex digits of the SHA-256 of `text`, a plain folder name for an id of
/// any form. Inputs: the text and the length. Output: the digits.
pub(crate) fn digest(text: &str, length: usize) -> String {
    let hex: String = Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert!(length <= hex.len());
    hex[..length].to_owned()
}

/// Tells whether a name is one the engine makes, or takes from uv, as a folder name: only
/// `a` to `z`, `0` to `9` and `-`, 1 to 64 bytes, so never `.`, `..` or `.git` in any case.
/// Input: the name. Output: the answer.
fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= NAME_BYTES_MAX
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// Sets aside the caches One per agent gave some agents of one project, at every level and
/// whatever their runs were given, and the shelves of their home caches, each in
/// one rename into the tool cache folder, so it returns at once; [`sweep_removed`] deletes them.
/// A shared cache stays, since other agents of its level use it. No link is followed: a link in a
/// cache's place is moved as it is, and a link or another user's folder above the caches fails
/// with nothing moved. Inputs: the engine runtime folder, the project as [`project_folder`]
/// names it and the agents' ids, none of which may be running. Output: Ok, also when there was
/// nothing to move, else the plain code.
pub fn set_aside_agents(
    runtime: &Path,
    project: &str,
    agents: &[&str],
) -> Result<(), &'static str> {
    let Some(tools) = existing_tools(runtime)? else {
        return Ok(());
    };
    let Some(owned) = existing_engine_folder(&tools, &digest(project, 32))? else {
        return Ok(());
    };
    let held = names(&owned)?;
    for agent in agents {
        crate::home_cache::set_aside_shelves(&tools, &owned, agent)?;
        let own = AgentAccess::ALL.map(|access| own_name(access, agent));
        let theirs = |name: &str| {
            own.iter()
                .filter_map(|own| name.strip_prefix(own.as_str()))
                .any(|rest| rest.is_empty() || rest.starts_with('-'))
        };
        for name in held.iter().filter(|name| theirs(name)) {
            set_aside(&tools, &owned, name)?;
        }
    }
    Ok(())
}

/// Sets aside the caches of every project that is not one of those kept, so a removed project's
/// caches go, and a moved one's at its old path. Inputs: the engine runtime folder and every
/// project to keep, as [`project_folder`] names it. Output: Ok, or the plain code.
pub fn set_aside_projects(runtime: &Path, kept: &[String]) -> Result<(), &'static str> {
    let Some(tools) = existing_tools(runtime)? else {
        return Ok(());
    };
    let kept: Vec<String> = kept.iter().map(|project| digest(project, 32)).collect();
    let project =
        |name: &str| name.len() == 32 && name.bytes().all(|byte| byte.is_ascii_hexdigit());
    for name in names(&tools)? {
        if project(&name) && !kept.contains(&name) {
            set_aside(&tools, &tools, &name)?;
        }
    }
    Ok(())
}

/// Whether a name is one [`set_aside`] gives: its mark, a process, a time and a count.
fn is_set_aside(name: &str) -> bool {
    let number = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    name.strip_prefix(REMOVED)
        .is_some_and(|rest| rest.split('-').count() == 3 && rest.split('-').all(number))
}

/// Deletes everything set aside, through the hooks' removal, which opens what an agent shut and
/// follows no link. What an earlier run did not finish goes too. One sweep runs at a time. What
/// is refused once is left alone until the host starts again. Inputs: the hooks and the engine
/// runtime folder. Output: Ok once nothing is left but what an earlier sweep reported, else the
/// last refusal's code, the other folders still deleted.
pub fn sweep_removed(hooks: &ToolCacheHooks, runtime: &Path) -> Result<(), &'static str> {
    static REFUSED: std::sync::Mutex<BTreeSet<PathBuf>> = std::sync::Mutex::new(BTreeSet::new());
    let mut refused = REFUSED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(tools) = existing_tools(runtime)? else {
        return Ok(());
    };
    let mut ended = Ok(());
    for name in names(&tools)? {
        let place = runtime.join(FOLDER).join(&name);
        if !is_set_aside(&name) || refused.contains(&place) {
            continue;
        }
        let gone = match rustix::fs::statat(&tools, name.as_str(), AtFlags::SYMLINK_NOFOLLOW) {
            Ok(found) if FileType::from_raw_mode(found.st_mode) == FileType::Directory => {
                (hooks.remove_agent_entry)(tools.as_fd(), &name, "tool_cache_removal_failed")
            }
            _ => rustix::fs::unlinkat(&tools, name.as_str(), AtFlags::empty())
                .map_err(|_| "tool_cache_removal_failed"),
        };
        if gone.is_err() {
            refused.insert(place);
        }
        ended = gone.and(ended);
    }
    ended
}

/// The engine's open tool cache folder, or none when nothing was ever cached.
pub(crate) fn existing_tools(runtime: &Path) -> Result<Option<OwnedFd>, &'static str> {
    match rustix::fs::open(runtime, OPEN_FOLDER, Mode::empty()) {
        Ok(base) => existing_engine_folder(&base, FOLDER),
        Err(Errno::NOENT) => Ok(None),
        Err(_) => Err("tool_cache_link"),
    }
}

/// The names in an open folder, refused when one cannot be read or is not text, so a caller
/// never acts on a part of them.
pub(crate) fn names(folder: &OwnedFd) -> Result<Vec<String>, &'static str> {
    let listed = rustix::fs::Dir::read_from(folder).map_err(|_| "tool_cache_removal_failed")?;
    listed
        .map(|entry| {
            let entry = entry.map_err(|_| "tool_cache_removal_failed")?;
            let name = entry.file_name().to_str();
            name.map(str::to_owned)
                .map_err(|_| "tool_cache_removal_failed")
        })
        .collect()
}

/// Renames one entry of `parent` to a name of its own in the tool cache folder. A folder shut
/// against its owner is opened first, since macOS refuses to move it shut.
pub(crate) fn set_aside(tools: &OwnedFd, parent: &OwnedFd, name: &str) -> Result<(), &'static str> {
    let found = match rustix::fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(found) => found,
        Err(Errno::NOENT) => return Ok(()),
        Err(_) => return Err("tool_cache_removal_failed"),
    };
    if FileType::from_raw_mode(found.st_mode) == FileType::Directory {
        let _ = rustix::fs::chmodat(parent, name, Mode::RWXU, AtFlags::SYMLINK_NOFOLLOW);
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let count = STAGING.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let aside = format!("{REMOVED}{}-{nanos}-{count}", std::process::id());
    rustix::fs::renameat(parent, name, tools, aside.as_str())
        .map_err(|_| "tool_cache_removal_failed")
}

/// Finds the cache buckets of this uv before any launch asks for them, running it once
/// ([`prime`]) when no record matches it, and keeps them in the tool cache folder for
/// [`prepare`]. It takes up to 30 s the first time and after uv changed, so a caller holds no
/// lock of its own across it. Calls at once prime once. Inputs: the hooks, the canonical
/// engine runtime folder, the canonical uv binary and whether the caller gave up, which also
/// ends a running priming. Output: Ok once the record matches uv, else the plain code.
pub fn warm(
    hooks: &ToolCacheHooks,
    runtime: &Path,
    uv: &Path,
    stopped: &dyn Fn() -> bool,
) -> Result<(), &'static str> {
    let base =
        rustix::fs::open(runtime, OPEN_FOLDER, Mode::empty()).map_err(|_| "tool_cache_unmade")?;
    let tools = engine_folder(&base, FOLDER)?;
    let _one = loop {
        if stopped() {
            return Err("tool_cache_priming_stopped");
        }
        match PRIMING.try_lock() {
            Ok(held) => break held,
            Err(std::sync::TryLockError::Poisoned(held)) => break held.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(POLL),
        }
    };
    let identity = identity(uv)?;
    if read_record(&tools, RECORD).is_some_and(|(known, _)| known == identity) {
        return Ok(());
    }
    let buckets = prime(hooks, &tools, &runtime.join(FOLDER), uv, stopped)?;
    write_record(&tools, RECORD, &identity, &buckets)
}

/// Makes, or finds, the tool cache `<project folder>/<key>` for one launch, with `uv`,
/// `pnpm-store` and `locks` folders inside, and, when [`warm`] has recorded the given uv binary, a `.git`
/// link to exactly `/dev/null` in each cache bucket uv makes a `.git` file in, so uv runs under
/// the deny of `.git` in every writable root that is not a working tree, with no exemption. It
/// starts no program. Every folder is made and opened one part at a time with no link followed,
/// the engine's own as plain 0700 folders of this user; a link or someone else's folder
/// anywhere fails closed. A cache with a link or a file it cannot clear in a folder's place,
/// as a file flagged immutable is, is left as it is and the next of a fixed few names beside
/// it is used, so the root returned may not be `<project folder>/<key>`. A later launch checks each marker and makes one an agent's move of
/// its bucket took away. Inputs: the hooks, the engine runtime folder, the project as
/// [`project_folder`] names it, the key and the canonical uv binary, if any. Output: the
/// prepared cache, without uv when none is recorded, or the plain code that refused it.
pub fn prepare(
    hooks: &ToolCacheHooks,
    runtime: &Path,
    project: &str,
    key: &str,
    uv: Option<&Path>,
) -> Result<Prepared, &'static str> {
    assert!(plain_name(key));
    let base =
        rustix::fs::open(runtime, OPEN_FOLDER, Mode::empty()).map_err(|_| "tool_cache_unmade")?;
    let tools = engine_folder(&base, FOLDER)?;
    let owned = engine_folder(&tools, &digest(project, 32))?;
    let recorded = match uv {
        Some(uv) => {
            let identity = identity(uv)?;
            read_record(&tools, RECORD).filter(|(known, _)| *known == identity)
        }
        None => None,
    };
    let buckets = recorded.as_ref().map_or(&[][..], |(_, buckets)| buckets);
    assert!(buckets.len() <= BUCKETS_MAX);
    let mut refused = Err("tool_cache_link");
    for name in cache_names(key) {
        refused = filled(hooks, &owned, &name, buckets).map(|()| Prepared {
            root: project_folder(runtime, project).join(&name),
            uv: recorded.is_some(),
        });
        if refused != Err("tool_cache_link") {
            break;
        }
    }
    refused
}

/// The names a key's cache may have, in the order every launch tries them.
fn cache_names(key: &str) -> impl Iterator<Item = String> {
    let fresh = (2..=CACHES_PER_KEY_MAX).map(move |count| format!("{key}-{count}"));
    std::iter::once(key.to_owned()).chain(fresh)
}

/// Makes or checks what one cache holds. Inputs: the hooks, the open project folder, the
/// cache's name and the buckets to mark. Output: Ok, or the plain code that refused it.
fn filled(
    hooks: &ToolCacheHooks,
    owned: &OwnedFd,
    name: &str,
    buckets: &[String],
) -> Result<(), &'static str> {
    let cache = reopened(hooks, engine_folder(owned, name)?)?;
    agent_folder(hooks, &cache, PNPM)?;
    agent_folder(hooks, &cache, LOCKS)?;
    let store = agent_folder(hooks, &cache, UV)?;
    for bucket in buckets {
        marker(&agent_folder(hooks, &store, bucket)?)?;
    }
    Ok(())
}

/// Makes or opens one of the engine's own folders below `parent` with no link followed, and
/// accepts it only as a folder of this user that nobody else may enter. Inputs: the open
/// parent and the name. Output: the open folder, or the plain code that refused it.
pub(crate) fn engine_folder(parent: &OwnedFd, name: &str) -> Result<OwnedFd, &'static str> {
    engine_owned(open_folder(parent, name)?)
}

/// Opens one of the engine's own folders below `parent` that is already there, with no link
/// followed, by the rule [`engine_folder`] applies, and makes none. Inputs: the open parent
/// and a plain name. Output: the open folder, None when nothing has the name, else
/// `tool_cache_link`, `tool_cache_unmade` or `tool_cache_folder_refused`.
pub(crate) fn existing_engine_folder(
    parent: &OwnedFd,
    name: &str,
) -> Result<Option<OwnedFd>, &'static str> {
    assert!(plain_name(name), "{name}");
    match rustix::fs::openat(parent, name, OPEN_FOLDER, Mode::empty()) {
        Ok(folder) => engine_owned(folder).map(Some),
        Err(Errno::NOENT) => Ok(None),
        Err(_) => Err("tool_cache_link"),
    }
}

/// Accepts an open folder only as one of this user's that nobody else may enter. Input: the
/// open folder. Output: the folder, else `tool_cache_unmade` or `tool_cache_folder_refused`.
fn engine_owned(folder: OwnedFd) -> Result<OwnedFd, &'static str> {
    let stat = rustix::fs::fstat(&folder).map_err(|_| "tool_cache_unmade")?;
    if stat.st_uid != rustix::process::geteuid().as_raw() || u32::from(stat.st_mode) & 0o077 != 0 {
        return Err("tool_cache_folder_refused");
    }
    Ok(folder)
}

/// Makes or opens a folder below `parent` with no link followed, mode 0700 when made.
/// Inputs: the open parent and a plain name. Output: the open folder, else
/// `tool_cache_unmade` or `tool_cache_link`.
fn open_folder(parent: &OwnedFd, name: &str) -> Result<OwnedFd, &'static str> {
    assert!(plain_name(name), "{name}");
    match rustix::fs::mkdirat(parent, name, Mode::from_raw_mode(0o700)) {
        Ok(()) | Err(Errno::EXIST) => {}
        Err(_) => return Err("tool_cache_unmade"),
    }
    rustix::fs::openat(parent, name, OPEN_FOLDER, Mode::empty()).map_err(|_| "tool_cache_link")
}

/// Makes or opens a folder in the agent's cache, which the agent may have moved, emptied or remade.
/// A link or a file an agent left under the folder's name is unlinked, never followed, and a folder
/// of this user it closed gets owner rwx again, once, so no agent at a Shared key keeps every later
/// launch there from a cache. A file it pinned there is unpinned before the unlink, and the open
/// folder goes through [`reopened`]. Inputs: the open parent and the name. Output: the open folder,
/// or the plain code that refused it.
fn agent_folder(
    hooks: &ToolCacheHooks,
    parent: &OwnedFd,
    name: &str,
) -> Result<OwnedFd, &'static str> {
    match open_folder(parent, name) {
        Err("tool_cache_link") => {}
        opened => return reopened(hooks, opened?),
    }
    let found = rustix::fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
        .map_err(|_| "tool_cache_link")?;
    let repaired = match FileType::from_raw_mode(found.st_mode) {
        FileType::Directory if found.st_uid == rustix::process::geteuid().as_raw() => {
            rustix::fs::chmodat(parent, name, Mode::RWXU, AtFlags::SYMLINK_NOFOLLOW)
        }
        FileType::Directory => return Err("tool_cache_link"),
        _ => {
            (hooks.unpin)(parent.as_fd(), name);
            rustix::fs::unlinkat(parent, name, AtFlags::empty())
        }
    };
    repaired.map_err(|_| "tool_cache_link")?;
    reopened(hooks, open_folder(parent, name)?)
}

/// Gives an open folder of the cache agents write back to its owner: clears the immutable and
/// append-only flags an agent may set on it, owner rwx it took away and writing it gave to others,
/// so no agent at a Shared key keeps every later launch there from making what it needs inside, or
/// pnpm from locking in a folder it takes only while no one else can write it. A folder of another user keeps
/// its mode. A link pinned in a folder's place, or an entry pinned at mode 000, cannot be unpinned
/// safely and still refuses the cache. Input: the open folder. Output: the folder, or
/// `tool_cache_unmade`.
fn reopened(hooks: &ToolCacheHooks, folder: OwnedFd) -> Result<OwnedFd, &'static str> {
    (hooks.unpin)(folder.as_fd(), ".");
    let stat = rustix::fs::fstat(&folder).map_err(|_| "tool_cache_unmade")?;
    if stat.st_uid == rustix::process::geteuid().as_raw()
        && u32::from(stat.st_mode) & 0o722 != 0o700
    {
        rustix::fs::fchmod(&folder, Mode::RWXU).map_err(|_| "tool_cache_unmade")?;
    }
    Ok(folder)
}

/// Puts the uv marker in one cache bucket: makes `.git` as a link to exactly `/dev/null`, or finds
/// one an earlier or a parallel launch made, and then accepts what is there only as that link, so
/// launches racing on one Shared key all get the marker. A file, a folder or a link to anything
/// else there fails closed. Input: the open bucket. Output: Ok, else `tool_cache_marker_unexpected`
/// or `tool_cache_marker_unmade`.
fn marker(bucket: &OwnedFd) -> Result<(), &'static str> {
    match rustix::fs::symlinkat(MARKER_TARGET, bucket, MARKER) {
        Ok(()) | Err(Errno::EXIST) => {}
        Err(_) => return Err("tool_cache_marker_unmade"),
    }
    let target = rustix::fs::readlinkat(bucket, MARKER, Vec::new())
        .map_err(|_| "tool_cache_marker_unexpected")?;
    if target.as_bytes() == MARKER_TARGET.as_bytes() {
        Ok(())
    } else {
        Err("tool_cache_marker_unexpected")
    }
}

/// The identity of a uv binary a priming record holds: its device, inode, size, modification time
/// and change time, so a replaced or upgraded uv primes again, even one rewritten in place or given
/// a freed inode with its old size and modification time. Input: the canonical binary. Output: the
/// identity line, or `tool_cache_uv_unread`.
fn identity(uv: &Path) -> Result<String, &'static str> {
    let metadata = std::fs::metadata(uv).map_err(|_| "tool_cache_uv_unread")?;
    Ok(format!(
        "{} {} {} {}.{} {}.{}",
        metadata.dev(),
        metadata.ino(),
        metadata.len(),
        metadata.mtime(),
        metadata.mtime_nsec(),
        metadata.ctime(),
        metadata.ctime_nsec()
    ))
}

/// Reads a priming record, a regular file in the engine's project folder: the uv identity
/// on the first line and one bucket name per line after it. A record that is missing, a
/// link, too long or holds a name [`plain_name`] refuses or too many reads as none, so the
/// launch primes again. Inputs: the open project folder and the record's name. Output: the
/// identity and the buckets, or None.
fn read_record(owned: &OwnedFd, record: &str) -> Option<(String, Vec<String>)> {
    let file = rustix::fs::openat(
        owned,
        record,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    let file = std::fs::File::from(file);
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    file.take(RECORD_BYTES_MAX + 1)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() as u64 > RECORD_BYTES_MAX {
        return None;
    }
    let mut lines = text.lines();
    let identity = lines.next()?.to_owned();
    let buckets: Vec<String> = lines.map(str::to_owned).collect();
    (buckets.len() <= BUCKETS_MAX && buckets.iter().all(|name| plain_name(name)))
        .then_some((identity, buckets))
}

/// Writes a priming record in place of the last one, through a staging file of this writer
/// alone, named by this process and a count of its writes, so launches priming one cache at
/// once never share one; staging files of the record another process left go first
/// ([`sweep_staging`]). Inputs: the open project folder, the record's name, the uv identity
/// and the buckets. Output: Ok, or `tool_cache_record_unwritten`.
fn write_record(
    owned: &OwnedFd,
    record: &str,
    identity: &str,
    buckets: &[String],
) -> Result<(), &'static str> {
    sweep_staging(owned, record);
    let count = STAGING.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let side = format!("{record}.{}.{count}.new", std::process::id());
    let mut text = format!("{identity}\n");
    for bucket in buckets {
        text.push_str(bucket);
        text.push('\n');
    }
    publish(owned, record, &side, text.as_bytes())
}

/// Unlinks, never follows, each staging file of a record whose pid is not this process's, as
/// a writer that died between its create and its rename leaves. It holds only while one
/// process writes this folder, as the engine's database lock keeps one engine per data root,
/// so every live writer has this pid. A name it cannot read or unlink stays. Inputs: the open
/// project folder and the record's name.
fn sweep_staging(owned: &OwnedFd, record: &str) {
    let own = std::process::id();
    let Ok(listed) = rustix::fs::Dir::read_from(owned) else {
        return;
    };
    let left: Vec<String> = listed
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().to_str().ok().map(str::to_owned))
        .filter(|name| staging_pid(name, record).is_some_and(|pid| pid != own))
        .collect();
    for name in &left {
        let _ = rustix::fs::unlinkat(owned, name.as_str(), AtFlags::empty());
    }
}

/// The pid in a staging name of a record, exactly `{record}.{pid}.{count}.new` with both
/// parts plain decimal digits. Inputs: the name and the record's name. Output: the pid, or
/// none for any other name.
fn staging_pid(name: &str, record: &str) -> Option<u32> {
    let rest = name
        .strip_prefix(record)?
        .strip_prefix('.')?
        .strip_suffix(".new")?;
    let (pid, count) = rest.split_once('.')?;
    named_pid(pid, count)
}

/// The pid in a priming folder's name, exactly `.priming-{pid}-{nanos}` with both parts
/// plain decimal digits. Input: the name. Output: the pid, or none for any other name.
fn priming_pid(name: &str) -> Option<u32> {
    let (pid, nanos) = name.strip_prefix(".priming-")?.split_once('-')?;
    named_pid(pid, nanos)
}

/// The pid of a name's pid part when it and the part after it are plain decimal digits.
/// Inputs: the two parts. Output: the pid, or none.
fn named_pid(pid: &str, after: &str) -> Option<u32> {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(pid) || !digits(after) {
        return None;
    }
    pid.parse().ok()
}

/// Puts a record in place through a staging file made with exclusive creation, so no other
/// writer opens it; one already there can only be left by a dead process with this pid and
/// is removed once. The rename comes after the whole text, and any failure removes the
/// staging file. Inputs: the folder, the record, the staging name and the text. Output: Ok,
/// or `tool_cache_record_unwritten`.
fn publish(owned: &OwnedFd, record: &str, side: &str, text: &[u8]) -> Result<(), &'static str> {
    assert!(side.ends_with(".new") && side != record);
    let unwritten = |_| "tool_cache_record_unwritten";
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mode = Mode::from_raw_mode(0o600);
    let file = match rustix::fs::openat(owned, side, flags, mode) {
        Err(Errno::EXIST) => {
            rustix::fs::unlinkat(owned, side, AtFlags::empty()).map_err(unwritten)?;
            rustix::fs::openat(owned, side, flags, mode)
        }
        opened => opened,
    }
    .map_err(unwritten)?;
    let published = std::fs::File::from(file)
        .write_all(text)
        .map_err(|_| "tool_cache_record_unwritten")
        .and_then(|()| rustix::fs::renameat(owned, side, owned, record).map_err(unwritten));
    if published.is_err() {
        let _ = rustix::fs::unlinkat(owned, side, AtFlags::empty());
    }
    published
}

/// Finds the cache buckets this uv makes a `.git` file in by running it once in a fresh folder
/// under the priming profile ([`ToolCacheHooks::priming_command`]), then removes the folder.
/// Nothing an agent wrote is read, and no regular `.git` file is ever made anywhere else. Inputs:
/// the engine's open tool cache folder, its path and the canonical uv binary. Output: the bucket
/// names, sorted, or the plain code that refused them.
fn prime(
    hooks: &ToolCacheHooks,
    tools: &OwnedFd,
    folder: &Path,
    uv: &Path,
    stopped: &dyn Fn() -> bool,
) -> Result<Vec<String>, &'static str> {
    sweep_priming(hooks, tools);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos());
    let name = format!(".priming-{}-{nanos}", std::process::id());
    rustix::fs::mkdirat(tools, name.as_str(), Mode::from_raw_mode(0o700))
        .map_err(|_| "tool_cache_priming_failed")?;
    let priming = folder.join(&name);
    let found =
        run_priming(hooks, &priming, uv, stopped).and_then(|()| buckets_in(&priming.join("cache")));
    let removed = (hooks.remove_agent_entry)(tools.as_fd(), &name, "tool_cache_priming_failed");
    let found = found?;
    removed.map_err(|_| "tool_cache_priming_failed")?;
    Ok(found)
}

/// Removes, through the hooks' entry removal, each priming folder in the tool cache folder
/// whose pid is not this process's, as an engine that died while priming leaves. It holds
/// only while one engine uses this data root, as its database lock keeps it, so every live
/// priming has this pid; a folder the removal refuses stays for the next priming. Inputs:
/// the hooks and the open tool cache folder.
fn sweep_priming(hooks: &ToolCacheHooks, tools: &OwnedFd) {
    let own = std::process::id();
    let Ok(listed) = rustix::fs::Dir::read_from(tools) else {
        return;
    };
    let left: Vec<String> = listed
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().to_str().ok().map(str::to_owned))
        .filter(|name| priming_pid(name).is_some_and(|pid| pid != own))
        .collect();
    for name in &left {
        let _ = (hooks.remove_agent_entry)(tools.as_fd(), name, "tool_cache_priming_failed");
    }
}

/// Runs the priming process until it ends, the caller gave up or [`PRIMING_TIME`] passes,
/// then ends its whole process group. Inputs: the priming folder, the uv binary and whether
/// the caller gave up. Output: Ok when uv ended
/// with success, else `tool_cache_priming_failed`.
fn run_priming(
    hooks: &ToolCacheHooks,
    folder: &Path,
    uv: &Path,
    stopped: &dyn Fn() -> bool,
) -> Result<(), &'static str> {
    let failed = |_| "tool_cache_priming_failed";
    std::fs::create_dir(folder.join("home")).map_err(failed)?;
    let mut command = (hooks.priming_command)(folder, uv);
    let mut child = kernel_processes::spawn_gate::spawn(&mut command).map_err(failed)?;
    let until = Instant::now() + PRIMING_TIME;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < until && !stopped() => std::thread::sleep(POLL),
            _ => break None,
        }
    };
    stop_group(child.id());
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    match status {
        Some(status) if status.success() => Ok(()),
        _ => Err("tool_cache_priming_failed"),
    }
}

/// Reads the buckets uv made in a fresh cache: each folder holding an empty regular `.git` file.
/// Every name must pass [`plain_name`] and there may be at most [`BUCKETS_MAX`], else the whole
/// cache is refused, so a swapped uv cannot name a bucket `.git` or `..`. Input: the fresh cache.
/// Output: the names, sorted, or `tool_cache_bucket_refused`.
fn buckets_in(cache: &Path) -> Result<Vec<String>, &'static str> {
    let refused = |_| "tool_cache_bucket_refused";
    let mut found = Vec::new();
    for entry in std::fs::read_dir(cache).map_err(refused)? {
        let entry = entry.map_err(refused)?;
        if !entry.file_type().map_err(refused)?.is_dir() {
            continue;
        }
        let marked = std::fs::symlink_metadata(entry.path().join(MARKER))
            .is_ok_and(|marker| marker.is_file() && marker.len() == 0);
        if !marked {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "tool_cache_bucket_refused")?;
        if !plain_name(&name) || found.len() == BUCKETS_MAX {
            return Err("tool_cache_bucket_refused");
        }
        found.push(name);
    }
    found.sort();
    Ok(found)
}

/// Sends SIGKILL to the priming process's group, which it leads, so nothing it started
/// outlives it; a group already gone is fine. Input: the group leader's id.
fn stop_group(id: u32) {
    let Some(pid) = i32::try_from(id)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    else {
        return;
    };
    assert!(pid.as_raw_nonzero().get() > 1);
    let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
}

/// What the tool cache asks of the engine that hosts it: clearing an agent's pinning flags,
/// removing a folder an agent wrote and building the priming process. The engine passes one
/// value; rows pass stand-ins.
#[derive(Debug)]
pub struct ToolCacheHooks {
    /// Clears the immutable and append-only flags an agent may set on an entry, never
    /// following a link. Inputs: the open parent and the entry's name. Output: none.
    pub unpin: fn(std::os::fd::BorrowedFd<'_>, &str),
    /// Removes the entry `name` of an open folder with all it holds, each step relative to an
    /// open folder handle and none following a link, also a folder an agent shut. Inputs:
    /// the open parent, the entry name and the code for a refusal the engine has no own code
    /// for. Output: done once nothing has the name, or the refusal code.
    pub remove_agent_entry:
        fn(std::os::fd::BorrowedFd<'_>, &str, &'static str) -> Result<(), &'static str>,
    /// Builds the unspawned priming process. Inputs: the priming folder and the canonical uv
    /// binary. Output: the command.
    pub priming_command: fn(&std::path::Path, &std::path::Path) -> std::process::Command,
}

#[cfg(test)]
mod tests;
