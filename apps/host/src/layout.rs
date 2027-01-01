use crate::sdk_settings::sandbox_settings;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::project_policy::{LaunchPaths, Reader};
use kernel_common::names::ENGINE_DATABASE;
use kernel_processes::finding::{FindingHooks, FindingSeed};
use kernel_processes::host_root::{
    VendorFolders, absolute_value, plain_absolute, vendor_folders_from,
};
use kernel_sandbox::access::AccessHooks;
use kernel_sandbox::engine_root::EngineRoot;
#[cfg(unix)]
use kernel_sandbox::engine_scratch::EngineScratch;
use kernel_sandbox::error::{SandboxError, invalid};
#[cfg(unix)]
use kernel_sandbox::ide_shell;
use kernel_sandbox::net::SandboxNetwork;
use kernel_sandbox::policy::AgentAccess;
#[cfg(unix)]
use kernel_sandbox::policy::AgentNetwork;
use kernel_sandbox::profile::installed::InstalledSandbox;
use kernel_sandbox::profile::{ProfileHooks, ProjectSandbox};
#[cfg(unix)]
use kernel_sandbox::python_tool::PythonTool;
use kernel_sandbox::settings::{LinuxSockets, LinuxStrict, LinuxSupervisor, SandboxSettings};
use kernel_sandbox::toolchains::ToolchainHooks;
use kernel_storage::StorageError;

#[cfg(any(unix, windows_agents))]
mod held;
#[cfg_attr(all(windows, not(windows_agents), not(test)), expect(dead_code))]
mod hooks;
#[cfg(unix)]
mod removal;
#[cfg(any(unix, windows_agents))]
pub(crate) use held::agents_held;
#[cfg(any(unix, windows_agents, test))]
pub(crate) use hooks::NoHookFolder;
pub(crate) use hooks::remove_hooks;
#[cfg(all(windows, any(windows_agents, test)))]
pub(crate) use hooks::write_hooks;
mod search;

#[cfg(all(test, unix))]
mod pins;
#[cfg(test)]
mod tests;

/// The most retained 2.4.4 roots a layout keeps out: the override plus at most two platform
/// defaults, within the kernel's own bound.
const RETAINED_MAX: usize = 4;

/// The leaf of the private folder that holds each agent's installed sandbox profile.
const PROFILES_FOLDER: &str = "sandbox-profiles";

/// The leaf of the folder that holds each run's agent home and agent temp folder.
const AGENTS_FOLDER: &str = "agents";

/// The leaf of a run's agent temp folder inside its run folder.
const RUN_TMP: &str = "tmp";

/// The leaf of a run's agent home inside its run folder.
#[cfg(unix)]
const RUN_HOME: &str = "home";

/// The leaf of the 2.4.4 root in the vendor folder, kept out of every agent sandbox.
const LEGACY_LEAF: &str = "engine";

/// The variable that overrides the 2.4.4 root; the 2.5 host never reads it as its own.
const LEGACY_OVERRIDE: &str = "CRAZYAGENT_HOME";

/// The project state folder's leaf in a project, the name 2.4.4 already uses there.
const PROJECT_STATE: &str = kernel_common::names::CRAZYAGENT_DIRECTORY;

/// The entry the host writes in each agent home at a launch.
const LAUNCH_STATE: &str = "host-launch";

/// The lock the host holds in each agent home during a launch.
const LAUNCH_LOCK: &str = "host-launch.lock";

/// The leaf of the setup folder in the state root, where the host keeps what its installs
/// need.
const SETUP_FOLDER: &str = "setup";

/// The leaf of the npm global prefix the harness installs write, inside the setup folder.
const HARNESSES_FOLDER: &str = "harnesses";

/// The leaf of the pinned Node's folder inside the setup folder.
pub(crate) const NODE_FOLDER: &str = "node";

/// The leaf under the setup folder of the pinned uv.
pub(crate) const UV_FOLDER: &str = "uv";

/// The leaf of the home folder an install child sees, inside the setup folder.
const SETUP_HOME_FOLDER: &str = "home";

/// The leaf of the empty npm user config file inside the setup folder.
const USER_CONFIG: &str = "npmrc-user";

/// The leaf of the empty npm global config file inside the setup folder.
const GLOBAL_CONFIG: &str = "npmrc-global";

/// The leaf of the file whose exclusive lock serializes the writers of the harness prefix.
const PREFIX_LOCK: &str = "harnesses.lock";

/// The leaf of the file in the state root whose exclusive lock one host holds for the whole
/// life of its process, so a second host on that state root refuses to start.
const INSTANCE_LOCK: &str = "host.lock";

/// The refusal of the instance lock while another host holds it.
pub(crate) const ALREADY_HELD: &str = "host_already_running";

/// The `O_NOFOLLOW` flag in the form `OpenOptionsExt::custom_flags` takes, checked to fit
/// when the host is built.
#[cfg(unix)]
const NOFOLLOW: i32 = {
    let flag = rustix::fs::OFlags::NOFOLLOW.bits();
    assert!(flag <= i32::MAX as u32, "the flag fits an i32");
    flag as i32
};

/// The `O_NONBLOCK` flag in the form `OpenOptionsExt::custom_flags` takes, so an open of a
/// FIFO returns instead of waiting for a peer.
#[cfg(unix)]
const NONBLOCK: i32 = {
    let flag = rustix::fs::OFlags::NONBLOCK.bits();
    assert!(flag <= i32::MAX as u32, "the flag fits an i32");
    flag as i32
};

/// The Windows error while another handle holds a lock on the file, `ERROR_LOCK_VIOLATION`.
#[cfg(windows)]
const LOCK_VIOLATION: i32 = 33;

/// The most run folders the agents folder may hold when a short temp folder is matched to
/// its run: past it the removal refuses, as no host keeps that many runs.
#[cfg(unix)]
const AGENT_RUNS_MAX: usize = 65_536;

