use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use kernel_common::names::ENGINE_DATABASE;
use kernel_processes::finding::{FindingHooks, FindingSeed};
use kernel_sandbox::access::AccessHooks;
use kernel_sandbox::engine_root::EngineRoot;
use kernel_sandbox::error::{SandboxError, invalid};
use kernel_sandbox::net::SandboxNetwork;
use kernel_sandbox::profile::installed::InstalledSandbox;
use kernel_sandbox::profile::{ProfileHooks, ProjectSandbox};
use kernel_sandbox::settings::{LinuxStrict, LinuxSupervisor};
use kernel_sandbox::toolchains::ToolchainHooks;

#[cfg(test)]
mod tests;

/// The most retained 2.4.4 roots a layout keeps out: the override plus at most two platform
/// defaults, within the kernel's own bound.
#[cfg_attr(not(test), expect(dead_code))]
const RETAINED_MAX: usize = 4;

/// The leaf of the private folder that holds each agent's installed sandbox profile.
#[cfg_attr(not(test), expect(dead_code))]
const PROFILES_FOLDER: &str = "sandbox-profiles";

/// The leaf of the folder that holds each run's agent home and agent temp folder.
#[cfg_attr(not(test), expect(dead_code))]
const AGENTS_FOLDER: &str = "agents";

/// The leaf of a run's agent temp folder inside its run folder.
#[cfg_attr(not(test), expect(dead_code))]
const RUN_TMP: &str = "tmp";

/// The leaf of a run's agent home inside its run folder.
#[cfg(unix)]
#[cfg_attr(not(test), expect(dead_code))]
const RUN_HOME: &str = "home";

/// The leaf of the 2.5 state root in the vendor folder, named after the host daemon.
#[cfg_attr(not(test), expect(dead_code))]
const STATE_LEAF: &str = "host";

/// The leaf of the 2.4.4 root in the vendor folder, kept out of every agent sandbox.
#[cfg_attr(not(test), expect(dead_code))]
const LEGACY_LEAF: &str = "engine";

/// The variable that overrides the 2.4.4 root; the 2.5 host never reads it as its own.
#[cfg_attr(not(test), expect(dead_code))]
const LEGACY_OVERRIDE: &str = "CRAZYAGENT_HOME";

/// The variable that names the folder the vendor folder is built under.
#[cfg_attr(not(test), expect(dead_code))]
const BASE_VARIABLE: &str = if cfg!(windows) {
    "LOCALAPPDATA"
} else {
    "HOME"
};

/// The project state folder's leaf in a project, the name 2.4.4 already uses there.
#[cfg_attr(not(test), expect(dead_code))]
const PROJECT_STATE: &str = kernel_common::names::CRAZYAGENT_DIRECTORY;

/// The entry the host writes in each agent home at a launch.
#[cfg_attr(not(test), expect(dead_code))]
const LAUNCH_STATE: &str = "host-launch";

/// The lock the host holds in each agent home during a launch.
#[cfg_attr(not(test), expect(dead_code))]
const LAUNCH_LOCK: &str = "host-launch.lock";

/// The most run folders the agents folder may hold when a short temp folder is matched to
/// its run: past it the removal refuses, as no host keeps that many runs.
#[cfg(unix)]
#[cfg_attr(not(test), expect(dead_code))]
const AGENT_RUNS_MAX: usize = 65_536;

/// The deepest folder below an agent home entry that a removal walks into; past it the
/// removal refuses with [`HOME_WALK_TOO_DEEP`].
#[cfg(unix)]
#[cfg_attr(not(test), expect(dead_code))]
const HOME_DEPTH_MAX: usize = 64;

/// The most names one removal walk lists across all its folders; past it the removal
/// refuses with [`HOME_WALK_TOO_LONG`].
#[cfg(unix)]
#[cfg_attr(not(test), expect(dead_code))]
const HOME_WALK_NAMES_MAX: usize = 1 << 20;

/// The refusal of a removal walk past [`HOME_DEPTH_MAX`] folders deep.
#[cfg(unix)]
#[cfg_attr(not(test), expect(dead_code))]
const HOME_WALK_TOO_DEEP: &str = "host_home_walk_over_depth_max";

