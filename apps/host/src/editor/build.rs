use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use kernel_processes::install::{CURL, TAR};
use kernel_processes::run::file_sha256;
use serde::{Deserialize, Serialize};

use super::hide;
use super::private;

#[cfg(test)]
pub(super) mod tests;

/// The releases every pinned address is below.
const RELEASES: &str = "https://github.com/VSCodium/vscodium/releases/download/";
/// The builds this app ships with.
const BUILDS: &str = include_str!("builds.json");
/// The archive systems a release names, per Rust target.
const PLATFORMS: [(&str, &str); 5] = [
    ("aarch64-apple-darwin", "darwin-arm64"),
    ("x86_64-apple-darwin", "darwin-x64"),
    ("x86_64-unknown-linux-gnu", "linux-x64"),
    ("aarch64-unknown-linux-gnu", "linux-arm64"),
    ("x86_64-pc-windows-msvc", "win32-x64"),
];

const DOWNLOAD_FAILED: &str = "editor_build_download_failed";
const TOO_LARGE: &str = "editor_build_too_large";
const MISMATCH: &str = "editor_build_hash_mismatch";
const ARCHIVE_INVALID: &str = "editor_build_archive_invalid";
const STORE: &str = "editor_build_storage";

const DOWNLOAD_LIMIT: Duration = Duration::from_secs(30 * 60);
const UNPACK_LIMIT: Duration = Duration::from_secs(5 * 60);
/// How long after a failed fetch the silent fetch at start leaves it alone.
const BACKOFF: Duration = Duration::from_secs(6 * 60 * 60);
const POLL: Duration = Duration::from_millis(50);
const ENTRIES_MAX: usize = 200_000;
const LISTING_BYTES_MAX: u64 = 32 * 1024 * 1024;
const STATE_BYTES_MAX: u64 = 4 * 1024;
const FAILURE_FILE: &str = "build-state.json";

/// One pinned build for one platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    /// The release's version.
    pub version: String,
    /// The official download address.
    pub url: String,
    /// The archive's SHA-256 in lowercase hex.
    pub sha256: String,
    /// The archive's exact size, also the download cap.
    pub bytes: u64,
}

impl Pin {
    /// The folder the build installs under: its version and what it was hidden with.
    fn folder(&self) -> String {
        format!("{}-{}", self.version, hide::REVISION)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: String,
    builds: BTreeMap<String, Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    url: String,
    sha256: String,
    bytes: u64,
}

/// Reads one platform's pin from a build list, whose address must be exactly the official
/// release download of that version and platform.
///
/// # Errors
///
/// `editor_build_manifest_invalid`, `editor_build_unsupported_platform` or
/// `editor_build_url_refused`.
pub fn parse(list: &str, target: &str) -> Result<Pin, &'static str> {
    const INVALID: &str = "editor_build_manifest_invalid";
    let manifest: Manifest = serde_json::from_str(list).map_err(|_| INVALID)?;
    let version = manifest.version;
    let numbers = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    if version.len() > 32 || !version.split('.').all(numbers) {
        return Err(INVALID);
    }
    let (Some(entry), Some((_, platform))) = (
        manifest.builds.get(target),
        PLATFORMS.iter().find(|(known, _)| *known == target),
    ) else {
        return Err("editor_build_unsupported_platform");
    };
    let hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    if entry.sha256.len() != 64 || !entry.sha256.bytes().all(hex) || entry.bytes == 0 {
        return Err(INVALID);
    }
    let official = format!("{RELEASES}{version}/vscodium-reh-web-{platform}-{version}.tar.gz");
    if entry.url != official {
        return Err("editor_build_url_refused");
    }
    Ok(Pin {
        version,
        url: official,
        sha256: entry.sha256.clone(),
        bytes: entry.bytes,
    })
}