/// The deepest folder below an agent home entry that a removal walks into; past it the
/// removal refuses with [`HOME_WALK_TOO_DEEP`].
#[cfg(unix)]
const HOME_DEPTH_MAX: usize = 64;

/// The most names one removal walk lists across all its folders; past it the removal
/// refuses with [`HOME_WALK_TOO_LONG`].
#[cfg(unix)]
const HOME_WALK_NAMES_MAX: usize = 1 << 20;

/// The refusal of a removal walk past [`HOME_DEPTH_MAX`] folders deep.
#[cfg(unix)]
const HOME_WALK_TOO_DEEP: &str = "host_home_walk_over_depth_max";

/// The refusal of a short temp match past [`AGENT_RUNS_MAX`] run folders.
#[cfg(unix)]
const AGENT_RUNS_TOO_MANY: &str = "host_agent_runs_over_max";

/// The refusal of a removal walk that listed more than [`HOME_WALK_NAMES_MAX`] names.
#[cfg(unix)]
const HOME_WALK_TOO_LONG: &str = "host_home_walk_over_names_max";

/// The reparse point attribute of a Windows file, set on a link or a junction.
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// Where the 2.5 host keeps its state and which 2.4.4 roots it keeps out of every agent
/// sandbox. Built from an environment lookup, never from a disk read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HostLayout {
    state_root: PathBuf,
    profiles: PathBuf,
    agents: PathBuf,
    retained: Vec<PathBuf>,
    hooks: PathBuf,
}

impl HostLayout {
    /// Resolves the state root and the retained 2.4.4 roots from an environment lookup; a
    /// base, 2.4.4 override or data folder that holds a `.` or `..` part refuses.
    /// Input: the lookup. Output: the layout, or `layout_base_missing` or
    /// `layout_state_in_retained`.
    pub(crate) fn from_env(var: impl Fn(&str) -> Option<OsString>) -> Result<Self, &'static str> {
        let folders = vendor_folders_from(&var)?;
        let state_root = folders.state_root();
        let VendorFolders {
            home: home_vendor,
            data: data_vendor,
        } = folders;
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
            hooks: hooks::root_from(&var)?,
            profiles: state_root.join(PROFILES_FOLDER),
            agents: state_root.join(AGENTS_FOLDER),
            state_root,
            retained,
        })
    }

    /// The layout of this process's own environment, read once at host start.
    /// Output: the layout, or the `from_env` refusal.
    pub(crate) fn current() -> Result<Self, &'static str> {
        Self::from_env(|name| std::env::var_os(name))
    }

    /// The 2.5 state root. Output: the folder.
    pub(crate) fn state_root(&self) -> &Path {
        &self.state_root
    }

    /// The private folder each installed profile sits directly in. Output: the folder.
    pub(crate) fn profiles(&self) -> &Path {
        &self.profiles
    }

    /// The folder each run's agent home and agent temp folder sit under. Output: the folder.
    pub(crate) fn agents(&self) -> &Path {
        &self.agents
    }

    /// The folders and files the host's installs use, all inside the state root. They are
    /// names only: no disk read. Output: the folders and files.
    pub(crate) fn setup(&self) -> SetupFolders {
        let setup = self.state_root.join(SETUP_FOLDER);
        SetupFolders {
            node: setup.join(NODE_FOLDER),
            uv: setup.join(UV_FOLDER),
            #[cfg(unix)]
            prefix: setup.join(HARNESSES_FOLDER),
            home: setup.join(SETUP_HOME_FOLDER),
            user_config: setup.join(USER_CONFIG),
            global_config: setup.join(GLOBAL_CONFIG),
            prefix_lock: setup.join(PREFIX_LOCK),
            setup,
        }
    }

    /// The retained 2.4.4 roots, at most [`RETAINED_MAX`]. Output: the roots.
    fn retained(&self) -> &[PathBuf] {
        assert!(self.retained.len() <= RETAINED_MAX);
        &self.retained
    }

    /// The folders `prepare` makes and judges, the state root first. Output: the folders.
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
    pub(crate) fn prepare(&self) -> Result<(), &'static str> {
        const UNSAFE: &str = "layout_folder_unsafe";
        let folders = self.host_folders();
        let mut builder = private_dirs();
        let created = builder.recursive(true).create(&self.state_root);
        created.map_err(|_| UNSAFE)?;
        builder.recursive(false);
        for folder in folders.iter().skip(1) {
            if let Err(error) = builder.create(folder)
                && error.kind() != io::ErrorKind::AlreadyExists
            {
                return Err(UNSAFE);
            }
        }
        let trusted = |folder: &PathBuf| private_folder(folder).unwrap_or(false);
        folders.iter().all(trusted).then_some(()).ok_or(UNSAFE)
    }

    /// Takes this state root's single-instance lock, before [`HostLayout::prepare`] runs: it
    /// makes the state root alone, as private as `prepare` makes it, checks it, then holds
    /// [`INSTANCE_LOCK`] in it exclusively for as long as the lock lives. Output: the lock,
    /// `layout_folder_unsafe` for a state root this user does not own privately,
    /// `host_already_running` while another host holds the lock, or `host_lock_failed` for a
    /// lock file that cannot be made, read or held.
    pub(crate) fn lock_instance(&self) -> Result<InstanceLock, &'static str> {
        let made = private_dirs().recursive(true).create(&self.state_root);
        let own = made.and_then(|()| private_folder(&self.state_root));
        if !matches!(own, Ok(true)) {
            return Err("layout_folder_unsafe");
        }
        let path = self.state_root.join(INSTANCE_LOCK);
        hold(&path)
    }
}

/// Whether a host holds the instance lock of a state root. Nothing is made there, and the lock
/// is left free when it was. Input: the state root. Output: the answer.
pub(crate) fn instance_held(state_root: &Path) -> bool {
    let path = state_root.join(INSTANCE_LOCK);
    fs::symlink_metadata(&path).is_ok() && hold(&path).is_err_and(|refusal| refusal == ALREADY_HELD)
}