/// The refusal of a short temp match past [`AGENT_RUNS_MAX`] run folders.
#[cfg(unix)]
#[cfg_attr(not(test), expect(dead_code))]
const AGENT_RUNS_TOO_MANY: &str = "host_agent_runs_over_max";

/// The refusal of a removal walk that listed more than [`HOME_WALK_NAMES_MAX`] names.
#[cfg(unix)]
#[cfg_attr(not(test), expect(dead_code))]
const HOME_WALK_TOO_LONG: &str = "host_home_walk_over_names_max";

/// The reparse point attribute of a Windows file, set on a link or a junction.
#[cfg(windows)]
#[cfg_attr(not(test), expect(dead_code))]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// Where the 2.5 host keeps its state and which 2.4.4 roots it keeps out of every agent
/// sandbox. Built from an environment lookup, never from a disk read.
#[cfg_attr(not(test), expect(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HostLayout {
    state_root: PathBuf,
    profiles: PathBuf,
    agents: PathBuf,
    retained: Vec<PathBuf>,
}

impl HostLayout {
    /// Resolves the state root and the retained 2.4.4 roots from an environment lookup; a
    /// base, 2.4.4 override or data folder that holds a `.` or `..` part refuses.
    /// Input: the lookup. Output: the layout, or `layout_base_missing` or
    /// `layout_state_in_retained`.
    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn from_env(var: impl Fn(&str) -> Option<OsString>) -> Result<Self, &'static str> {
        let base = var(BASE_VARIABLE)
            .map(PathBuf::from)
            .filter(|base| plain_absolute(base))
            .ok_or("layout_base_missing")?;
        let home_vendor = vendor_in(&base);
        let data_vendor = data_vendor(&var)?.unwrap_or_else(|| home_vendor.clone());
        let state_root = data_vendor.join(STATE_LEAF);
        let mut retained: Vec<PathBuf> = Vec::new();
        let candidates = [
            absolute_value(&var, LEGACY_OVERRIDE)?,
            Some(data_vendor.join(LEGACY_LEAF)),
            Some(home_vendor.join(LEGACY_LEAF)),
        ];
        for root in candidates.into_iter().flatten() {
            if !retained.iter().any(|kept| same_path(kept, &root)) {
                retained.push(root);
            }
        }
        assert!(!retained.is_empty() && retained.len() <= RETAINED_MAX);
        if retained
            .iter()
            .any(|root| holds(root, &state_root) || holds(&state_root, root))
        {
            return Err("layout_state_in_retained");
        }
        assert!(plain_absolute(&state_root));
        Ok(Self {
            profiles: state_root.join(PROFILES_FOLDER),
            agents: state_root.join(AGENTS_FOLDER),
            state_root,
            retained,
        })
    }

    /// The layout of this process's own environment, read once at host start.
    /// Output: the layout, or the `from_env` refusal.
    #[expect(dead_code)]
    pub(crate) fn current() -> Result<Self, &'static str> {
        Self::from_env(|name| std::env::var_os(name))
    }

    /// The 2.5 state root. Output: the folder.
    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn state_root(&self) -> &Path {
        &self.state_root
    }

    /// The private folder each installed profile sits directly in. Output: the folder.
    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn profiles(&self) -> &Path {
        &self.profiles
    }

    /// The folder each run's agent home and agent temp folder sit under. Output: the folder.
    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn agents(&self) -> &Path {
        &self.agents
    }

    /// The retained 2.4.4 roots, at most [`RETAINED_MAX`]. Output: the roots.
    #[cfg_attr(not(test), expect(dead_code))]
    fn retained(&self) -> &[PathBuf] {
        assert!(self.retained.len() <= RETAINED_MAX);
        &self.retained
    }

    /// The folders `prepare` makes and judges, the state root first. Output: the folders.
    #[cfg_attr(not(test), expect(dead_code))]
    fn host_folders(&self) -> Vec<PathBuf> {
        let mut folders = vec![
            self.state_root.clone(),
            self.profiles.clone(),
            self.agents.clone(),
        ];
        folders.extend(
            cfg!(windows).then(|| self.state_root.join(kernel_sandbox::windows::GRANTS_FOLDER)),
        );
        folders
    }

    /// Makes the state root and the host folders private, refusing any existing one that is a
    /// link, not a folder, or shared. Output: done, or `layout_folder_unsafe`.
    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn prepare(&self) -> Result<(), &'static str> {
        let unsafe_folder = |_| "layout_folder_unsafe";
        let folders = self.host_folders();
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
            .recursive(true)
            .create(&self.state_root)
            .map_err(unsafe_folder)?;
        builder.recursive(false);
        for folder in &folders[1..] {
            match builder.create(folder) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(unsafe_folder(error)),
            }
        }
        for folder in &folders {
            if !private_folder(folder).map_err(unsafe_folder)? {
                return Err("layout_folder_unsafe");
            }
        }
        Ok(())
    }
}