/// The pin this app ships for this computer.
///
/// # Errors
///
/// As [`parse`].
pub fn pinned() -> Result<Pin, &'static str> {
    let target = match (std::env::consts::ARCH, std::env::consts::OS) {
        ("aarch64", "macos") => "aarch64-apple-darwin",
        ("x86_64", "macos") => "x86_64-apple-darwin",
        ("x86_64", "linux") => "x86_64-unknown-linux-gnu",
        ("aarch64", "linux") => "aarch64-unknown-linux-gnu",
        _ => "",
    };
    parse(BUILDS, target)
}

/// Where the pinned build stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State {
    /// Not fetched.
    Missing,
    /// Being downloaded.
    Downloading {
        /// Bytes on disk so far.
        bytes: u64,
        /// The pinned size.
        total: u64,
    },
    /// Downloaded and being checked and unpacked.
    Verifying,
    /// Installed.
    Ready {
        /// The installed version.
        version: String,
    },
    /// The last fetch failed.
    Failed {
        /// The fixed code of the step that failed.
        code: String,
    },
}

#[derive(Default)]
struct Fetching {
    active: bool,
    verifying: bool,
    worker: Option<JoinHandle<()>>,
}

/// The builds folder of one state root, and the one fetch that may run into it.
pub struct Builds {
    folder: PathBuf,
    fetching: Mutex<Fetching>,
    cancel: AtomicBool,
}

impl Builds {
    /// The builds under `<state root>/ide`. Input: the state root. Output: the builds.
    pub fn new(state_root: &Path) -> Self {
        Self {
            folder: state_root.join("ide"),
            fetching: Mutex::default(),
            cancel: AtomicBool::new(false),
        }
    }

    fn fetching(&self) -> MutexGuard<'_, Fetching> {
        self.fetching.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn installed(&self, pin: &Pin) -> PathBuf {
        self.folder.join("build").join(pin.folder())
    }

    fn archive(&self) -> PathBuf {
        self.folder.join("build").join(".download")
    }

    /// The installed build's folder. Input: the pin. Output: the folder, when installed.
    pub fn root(&self, pin: &Pin) -> Option<PathBuf> {
        let root = self.installed(pin);
        fs::symlink_metadata(&root)
            .is_ok_and(|found| found.is_dir())
            .then_some(root)
    }

    /// Where the build stands. Input: the pin. Output: the state.
    pub fn state(&self, pin: &Pin) -> State {
        let fetching = self.fetching();
        if fetching.active {
            if fetching.verifying {
                return State::Verifying;
            }
            let bytes = fs::metadata(self.archive()).map_or(0, |found| found.len());
            return State::Downloading {
                bytes,
                total: pin.bytes,
            };
        }
        if self.root(pin).is_some() {
            return State::Ready {
                version: pin.version.clone(),
            };
        }
        self.failure()
            .map_or(State::Missing, |code| State::Failed { code })
    }

    fn failure(&self) -> Option<String> {
        let mut text = String::new();
        fs::File::open(self.folder.join(FAILURE_FILE))
            .ok()?
            .take(STATE_BYTES_MAX)
            .read_to_string(&mut text)
            .ok()?;
        match serde_json::from_str(&text) {
            Ok(State::Failed { code }) => Some(code),
            _ => None,
        }
    }

    /// Whether a fetch failed so recently that only the owner should try again.
    pub fn backing_off(&self) -> bool {
        self.failure().is_some()
            && fs::metadata(self.folder.join(FAILURE_FILE))
                .and_then(|found| found.modified())
                .ok()
                .and_then(|at| at.elapsed().ok())
                .is_some_and(|since| since < BACKOFF)
    }

    /// Claims the one fetch. Output: false when one runs or the builds are stopping.
    fn claim(&self) -> bool {
        let mut fetching = self.fetching();
        if fetching.active || self.cancel.load(Ordering::SeqCst) {
            return false;
        }
        fetching.active = true;
        fetching.verifying = false;
        true
    }

