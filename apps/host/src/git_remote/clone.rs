//! Cloning one repository into the projects folder: git writes into a hidden private folder
//! there, which is checked and renamed into place only when whole. The folder is recorded
//! under the state root before it is made, so only a folder made here is ever removed.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use sdk::generated::git_remote::Cloned;

use super::{GitRemote, command};
use crate::sdk_install::Task;

/// The hidden folder a clone is made in, before its sixteen random hex digits.
const PREFIX: &str = ".crazyagent-cloning-";

/// The most bytes of an owner or a repository name.
const NAME_BYTES_MAX: usize = 100;

/// The most bytes of a clone's config or of a record that are read.
const READ_BYTES_MAX: u64 = 64 << 10;

/// How often a running clone's size is measured.
const MEASURE_EVERY: Duration = Duration::from_secs(1);

const NAME_INVALID: &str = "github_repo_name_invalid";
const HOME_UNSET: &str = "projects_home_unset";
const HOME_MISSING: &str = "projects_home_missing";
const HOME_MOVING: &str = "home_move_in_progress";
const TAKEN: &str = "clone_destination_exists";
pub(super) const NO_GIT: &str = "github_git_missing";
pub(super) const GIT_REPLACEABLE: &str = "github_git_replaceable";
pub(super) const GIT_SECOND_NAME: &str = "github_git_second_name";
const NOT_SIGNED_IN: &str = "github_not_signed_in";
const UNSUPPORTED: &str = "github_clone_unsupported";
const FAILED: &str = "github_clone_failed";
const STOPPED: &str = "github_clone_stopped";
const TIMED_OUT: &str = "github_clone_timed_out";
const TOO_LARGE: &str = "github_clone_too_large";

/// Whether a word is an owner or a repository name that is also a safe folder name.
pub(crate) fn plain(word: &str) -> bool {
    let sized = (1..=NAME_BYTES_MAX).contains(&word.len());
    let spelled = word
        .bytes()
        .all(|byte| matches!(byte, b'.' | b'_' | b'-') || byte.is_ascii_alphanumeric());
    let hidden_or_flag = word.starts_with(['.', '-']);
    let suffixed = word.strip_suffix('.').or(word.strip_suffix(".git"));
    sized && spelled && !hidden_or_flag && suffixed.is_none()
}

fn taken(path: &Path) -> bool {
    !matches!(
        std::fs::symlink_metadata(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    )
}

/// Clones `owner/name` with the caller's kept token into the folder `name` of the projects
/// folder. git's arguments, environment and config never hold the token. Inputs: the
/// provider, the calling plugin, the owner and name, and the token's handle. Output: the
/// folder, or one of this file's codes.
pub(super) fn clone(
    remote: &GitRemote<'_, '_>,
    caller: &'static str,
    (owner, name): (&str, &str),
    token: u64,
) -> Result<Cloned, &'static str> {
    let setup = &remote.setup;
    if !plain(owner) || !plain(name) {
        return Err(NAME_INVALID);
    }
    if !setup.on {
        return Err(UNSUPPORTED);
    }
    if remote.home_moving {
        return Err(HOME_MOVING);
    }
    let home = setup.home.as_deref().ok_or(HOME_UNSET)?;
    if !home.is_absolute() || !std::fs::symlink_metadata(home).is_ok_and(|found| found.is_dir()) {
        return Err(HOME_MISSING);
    }
    let placing = placing_record(&setup.records);
    let _ = std::fs::remove_file(&placing);
    let destination = home.join(name);
    if taken(&destination) {
        return Err(TAKEN);
    }
    let (address, host) = remote.address(owner, name).ok_or(NAME_INVALID)?;
    let git = (setup.git)()?;
    let _running = remote.installs.begin(Task::Clones).ok_or(STOPPED)?;
    if (remote.stopping)() {
        return Err(STOPPED);
    }
    let helper = remote
        .secrets
        .git_helper(caller, token, &host)
        .map_err(|_| NOT_SIGNED_IN)?;

    let staging = Staging::make(&setup.records, home).ok_or(FAILED)?;
    let empty = staging.folder.join("home");
    let none = empty.join("none");
    let checkout = staging.folder.join("repo");
    private_folder(&empty).map_err(|_| FAILED)?;
    private_folder(&none).map_err(|_| FAILED)?;

    let scheme = address.scheme();
    let mut clone = command::git(&git, &empty, scheme);
    command::reach(&mut clone, &helper, &none, scheme);
    clone
        .args(["clone", "--quiet", "--no-recurse-submodules", "--template="])
        .arg("--")
        .arg(address.as_str())
        .arg(&checkout)
        .stdout(Stdio::null());
    let child = command::start(&mut clone).ok_or(FAILED)?;
    staging.led_by(child.id());
    let since = Instant::now();
    let mut measured = since;
    let overdue = || {
        command::overdue(
            since,
            setup.limits.time,
            remote.stopping,
            STOPPED,
            TIMED_OUT,
        )
    };
    let status = command::wait(child, FAILED, || {
        let given_up = overdue();
        if given_up.is_some() || measured.elapsed() < MEASURE_EVERY {
            return given_up;
        }
        measured = Instant::now();
        oversize(&checkout, setup.limits, &overdue)
    })?;
    if !status.success() {
        return Err(FAILED);
    }
    if let Some(code) = oversize(&checkout, setup.limits, &overdue) {
        return Err(code);
    }
    verify_config(&git, &empty, &checkout.join(".git/config"), &address)?;
    let folder = destination.to_str().ok_or(FAILED)?.to_owned();
    let from = checkout.to_str().ok_or(FAILED)?;
    std::fs::write(&placing, format!("{}\0{from}\0{folder}", remote.job)).map_err(|_| FAILED)?;
    place(&checkout, &destination).inspect_err(|_| {
        let _ = std::fs::remove_file(&placing);
    })?;
    Ok(Cloned { folder })
}