/// The vendor folder the 2.5 state root and the 2.4.4 root share under the base folder.
/// Input: the base folder. Output: the vendor folder.
#[cfg_attr(not(test), expect(dead_code))]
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
#[cfg_attr(not(test), expect(dead_code))]
fn data_vendor(var: &impl Fn(&str) -> Option<OsString>) -> Result<Option<PathBuf>, &'static str> {
    if cfg!(any(target_os = "macos", windows)) {
        return Ok(None);
    }
    Ok(absolute_value(var, "XDG_DATA_HOME")?.map(|data| data.join("crazyagent")))
}

/// A variable's value as a path when it is nonempty and absolute; an absolute value that
/// holds a `.` or `..` part refuses, so no root is dropped or compared with a climb in it.
/// Inputs: the lookup and the name. Output: the path, if any, or `layout_base_missing`.
#[cfg_attr(not(test), expect(dead_code))]
fn absolute_value(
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

/// Whether a path is absolute and climbs through no `..` part. Input: the path. Output: the
/// answer.
#[cfg_attr(not(test), expect(dead_code))]
fn plain_absolute(path: &Path) -> bool {
    path.is_absolute()
        && path
            .components()
            .all(|part| !matches!(part, Component::CurDir | Component::ParentDir))
}

/// A path's parts in their native form, so two different native names never compare equal;
/// on Windows a part that is valid Unicode is folded to lower case, and any other part is
/// kept as it is. Input: the path. Output: the parts.
#[cfg_attr(not(test), expect(dead_code))]
fn compared_parts(path: &Path) -> Vec<OsString> {
    path.components()
        .map(|part| match part.as_os_str().to_str() {
            Some(text) if cfg!(windows) => OsString::from(text.to_lowercase()),
            _ => part.as_os_str().to_os_string(),
        })
        .collect()
}

/// Whether two paths name the same place part by part. Inputs: the paths. Output: the answer.
#[cfg_attr(not(test), expect(dead_code))]
fn same_path(left: &Path, right: &Path) -> bool {
    compared_parts(left) == compared_parts(right)
}

/// Whether a root is a path or lies above it, part by part. Inputs: the root and the path.
/// Output: the answer.
#[cfg_attr(not(test), expect(dead_code))]
fn holds(root: &Path, path: &Path) -> bool {
    let (root, path) = (compared_parts(root), compared_parts(path));
    path.len() >= root.len() && path[..root.len()] == root[..]
}

/// Whether a folder is a real folder no other user can reach: not a link, and on Unix owned
/// by this process's user with no group or other bits, on Windows no reparse point.
/// Input: the folder. Output: the answer, or the read error.
#[cfg_attr(not(test), expect(dead_code))]
fn private_folder(folder: &Path) -> io::Result<bool> {
    let metadata = fs::symlink_metadata(folder)?;
    let kind = metadata.file_type();
    if kind.is_symlink() || !kind.is_dir() {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(metadata.uid() == rustix::process::geteuid().as_raw() && metadata.mode() & 0o077 == 0)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        Ok(metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
    }
}

/// The layout the hooks read in production, set once at host start ([`record_host_layout`]).
#[cfg_attr(not(test), expect(dead_code))]
static RECORDED: OnceLock<HostLayout> = OnceLock::new();

/// Records the layout every hook reads for the rest of the process, once, at host start
/// after `prepare`. Input: the layout. Output: the recorded layout. Recording a different
/// layout later is a bug.
#[expect(dead_code)]
pub(crate) fn record_host_layout(layout: HostLayout) -> &'static HostLayout {
    record_in(&RECORDED, layout)
}

/// Records a layout in a cell once; a second, different layout asserts. Inputs: the cell
/// and the layout. Output: the layout the cell keeps.
#[cfg_attr(not(test), expect(dead_code))]
fn record_in(cell: &OnceLock<HostLayout>, layout: HostLayout) -> &HostLayout {
    let kept = cell.get_or_init(|| layout.clone());
    assert_eq!(*kept, layout, "one host layout per process");
    kept
}

#[cfg(test)]
thread_local! {
    static OVERRIDE: std::cell::RefCell<Option<HostLayout>> = const { std::cell::RefCell::new(None) };
}

/// A row's layout for the hooks on this thread while the scope lives; dropping it restores
/// the layout the thread had before.
#[cfg(test)]
pub(crate) struct LayoutScope {
    previous: Option<HostLayout>,
}

#[cfg(test)]
impl LayoutScope {
    /// Points this thread's hooks at a fixture layout until the scope drops.
    /// Input: the layout. Output: the scope.
    pub(crate) fn enter(layout: &HostLayout) -> LayoutScope {
        let previous = OVERRIDE.with(|slot| slot.borrow_mut().replace(layout.clone()));
        LayoutScope { previous }
    }
}

#[cfg(test)]
impl Drop for LayoutScope {
    /// Restores this thread's layout from before the scope.
    fn drop(&mut self) {
        let previous = self.previous.take();
        OVERRIDE.with(|slot| *slot.borrow_mut() = previous);
    }
}

/// The layout the hooks see: a row's override on this thread, else the recorded one.
/// Output: the layout, or none when neither is set, which every hook treats as a refusal.
#[cfg_attr(not(test), expect(dead_code))]
fn hook_layout() -> Option<HostLayout> {
    #[cfg(test)]
    if let Some(layout) = OVERRIDE.with(|slot| slot.borrow().clone()) {
        return Some(layout);
    }
    RECORDED.get().cloned()
}

/// The absolute git an agent's own `git` runs, filled once by the agent launch before its
/// first agent starts; [`host_sandboxed_git`] is its only reader.
#[cfg(unix)]
#[cfg_attr(not(test), expect(dead_code))]
pub(crate) static SANDBOXED_GIT: OnceLock<PathBuf> = OnceLock::new();

/// Refuses, before any build and without a disk read, a profile not directly in the
/// layout's profiles folder or an agent folder not strictly below its agents folder.
/// Inputs: the layout, the profile and the agent folders. Output: done, or the refusal code.
#[cfg_attr(not(test), expect(dead_code))]
fn refuse_outside(
    layout: &HostLayout,
    profile: &Path,
    agent_home: &Path,
    agent_tmp: &Path,
) -> Result<(), &'static str> {
    let profile_inside = plain_absolute(profile)
        && profile.file_name().is_some()
        && profile.parent() == Some(layout.profiles());
    if !profile_inside {
        return Err("layout_profile_outside");
    }
    for folder in [agent_home, agent_tmp] {
        if !plain_absolute(folder)
            || !folder.starts_with(layout.agents())
            || folder == layout.agents()
        {
            return Err("layout_agent_outside");
        }
    }
    Ok(())
}