    /// Starts a fetch in the background unless the build is installed or one runs. Input:
    /// the pin. Output: true when this call started one.
    pub fn ensure(self: &Arc<Self>, pin: Pin) -> bool {
        if self.root(&pin).is_some() || !self.claim() {
            return false;
        }
        let builds = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("editor-fetch".to_owned())
            .spawn(move || {
                builds.run_claimed(&pin);
            });
        let mut fetching = self.fetching();
        match spawned {
            Ok(worker) => fetching.worker = Some(worker),
            Err(_) => fetching.active = false,
        }
        fetching.worker.is_some()
    }

    /// Fetches the build now, on this thread. Input: the pin. Output: where it ended.
    pub fn fetch(&self, pin: &Pin) -> State {
        if self.claim() {
            self.run_claimed(pin);
        }
        self.state(pin)
    }

    /// Ends a running fetch with its download and unpack, and refuses any later one.
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        let worker = self.fetching().worker.take();
        if let Some(worker) = worker {
            let _ = worker.join();
        }
    }

    fn run_claimed(&self, pin: &Pin) {
        let result = self.install(pin);
        let failure = self.folder.join(FAILURE_FILE);
        match result {
            Ok(()) => {
                let _ = fs::remove_file(failure);
            }
            Err(code) => {
                let state = State::Failed {
                    code: code.to_owned(),
                };
                let text = serde_json::to_vec(&state).unwrap_or_default();
                if fs::write(failure, text).is_err() {
                    eprintln!("editor_build_state_unwritten");
                }
            }
        }
        self.fetching().active = false;
    }

    fn install(&self, pin: &Pin) -> Result<(), &'static str> {
        private(&self.folder).map_err(|_| STORE)?;
        let builds = self.folder.join("build");
        private(&builds).map_err(|_| STORE)?;
        let archive = self.archive();
        let staging = builds.join(".staging");
        let listing = builds.join(".listing");
        clear(&[&archive, &staging, &listing]);
        let result = self.staged(pin, &archive, &staging, &listing);
        clear(&[&archive, &staging, &listing]);
        if result.is_ok() {
            prune(&builds, &pin.folder());
        }
        result
    }

    fn staged(
        &self,
        pin: &Pin,
        archive: &Path,
        staging: &Path,
        listing: &Path,
    ) -> Result<(), &'static str> {
        let mut curl = Command::new(CURL);
        curl.args(["-q", "-fsSL", "--proto", "=https,file", "--max-filesize"])
            .arg(pin.bytes.to_string())
            .arg("--max-time")
            .arg(DOWNLOAD_LIMIT.as_secs().to_string())
            .arg("-o")
            .arg(archive)
            .arg(&pin.url);
        match self.run(curl, None, DOWNLOAD_LIMIT) {
            Some(0) => {}
            Some(63) => return Err(TOO_LARGE),
            _ => return Err(DOWNLOAD_FAILED),
        }
        self.fetching().verifying = true;
        let size = fs::metadata(archive).map_err(|_| DOWNLOAD_FAILED)?.len();
        if size > pin.bytes {
            return Err(TOO_LARGE);
        }
        if file_sha256(archive).map_err(|_| STORE)? != pin.sha256 {
            return Err(MISMATCH);
        }
        let mut list = Command::new(TAR);
        list.arg("-tzPf").arg(archive);
        let out = fs::File::create(listing).map_err(|_| STORE)?;
        if self.run(list, Some(out), UNPACK_LIMIT) != Some(0) {
            return Err(ARCHIVE_INVALID);
        }
        check_names(listing)?;
        private(staging).map_err(|_| STORE)?;
        let mut unpack = Command::new(TAR);
        unpack
            .args(["--no-same-owner", "--no-same-permissions", "-xzf"])
            .arg(archive)
            .arg("-C")
            .arg(staging);
        if self.run(unpack, None, UNPACK_LIMIT) != Some(0) {
            return Err(ARCHIVE_INVALID);
        }
        check_tree(staging)?;
        hide::apply(staging)?;
        let root = self.installed(pin);
        clear(&[&root]);
        fs::rename(staging, &root).map_err(|_| STORE)
    }

    /// Runs one child in its own group with a fixed environment, killing the group past its
    /// limit or when the builds stop. Output: its exit code, or none when it did not end by
    /// itself.
    fn run(&self, mut command: Command, out: Option<fs::File>, limit: Duration) -> Option<i32> {
        command
            .env_clear()
            .env("PATH", OsString::from("/usr/bin:/bin"))
            .current_dir(&self.folder)
            .stdin(Stdio::null())
            .stdout(out.map_or_else(Stdio::null, Stdio::from))
            .stderr(Stdio::null())
            .process_group(0);
        let mut child = kernel_processes::spawn_gate::spawn(&mut command).ok()?;
        let deadline = Instant::now() + limit;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status.code(),
                Ok(None) if !self.cancel.load(Ordering::SeqCst) && Instant::now() < deadline => {
                    std::thread::sleep(POLL);
                }
                _ => {
                    let group = rustix::process::Pid::from_child(&child);
                    let _ =
                        rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
                    let _ = child.wait();
                    return None;
                }
            }
        }
    }
}