/// A builder of folders only this user can open.
pub(crate) fn private_dirs() -> fs::DirBuilder {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
}

/// Holds the lock file at a path for this process. Output: the hold,
/// `host_already_running` or `host_lock_failed`.
#[cfg(unix)]
fn hold(path: &Path) -> Result<InstanceLock, &'static str> {
    use rustix::fs::{FlockOperation, flock};
    let file = lock_file(path).ok_or("host_lock_failed")?;
    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(InstanceLock { file }),
        Err(rustix::io::Errno::WOULDBLOCK) => Err(ALREADY_HELD),
        Err(_) => Err("host_lock_failed"),
    }
}

/// Holds the lock file at a path for this process. Output: the hold,
/// `host_already_running` or `host_lock_failed`.
#[cfg(windows)]
pub(crate) fn hold(path: &Path) -> Result<InstanceLock, &'static str> {
    use crazyagent_win_sandbox::private;
    let file = match private::file(path, true) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => private::file(path, false),
        opened => opened,
    }
    .map_err(|_| "host_lock_failed")?;
    match private::lock(&file) {
        Ok(()) => Ok(InstanceLock { file }),
        Err(error) if error.raw_os_error() == Some(LOCK_VIOLATION) => Err(ALREADY_HELD),
        Err(_) => Err("host_lock_failed"),
    }
}

/// The lock file, made when missing and never emptied: a plain file of this user's alone,
/// under one name, and never reached through a link.
#[cfg(unix)]
fn lock_file(path: &Path) -> Option<fs::File> {
    use rustix::fs::{Mode, OFlags};
    use std::os::unix::fs::MetadataExt as _;
    let flags = OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let opened = rustix::fs::open(path, flags, Mode::RUSR | Mode::WUSR).ok()?;
    let file = fs::File::from(opened);
    let found = file.metadata().ok()?;
    let ours = found.uid() == rustix::process::geteuid().as_raw() && found.mode() & 0o077 == 0;
    (ours && found.is_file() && found.nlink() == 1).then_some(file)
}

/// Where the host's installs keep their folders and files, each inside the state root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SetupFolders {
    pub(crate) setup: PathBuf,
    pub(crate) node: PathBuf,
    /// The folder of the pinned uv.
    pub(crate) uv: PathBuf,
    #[cfg(unix)]
    pub(crate) prefix: PathBuf,
    pub(crate) home: PathBuf,
    pub(crate) user_config: PathBuf,
    pub(crate) global_config: PathBuf,
    pub(crate) prefix_lock: PathBuf,
}

impl SetupFolders {
    /// Makes the setup folder and the install home private, and the two npm config files empty
    /// and private. Output: done, or `install_setup_unsafe` for one that is a link, shared or on
    /// a disk that keeps no rights.
    #[cfg(windows)]
    pub(crate) fn prepare(&self) -> Result<(), &'static str> {
        use kernel_storage::private_files::{emptied, make_folder};
        make_folder(&self.setup)
            .and_then(|()| make_folder(&self.home))
            .and_then(|()| emptied(&self.user_config))
            .and_then(|_| emptied(&self.global_config))
            .map(drop)
            .map_err(|_| "install_setup_unsafe")
    }

    /// Makes the setup folder, the prefix and the install home private and checks each, then
    /// makes the two npm config files empty and private. A name that is a link, not a
    /// folder or file, or shared refuses. Output: done, or `install_setup_unsafe`.
    #[cfg(unix)]
    pub(crate) fn prepare(&self) -> Result<(), &'static str> {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
        const UNSAFE: &str = "install_setup_unsafe";
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        for folder in [&self.setup, &self.prefix, &self.home] {
            match builder.create(folder) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err(UNSAFE),
            }
            if !private_folder(folder).map_err(|_| UNSAFE)? {
                return Err(UNSAFE);
            }
        }
        for config in [&self.user_config, &self.global_config] {
            let file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .custom_flags(NOFOLLOW | NONBLOCK)
                .open(config)
                .map_err(|_| UNSAFE)?;
            let found = file.metadata().map_err(|_| UNSAFE)?;
            if !found.is_file() || found.nlink() != 1 {
                return Err(UNSAFE);
            }
            file.set_len(0).map_err(|_| UNSAFE)?;
        }
        Ok(())
    }
}

/// One host's exclusive hold on a state root, taken before anything else at start and held
/// for the whole life of the process. Dropping it releases the lock before it closes the
/// file, so a child forked while it was held, which shares the descriptor until its exec,
/// never keeps the next host out.
pub(crate) struct InstanceLock {
    file: fs::File,
}

impl Drop for InstanceLock {
    /// Releases the lock, then lets the file close.
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use rustix::fs::{FlockOperation, flock};
            let release = || flock(&self.file, FlockOperation::Unlock);
            while release() == Err(rustix::io::Errno::INTR) {}
        }
        #[cfg(windows)]
        let _ = crazyagent_win_sandbox::private::unlock(&self.file);
    }
}

/// A path's parts in their native form, so two different native names never compare equal;
/// on Windows a part that is valid Unicode is folded to lower case, and any other part is
/// kept as it is. Input: the path. Output: the parts.
fn compared_parts(path: &Path) -> Vec<OsString> {
    path.components()
        .map(|part| match part.as_os_str().to_str() {
            Some(text) if cfg!(windows) => OsString::from(text.to_lowercase()),
            _ => part.as_os_str().to_os_string(),
        })
        .collect()
}

/// Whether two paths name the same place part by part. Inputs: the paths. Output: the answer.
fn same_path(left: &Path, right: &Path) -> bool {
    compared_parts(left) == compared_parts(right)
}