/// Builds one agent's installed sandbox: refuses a profile or agent folder outside the
/// layout, checks the hooks see the same layout, then guards the 2.5 store and each
/// retained root, confines to the worktree, on Unix adds the agent's short temp folder, and
/// installs the profile. Inputs: the layout and the launch's folders and choices. Output:
/// the installed sandbox, or the refusal.
#[cfg_attr(not(test), expect(dead_code))]
#[expect(clippy::too_many_arguments)]
pub(crate) fn agent_sandbox(
    layout: &HostLayout,
    project_root: &Path,
    worktree: &Path,
    agent_home: &Path,
    agent_tmp: &Path,
    network: SandboxNetwork,
    profile: &Path,
    calls: LinuxSupervisor,
    strict: LinuxStrict,
) -> Result<InstalledSandbox, SandboxError> {
    refuse_outside(layout, profile, agent_home, agent_tmp).map_err(invalid)?;
    assert_eq!(
        hook_layout().as_ref(),
        Some(layout),
        "the hooks read the layout given"
    );
    let engine = EngineRoot::of_database(&layout.state_root.join(ENGINE_DATABASE))?;
    let mut sandbox =
        ProjectSandbox::new(&HOST_HOOKS, project_root, agent_home, agent_tmp, network)?
            .guard_engine(&engine)?;
    for root in layout.retained() {
        sandbox = sandbox.guard_retained(root)?;
    }
    let sandbox = sandbox.confine_to_worktree(worktree)?;
    #[cfg(unix)]
    let sandbox = sandbox.allow_scratch(&kernel_sandbox::toolchains::make_tmp(
        HOST_HOOKS.toolchain,
        agent_home,
    )?)?;
    InstalledSandbox::install(sandbox, profile, calls, strict)
}