/// Where a clone about to be renamed into place is written down: beside the folder of
/// records, as the job, the checkout and the destination. Input: the folder of records.
pub(super) fn placing_record(records: &Path) -> PathBuf {
    records.with_extension("placing")
}

/// The job, checkout and destination written down by [`placing_record`], when readable.
fn placing(records: &Path) -> Option<(String, PathBuf, String)> {
    let mut text = String::new();
    std::fs::File::open(placing_record(records))
        .ok()?
        .take(READ_BYTES_MAX)
        .read_to_string(&mut text)
        .ok()?;
    let mut parts = text.split('\0');
    let job = parts.next()?.to_owned();
    let from = PathBuf::from(parts.next()?);
    let folder = parts.next()?.to_owned();
    (!job.is_empty()).then_some((job, from, folder))
}

/// The clone written down as going into place whose checkout has left its staging folder
/// and whose destination is a folder. Input: the folder of records. Output: its job and
/// folder, or none.
pub(super) fn placed(records: &Path) -> Option<(String, String)> {
    let (job, from, folder) = placing(records)?;
    let there = std::fs::symlink_metadata(&folder).is_ok_and(|found| found.is_dir());
    (!taken(&from) && there).then_some((job, folder))
}

/// Why a measured folder ends its clone: it holds more bytes or more files than the
/// limits, or `give_up` gave a reason while it was walked. Links are not followed. Inputs:
/// the folder, the limits and the look. Output: the reason, or none.
pub(super) fn oversize(
    folder: &Path,
    limits: super::Limits,
    give_up: &dyn Fn() -> Option<&'static str>,
) -> Option<&'static str> {
    let mut waiting = vec![folder.to_owned()];
    let mut seen = Held::default();
    while let Some(next) = waiting.pop() {
        for entry in std::fs::read_dir(next).into_iter().flatten().flatten() {
            let reason = give_up();
            if reason.is_some() {
                return reason;
            }
            let Ok(found) = entry.metadata() else {
                continue;
            };
            if found.is_dir() {
                waiting.push(entry.path());
                seen.count(0);
            } else {
                seen.count(found.len());
            }
            if seen.bytes > limits.bytes || seen.entries > limits.files {
                return Some(TOO_LARGE);
            }
        }
    }
    None
}

/// What a walk has found so far.
#[derive(Default)]
struct Held {
    entries: u64,
    bytes: u64,
}

impl Held {
    fn count(&mut self, size: u64) {
        self.entries += 1;
        self.bytes = self.bytes.saturating_add(size);
    }
}

/// Checks the config a clone wrote: its one origin address is the one cloned and it holds
/// no `credential.` key, so the helper stayed out of the project. git lists the keys, so a
/// name in any case compares alike.
pub(super) fn verify_config(
    git: &[OsString],
    empty: &Path,
    config: &Path,
    address: &url::Url,
) -> Result<(), &'static str> {
    let readable = std::fs::symlink_metadata(config)
        .is_ok_and(|found| found.is_file() && found.len() <= READ_BYTES_MAX);
    if !readable {
        return Err(FAILED);
    }
    let listing = list_config(command::git(git, empty, address.scheme()), config)?;
    let entries = listing.split(|byte| *byte == 0).map(|entry| {
        let mut halves = entry.splitn(2, |byte| *byte == b'\n');
        let key = halves.next().unwrap_or_default();
        (key, halves.next().unwrap_or_default())
    });
    let mut origins = Vec::new();
    for (key, value) in entries {
        if key.starts_with(b"credential.") {
            return Err(FAILED);
        }
        if key == b"remote.origin.url" {
            origins.push(value);
        }
    }
    let only_the_cloned = origins == [address.as_str().as_bytes()];
    only_the_cloned.then_some(()).ok_or(FAILED)
}

