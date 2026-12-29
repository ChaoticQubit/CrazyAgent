use rustix::fs::{AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;
use rustix::path::Arg;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsFd, OwnedFd};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) const MANIFEST_BYTES_MAX: u64 = 64 * 1024;
pub(crate) const NATIVE_BYTES_MAX: u64 = 1 << 30;
pub(crate) const PLACEHOLDER_BYTES_MAX: u64 = 4096;

const _: () = assert!(PLACEHOLDER_BYTES_MAX < NATIVE_BYTES_MAX);

pub(crate) const PLATFORM: &str = "install_native_platform";
pub(crate) const TRANSLATED: &str = "install_native_translated";
pub(crate) const MISSING: &str = "install_native_missing";
pub(crate) const LINK: &str = "install_native_link";
pub(crate) const KIND: &str = "install_native_kind";
pub(crate) const SIZE: &str = "install_native_size";
pub(crate) const MANIFEST: &str = "install_native_manifest";
pub(crate) const MISMATCH: &str = "install_native_mismatch";
pub(crate) const PLACE: &str = "install_native_place";

const WRAPPER_NAME: &str = "@anthropic-ai/claude-code";
const PLATFORM_PREFIX: &str = "claude-code-";
const WRAPPER_BIN: &str = "bin/claude.exe";
const DEST: &str = "claude.exe";
/// The name a staged copy starts with. A call's own staging file is `STAGING.<pid>.<count>`;
/// the bare name is what an earlier build left.
pub(crate) const STAGING: &str = ".claude.exe.place";

static STAGED: AtomicU64 = AtomicU64::new(0);
const BINARY: &str = "claude";

const ROWS: [(&str, &str); 6] = [
    ("aarch64-apple-darwin", "darwin-arm64"),
    ("x86_64-apple-darwin", "darwin-x64"),
    ("x86_64-unknown-linux-gnu", "linux-x64"),
    ("aarch64-unknown-linux-gnu", "linux-arm64"),
    ("x86_64-unknown-linux-musl", "linux-x64-musl"),
    ("aarch64-unknown-linux-musl", "linux-arm64-musl"),
];

/// The target triple of this host, the key into the platform table. A Unix host outside the
/// table reads as `unsupported`, which `place` refuses.
pub(crate) const HOST_TARGET: &str = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    "aarch64-apple-darwin"
} else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
    "x86_64-apple-darwin"
} else if cfg!(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
)) {
    "x86_64-unknown-linux-gnu"
} else if cfg!(all(
    target_os = "linux",
    target_arch = "aarch64",
    target_env = "gnu"
)) {
    "aarch64-unknown-linux-gnu"
} else if cfg!(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "musl"
)) {
    "x86_64-unknown-linux-musl"
} else if cfg!(all(
    target_os = "linux",
    target_arch = "aarch64",
    target_env = "musl"
)) {
    "aarch64-unknown-linux-musl"
} else {
    "unsupported"
};

pub(crate) struct Row {
    pub(crate) key: &'static str,
    pub(crate) binary: &'static str,
}

pub(crate) fn row(target: &str, translated: bool) -> Result<Row, &'static str> {
    let Some((_, key)) = ROWS.iter().find(|(triple, _)| *triple == target) else {
        return Err(PLATFORM);
    };
    if translated && target == "x86_64-apple-darwin" {
        return Err(TRANSLATED);
    }
    Ok(Row {
        key,
        binary: BINARY,
    })
}

#[derive(Deserialize)]
struct Bin {
    claude: String,
}

#[derive(Deserialize)]
struct Wrapper {
    name: String,
    version: String,
    bin: Bin,
    #[serde(rename = "optionalDependencies")]
    optional: HashMap<String, String>,
}

#[derive(Deserialize)]
struct Platform {
    name: String,
    version: String,
}

fn assert_component(name: &str) {
    assert!(
        !name.is_empty()
            && name != "."
            && name != ".."
            && !name.contains('/')
            && !name.contains('\0'),
        "path component {name:?} is not one plain name"
    );
}

/// What the walk expects at a name: a folder to step into or a file to read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wanted {
    Folder,
    File,
}

impl Wanted {
    fn kind(self) -> FileType {
        match self {
            Wanted::Folder => FileType::Directory,
            Wanted::File => FileType::RegularFile,
        }
    }

    fn flags(self) -> OFlags {
        let own = match self {
            Wanted::Folder => OFlags::DIRECTORY,
            Wanted::File => OFlags::NONBLOCK,
        };
        own | OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC
    }