/// Whether a root is a path or lies above it, part by part. Inputs: the root and the path.
/// Output: the answer.
fn holds(root: &Path, path: &Path) -> bool {
    let (root, path) = (compared_parts(root), compared_parts(path));
    path.len() >= root.len() && path[..root.len()] == root[..]
}

/// Whether a folder is a real folder no other user can reach: not a link, and on Unix owned
/// by this process's user with no group or other bits, on Windows no reparse point.
/// Input: the folder. Output: the answer, or the read error.
pub(crate) fn private_folder(folder: &Path) -> io::Result<bool> {
    let metadata = fs::symlink_metadata(folder)?;
    let kind = metadata.file_type();
    let real = kind.is_dir() && !kind.is_symlink();
    if !real {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let user = rustix::process::geteuid();
        let closed = metadata.mode() & 0o077 == 0;
        Ok(closed && user.as_raw() == metadata.uid())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        Ok(metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
    }
}

/// The layout the hooks read in production, set once at host start ([`record_host_layout`]).
static RECORDED: OnceLock<HostLayout> = OnceLock::new();

/// Records the layout every hook reads for the rest of the process, once, at host start
/// after `prepare`. Input: the layout. Output: the recorded layout. Recording a different
/// layout later is a bug.
pub(crate) fn record_host_layout(layout: HostLayout) -> &'static HostLayout {
    record_in(&RECORDED, layout)
}

/// Records a layout in a cell once; a second, different layout asserts. Inputs: the cell
/// and the layout. Output: the layout the cell keeps.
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

/// The layout the hooks see, for an install that reads it. Output: the layout, or none when
/// no layout is recorded.
pub(crate) fn installed_layout() -> Option<HostLayout> {
    hook_layout()
}

/// The layout the hooks see: a row's override on this thread, else the recorded one.
/// Output: the layout, or none when neither is set, which every hook treats as a refusal.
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
pub(crate) static SANDBOXED_GIT: OnceLock<PathBuf> = OnceLock::new();

/// Refuses, before any build and without a disk read, a profile not directly in the
/// layout's profiles folder or an agent folder not strictly below its agents folder.
/// Inputs: the layout, the profile and the agent folders. Output: done, or the refusal code.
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
#[expect(clippy::too_many_arguments)]
pub(crate) fn agent_sandbox(
    layout: &HostLayout,
    project_root: &Path,
    worktree: &Path,
    agent_home: &Path,
    agent_tmp: &Path,
    network: SandboxNetwork,
    profile: &Path,
    paths: &LaunchPaths,
) -> Result<InstalledSandbox, SandboxError> {
    agent_sandbox_running(
        layout,
        project_root,
        worktree,
        agent_home,
        agent_tmp,
        network,
        profile,
        None,
        paths,
        Checkout::Linked,
        None,
        None,
    )
}

/// The kind of copy of the project an agent works in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Checkout {
    /// A linked worktree, whose history only the host writes.
    Linked,
    /// A worktree with a git folder of its own, where the agent has full git.
    #[cfg(unix)]
    Own,
}

/// Why this computer serves no project shell, as a fixed code, or none.
pub(crate) fn shell_unserved() -> Option<&'static str> {
    shell_refusal(cfg!(target_os = "macos"), crate::agents::SERVED)
}

/// The refusal of a project shell. Inputs: whether this is macOS and whether agents are served.
fn shell_refusal(mac: bool, agents: bool) -> Option<&'static str> {
    const OTHER: [&str; 2] = ["terminal_unserved", "terminal_shell_unserved"];
    (!mac).then_some(OTHER[usize::from(agents)])
}

/// The access level a project's shell runs at for the saved one. A shell works in the
/// project's own folder, where Own branch gives nothing more than Sandboxed. Input: the saved
/// level. Output: Sandboxed or Full access.
#[cfg(unix)]
pub(crate) fn shell_access(saved: AgentAccess) -> AgentAccess {
    match saved {
        AgentAccess::Full => AgentAccess::Full,
        AgentAccess::Sandboxed | AgentAccess::OwnBranch => AgentAccess::Sandboxed,
    }
}

/// The command of the owner's login shell confined to one project: the project's folder is
/// writable, the host's state is guarded, and it has a home of its own. It reads what the
/// project's saved policy lets its agents read and reaches only `network`. Inputs: the
/// layout, the project's id and folder, the shell, the saved choices and the network.
/// Output: the command, or the refusal, which every platform but macOS gives.
#[cfg(unix)]
pub(crate) fn project_shell(
    layout: &HostLayout,
    project: &str,
    root: &Path,
    shell: &Path,
    paths: &LaunchPaths,
    network: SandboxNetwork,
) -> Result<std::process::Command, SandboxError> {
    let engine = EngineRoot::of_database(&layout.state_root.join(ENGINE_DATABASE))?;
    let terminal = [("TERM".into(), "xterm-256color".into())];
    ide_shell::command_reaching(
        &HOST_HOOKS,
        &ide_shell::Launch {
            root: &engine,
            project,
            folder: root,
            cwd: root,
            shell,
            arguments: &[],
            incoming: &terminal,
            extra_reads: &[],
            level: shell_access(paths.policy().access),
            network: AgentNetwork::None,
            kept_ports: &[],
            agent_files: paths.agent_files(),
        },
        network,
        |sandbox| {
            let sandbox = sandbox.guard_retained(layout.hooks_root())?;
            let reader = Reader::ProjectShell;
            paths.applied(&HOST_ACCESS, sandbox, root, &layout.state_root, reader)
        },
    )
}