/// The finding seed of the host: its hooks and its state root as the data folder.
/// Input: the layout. Output: the seed.
#[cfg_attr(not(test), expect(dead_code))]
pub(crate) fn host_finding_seed(layout: &HostLayout) -> FindingSeed {
    FindingSeed {
        hooks: HOST_FINDING_HOOKS,
        layout_root: Some(layout.state_root.clone()),
        harness_locations: Vec::new(),
    }
}

/// Whether a path lies in a run's agent temp folder of a layout or in an agent's short temp
/// folder. Inputs: the layout and the path. Output: the answer.
#[cfg_attr(not(test), expect(dead_code))]
fn in_agent_tmp_in(layout: &HostLayout, path: &Path) -> bool {
    kernel_sandbox::toolchains::in_agent_tmp(path)
        || path.strip_prefix(layout.agents()).is_ok_and(|rest| {
            let mut parts = rest.components();
            parts.next().is_some() && parts.next().is_some_and(|part| part.as_os_str() == RUN_TMP)
        })
}

/// Whether a path lies in an agent temp folder, true when no layout is set.
/// Input: the path. Output: the answer.
#[cfg_attr(not(test), expect(dead_code))]
fn in_agent_tmp(path: &Path) -> bool {
    hook_layout().is_none_or(|layout| in_agent_tmp_in(&layout, path))
}