    /// The code for a name that could not be looked at.
    fn unseen(self, errno: Errno) -> &'static str {
        match errno {
            Errno::NOENT => MISSING,
            Errno::NOTDIR if self == Wanted::Folder => MISSING,
            _ => KIND,
        }
    }
}

/// Opens `path` under `parent` only when it is what is wanted and not a link, looking
/// before opening so that a wrong kind is never opened.
fn open_as<P: Arg + Copy>(
    parent: impl AsFd,
    path: P,
    wanted: Wanted,
) -> Result<OwnedFd, &'static str> {
    let seen = rustix::fs::statat(parent.as_fd(), path, AtFlags::SYMLINK_NOFOLLOW)
        .map_err(|errno| wanted.unseen(errno))?;
    let kind = FileType::from_raw_mode(seen.st_mode);
    if kind != wanted.kind() {
        return Err(if kind == FileType::Symlink {
            LINK
        } else {
            KIND
        });
    }
    rustix::fs::openat(parent.as_fd(), path, wanted.flags(), Mode::empty()).map_err(|errno| {
        match errno {
            Errno::LOOP => LINK,
            Errno::NOENT => MISSING,
            _ => KIND,
        }
    })
}

pub(crate) fn open_root(path: &Path) -> Result<OwnedFd, &'static str> {
    open_as(rustix::fs::CWD, path, Wanted::Folder)
}

pub(crate) fn open_dir(parent: impl AsFd, name: &str) -> Result<OwnedFd, &'static str> {
    assert_component(name);
    open_as(parent, name, Wanted::Folder)
}

/// A regular file's handle and its length. The kind is read again from the handle, since
/// the name can change between the look and the open.
fn open_file(parent: impl AsFd, name: &str) -> Result<(File, u64), &'static str> {
    assert_component(name);
    let file = File::from(open_as(parent, name, Wanted::File)?);
    match file.metadata() {
        Ok(held) if held.is_file() => Ok((file, held.len())),
        _ => Err(KIND),
    }
}

fn read_manifest<T: for<'de> Deserialize<'de>>(folder: impl AsFd) -> Result<T, &'static str> {
    let fits = |length: u64| {
        if length <= MANIFEST_BYTES_MAX {
            Ok(())
        } else {
            Err(SIZE)
        }
    };
    let (manifest, listed) = open_file(folder, "package.json")?;
    fits(listed)?;
    let mut body = Vec::new();
    let read = manifest
        .take(MANIFEST_BYTES_MAX + 1)
        .read_to_end(&mut body)
        .map_err(|_| MANIFEST)?;
    fits(read as u64)?;
    serde_json::from_slice(&body).map_err(|_| MANIFEST)
}

fn check_manifests(wrapper: &Wrapper, platform: &Platform, key: &str) -> Result<(), &'static str> {
    let platform_name = format!("{WRAPPER_NAME}-{key}");
    let Some(optional) = wrapper.optional.get(&platform_name) else {
        return Err(MANIFEST);
    };
    if wrapper.version.is_empty() || platform.version.is_empty() || optional.is_empty() {
        return Err(MANIFEST);
    }
    if wrapper.name != WRAPPER_NAME
        || wrapper.bin.claude != WRAPPER_BIN
        || platform.name != platform_name
    {
        return Err(MISMATCH);
    }
    if wrapper.version != *optional || wrapper.version != platform.version {
        return Err(MISMATCH);
    }
    Ok(())
}

fn staging_name() -> String {
    let name = format!(
        "{STAGING}.{}.{}",
        std::process::id(),
        STAGED.fetch_add(1, Ordering::Relaxed)
    );
    assert_component(&name);
    name
}

/// False only when the system says no process has this number; a number it cannot ask
/// about counts as running.
fn is_alive(pid: u32) -> bool {
    let asked = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
        .map(rustix::process::test_kill_process);
    !matches!(asked, Some(Err(Errno::SRCH)))
}

fn sweep_staging(bin: &OwnedFd) -> Result<(), &'static str> {
    let entries = rustix::fs::Dir::read_from(bin).map_err(|_| PLACE)?;
    for entry in entries {
        let entry = entry.map_err(|_| PLACE)?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if name == STAGING {
            remove_if_there(bin, name)?;
            continue;
        }
        let Some(rest) = name
            .strip_prefix(STAGING)
            .and_then(|rest| rest.strip_prefix('.'))
        else {
            continue;
        };
        let Some((pid, count)) = rest.split_once('.') else {
            continue;
        };
        let (Ok(pid), Ok(_)) = (pid.parse::<u32>(), count.parse::<u64>()) else {
            continue;
        };
        if pid != std::process::id() && !is_alive(pid) {
            let _ = rustix::fs::unlinkat(bin, name, AtFlags::empty());
        }
    }
    Ok(())
}