/// Removes files and folders that may or may not be there, never through a link.
fn clear(paths: &[&Path]) {
    for path in paths {
        let _ = match fs::symlink_metadata(path) {
            Ok(found) if found.is_dir() => fs::remove_dir_all(path),
            Ok(_) => fs::remove_file(path),
            Err(_) => Ok(()),
        };
    }
}

/// Removes every build but the one just installed.
fn prune(builds: &Path, kept: &str) {
    let Ok(entries) = fs::read_dir(builds) else {
        return;
    };
    for entry in entries.flatten().take(64) {
        if entry.file_name() != kept {
            clear(&[&entry.path()]);
        }
    }
}

/// Refuses an archive with an entry that could land outside the folder it unpacks into.
fn check_names(listing: &Path) -> Result<(), &'static str> {
    let file = fs::File::open(listing).map_err(|_| STORE)?;
    if file.metadata().map_err(|_| STORE)?.len() > LISTING_BYTES_MAX {
        return Err(ARCHIVE_INVALID);
    }
    let mut count = 0_usize;
    for line in BufReader::new(file).lines() {
        let line = line.map_err(|_| ARCHIVE_INVALID)?;
        let name = line.strip_prefix("./").unwrap_or(&line);
        count += 1;
        if count > ENTRIES_MAX
            || name.starts_with('/')
            || name.contains('\\')
            || name.chars().any(char::is_control)
            || name.split('/').any(|part| part == "..")
        {
            return Err(ARCHIVE_INVALID);
        }
    }
    (count > 0).then_some(()).ok_or(ARCHIVE_INVALID)
}

/// Refuses an unpacked tree that holds anything but folders and files, or a file that shares
/// its data with one outside the tree. The pinned builds hold no link.
fn check_tree(top: &Path) -> Result<(), &'static str> {
    let mut folders = vec![top.to_path_buf()];
    let mut shared: BTreeMap<(u64, u64), (u64, u64)> = BTreeMap::new();
    let mut count = 0_usize;
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).map_err(|_| ARCHIVE_INVALID)? {
            count += 1;
            if count > ENTRIES_MAX {
                return Err(ARCHIVE_INVALID);
            }
            let path = entry.map_err(|_| ARCHIVE_INVALID)?.path();
            let found = fs::symlink_metadata(&path).map_err(|_| ARCHIVE_INVALID)?;
            if found.is_dir() {
                folders.push(path);
            } else if !found.is_file() {
                return Err(ARCHIVE_INVALID);
            } else if found.nlink() > 1 {
                let seen = shared
                    .entry((found.dev(), found.ino()))
                    .or_insert((found.nlink(), 0));
                seen.1 += 1;
            }
        }
    }
    let inside = shared.values().all(|(links, seen)| links == seen);
    inside.then_some(()).ok_or(ARCHIVE_INVALID)
}