/// What decides which programs a project's agents may have the host run, before any agent has
/// files of its own: the project and what its saved choices open. Inputs: the layout, the
/// project's folder, the choices and what to find there. Output: what was found; the sandbox
/// itself is never installed or handed out.
#[cfg(target_os = "macos")]
pub(crate) fn agent_program(
    layout: &HostLayout,
    project_root: &Path,
    paths: &LaunchPaths,
    found: fn(&ProjectSandbox) -> Option<PathBuf>,
) -> Result<Option<PathBuf>, SandboxError> {
    let own = layout.agents();
    let network = SandboxNetwork::Open;
    let engine = EngineRoot::of_database(&layout.state_root.join(ENGINE_DATABASE))?;
    let sandbox =
        ProjectSandbox::new(&HOST_HOOKS, project_root, own, own, network)?.guard_engine(&engine)?;
    let sandbox = paths.applied(
        &HOST_ACCESS,
        sandbox,
        project_root,
        &layout.state_root,
        Reader::Agent,
    )?;
    Ok(found(&sandbox))
}

/// [`agent_sandbox`] for an agent whose harness is installed outside the project: the
/// folder of the program's real file, and the `node` beside a Node harness, are also
/// readable. With `unread`, paths with a part of that name are closed to the launch, save
/// where its home, temp folder, program folder or socket sits in one. Of the hook folders it
/// reads `hooks` alone and writes none. Inputs: those of
/// [`agent_sandbox`], the program, the name and the run's own hook folder. Output: the installed sandbox, or the
/// refusal, which a folder holding a secret path gives.
#[expect(clippy::too_many_arguments)]
pub(crate) fn agent_sandbox_running(
    layout: &HostLayout,
    project_root: &Path,
    worktree: &Path,
    agent_home: &Path,
    agent_tmp: &Path,
    network: SandboxNetwork,
    profile: &Path,
    program: Option<&Path>,
    paths: &LaunchPaths,
    checkout: Checkout,
    unread: Option<&'static str>,
    hooks: Option<&Path>,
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
    sandbox = sandbox.guard_retained(layout.hooks_root())?;
    if paths.starts_agent() {
        sandbox = sandbox.for_agent();
    }
    let sandbox = match checkout {
        Checkout::Linked => sandbox.confine_to_worktree(worktree)?,
        #[cfg(unix)]
        Checkout::Own => sandbox.confine_to_clone(worktree)?,
    };
    let links = kernel_sandbox::toolchains::prepare_cargo_home(
        HOST_HOOKS.toolchain,
        agent_home,
        &kernel_sandbox::toolchains::ToolHomes::owner()?,
    )?;
    let sandbox = sandbox.keep_cache_links(links);
    #[cfg(unix)]
    let sandbox = sandbox.allow_scratch(&kernel_sandbox::toolchains::make_tmp(
        HOST_HOOKS.toolchain,
        agent_home,
    )?)?;
    let sandbox = match hooks {
        Some(folder) => sandbox.allow_read_in_retained(folder)?,
        None => sandbox,
    };
    let mut installed_in = None;
    let sandbox = match program {
        Some(program) => {
            let real = kernel_sandbox::paths::canonical(program)?;
            let folder = real
                .parent()
                .ok_or_else(|| invalid("layout_program_unrooted"))?;
            installed_in = Some(folder.to_path_buf());
            sandbox.allow_node_for(&real)?.allow_read(folder)?
        }
        None => sandbox,
    };
    let sandbox = paths.applied(
        &HOST_ACCESS,
        sandbox,
        project_root,
        &layout.state_root,
        Reader::Agent,
    )?;
    let sandbox = paths.cached(
        sandbox,
        &layout.state_root,
        project_root,
        worktree,
        checkout,
    );
    let sandbox = match paths.asking() {
        Some(socket) => sandbox.reach_unix_socket(socket)?,
        None => sandbox,
    };
    let sandbox = match unread {
        Some(name) => {
            let kept: Vec<&Path> = [Some(agent_home), Some(agent_tmp), installed_in.as_deref()]
                .into_iter()
                .chain([paths.asking()])
                .flatten()
                .collect();
            sandbox.leave_unread(name, &kept)?
        }
        None => sandbox,
    };
    let settings = saved_settings(layout);
    let installed = InstalledSandbox::install(
        sandbox.limit_sockets(settings.linux_sockets),
        profile,
        settings.linux_supervisor,
        settings.linux_strict,
    )?;
    Ok(match paths.policy().access {
        AgentAccess::Full => installed.unconfined(),
        AgentAccess::Sandboxed | AgentAccess::OwnBranch => installed,
    })
}

/// Builds the installed sandbox the host's own git runs in for a project's agents: the same
/// guards as [`agent_sandbox`] with the whole project writable, so it can add a worktree and
/// move a branch, and no network. No program but git runs in it. Inputs: the layout, git's own
/// file, the project, the run's home and temp folders and the profile. Output: the installed
/// sandbox, or the refusal.
#[cfg(unix)]
pub(crate) fn repo_sandbox(
    layout: &HostLayout,
    git: &Path,
    project_root: &Path,
    agent_home: &Path,
    agent_tmp: &Path,
    profile: &Path,
) -> Result<InstalledSandbox, SandboxError> {
    refuse_outside(layout, profile, agent_home, agent_tmp).map_err(invalid)?;
    assert_eq!(
        hook_layout().as_ref(),
        Some(layout),
        "the hooks read the layout given"
    );
    let engine = EngineRoot::of_database(&layout.state_root.join(ENGINE_DATABASE))?;
    let mut sandbox = ProjectSandbox::new(
        &HOST_HOOKS,
        project_root,
        agent_home,
        agent_tmp,
        SandboxNetwork::Only(Vec::new()),
    )?
    .guard_engine(&engine)?;
    for root in layout.retained() {
        sandbox = sandbox.guard_retained(root)?;
    }
    sandbox = sandbox.guard_retained(layout.hooks_root())?;
    let sandbox = sandbox.adding_worktrees().starting_only_git(git)?;
    let sandbox = sandbox.allow_scratch(&kernel_sandbox::toolchains::make_tmp(
        HOST_HOOKS.toolchain,
        agent_home,
    )?)?;
    let settings = saved_settings(layout);
    InstalledSandbox::install(
        sandbox.limit_sockets(settings.linux_sockets),
        profile,
        settings.linux_supervisor,
        settings.linux_strict,
    )
}

