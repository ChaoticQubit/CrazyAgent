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

fn open_dir_at<P: Arg + Copy>(parent: impl AsFd, path: P) -> Result<OwnedFd, &'static str> {
    let found = match rustix::fs::statat(parent.as_fd(), path, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(found) => found,
        Err(Errno::NOENT | Errno::NOTDIR) => return Err(MISSING),
        Err(_) => return Err(KIND),
    };
    match FileType::from_raw_mode(found.st_mode) {
        FileType::Symlink => return Err(LINK),
        FileType::Directory => {}
        _ => return Err(KIND),
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    match rustix::fs::openat(parent.as_fd(), path, flags, Mode::empty()) {
        Ok(fd) => Ok(fd),
        Err(Errno::LOOP) => Err(LINK),
        Err(Errno::NOENT) => Err(MISSING),
        Err(_) => Err(KIND),
    }
}

pub(crate) fn open_root(path: &Path) -> Result<OwnedFd, &'static str> {
    open_dir_at(rustix::fs::CWD, path)
}

pub(crate) fn open_dir(parent: impl AsFd, name: &str) -> Result<OwnedFd, &'static str> {
    assert_component(name);
    open_dir_at(parent, name)
}

fn open_file(parent: impl AsFd, name: &str) -> Result<(File, u64), &'static str> {
    assert_component(name);
    let found = match rustix::fs::statat(parent.as_fd(), name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(found) => found,
        Err(Errno::NOENT) => return Err(MISSING),
        Err(_) => return Err(KIND),
    };
    match FileType::from_raw_mode(found.st_mode) {
        FileType::Symlink => return Err(LINK),
        FileType::RegularFile => {}
        _ => return Err(KIND),
    }
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let fd = match rustix::fs::openat(parent.as_fd(), name, flags, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::LOOP) => return Err(LINK),
        Err(Errno::NOENT) => return Err(MISSING),
        Err(_) => return Err(KIND),
    };
    let opened = rustix::fs::fstat(&fd).map_err(|_| KIND)?;
    if FileType::from_raw_mode(opened.st_mode) != FileType::RegularFile {
        return Err(KIND);
    }
    let size = u64::try_from(opened.st_size).map_err(|_| SIZE)?;
    Ok((File::from(fd), size))
}

fn read_manifest<T: for<'de> Deserialize<'de>>(folder: impl AsFd) -> Result<T, &'static str> {
    let (file, size) = open_file(folder, "package.json")?;
    if size > MANIFEST_BYTES_MAX {
        return Err(SIZE);
    }
    let mut bytes = Vec::new();
    file.take(MANIFEST_BYTES_MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| MANIFEST)?;
    if bytes.len() as u64 > MANIFEST_BYTES_MAX {
        return Err(SIZE);
    }
    serde_json::from_slice(&bytes).map_err(|_| MANIFEST)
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

fn is_alive(pid: u32) -> bool {
    let Some(pid) = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    else {
        return true;
    };
    !matches!(rustix::process::test_kill_process(pid), Err(Errno::SRCH))
}

fn sweep_staging(bin: &OwnedFd) -> Result<(), &'static str> {
    let entries = rustix::fs::Dir::read_from(bin).map_err(|_| PLACE)?;
    for entry in entries {
        let entry = entry.map_err(|_| PLACE)?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if name == STAGING {
            match rustix::fs::unlinkat(bin, name, AtFlags::empty()) {
                Ok(()) | Err(Errno::NOENT) => {}
                Err(_) => return Err(PLACE),
            }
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

fn write_binary(bin: &OwnedFd, source: File) -> Result<(), &'static str> {
    sweep_staging(bin)?;
    let staging = staging_name();
    match rustix::fs::unlinkat(bin, staging.as_str(), AtFlags::empty()) {
        Ok(()) | Err(Errno::NOENT) => {}
        Err(_) => return Err(PLACE),
    }
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = rustix::fs::openat(bin, staging.as_str(), flags, Mode::from_raw_mode(0o600))
        .map_err(|_| PLACE)?;
    let written = copy_and_rename(bin, &staging, File::from(fd), source);
    if written.is_err() {
        let _ = rustix::fs::unlinkat(bin, staging.as_str(), AtFlags::empty());
    }
    written
}

fn copy_and_rename(
    bin: &OwnedFd,
    staging: &str,
    mut dest: File,
    source: File,
) -> Result<(), &'static str> {
    let copied =
        std::io::copy(&mut source.take(NATIVE_BYTES_MAX + 1), &mut dest).map_err(|_| PLACE)?;
    if copied > NATIVE_BYTES_MAX || copied <= PLACEHOLDER_BYTES_MAX {
        return Err(SIZE);
    }
    assert!(copied <= NATIVE_BYTES_MAX);
    dest.sync_all().map_err(|_| PLACE)?;
    rustix::fs::fchmod(&dest, Mode::from_raw_mode(0o755)).map_err(|_| PLACE)?;
    rustix::fs::renameat(bin, staging, bin, DEST).map_err(|_| PLACE)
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