/// Whether a canonical folder is the short temp folder of a run's agent home in the layout,
/// hashed from the layout's own spelling of that home, the form the launch passes. Inputs:
/// the layout and the folder. Output: the answer, or a refusal past [`AGENT_RUNS_MAX`] runs.
#[cfg(unix)]
#[cfg_attr(not(test), expect(dead_code))]
fn is_run_short_tmp(layout: &HostLayout, found: &Path) -> io::Result<bool> {
    use kernel_sandbox::toolchains::{TMP_PARENT, in_agent_tmp, tmp_path};
    if found.parent() != Some(Path::new(TMP_PARENT)) || !in_agent_tmp(found) {
        return Ok(false);
    }
    for (count, entry) in fs::read_dir(layout.agents())?.enumerate() {
        if count >= AGENT_RUNS_MAX {
            return Err(io::Error::other(AGENT_RUNS_TOO_MANY));
        }
        let run = layout.agents().join(entry?.file_name());
        if fs::symlink_metadata(&run).is_ok_and(|metadata| metadata.is_dir())
            && tmp_path(&run.join(RUN_HOME)) == found
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Removes an agent folder tree after its links are read: one below the layout's agents
/// folder, or exactly the short temp folder of a run's agent home present there; any other
/// is refused. Inputs: the layout and the folder. Output: done, or the error.
#[cfg_attr(not(test), expect(dead_code))]
fn remove_agent_tree_in(layout: &HostLayout, folder: &Path) -> io::Result<()> {
    let found = match kernel_sandbox::paths::canonical(folder) {
        Ok(found) => found,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let agents = kernel_sandbox::paths::canonical(layout.agents())?;
    let below_agents = found
        .strip_prefix(&agents)
        .is_ok_and(|rest| rest.components().next().is_some());
    #[cfg(unix)]
    let accepted = below_agents || is_run_short_tmp(layout, &found)?;
    #[cfg(not(unix))]
    let accepted = below_agents;
    if !accepted {
        return Err(io::Error::other("host_agent_tree_outside"));
    }
    fs::remove_dir_all(&found)
}

/// Removes a run's agent folder tree, refusing when no layout is set. Input: the folder.
/// Output: done, or the error.
#[cfg_attr(not(test), expect(dead_code))]
fn remove_agent_tree(folder: &Path) -> io::Result<()> {
    let layout = hook_layout().ok_or_else(|| io::Error::other("host_layout_unset"))?;
    remove_agent_tree_in(&layout, folder)
}

/// The canonical path of the folder an open handle names. Input: the handle. Output: the
/// path, or the error.
#[cfg(unix)]
#[cfg_attr(not(test), expect(dead_code))]
fn handle_path(folder: std::os::fd::BorrowedFd<'_>) -> io::Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let named = rustix::fs::getpath(folder)?;
        Ok(PathBuf::from(std::ffi::OsStr::from_bytes(named.to_bytes())))
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        fs::read_link(format!("/proc/self/fd/{}", folder.as_raw_fd()))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = folder;
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Removes one entry of an agent home with all it holds, each step relative to an open
/// folder handle and none following a link, so a planted link goes as that link. Inputs:
/// the parent handle, the entry, its depth below the home entry and the names the walk may
/// still list. Output: done, or the refusal: [`HOME_WALK_TOO_LONG`] or [`HOME_WALK_TOO_DEEP`]
/// past a bound, otherwise none, for the caller to name.
#[cfg(unix)]
#[cfg_attr(not(test), expect(dead_code))]
fn remove_below(
    parent: std::os::fd::BorrowedFd<'_>,
    name: &std::ffi::CStr,
    depth: usize,
    left: &mut usize,
) -> Result<(), Option<&'static str>> {
    use rustix::fs::{AtFlags, FileType, Mode, OFlags};
    use rustix::io::Errno;
    use std::os::fd::AsFd;
    assert!(
        !name.to_bytes().is_empty() && !name.to_bytes().contains(&b'/'),
        "one plain entry name"
    );
    if depth > HOME_DEPTH_MAX {
        return Err(Some(HOME_WALK_TOO_DEEP));
    }
    let found = match rustix::fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => return Ok(()),
        Err(_) => return Err(None),
        Ok(found) => found,
    };
    if FileType::from_raw_mode(found.st_mode) != FileType::Directory {
        return match rustix::fs::unlinkat(parent, name, AtFlags::empty()) {
            Ok(()) | Err(Errno::NOENT) => Ok(()),
            Err(_) => Err(None),
        };
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let folder = rustix::fs::openat(parent, name, flags, Mode::empty()).map_err(|_| None)?;
    let mut names = Vec::new();
    for entry in rustix::fs::Dir::read_from(&folder).map_err(|_| None)? {
        let entry = entry.map_err(|_| None)?;
        let entry_name = entry.file_name();
        if entry_name == c"." || entry_name == c".." {
            continue;
        }
        *left = left.checked_sub(1).ok_or(Some(HOME_WALK_TOO_LONG))?;
        names.push(entry_name.to_owned());
    }
    for entry_name in &names {
        remove_below(folder.as_fd(), entry_name, depth + 1, left)?;
    }
    match rustix::fs::unlinkat(parent, name, AtFlags::REMOVEDIR) {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(_) => Err(None),
    }
}

/// Removes one entry of an agent home inside the layout's agents folder, never following a
/// link. Inputs: the layout, the open home, the entry and the fallback code. Output: done,
/// or the refusal code.
#[cfg(unix)]
#[cfg_attr(not(test), expect(dead_code))]
fn remove_home_entry_in(
    layout: &HostLayout,
    home: std::os::fd::BorrowedFd<'_>,
    entry: &str,
    code: &'static str,
) -> Result<(), &'static str> {
    let at = handle_path(home).map_err(|_| code)?;
    let agents = kernel_sandbox::paths::canonical(layout.agents()).map_err(|_| code)?;
    if !at
        .strip_prefix(&agents)
        .is_ok_and(|rest| rest.components().next().is_some())
    {
        return Err(code);
    }
    if entry.is_empty() || entry == "." || entry == ".." || entry.contains('/') {
        return Err(code);
    }
    let name = std::ffi::CString::new(entry).map_err(|_| code)?;
    let mut left = HOME_WALK_NAMES_MAX;
    remove_below(home, &name, 0, &mut left).map_err(|refusal| refusal.unwrap_or(code))
}

/// Removes one entry of an agent's cargo home, refusing when no layout is set. Inputs: the
/// open home, the entry and the fallback code. Output: done, or the refusal code.
#[cfg(unix)]
#[cfg_attr(not(test), expect(dead_code))]
fn remove_home_entry(
    home: std::os::fd::BorrowedFd<'_>,
    entry: &str,
    code: &'static str,
) -> Result<(), &'static str> {
    let layout = hook_layout().ok_or("host_layout_unset")?;
    remove_home_entry_in(&layout, home, entry, code)
}

/// The Windows grants folder of a layout, which `prepare` made. Input: the layout.
/// Output: the folder, or the refusal.
#[cfg(target_os = "windows")]
#[cfg_attr(not(test), expect(dead_code))]
fn grants_folder_in(layout: &HostLayout) -> Result<PathBuf, SandboxError> {
    Ok(layout
        .state_root
        .join(kernel_sandbox::windows::GRANTS_FOLDER))
}

/// The Windows grants folder, refused when no layout is set. Output: the folder, or the
/// refusal.
#[cfg(target_os = "windows")]
#[cfg_attr(not(test), expect(dead_code))]
fn grants_folder() -> Result<PathBuf, SandboxError> {
    let layout =
        hook_layout().ok_or_else(|| SandboxError::Unavailable("host_layout_unset".into()))?;
    grants_folder_in(&layout)
}

/// Whether a path runs through a project state folder. Input: the path. Output: the answer.
#[cfg_attr(not(test), expect(dead_code))]
fn in_project_state(path: &Path) -> bool {
    path.components()
        .any(|part| part.as_os_str() == PROJECT_STATE)
}

/// A project's state folder. Input: the project folder. Output: the folder.
#[cfg_attr(not(test), expect(dead_code))]
fn state_folder(project: &Path) -> PathBuf {
    project.join(PROJECT_STATE)
}

/// The agent home entries a launch walks and pins: the folders the profile rules require
/// and the cargo cache links. Output: the paths, relative to the home, each folder ahead of
/// what it holds.
#[cfg_attr(not(test), expect(dead_code))]
fn pinned_entries() -> Vec<String> {
    [
        "Library",
        ".cargo",
        ".cargo/registry",
        ".cargo/git",
        ".config",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

/// The agent home entries the host writes at a launch, which the profile keeps the agent
/// from flagging. Output: the paths, relative to the home.
#[cfg_attr(not(test), expect(dead_code))]
fn kept_entries() -> Vec<String> {
    [LAUNCH_STATE, LAUNCH_LOCK]
        .into_iter()
        .map(String::from)
        .collect()
}

/// The owner-home folders and files that belong to a harness. Output: the names.
#[cfg_attr(not(test), expect(dead_code))]
fn harness_folders() -> Vec<&'static str> {
    vec![".claude", ".claude.json", ".codex"]
}

/// The Windows agent command hook, unused by the host, which launches through the
/// installed sandbox. Output: the refusal.
#[cfg(target_os = "windows")]
#[cfg_attr(not(test), expect(dead_code))]
fn windows_agent_command(
    _profile: &Path,
    _program: &Path,
    _base: &[(&str, &std::ffi::OsStr)],
    _harness: Vec<(&std::ffi::OsStr, Option<&std::ffi::OsStr>)>,
) -> Result<std::process::Command, SandboxError> {
    Err(SandboxError::Unavailable(
        "host_windows_agent_command_unused".into(),
    ))
}

/// The git the host's agents run. Output: the path, empty until the agent launch fills it.
#[cfg(unix)]
#[cfg_attr(not(test), expect(dead_code))]
fn host_sandboxed_git() -> &'static Path {
    SANDBOXED_GIT.get().map_or(Path::new(""), PathBuf::as_path)
}

/// The host's project access hooks.
#[cfg_attr(not(test), expect(dead_code))]
static HOST_ACCESS: AccessHooks = AccessHooks {
    owner_git: |_| Err(()),
    harness_folders,
    state_folder,
    untracked: |_| None,
};

/// The host's agent toolchain hooks.
#[cfg_attr(not(test), expect(dead_code))]
static HOST_TOOLCHAIN: ToolchainHooks = ToolchainHooks {
    #[cfg(unix)]
    remove_home_entry,
    #[cfg(unix)]
    sandboxed_git: host_sandboxed_git,
    #[cfg(unix)]
    remove_shell_startup: |_, _| Err("host_ide_shell_unused"),
    mates_home: |home| home.with_file_name("host-mates"),
    launch_state: LAUNCH_STATE,
    remove_agent_tree,
};

/// The host's profile hooks, the only [`ProfileHooks`] the host passes.
#[cfg_attr(not(test), expect(dead_code))]
pub(crate) static HOST_HOOKS: ProfileHooks = ProfileHooks {
    access: &HOST_ACCESS,
    toolchain: &HOST_TOOLCHAIN,
    linked_prefix: "host-agent/",
    teammates_folder: ".host-teammates",
    is_agent_branch: |_| false,
    #[cfg(unix)]
    claude_bash_preludes: &["shell-snapshots", "session-env"],
    project_file: "instructions.md",
    claude_instruction_file: "CLAUDE.md",
    codex_instruction_file: "AGENTS.md",
    zsh_startup: &[".zshenv", ".zprofile", ".zshrc", ".zlogin", ".zlogout"],
    zsh_compiled: ".zwc",
    sh_startup: &[
        ".bashrc",
        ".bash_profile",
        ".bash_login",
        ".bash_logout",
        ".profile",
    ],
    pinned_entries,
    kept_entries,
    relay_lead_part: "host-lead",
    relay_plugin_folder: "host-relay",
    relay_roster_file: "host-roster",
    configured_sdk_homes_folder: "configured-sdk-homes",
    native_profiles_folder: "native-profiles",
    #[cfg(unix)]
    listed_slot_key: |_| String::new(),
    #[cfg(unix)]
    holds_no_sign_in: |_| false,
    in_crazyagent_folder: in_project_state,
    node_prefix: |_| None,
    launch_state: LAUNCH_STATE,
    launch_lock: LAUNCH_LOCK,
    codex_system_skills: ".system",
    crazyagent_directory: PROJECT_STATE,
    #[cfg(unix)]
    binding_path: Path::to_path_buf,
    mailbox_folder: "host-mailbox",
    reply_suffix: ".host-reply",
    answer_part_suffix: ".host-part",
    key_folders: &[],
    engine_secret_folders: &[
        kernel_storage::migrations::BACKUPS,
        kernel_plugin_host::registry::FOLDER,
        kernel_plugin_host::sources::CODE_FOLDER,
    ],
    plain_record_folders: &[AGENTS_FOLDER, PROFILES_FOLDER],
    #[cfg(target_os = "windows")]
    windows_agent_command,
    #[cfg(target_os = "windows")]
    grants_folder,
};

/// The host's program finding hooks, the only [`FindingHooks`] the host passes.
#[cfg_attr(not(test), expect(dead_code))]
pub(crate) static HOST_FINDING_HOOKS: FindingHooks = FindingHooks {
    link_hops: kernel_processes::finding::links::link_hops,
    home_places: |_| Vec::new(),
    in_crazyagent_folder: in_project_state,
    is_shim: |_, _| false,
    npm_prefix: |_| None,
    registered_projects: |_| None,
    last_good_load: |_| None,
    last_good_store: |_, _| {},
    projects_marker: PROJECT_STATE,
    data_twin: |_| None,
    one_spelling: kernel_sandbox::paths::one_spelling,
    canonical: kernel_sandbox::paths::canonical,
    in_agent_tmp,
    harness_prefix: |root| root.join("setup").join("harnesses"),
    gate_root: || None,
    folder_probes: cfg!(not(test)),
};