/// Builds the installed sandbox a git runs in that may only look at a project: the scratch
/// folder is what it writes, beside its own home and temp folder, the project is read and
/// never written, no other folder of the owner is read and there is no network. Inputs: the
/// layout, the scratch, the project, the run's home and temp folders and the profile.
/// Output: the installed sandbox, or the refusal.
#[cfg(unix)]
pub(crate) fn looking_sandbox(
    layout: &HostLayout,
    scratch: &EngineScratch,
    project_root: &Path,
    agent_home: &Path,
    agent_tmp: &Path,
    profile: &Path,
) -> Result<InstalledSandbox, SandboxError> {
    let reads = Reads::Project(project_root);
    scratch_sandbox(layout, scratch, reads, [agent_home, agent_tmp, profile])
}

/// Builds the installed sandbox a Python tool runs in over files the host put in a scratch
/// folder: it writes that folder and its own home and temp folder, reads the tool and what
/// every sandbox reads, and has no network. No project folder is read. Inputs: the layout,
/// the scratch, the tool, the run's home and temp folders and the profile. Output: the
/// installed sandbox, or the refusal, which a tool that cannot be granted gives.
#[cfg(unix)]
pub(crate) fn tool_sandbox(
    layout: &HostLayout,
    scratch: &EngineScratch,
    tool: &PythonTool,
    agent_home: &Path,
    agent_tmp: &Path,
    profile: &Path,
) -> Result<InstalledSandbox, SandboxError> {
    let reads = Reads::Tool(tool);
    scratch_sandbox(layout, scratch, reads, [agent_home, agent_tmp, profile])
}

/// What a sandbox over a scratch folder reads beside it.
#[cfg(unix)]
enum Reads<'a> {
    Project(&'a Path),
    Tool(&'a PythonTool),
}

/// The sandbox [`looking_sandbox`] and [`tool_sandbox`] share: the scratch as the only folder
/// written, the host's state guarded and no network. Inputs: the layout, the scratch, what
/// else is read, and the run's home and temp folders and profile.
#[cfg(unix)]
fn scratch_sandbox(
    layout: &HostLayout,
    scratch: &EngineScratch,
    reads: Reads<'_>,
    [agent_home, agent_tmp, profile]: [&Path; 3],
) -> Result<InstalledSandbox, SandboxError> {
    refuse_outside(layout, profile, agent_home, agent_tmp).map_err(invalid)?;
    assert_eq!(
        hook_layout().as_ref(),
        Some(layout),
        "the hooks read the layout given"
    );
    let engine = EngineRoot::of_database(&layout.state_root.join(ENGINE_DATABASE))?;
    let mut sandbox = ProjectSandbox::in_engine_scratch(
        &HOST_HOOKS,
        scratch,
        agent_home,
        agent_tmp,
        SandboxNetwork::Only(Vec::new()),
    )?
    .guard_engine(&engine)?;
    for root in layout.retained() {
        sandbox = sandbox.guard_retained(root)?;
    }
    match reads {
        Reads::Project(root) => sandbox = sandbox.allow_read(root)?,
        Reads::Tool(tool) => {
            let granted;
            (sandbox, granted) = sandbox.allow_python_tool(tool)?;
            if !granted {
                return Err(invalid("layout_tool_not_granted"));
            }
        }
    }
    let sandbox = sandbox.allow_scratch(&kernel_sandbox::toolchains::make_tmp(
        HOST_HOOKS.toolchain,
        agent_home,
    )?)?;
    let settings = saved_settings(layout);
    InstalledSandbox::install(
        sandbox.limit_sockets(settings.linux_sockets),
        profile,
        settings.linux_supervisor,
        settings.linux_strict,
    )
}

/// The owner's saved sandbox settings as the launch reads them now; every one at its
/// strictest when the host's state cannot be read. Input: the layout. Output: the settings.
fn saved_settings(layout: &HostLayout) -> SandboxSettings {
    let read = crate::store::reader(&layout.state_root).and_then(|mut db| {
        let tx = db
            .transaction()
            .map_err(|_| StorageError("host_settings_read".to_owned()))?;
        sandbox_settings(&tx)
    });
    match read {
        Ok(stored) => stored.settings,
        Err(error) => {
            eprintln!("host_sandbox_settings_unread code={}", error.0);
            SandboxSettings {
                linux_sockets: LinuxSockets::Refuse,
                linux_supervisor: LinuxSupervisor::On,
                linux_strict: LinuxStrict::On,
            }
        }
    }
}

/// The finding seed of the host: its hooks and its state root as the data folder.
/// Input: the layout. Output: the seed.
pub(crate) fn host_finding_seed(layout: &HostLayout) -> FindingSeed {
    FindingSeed {
        hooks: HOST_FINDING_HOOKS,
        layout_root: Some(layout.state_root.clone()),
        harness_locations: search::HARNESS_FOLDERS.to_vec(),
    }
}

/// Whether a path lies in a run's agent temp folder of a layout or in an agent's short temp
/// folder. Inputs: the layout and the path. Output: the answer.
fn in_agent_tmp_in(layout: &HostLayout, path: &Path) -> bool {
    kernel_sandbox::toolchains::in_agent_tmp(path)
        || path.strip_prefix(layout.agents()).is_ok_and(|rest| {
            let mut parts = rest.components();
            parts.next().is_some() && parts.next().is_some_and(|part| part.as_os_str() == RUN_TMP)
        })
}

/// Whether a path lies in an agent temp folder, true when no layout is set.
/// Input: the path. Output: the answer.
fn in_agent_tmp(path: &Path) -> bool {
    hook_layout().is_none_or(|layout| in_agent_tmp_in(&layout, path))
}

/// Whether a canonical folder is the short temp folder of a run's agent home in the layout,
/// hashed from the layout's own spelling of that home, the form the launch passes. Inputs:
/// the layout and the folder. Output: the answer, or a refusal past [`AGENT_RUNS_MAX`] runs.
#[cfg(unix)]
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
    remove_folder(&found)
}

