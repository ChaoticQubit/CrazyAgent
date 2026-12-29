//! Cloning one repository into the projects folder: git writes into a hidden private folder
//! there, which is checked and renamed into place only when whole. The folder is recorded
//! under the state root before it is made, so only a folder made here is ever removed.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use sdk::generated::git_remote::Cloned;

use super::{GitRemote, command};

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
const TAKEN: &str = "clone_destination_exists";
const NO_GIT: &str = "github_git_missing";
const NOT_SIGNED_IN: &str = "github_not_signed_in";
const UNSUPPORTED: &str = "github_clone_unsupported";
const FAILED: &str = "github_clone_failed";
const STOPPED: &str = "github_clone_stopped";
const TIMED_OUT: &str = "github_clone_timed_out";
const TOO_LARGE: &str = "github_clone_too_large";

/// Whether a word is an owner or a repository name that is also a safe folder name.
fn plain(word: &str) -> bool {
    !word.is_empty()
        && word.len() <= NAME_BYTES_MAX
        && !word.starts_with(['.', '-'])
        && !word.ends_with('.')
        && !word.ends_with(".git")
        && word
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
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
    let home = setup.home.as_deref().ok_or(HOME_UNSET)?;
    if !home.is_absolute() || !std::fs::symlink_metadata(home).is_ok_and(|found| found.is_dir()) {
        return Err(HOME_MISSING);
    }
    let destination = home.join(name);
    if taken(&destination) {
        return Err(TAKEN);
    }
    let address = setup
        .web
        .join(&format!("{owner}/{name}.git"))
        .map_err(|_| NAME_INVALID)?;
    assert!(address.username().is_empty() && address.password().is_none());
    let host = address.host_str().ok_or(FAILED)?;
    let host = match address.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    let git = (setup.git)().ok_or(NO_GIT)?;
    let _running = remote.installs.begin().ok_or(STOPPED)?;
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
    let since = Instant::now();
    let mut measured = since;
    let status = command::wait(child, FAILED, || {
        let overdue = command::overdue(
            since,
            setup.limits.time,
            remote.stopping,
            STOPPED,
            TIMED_OUT,
        );
        if overdue.is_some() || measured.elapsed() < MEASURE_EVERY {
            return overdue;
        }
        measured = Instant::now();
        too_large(&checkout, setup.limits).then_some(TOO_LARGE)
    })?;
    if !status.success() {
        return Err(FAILED);
    }
    if too_large(&checkout, setup.limits) {
        return Err(TOO_LARGE);
    }
    verify_config(&git, &empty, &checkout.join(".git/config"), &address)?;
    place(&checkout, &destination)?;
    let folder = destination.to_str().ok_or(FAILED)?.to_owned();
    Ok(Cloned { folder })
}

/// Whether a folder holds more bytes or more files than the limits, following no link and
/// stopping at the first limit passed.
fn too_large(folder: &Path, limits: super::Limits) -> bool {
    let (mut bytes, mut files) = (0_u64, 0_u64);
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(found) = entry.metadata() else {
                continue;
            };
            files += 1;
            if found.is_dir() {
                folders.push(entry.path());
            } else {
                bytes = bytes.saturating_add(found.len());
            }
            if bytes > limits.bytes || files > limits.files {
                return true;
            }
        }
    }
    false
}

/// Checks the config a clone wrote: its one origin address is the one cloned and it holds
/// no `credential.` key, so the helper stayed out of the project. git lists the keys, so a
/// name in any case compares alike.
fn verify_config(
    git: &[OsString],
    empty: &Path,
    config: &Path,
    address: &url::Url,
) -> Result<(), &'static str> {
    let found = std::fs::symlink_metadata(config).map_err(|_| FAILED)?;
    if !found.is_file() || found.len() > READ_BYTES_MAX {
        return Err(FAILED);
    }
    let mut list = command::git(git, empty, address.scheme());
    list.args(["config", "--file"])
        .arg(config)
        .args(["--no-includes", "-z", "--list"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let listed = kernel_processes::spawn_gate::output(&mut list).map_err(|_| FAILED)?;
    if !listed.status.success() {
        return Err(FAILED);
    }
    let mut origins = 0_usize;
    for entry in listed.stdout.split(|byte| *byte == 0) {
        let (key, value) = match entry.iter().position(|byte| *byte == b'\n') {
            Some(at) => (&entry[..at], &entry[at + 1..]),
            None => (entry, &entry[entry.len()..]),
        };
        if key.starts_with(b"credential.") {
            return Err(FAILED);
        }
        if key == b"remote.origin.url" {
            if value != address.as_str().as_bytes() {
                return Err(FAILED);
            }
            origins += 1;
        }
    }
    (origins == 1).then_some(()).ok_or(FAILED)
}

/// Renames the finished clone into place, replacing nothing.
fn place(from: &Path, to: &Path) -> Result<(), &'static str> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let renamed = rustix::fs::renameat_with(
        rustix::fs::CWD,
        from,
        rustix::fs::CWD,
        to,
        rustix::fs::RenameFlags::NOREPLACE,
    )
    .map_err(std::io::Error::from);
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let renamed = std::fs::rename(from, to);
    renamed.map_err(|_| if taken(to) { TAKEN } else { FAILED })
}

/// Creates a folder only this user can open.
fn private_folder(path: &Path) -> std::io::Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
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
}

impl Drop for Staging {
    fn drop(&mut self) {
        if std::fs::remove_dir_all(&self.folder).is_ok() || !taken(&self.folder) {
            let _ = std::fs::remove_file(&self.record);
        }
    }
}

/// The folder a record names, when it is one a clone of that record's name would make.
fn recorded(record: &Path) -> Option<PathBuf> {
    let mut text = String::new();
    std::fs::File::open(record)
        .ok()?
        .take(READ_BYTES_MAX)
        .read_to_string(&mut text)
        .ok()?;
    let folder = PathBuf::from(text);
    let name = format!("{PREFIX}{}", record.file_name()?.to_str()?);
    (folder.is_absolute() && folder.file_name()?.to_str()? == name).then_some(folder)
}

/// Removes each recorded folder that is still a real folder, then its record.
pub(super) fn sweep(records: &Path) {
    let Ok(entries) = std::fs::read_dir(records) else {
        return;
    };
    for record in entries.flatten().map(|entry| entry.path()) {
        if let Some(folder) = recorded(&record)
            && std::fs::symlink_metadata(&folder).is_ok_and(|found| found.is_dir())
            && std::fs::remove_dir_all(&folder).is_err()
        {
            continue;
        }
        let _ = std::fs::remove_file(&record);
    }
}
