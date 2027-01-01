use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{self, BufRead, BufReader};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use kernel_processes::install::{curl_path, missing_program, tar_path};
use kernel_processes::run::file_sha256;
use rustix::process::{Pid, Signal, kill_process_group};
use serde::{Deserialize, Serialize};
use serde_json::json;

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

/// A build list: one version and its download for each Rust target.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List<'a> {
    #[serde(borrow)]
    builds: BTreeMap<&'a str, Download<'a>>,
    version: &'a str,
}

/// What a build list says of one download.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Download<'a> {
    bytes: u64,
    sha256: &'a str,
    url: &'a str,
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
    let List { builds, version } = serde_json::from_str(list).map_err(|_| INVALID)?;
    let numbered = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    if version.len() > 32 || !version.split('.').all(numbered) {
        return Err(INVALID);
    }
    let platform = PLATFORMS.iter().find(|(known, _)| *known == target);
    let (Some(listed), Some((_, platform))) = (builds.get(target), platform) else {
        return Err("editor_build_unsupported_platform");
    };
    let digest = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    if listed.sha256.len() != 64 || !listed.sha256.bytes().all(digest) || listed.bytes == 0 {
        return Err(INVALID);
    }
    let official = format!("{RELEASES}{version}/vscodium-reh-web-{platform}-{version}.tar.gz");
    if listed.url != official {
        return Err("editor_build_url_refused");
    }
    Ok(Pin {
        version: version.to_owned(),
        url: official,
        sha256: listed.sha256.to_owned(),
        bytes: listed.bytes,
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
    patience: Patience,
}

/// When a fetch gives up on what cannot go on.
#[derive(Debug, Clone, Copy)]
struct Patience {
    /// The longest a download may bring nothing.
    stall: Duration,
    /// Free space below which a failed step ran out of disk.
    room: u64,
}

impl Builds {
    /// The builds under `<state root>/ide`. Input: the state root. Output: the builds.
    pub fn new(state_root: &Path) -> Self {
        Self {
            folder: state_root.join("ide"),
            fetching: Mutex::default(),
            cancel: AtomicBool::new(false),
            patience: Patience {
                stall: Duration::from_secs(60),
                room: 16 * 1024 * 1024,
            },
        }
    }

    fn fetching(&self) -> MutexGuard<'_, Fetching> {
        self.fetching.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Where a pin's build goes: a folder named after its version and what it is hidden with.
    fn installed(&self, pin: &Pin) -> PathBuf {
        let name = format!("{}-{}", pin.version, hide::REVISION);
        self.folder.join("build").join(name)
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

    /// The code the last fetch failed with, if it failed.
    fn failure(&self) -> Option<String> {
        let kept = super::plain(&self.folder.join(FAILURE_FILE), STATE_BYTES_MAX).ok()?;
        let State::Failed { code } = serde_json::from_slice(&kept).ok()? else {
            return None;
        };
        Some(code)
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

    /// Runs the claimed fetch and records how it ended. One that was stopped is neither a
    /// success nor a failure and leaves no record.
    fn run_claimed(&self, pin: &Pin) {
        let ended = self.install(pin);
        let record = self.folder.join(FAILURE_FILE);
        let kept = match ended {
            Ok(()) => fs::remove_file(record).or_else(super::absent),
            Err(_) if self.cancel.load(Ordering::SeqCst) => Ok(()),
            Err(code) => {
                let failed = json!(State::Failed { code: code.into() });
                fs::write(record, failed.to_string())
            }
        };
        if kept.is_err() {
            eprintln!("editor_build_state_unwritten");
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
        let mut result = self.staged(pin, &archive, &staging, &listing);
        let unfit = [Err(MISMATCH), Err(TOO_LARGE)].contains(&result);
        if result.is_err() && !unfit && self.out_of_room() {
            result = Err(STORE);
        }
        clear(&[&archive, &staging, &listing]);
        if result.is_ok() {
            prune(&builds, &self.installed(pin));
        }
        result
    }

    /// Whether the disk is full, asked while a failed step's files are still on it.
    fn out_of_room(&self) -> bool {
        rustix::fs::statvfs(&self.folder)
            .is_ok_and(|disk| disk.f_bavail.saturating_mul(disk.f_frsize) < self.patience.room)
    }

    fn staged(
        &self,
        pin: &Pin,
        archive: &Path,
        staging: &Path,
        listing: &Path,
    ) -> Result<(), &'static str> {
        let mut curl = Command::new(curl_path());
        curl.args(["-q", "-fsSL", "--proto", "=https,file", "--max-filesize"])
            .arg(pin.bytes.to_string())
            .arg("--max-time")
            .arg(DOWNLOAD_LIMIT.as_secs().to_string())
            .arg("-o")
            .arg(archive)
            .arg(&pin.url);
        match self.run(curl, None, DOWNLOAD_LIMIT, Some(archive))? {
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
        let mut list = Command::new(tar_path());
        list.arg("-tzPf").arg(archive);
        let out = fs::File::create(listing).map_err(|_| STORE)?;
        if self.run(list, Some(out), UNPACK_LIMIT, None)? != Some(0) {
            return Err(ARCHIVE_INVALID);
        }
        check_names(listing)?;
        private(staging).map_err(|_| STORE)?;
        let mut unpack = Command::new(tar_path());
        unpack
            .args(["--no-same-owner", "--no-same-permissions", "-xzf"])
            .arg(archive)
            .arg("-C")
            .arg(staging);
        if self.run(unpack, None, UNPACK_LIMIT, None)? != Some(0) {
            return Err(ARCHIVE_INVALID);
        }
        check_tree(staging)?;
        hide::apply(staging)?;
        let root = self.installed(pin);
        clear(&[&root]);
        fs::rename(staging, &root).map_err(|_| STORE)
    }

    /// Runs one tool with a fixed environment to its end, and ends it with everything it
    /// started when its time is over, when the builds stop or when the file it writes has not
    /// grown for too long. Inputs: the tool, the file its output goes to, its time and the
    /// file it writes. Output: its exit code, none when it did not end by itself, or
    /// `curl_missing` or `tar_missing` when the tool is not there.
    fn run(
        &self,
        mut tool: Command,
        output: Option<fs::File>,
        time: Duration,
        writes: Option<&Path>,
    ) -> Result<Option<i32>, &'static str> {
        tool.env_clear().env("PATH", "/usr/bin:/bin");
        tool.current_dir(&self.folder).process_group(0);
        tool.stdin(Stdio::null()).stderr(Stdio::null());
        tool.stdout(output.map_or_else(Stdio::null, Stdio::from));
        let program = PathBuf::from(tool.get_program());
        let mut tool = match kernel_processes::spawn_gate::spawn(&mut tool) {
            Ok(child) => Tool(child),
            Err(_) => return missing_program(&program).map_or(Ok(None), Err),
        };
        let started = Instant::now();
        let mut grown = (0, started);
        while started.elapsed() < time && !self.cancel.load(Ordering::SeqCst) {
            let Ok(waited) = tool.0.try_wait() else {
                return Ok(None);
            };
            if let Some(status) = waited {
                return Ok(status.code());
            }
            if let Some(file) = writes {
                let size = fs::metadata(file).map_or(0, |found| found.len());
                if size != grown.0 {
                    grown = (size, Instant::now());
                } else if grown.1.elapsed() >= self.patience.stall {
                    break;
                }
            }
            std::thread::sleep(POLL);
        }
        Ok(None)
    }
}

/// A running tool that leads its own group, which goes with it when this is dropped first.
struct Tool(Child);

impl Drop for Tool {
    fn drop(&mut self) {
        if let Ok(None) = self.0.try_wait() {
            let _ = kill_process_group(Pid::from_child(&self.0), Signal::KILL);
            let _ = self.0.wait();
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
fn prune(builds: &Path, kept: &Path) {
    let found = fs::read_dir(builds).into_iter().flatten().flatten();
    for path in found.map(|entry| entry.path()).take(64) {
        if path != kept {
            clear(&[&path]);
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
    let mut tree = Tree::default();
    let plain = tree.walk(top).is_ok_and(|plain| plain);
    let whole = tree.elsewhere.values().all(|names| *names == 0);
    (plain && whole).then_some(()).ok_or(ARCHIVE_INVALID)
}

/// What a walk over an unpacked tree has met.
#[derive(Default)]
struct Tree {
    entries: usize,
    /// For each file met, by device and number, how many of its names are still to be met.
    elsewhere: HashMap<(u64, u64), u64>,
}

impl Tree {
    /// Walks one folder. Output: whether it holds folders and files only, and not too many.
    fn walk(&mut self, folder: &Path) -> io::Result<bool> {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let about = entry.metadata()?;
            self.entries += 1;
            let plain = if about.is_dir() {
                self.walk(&entry.path())?
            } else {
                let file = (about.dev(), about.ino());
                *self.elsewhere.entry(file).or_insert(about.nlink()) -= 1;
                about.is_file()
            };
            if !plain || self.entries > ENTRIES_MAX {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