/// The open folder a path is in and the path's own name, refused where a link is on the way.
/// Input: a path with no link in it.
#[cfg(unix)]
fn parent_of(path: &Path) -> io::Result<(std::os::fd::OwnedFd, std::ffi::CString)> {
    use std::os::unix::ffi::OsStrExt as _;
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let open = std::os::fd::OwnedFd::from(fs::File::open(parent)?);
    match handle_path(std::os::fd::AsFd::as_fd(&open))? == parent {
        true => Ok((open, std::ffi::CString::new(name.as_bytes())?)),
        false => Err(io::Error::other("host_folder_moved")),
    }
}

/// Removes a folder something else than the host could write to, with all it holds, as
/// [`removal::remove_tree`] does. Input: its path with no link in it. Output: done, also when
/// nothing is there, or the error, with all that could be removed gone.
#[cfg(unix)]
pub(crate) fn remove_folder(folder: &Path) -> io::Result<()> {
    use std::os::fd::AsFd as _;
    match parent_of(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        found => found.and_then(|(parent, name)| {
            removal::remove_tree(parent.as_fd(), &name).map_err(io::Error::from)
        }),
    }
}

/// Removes a folder something else than the host could write to. Input: its path with no link in
/// it. Output: done, or the error.
#[cfg(not(unix))]
pub(crate) fn remove_folder(folder: &Path) -> io::Result<()> {
    fs::remove_dir_all(folder)
}

/// Gives this user a folder back that something else than the host shut against everyone, so that
/// it can be looked at. Input: its path with no link in it.
#[cfg(unix)]
pub(crate) fn open_up(folder: &Path) -> io::Result<()> {
    let (parent, name) = parent_of(folder)?;
    removal::opened_to_owner(std::os::fd::AsFd::as_fd(&parent), &name)?;
    Ok(())
}

/// Moves a folder something else than the host could write to, whole and in one step. Inputs:
/// its path and the new one on the same disk, neither with a link in it. Output: done, or the
/// error with everything where it was, `ResourceBusy` for a folder a disk is mounted in.
#[cfg(unix)]
pub(crate) fn move_folder(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::fd::AsFd as _;
    let ((parent, name), (into, new)) = (parent_of(from)?, parent_of(to)?);
    Ok(removal::move_tree(
        parent.as_fd(),
        &name,
        into.as_fd(),
        &new,
    )?)
}

/// Removes a run's agent folder tree, refusing when no layout is set. Input: the folder.
/// Output: done, or the error.
fn remove_agent_tree(folder: &Path) -> io::Result<()> {
    let layout = hook_layout().ok_or_else(|| io::Error::other("host_layout_unset"))?;
    remove_agent_tree_in(&layout, folder)
}

/// The canonical path of the folder an open handle names. Input: the handle. Output: the
/// path, or the error.
#[cfg(unix)]
fn handle_path(folder: std::os::fd::BorrowedFd<'_>) -> io::Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStringExt as _;
        let bytes = rustix::fs::getpath(folder)?.into_bytes();
        Ok(OsString::from_vec(bytes).into())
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
fn remove_below(
    parent: std::os::fd::BorrowedFd<'_>,
    name: &std::ffi::CStr,
    depth: usize,
    left: &mut usize,
) -> Result<(), Option<&'static str>> {
    use rustix::fs::{AtFlags, FileType, statat};
    let plain = name.to_bytes();
    assert!(
        !plain.is_empty() && !plain.contains(&b'/'),
        "one plain entry name"
    );
    if depth > HOME_DEPTH_MAX {
        return Err(Some(HOME_WALK_TOO_DEEP));
    }
    let kind = match statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(found) => FileType::from_raw_mode(found.st_mode),
        Err(rustix::io::Errno::NOENT) => return Ok(()),
        Err(_) => return Err(None),
    };
    if kind != FileType::Directory {
        return unlink(parent, name, AtFlags::empty());
    }
    empty_folder(parent, name, depth, left)?;
    unlink(parent, name, AtFlags::REMOVEDIR)
}

/// Removes one name of an open folder; a name already gone is removed.
#[cfg(unix)]
fn unlink(
    parent: std::os::fd::BorrowedFd<'_>,
    name: &std::ffi::CStr,
    how: rustix::fs::AtFlags,
) -> Result<(), Option<&'static str>> {
    match rustix::fs::unlinkat(parent, name, how) {
        Err(error) if error != rustix::io::Errno::NOENT => Err(None),
        _ => Ok(()),
    }
}

/// Removes all a folder holds: the folder is opened as itself, never through a link, and
/// listed whole, each name counted against `left`, before anything in it is removed.
#[cfg(unix)]
fn empty_folder(
    parent: std::os::fd::BorrowedFd<'_>,
    name: &std::ffi::CStr,
    depth: usize,
    left: &mut usize,
) -> Result<(), Option<&'static str>> {
    let folder = removal::opened_to_owner(parent, name).map_err(|_| None)?;
    let mut held = Vec::new();
    for listed in rustix::fs::Dir::read_from(&folder).map_err(|_| None)? {
        let inner = listed.map_err(|_| None)?.file_name().to_owned();
        if ![c".", c".."].contains(&inner.as_c_str()) {
            *left = left.checked_sub(1).ok_or(Some(HOME_WALK_TOO_LONG))?;
            held.push(inner);
        }
    }
    let below = std::os::fd::AsFd::as_fd(&folder);
    held.iter()
        .try_for_each(|inner| remove_below(below, inner, depth + 1, left))
}