/// Every key and value of one config file as git reads it, without its includes.
fn list_config(mut git: std::process::Command, config: &Path) -> Result<Vec<u8>, &'static str> {
    git.arg("config").arg("--file").arg(config);
    git.args(["--no-includes", "-z", "--list"]);
    git.stderr(Stdio::null())
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    match kernel_processes::spawn_gate::output(&mut git) {
        Ok(listed) if listed.status.success() => Ok(listed.stdout),
        _ => Err(FAILED),
    }
}

/// Renames the finished clone into place, replacing nothing.
pub(super) fn place(from: &Path, to: &Path) -> Result<(), &'static str> {
    rename_to_new(from, to).map_err(|_| if taken(to) { TAKEN } else { FAILED })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn rename_to_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)?)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn rename_to_new(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

/// Creates a folder only this user can open.
pub(super) fn private_folder(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        std::fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir(path)
    }
}

/// One clone's hidden folder and its record. Dropping it removes both; a folder that will
/// not go keeps its record for the next start.
struct Staging {
    folder: PathBuf,
    record: PathBuf,
}

impl Staging {
    fn make(records: &Path, home: &Path) -> Option<Self> {
        let mut random = [0_u8; 8];
        getrandom::fill(&mut random).ok()?;
        let id: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let folder = home.join(format!("{PREFIX}{id}"));
        std::fs::create_dir_all(records).ok()?;
        let record = records.join(&id);
        std::fs::write(&record, folder.to_str()?).ok()?;
        if private_folder(&folder).is_err() {
            let _ = std::fs::remove_file(&record);
            return None;
        }
        Some(Self { folder, record })
    }

    /// Adds to the record the process group git leads and when it started, so a later
    /// start can end it. Input: the group. Output: nothing.
    fn led_by(&self, group: u32) {
        let Some(started) = command::started(group) else {
            return;
        };
        let added = std::fs::OpenOptions::new()
            .append(true)
            .open(&self.record)
            .and_then(|mut record| write!(record, "\0{group}\0{started}"));
        if let Err(error) = added {
            eprintln!("host_clone_group_unrecorded {}", error.kind());
        }
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if std::fs::remove_dir_all(&self.folder).is_ok() || !taken(&self.folder) {
            let _ = std::fs::remove_file(&self.record);
        }
    }
}

/// What a record names: the folder, and the group of the git that wrote into it when that
/// was recorded.
struct Recorded {
    folder: PathBuf,
    group: Option<(u32, String)>,
}

/// What a record says, when its folder is one a clone of that record's name would make.
fn recorded(record: &Path) -> Option<Recorded> {
    let mut text = String::new();
    std::fs::File::open(record)
        .ok()?
        .take(READ_BYTES_MAX)
        .read_to_string(&mut text)
        .ok()?;
    let mut parts = text.split('\0');
    let folder = PathBuf::from(parts.next()?);
    let group = parts
        .next()
        .and_then(|group| group.parse().ok())
        .zip(parts.next().map(str::to_owned));
    let name = format!("{PREFIX}{}", record.file_name()?.to_str()?);
    (folder.is_absolute() && folder.file_name()?.to_str()? == name)
        .then_some(Recorded { folder, group })
}

/// Forgets a clone written down as going into place whose checkout is still in its staging
/// folder, since it was never renamed. Then ends the git each record names, removes each recorded folder that is still a real
/// folder, then its record. A record whose git will not end is kept for the next start.
pub(super) fn sweep(records: &Path) {
    if placing(records).is_some_and(|(_, from, _)| taken(&from)) {
        let _ = std::fs::remove_file(placing_record(records));
    }
    let Ok(entries) = std::fs::read_dir(records) else {
        return;
    };
    for record in entries.flatten().map(|entry| entry.path()) {
        if let Some(Recorded { folder, group }) = recorded(&record) {
            if group.is_some_and(|(group, since)| !command::end_recorded(group, &since)) {
                continue;
            }
            if std::fs::symlink_metadata(&folder).is_ok_and(|found| found.is_dir())
                && std::fs::remove_dir_all(&folder).is_err()
            {
                continue;
            }
        }
        let _ = std::fs::remove_file(&record);
    }
}
