use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

#[cfg(test)]
mod tests;

/// The leaf of the 2.5 state root in the vendor folder, named after the host daemon.
const STATE_LEAF: &str = "host";

/// The variable that names the folder the vendor folder is built under.
const BASE_VARIABLE: &str = if cfg!(windows) {
    "LOCALAPPDATA"
} else {
    "HOME"
};

/// The two vendor folders the 2.5 state root and the 2.4.4 root can share: the one under the
/// base folder and the one under an absolute `XDG_DATA_HOME` on Linux, else the same.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VendorFolders {
    pub home: PathBuf,
    pub data: PathBuf,
}

impl VendorFolders {
    /// The 2.5 state root. Output: `<data vendor>/host`.
    pub fn state_root(&self) -> PathBuf {
        self.data.join(STATE_LEAF)
    }
}

/// Whether a path is absolute and climbs through no `..` part. Input: the path. Output: the
/// answer.
pub fn plain_absolute(path: &Path) -> bool {
    path.is_absolute()
        && path
            .components()
            .all(|part| !matches!(part, Component::CurDir | Component::ParentDir))
}

/// A variable's value as a path when it is nonempty and absolute; an absolute value that
/// holds a `.` or `..` part refuses, so no root is dropped or compared with a climb in it.
/// Inputs: the lookup and the name. Output: the path, if any, or `layout_base_missing`.
pub fn absolute_value(
    var: &impl Fn(&str) -> Option<OsString>,
    name: &str,
) -> Result<Option<PathBuf>, &'static str> {
    match var(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        Some(path) if !plain_absolute(&path) => Err("layout_base_missing"),
        found => Ok(found),
    }
}

/// The vendor folder under a base folder. Input: the base folder. Output: the vendor folder.
fn vendor_in(base: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        base.join("Library")
            .join("Application Support")
            .join("CrazyAgent")
    } else if cfg!(windows) {
        base.join("CrazyAgent")
    } else {
        base.join(".local").join("share").join("crazyagent")
    }
}

/// The Linux vendor folder under an absolute `XDG_DATA_HOME`, none elsewhere.
/// Input: the lookup. Output: the folder, if any, or `layout_base_missing`.
fn data_vendor(var: &impl Fn(&str) -> Option<OsString>) -> Result<Option<PathBuf>, &'static str> {
    if cfg!(any(target_os = "macos", windows)) {
        return Ok(None);
    }
    Ok(absolute_value(var, "XDG_DATA_HOME")?.map(|data| data.join("crazyagent")))
}

/// Resolves both vendor folders from an environment lookup; `CRAZYAGENT_HOME` is not read,
/// as it names the 2.4.4 root only. Input: the lookup. Output: the folders, or
/// `layout_base_missing` when the base is missing, relative or holds a `.` or `..` part.
pub fn vendor_folders_from(
    var: impl Fn(&str) -> Option<OsString>,
) -> Result<VendorFolders, &'static str> {
    let base = var(BASE_VARIABLE)
        .map(PathBuf::from)
        .filter(|base| plain_absolute(base))
        .ok_or("layout_base_missing")?;
    let home = vendor_in(&base);
    let data = data_vendor(&var)?.unwrap_or_else(|| home.clone());
    Ok(VendorFolders { home, data })
}

/// The 2.5 host data folder from the process environment; see [`host_data_root_from`].
pub fn host_data_root() -> Option<PathBuf> {
    host_data_root_from(|name| std::env::var_os(name))
}

/// The 2.5 host data folder: `~/Library/Application Support/CrazyAgent/host` on macOS,
/// `${XDG_DATA_HOME:-~/.local/share}/crazyagent/host` on Linux and
/// `%LOCALAPPDATA%\CrazyAgent\host` on Windows. Input: an environment lookup.
/// Output: the folder, or None without a usable base.
pub fn host_data_root_from(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    vendor_folders_from(var)
        .ok()
        .map(|folders| folders.state_root())
}