/// Removes one entry of an agent home inside the layout's agents folder, never following a
/// link. Inputs: the layout, the open home, the entry and the fallback code. Output: done,
/// or the refusal code.
#[cfg(unix)]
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
    remove_entry(home, entry, code)
}

/// Removes one entry of a tool cache folder of the layout with all it holds, as
/// [`removal::remove_tree`] does. Inputs: the open folder, the entry and the code for a refusal.
/// Output: done, or the refusal code, also for a folder outside the layout's tool caches.
#[cfg(target_os = "macos")]
pub(crate) fn remove_cache_entry(
    folder: std::os::fd::BorrowedFd<'_>,
    entry: &str,
    code: &'static str,
) -> Result<(), &'static str> {
    let layout = hook_layout().ok_or("host_layout_unset")?;
    let at = handle_path(folder).map_err(|_| code)?;
    let caches = kernel_sandbox::paths::canonical(layout.state_root())
        .map_err(|_| code)?
        .join(kernel_sandbox::tool_cache::FOLDER);
    if !at.starts_with(&caches) || !plain_entry(entry) {
        return Err(code);
    }
    let name = std::ffi::CString::new(entry).map_err(|_| code)?;
    removal::remove_tree(folder, &name).map_err(|_| code)
}

/// Whether a text is one plain name of a folder.
#[cfg(unix)]
fn plain_entry(entry: &str) -> bool {
    !entry.is_empty() && entry != "." && entry != ".." && !entry.contains('/')
}

/// Removes one plain name of an open folder with all it holds. Inputs: the folder, the
/// name and the fallback code. Output: done, or the refusal code.
#[cfg(unix)]
fn remove_entry(
    folder: std::os::fd::BorrowedFd<'_>,
    entry: &str,
    code: &'static str,
) -> Result<(), &'static str> {
    if !plain_entry(entry) {
        return Err(code);
    }
    let name = std::ffi::CString::new(entry).map_err(|_| code)?;
    let mut left = HOME_WALK_NAMES_MAX;
    remove_below(folder, &name, 0, &mut left).map_err(|refusal| refusal.unwrap_or(code))
}

/// Removes one entry of an agent's cargo home, refusing when no layout is set. Inputs: the
/// open home, the entry and the fallback code. Output: done, or the refusal code.
#[cfg(unix)]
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
fn grants_folder_in(layout: &HostLayout) -> Result<PathBuf, SandboxError> {
    Ok(layout
        .state_root
        .join(kernel_sandbox::windows::GRANTS_FOLDER))
}

/// The Windows grants folder, refused when no layout is set. Output: the folder, or the
/// refusal.
#[cfg(target_os = "windows")]
fn grants_folder() -> Result<PathBuf, SandboxError> {
    let layout =
        hook_layout().ok_or_else(|| SandboxError::Unavailable("host_layout_unset".into()))?;
    grants_folder_in(&layout)
}

/// Whether a path runs through a project state folder. Input: the path. Output: the answer.
fn in_project_state(path: &Path) -> bool {
    path.components()
        .any(|part| part.as_os_str() == PROJECT_STATE)
}

/// A project's state folder. Input: the project folder. Output: the folder.
fn state_folder(project: &Path) -> PathBuf {
    project.join(PROJECT_STATE)
}

/// The agent home entries a launch walks and pins: the folders the profile rules require
/// and the cargo cache links. Output: the paths, relative to the home, each folder ahead of
/// what it holds.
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
fn kept_entries() -> Vec<String> {
    [LAUNCH_STATE, LAUNCH_LOCK]
        .into_iter()
        .map(String::from)
        .collect()
}

/// The owner-home folders and files that belong to a harness. Output: the names.
fn harness_folders() -> Vec<&'static str> {
    vec![".claude", ".claude.json", ".codex"]
}

/// The Windows agent command hook, unused by the host, which launches through the
/// installed sandbox. Output: the refusal.
#[cfg(target_os = "windows")]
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
fn host_sandboxed_git() -> &'static Path {
    SANDBOXED_GIT.get().map_or(Path::new(""), PathBuf::as_path)
}

/// The host's project access hooks.
pub(crate) static HOST_ACCESS: AccessHooks = AccessHooks {
    owner_git: crate::project_policy::tracked_git,
    harness_folders,
    state_folder,
    untracked: crate::project_policy::untracked,
    tracked: crate::project_policy::tracked,
    led_to: crate::project_policy::led_to,
};

/// The host's agent toolchain hooks.
static HOST_TOOLCHAIN: ToolchainHooks = ToolchainHooks {
    #[cfg(unix)]
    remove_home_entry,
    #[cfg(unix)]
    sandboxed_git: host_sandboxed_git,
    #[cfg(unix)]
    remove_shell_startup: crate::agents::terminal::remove_shell_startup,
    mates_home: |home| home.with_file_name("host-mates"),
    launch_state: LAUNCH_STATE,
    remove_agent_tree,
};

/// The host's profile hooks, the only [`ProfileHooks`] the host passes.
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
pub(crate) static HOST_FINDING_HOOKS: FindingHooks = FindingHooks {
    link_hops: kernel_processes::finding::links::link_hops,
    home_places: search::home_places,
    in_crazyagent_folder: in_project_state,
    is_shim: search::is_shim,
    npm_prefix: search::npm_prefix,
    registered_projects: search::registered_projects,
    last_good_load: |_| None,
    last_good_store: |_, _| {},
    projects_marker: PROJECT_STATE,
    data_twin: |_| None,
    one_spelling: kernel_sandbox::paths::one_spelling,
    canonical: kernel_sandbox::paths::canonical,
    in_agent_tmp,
    harness_prefix: |root| root.join(SETUP_FOLDER).join(HARNESSES_FOLDER),
    gate_root: || None,
    folder_probes: !crate::search_places::NARROWED,
};