/// A half made copy under its own name, removed on drop unless it took its place.
struct Staged<'a> {
    bin: &'a OwnedFd,
    name: String,
    placed: bool,
}

impl<'a> Staged<'a> {
    /// Claims a fresh staging name in `bin`, readable by the owner alone.
    fn create(bin: &'a OwnedFd) -> Result<(Self, File), &'static str> {
        let name = staging_name();
        remove_if_there(bin, &name)?;
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let fd = rustix::fs::openat(bin, name.as_str(), flags, Mode::RUSR | Mode::WUSR)
            .map_err(|_| PLACE)?;
        let staged = Staged {
            bin,
            name,
            placed: false,
        };
        Ok((staged, File::from(fd)))
    }

    /// Fills the copy, makes it durable and runnable, and renames it over the placeholder.
    fn fill_and_place(mut self, mut copy: File, source: File) -> Result<(), &'static str> {
        let mut bounded = source.take(NATIVE_BYTES_MAX + 1);
        let length = std::io::copy(&mut bounded, &mut copy).map_err(|_| PLACE)?;
        if !(PLACEHOLDER_BYTES_MAX + 1..=NATIVE_BYTES_MAX).contains(&length) {
            return Err(SIZE);
        }
        copy.sync_all().map_err(|_| PLACE)?;
        rustix::fs::fchmod(&copy, Mode::from_raw_mode(0o755)).map_err(|_| PLACE)?;
        rustix::fs::renameat(self.bin, self.name.as_str(), self.bin, DEST).map_err(|_| PLACE)?;
        self.placed = true;
        Ok(())
    }
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        if !self.placed {
            let _ = rustix::fs::unlinkat(self.bin, self.name.as_str(), AtFlags::empty());
        }
    }
}

fn remove_if_there(folder: &OwnedFd, name: &str) -> Result<(), &'static str> {
    match rustix::fs::unlinkat(folder, name, AtFlags::empty()) {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(_) => Err(PLACE),
    }
}

fn write_binary(bin: &OwnedFd, source: File) -> Result<(), &'static str> {
    sweep_staging(bin)?;
    let (staged, copy) = Staged::create(bin)?;
    staged.fill_and_place(copy, source)
}

/// Copies the Claude Code platform binary over the wrapper's `bin/claude.exe` placeholder in
/// the npm prefix under `state_root`, the one job of the wrapper's install script, which never
/// runs. The walk opens each folder by a fixed name with no link followed.
///
/// # Errors
///
/// A code of `install_native_*`: `platform` and `translated` for a host with no row,
/// `missing`, `link`, `kind`, `size`, `manifest` and `mismatch` for a tree that fails a check,
/// and `place` when writing fails. A refusal places nothing.
pub(crate) fn place(state_root: &Path, target: &str, translated: bool) -> Result<(), &'static str> {
    let found = row(target, translated)?;
    let mut folder = open_root(state_root)?;
    for name in [
        "setup",
        "harnesses",
        "lib",
        "node_modules",
        "@anthropic-ai",
        "claude-code",
    ] {
        folder = open_dir(&folder, name)?;
    }
    let wrapper_folder = folder;
    let bin = open_dir(&wrapper_folder, "bin")?;
    let mut platform_folder = wrapper_folder.try_clone().map_err(|_| PLACE)?;
    for name in ["node_modules", "@anthropic-ai"] {
        platform_folder = open_dir(&platform_folder, name)?;
    }
    let platform_folder = open_dir(&platform_folder, &format!("{PLATFORM_PREFIX}{}", found.key))?;
    let wrapper: Wrapper = read_manifest(&wrapper_folder)?;
    let platform: Platform = read_manifest(&platform_folder)?;
    check_manifests(&wrapper, &platform, found.key)?;
    let (source, size) = open_file(&platform_folder, found.binary)?;
    if size <= PLACEHOLDER_BYTES_MAX || size > NATIVE_BYTES_MAX {
        return Err(SIZE);
    }
    write_binary(&bin, source)
}

#[cfg(test)]
mod tests;
