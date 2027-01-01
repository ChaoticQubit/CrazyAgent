#[cfg(unix)]
use crate::layout::SANDBOXED_GIT;
use crate::layout::{HOST_HOOKS, HostLayout, agent_sandbox, remove_hooks};
use crate::project_policy::LaunchPaths;
use crate::start_checks::{self, PROGRAM_REPLACEABLE, PROGRAM_SECOND_NAME};
use kernel_exec_cap::{ENV_ALLOWED, ENV_REFUSED, OUTSIDE_GRANT, UNCONFINED_REFUSED, WRAP_REFUSED};
use kernel_processes::exec::{
    CLEANUP_UNCONFIRMED, INPUT_CLOSED, INPUT_FULL, NOT_CONFINED, NOT_TERMINAL, Owner,
    POSITION_INVALID, RUN_ENDED, RUN_UNKNOWN, RUNS_FULL, RunId, Runs, SPAWN_FAILED,
    WRITE_TOO_LARGE,
};
use kernel_processes::finding::{self, Places};
use kernel_sandbox::lines::{MODEL_LOOPBACK_UNAVAILABLE_WINDOWS, refusal_code};
use kernel_sandbox::net::SandboxNetwork;
use kernel_sandbox::paths::{canonical, windows_plain};
use kernel_sandbox::profile::consts::{
    AGENTS_AS_ROOT, AGENTS_HELPER_MISSING, AGENTS_NEED_LANDLOCK, AGENTS_NEED_LANDLOCK_PORTS,
    AGENTS_RUN_GROUP_UNAVAILABLE, AGENTS_SUPERVISOR_OFF, AGENTS_SUPERVISOR_UNAVAILABLE,
    LINUX_HARNESS_UNCHECKED, LINUX_HIDDEN_MOUNTED_AGAIN, LINUX_HIDDEN_MOUNTS_NOT_PRIVATE,
    LINUX_HIDDEN_NEEDS_NAMESPACES, LINUX_LIMITED_NETWORK_OFF, LINUX_NOT_FULL,
    LINUX_RESOLVER_NEEDS_UDP,
};
use kernel_sandbox::profile::installed::InstalledSandbox;
use kernel_sandbox::toolchains;
use kernel_storage::private_files;
use sdk::Refusal;
use sdk::generated::exec::{self, EnvVar, Launch, LaunchKind, Output, Run};
use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// A start refused because the host has no agent git that every launch can put first on its
/// search path, so a child's `git` by name would reach a git outside the sandbox.
pub(crate) const AGENT_GIT_NEEDS_TOOLS: &str = "agent_git_needs_tools";

/// A start refused because it would run git on Windows, where this version gives agents no
/// git.
pub(crate) const GIT_UNAVAILABLE_WINDOWS: &str = "exec_git_unavailable_windows";

/// A start refused because the run's profile file or agent folder name already exists.
pub(crate) const LAUNCH_TAKEN: &str = "exec_launch_taken";

/// A start refused because the host found no program to run under the name.
pub(crate) const PROGRAM_MISSING: &str = "exec_program_missing";

/// A start refused because the program is empty, a path, or named on a git launch.
pub(crate) const PROGRAM_REFUSED: &str = "exec_program_refused";

/// A start refused because the plugin has no project and worktree bound to it.
pub(crate) const RUN_UNBOUND: &str = "exec_run_unbound";

/// A start refused because the host's one sandbox entry point refused the launch.
pub(crate) const SANDBOX_REFUSED: &str = "exec_sandbox_refused";

/// A start refused because it asks for a terminal, which this provider does not serve.
pub(crate) const TERMINAL_UNSERVED: &str = "exec_terminal_unserved";

/// The codes that refuse the caller's input or its handle, so the caller can change the call.
const REJECTED: [&str; 11] = [
    OUTSIDE_GRANT,
    ENV_REFUSED,
    PROGRAM_REFUSED,
    TERMINAL_UNSERVED,
    RUN_UNKNOWN,
    NOT_TERMINAL,
    WRITE_TOO_LARGE,
    POSITION_INVALID,
    RUN_ENDED,
    INPUT_FULL,
    INPUT_CLOSED,
];

/// The codes the host met while serving a well-formed call.
const FAILED: [&str; 29] = [
    CLEANUP_UNCONFIRMED,
    RUN_UNBOUND,
    PROGRAM_MISSING,
    PROGRAM_REPLACEABLE,
    PROGRAM_SECOND_NAME,
    RUNS_FULL,
    LAUNCH_TAKEN,
    UNCONFINED_REFUSED,
    SANDBOX_REFUSED,
    AGENT_GIT_NEEDS_TOOLS,
    GIT_UNAVAILABLE_WINDOWS,
    SPAWN_FAILED,
    WRAP_REFUSED,
    NOT_CONFINED,
    LINUX_NOT_FULL,
    LINUX_HIDDEN_NEEDS_NAMESPACES,
    LINUX_HIDDEN_MOUNTED_AGAIN,
    LINUX_HIDDEN_MOUNTS_NOT_PRIVATE,
    LINUX_LIMITED_NETWORK_OFF,
    LINUX_RESOLVER_NEEDS_UDP,
    LINUX_HARNESS_UNCHECKED,
    AGENTS_SUPERVISOR_OFF,
    AGENTS_AS_ROOT,
    AGENTS_NEED_LANDLOCK,
    AGENTS_NEED_LANDLOCK_PORTS,
    AGENTS_SUPERVISOR_UNAVAILABLE,
    AGENTS_RUN_GROUP_UNAVAILABLE,
    AGENTS_HELPER_MISSING,
    MODEL_LOOPBACK_UNAVAILABLE_WINDOWS,
];

/// The `O_NOFOLLOW` flag in the form `OpenOptionsExt::custom_flags` takes, checked to fit
/// when the host is built.
#[cfg(unix)]
const NOFOLLOW: i32 = {
    let flag = rustix::fs::OFlags::NOFOLLOW.bits();
    assert!(flag <= i32::MAX as u32, "the flag fits an i32");
    flag as i32
};

/// The most entries one start sweep lists in each of the profiles and agents folders; past
/// it the listing stops and the start goes on, as no host leaves that many runs behind.
const SWEEP_ENTRIES_MAX: usize = 65_536;

/// The project a plugin's runs are confined to and the worktree inside it they may work in.
#[derive(Clone)]
pub struct RunBinding {
    pub project_root: PathBuf,
    pub worktree: PathBuf,
    /// The project's saved read and hidden folders, as `project_policy::launch_paths`
    /// answers them.
    pub paths: LaunchPaths,
}

/// The `exec` provider: it starts a plugin's pipe or git launch inside the host's installed
/// sandbox with its own profile file and agent folders, serves the run's output, input and
/// stop to the plugin that started it, and removes the run's files when the run is done. On Windows,
/// where a run's access is taken off each file it had, that goes on by itself after the call that
/// ended the run.
pub struct ExecCaps {
    layout: HostLayout,
    places: Places,
    pub(crate) git: Option<PathBuf>,
    runs: Runs,
    seq: AtomicU64,
    held: Mutex<Held>,
    #[cfg(windows)]
    later: release::later::Later,
    #[cfg(test)]
    unconfined: bool,
    #[cfg(test)]
    after_check: Option<Box<dyn Fn() + Send + Sync>>,
}

/// What the provider keeps between calls: each plugin's binding and run owner, the last
/// owner number given, and each live run it started, by kernel run id.
#[derive(Default)]
struct Held {
    bindings: HashMap<&'static str, RunBinding>,
    owners: HashMap<&'static str, Owner>,
    last_owner: u64,
    runs: HashMap<u64, Live>,
}

/// One run's profile file and agent folders, and its owner.
pub(crate) struct Leaves {
    pub(crate) owner: Owner,
    pub(crate) home: PathBuf,
    pub(crate) profile: PathBuf,
    pub(crate) folder: PathBuf,
}

/// A started run's files and the installed sandbox it runs in, kept alive until the files
/// are removed.
struct Live {
    leaves: Leaves,
    installed: InstalledSandbox,
}

impl Held {
    /// The run owner of a plugin, the next number the first time it is asked.
    /// Input: the plugin. Output: the owner.
    fn owner(&mut self, plugin: &'static str) -> Owner {
        let last = &mut self.last_owner;
        *self.owners.entry(plugin).or_insert_with(|| {
            *last += 1;
            Owner(*last)
        })
    }

    /// Takes a live run out of the table when the owner holds it. Inputs: the owner and the
    /// run. Output: the run, if the owner held it.
    fn take(&mut self, owner: Owner, id: RunId) -> Option<Live> {
        let held = self.runs.get(&id.0)?;
        if held.leaves.owner != owner {
            return None;
        }
        self.runs.remove(&id.0)
    }
}

impl ExecCaps {
    /// A provider over a prepared host layout and the places programs are found in; it fills
    /// the host's agent git once, and keeps none when another provider filled a different
    /// one. Inputs: the layout and the places. Output: the provider.
    pub(crate) fn new(layout: HostLayout, places: Places) -> Self {
        let found = if cfg!(target_os = "macos") {
            let tools = Path::new("/Library/Developer/CommandLineTools/usr/bin/git");
            fs::symlink_metadata(tools)
                .is_ok_and(|metadata| metadata.is_file())
                .then(|| tools.to_path_buf())
        } else {
            resolve_program("git", &places)
                .ok()
                .filter(|found| start_checks::only_ours(found).is_ok())
                .and_then(|found| plain_program(found.program.into_os_string(), cfg!(windows)))
                .map(PathBuf::from)
        };
        #[cfg(unix)]
        let git = found.filter(|git| SANDBOXED_GIT.get_or_init(|| git.clone()) == git);
        #[cfg(not(unix))]
        let git = found;
        Self {
            layout,
            places,
            git,
            runs: Runs::contained(kernel_sandbox::profile::warden::contained),
            seq: AtomicU64::new(1),
            held: Mutex::new(Held::default()),
            #[cfg(windows)]
            later: release::later::Later::default(),
            #[cfg(test)]
            unconfined: false,
            #[cfg(test)]
            after_check: None,
        }
    }

    /// Binds a plugin's runs to a project and a worktree inside it, replacing any binding it
    /// had. Inputs: the plugin and the binding. Output: none.
    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn bind(&self, plugin: &'static str, binding: RunBinding) {
        self.held().bindings.insert(plugin, binding);
    }

    /// Takes a plugin's binding back, so its next start is refused. Input: the plugin.
    /// Output: none.
    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn unbind(&self, plugin: &'static str) {
        self.held().bindings.remove(plugin);
    }

    /// The provider with every installed sandbox read as unconfined, for the row that shows
    /// the refusal. Output: the provider.
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn unconfined(mut self) -> Self {
        self.unconfined = true;
        self
    }

    /// The provider with a step run after the launch folder is checked and before the run
    /// starts, for the rows that change the folder between the two. Input: the step.
    /// Output: the provider.
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn after_check(mut self, step: impl Fn() + Send + Sync + 'static) -> Self {
        self.after_check = Some(Box::new(step));
        self
    }

    /// The provider with no agent git, for the row that shows every launch refused.
    /// Output: the provider.
    #[cfg(all(test, unix))]
    pub(crate) fn without_git(mut self) -> Self {
        self.git = None;
        self
    }

    /// The table of bindings, owners and run files, still served after a panic elsewhere so
    /// the provider's drop can remove what it holds. Output: the locked table.
    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the agent git is set, is the git every agent's copy names, and has a copy
    /// script, so every launch puts a sandboxed `git` first. Output: the answer.
    #[cfg(unix)]
    pub(crate) fn agent_git_ready(&self) -> bool {
        self.git.as_ref().is_some_and(|git| {
            SANDBOXED_GIT.get() == Some(git)
                && toolchains::git_script(git, toolchains::GitCopy::Worker, false).is_some()
        })
    }

    /// The program and first words that start a pipe launch, as the finder resolves its
    /// name. Input: the name. Output: the program and its words, or the code of
    /// [`program_words`].
    pub(crate) fn found(&self, name: &str) -> Result<(OsString, Vec<OsString>), &'static str> {
        program_words(name, &self.places)
    }

    /// Makes a run's files: the profile file with no follow and no reuse, then the run folder
    /// and its home and temp folders; a name taken removes what this call made. Inputs: the
    /// run key and its owner. Output: the files, or `LAUNCH_TAKEN`.
    pub(crate) fn reserve(&self, key: &str, owner: Owner) -> Result<Leaves, &'static str> {
        let profile = self.layout.profiles().join(format!("exec-{key}.sb"));
        let folder = self.layout.agents().join(key);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(NOFOLLOW);
        }
        options.open(&profile).map_err(|_| LAUNCH_TAKEN)?;
        #[cfg(unix)]
        let builder = {
            let mut builder = fs::DirBuilder::new();
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder
        };
        #[cfg(not(unix))]
        let builder = fs::DirBuilder::new();
        if builder.create(&folder).is_err() {
            removed("profile", fs::remove_file(&profile));
            return Err(LAUNCH_TAKEN);
        }
        let leaves = Leaves {
            owner,
            home: folder.join("home"),
            profile,
            folder,
        };
        let tmp = leaves.folder.join("tmp");
        if private_files::make_home(&leaves.home).is_err() || builder.create(&tmp).is_err() {
            torn_down(&leaves.folder, &leaves.profile);
            return Err(LAUNCH_TAKEN);
        }
        Ok(leaves)
    }

    /// Builds and installs the run's sandbox through the host's one entry point.
    /// Inputs: the binding and the run's files. Output: the installed sandbox, or the
    /// refusal's own engine code from [`refusal_code`], else `SANDBOX_REFUSED`.
    fn installed(
        &self,
        binding: &RunBinding,
        leaves: &Leaves,
    ) -> Result<InstalledSandbox, &'static str> {
        let installed = agent_sandbox(
            &self.layout,
            &binding.project_root,
            &binding.worktree,
            &leaves.home,
            &leaves.folder.join("tmp"),
            SandboxNetwork::Only(Vec::new()),
            &leaves.profile,
            &binding.paths,
        )
        .map_err(|error| {
            #[cfg(test)]
            eprintln!("sandbox refused: {error:?}");
            refusal_code(&error)
                .or_else(|| crate::project_policy::refusal(&error))
                .unwrap_or(SANDBOX_REFUSED)
        })?;
        #[cfg(test)]
        let installed = if self.unconfined {
            installed.unconfined()
        } else {
            installed
        };
        Ok(installed)
    }

    /// Wraps the launch in the run's installed sandbox and starts it in the run table, in the
    /// working folder the check resolved. Inputs: the resolved binding, the launch, its
    /// resolved folder, its program and first words, and the live run. Output: the run id, or
    /// the refusal code.
    fn spawned(
        &self,
        binding: &RunBinding,
        launch: &Launch,
        folder: &Path,
        words: &(OsString, Vec<OsString>),
        live: &Live,
    ) -> Result<RunId, &'static str> {
        let (program, first) = words;
        let installed = &live.installed;
        let mut command = Command::new(program);
        command.args(first).args(&launch.args).current_dir(folder);
        for var in &launch.env {
            command.env(&var.name, &var.value);
        }
        let confined = match launch.kind {
            LaunchKind::Pipe => kernel_exec_cap::confined(installed, &binding.worktree, &command),
            LaunchKind::Git => {
                kernel_exec_cap::confined_git(installed, &binding.worktree, &command)
            }
        }?;
        kernel_exec_cap::start(&self.runs, live.leaves.owner, confined)
    }

    /// Finishes each run of an owner that the run table no longer knows, which it drops when it
    /// makes room for a new run ([`Self::finish`]). Inputs: the table and the owner. Output: none.
    fn evicted(&self, held: &mut Held, owner: Owner) {
        let gone: Vec<u64> = held
            .runs
            .iter()
            .filter(|(id, live)| {
                live.leaves.owner == owner
                    && self.runs.read(owner, RunId(**id), u64::MAX).err() == Some(RUN_UNKNOWN)
            })
            .map(|(id, _)| *id)
            .collect();
        for id in gone {
            if let Some(live) = held.take(owner, RunId(id)) {
                self.finish(live);
            }
        }
    }

    /// Takes back the access of a run whose processes have all ended and removes its files, on
    /// Windows after this has answered, one run after the other. Input: the run.
    fn finish(&self, live: Live) {
        #[cfg(windows)]
        {
            #[cfg(test)]
            let layout = self.layout.clone();
            self.later.add(move || {
                #[cfg(test)]
                let _scope = crate::layout::LayoutScope::enter(&layout);
                ended(live, release::AFTER_IT);
            });
        }
        #[cfg(not(windows))]
        ended(live, release::AT_ITS_END);
    }

    /// Ends a run and finishes it ([`Self::finish`]). On Windows one whose processes are not known
    /// to have ended keeps its access and its files for the next start of the host. Inputs: the
    /// run's owner and id. Output: none once every process of it has ended, which says nothing of
    /// its access, else a code of [`Runs::stop`].
    fn halt(&self, owner: Owner, id: RunId) -> Result<(), &'static str> {
        let stopped = self.runs.stop(owner, id);
        let live = self.held().take(owner, id);
        if let Some(live) = live {
            if cfg!(windows) && stopped == Err(CLEANUP_UNCONFIRMED) {
                eprintln!("exec_run_kept_for_next_start cause=processes_not_ended");
            } else {
                self.finish(live);
            }
        }
        stopped
    }
}

impl exec::Provide for ExecCaps {
    fn start(&self, caller: &'static str, launch: Launch) -> Result<Run, Refusal> {
        let mut held = self.held();
        let binding = held
            .bindings
            .get(caller)
            .cloned()
            .ok_or_else(|| refusal(RUN_UNBOUND))?;
        if launch.terminal {
            return Err(refusal(TERMINAL_UNSERVED));
        }
        let named = !launch.program.is_empty();
        let refused = match launch.kind {
            LaunchKind::Pipe => !named || launch.program.contains(['/', '\\']),
            LaunchKind::Git => named,
        };
        if refused {
            return Err(refusal(PROGRAM_REFUSED));
        }
        let piped = match launch.kind {
            LaunchKind::Pipe => Some(self.found(&launch.program).map_err(refusal)?),
            LaunchKind::Git => None,
        };
        allowed_env(&launch.env).map_err(refusal)?;
        let binding = resolved(&binding).map_err(refusal)?;
        let folder = inside(&launch.folder, &binding.worktree).map_err(refusal)?;
        #[cfg(test)]
        if let Some(step) = &self.after_check {
            step();
        }
        #[cfg(unix)]
        if !self.agent_git_ready() {
            return Err(refusal(AGENT_GIT_NEEDS_TOOLS));
        }
        #[cfg(windows)]
        if starts_git(piped.as_ref()) {
            return Err(refusal(GIT_UNAVAILABLE_WINDOWS));
        }
        let words = match piped {
            Some(words) => words,
            None => {
                let git = self.git.clone().ok_or_else(|| refusal(PROGRAM_MISSING))?;
                (git.into_os_string(), Vec::new())
            }
        };
        let owner = held.owner(caller);
        let key = run_key(std::process::id(), self.seq.fetch_add(1, Ordering::Relaxed));
        let leaves = self.reserve(&key, owner).map_err(refusal)?;
        let installed = match self.installed(&binding, &leaves) {
            Ok(installed) => installed,
            Err(code) => {
                torn_down(&leaves.folder, &leaves.profile);
                return Err(refusal(code));
            }
        };
        let live = Live { leaves, installed };
        match self.spawned(&binding, &launch, &folder, &words, &live) {
            Ok(id) => {
                held_once(&mut held.runs, id.0, live);
                self.evicted(&mut held, owner);
                Ok(Run::from_kernel(id.0))
            }
            Err(code) => {
                self.finish(live);
                Err(refusal(code))
            }
        }
    }

    fn read(&self, caller: &'static str, run: Run, from: u64) -> Result<Output, Refusal> {
        let owner = self.held().owner(caller);
        let id = RunId(run.kernel_id());
        let read = self.runs.read(owner, id, from);
        let done = read
            .as_ref()
            .map_or_else(|code| *code == RUN_UNKNOWN, |out| out.ended);
        let live = if done {
            self.held().take(owner, id)
        } else {
            None
        };
        if let Some(live) = live {
            self.finish(live);
        }
        let out = read.map_err(refusal)?;
        Ok(Output {
            data: out.data,
            next: out.next,
            ended: out.ended,
            exit_code: out.exit_code.map(i32::cast_unsigned),
            dropped: out.dropped,
        })
    }

    fn write(&self, caller: &'static str, run: Run, data: Vec<u8>) -> Result<(), Refusal> {
        let owner = self.held().owner(caller);
        self.runs
            .write(owner, RunId(run.kernel_id()), &data)
            .map_err(refusal)
    }

    fn resize(&self, caller: &'static str, run: Run, rows: u16, cols: u16) -> Result<(), Refusal> {
        let owner = self.held().owner(caller);
        self.runs
            .resize(owner, RunId(run.kernel_id()), rows, cols)
            .map_err(refusal)
    }

    fn stop(&self, caller: &'static str, run: Run) -> Result<(), Refusal> {
        let owner = self.held().owner(caller);
        self.halt(owner, RunId(run.kernel_id())).map_err(refusal)
    }
}

impl Drop for ExecCaps {
    /// Stops every run the provider started and finishes each ([`ExecCaps::finish`]). What is not
    /// finished soon is left to the next start of the host.
    fn drop(&mut self) {
        let runs: Vec<(Owner, u64)> = {
            let held = self.held();
            let owners = held.runs.iter();
            owners.map(|(id, live)| (live.leaves.owner, *id)).collect()
        };
        for (owner, id) in runs {
            let _ = self.halt(owner, RunId(id));
        }
        #[cfg(windows)]
        if !self.later.idle(release::AT_ITS_END) {
            let waiting = self.later.stop();
            eprintln!("exec_releases_left_for_next_start waiting={waiting}");
        }
    }
}

/// The refusal a code gives: the caller's input or handle for a rejected code, the host's
/// service for a failed one. Input: the code. Output: the refusal.
fn refusal(code: &'static str) -> Refusal {
    let rejected = REJECTED.contains(&code);
    assert!(
        rejected != FAILED.contains(&code),
        "an exec code has one class: {code}"
    );
    let code = code.to_owned();
    if rejected {
        Refusal::Rejected { code }
    } else {
        Refusal::Failed { code }
    }
}

/// The program and first words that start a program by its name. Inputs: the name and the
/// places. Output: the program and its words, [`PROGRAM_REPLACEABLE`] for a file someone
/// else could replace, or `PROGRAM_MISSING`.
pub(crate) fn program_words(
    name: &str,
    places: &Places,
) -> Result<(OsString, Vec<OsString>), &'static str> {
    let found = resolve_program(name, places).map_err(|missing| {
        if start_checks::replaceable(&missing) {
            PROGRAM_REPLACEABLE
        } else {
            PROGRAM_MISSING
        }
    })?;
    start_words(found)
}

/// The program and first words that start a found file, whose files are checked here, at each
/// start. Input: the found file. Output: the program and its words, [`PROGRAM_REPLACEABLE`]
/// or `PROGRAM_MISSING`.
pub(crate) fn start_words(
    found: finding::Resolved,
) -> Result<(OsString, Vec<OsString>), &'static str> {
    start_checks::only_ours(&found)?;
    let mut words = found.argv().into_iter();
    let first = words.next().ok_or(PROGRAM_MISSING)?;
    assert!(
        found.grants().iter().any(|file| *file == *first),
        "the program that starts is one that was checked"
    );
    let program = plain_program(first, cfg!(windows)).ok_or(PROGRAM_MISSING)?;
    Ok((program, words.collect()))
}

/// The file names the finder is asked for a program name, in order, as the engine searches:
/// the name alone off Windows; on Windows `<name>.exe` then `<name>.cmd` (an npm cmd-shim the
/// finder maps to its script), and a name that already has an extension alone. Inputs: the
/// name and whether this is Windows. Output: the names.
fn program_names(name: &str, windows: bool) -> Vec<String> {
    let bare = windows && Path::new(name).extension().is_none();
    let endings: &[&str] = if bare { &[".exe", ".cmd"] } else { &[""] };
    endings
        .iter()
        .map(|ending| format!("{name}{ending}"))
        .collect()
}

/// Finds a program wherever the places look, by each of its file names ([`by_file_names`]).
/// Inputs: the name and the places. Output: the program, or why none was found.
pub(crate) fn resolve_program(
    name: &str,
    places: &Places,
) -> Result<finding::Resolved, finding::Missing> {
    let places = places.current();
    by_file_names(name, cfg!(windows), |file| finding::resolve(file, &places))
}

/// Finds a program in one folder, by each of its file names ([`by_file_names`]). Inputs: the
/// folder, the name, the places that judge the file and whether this is Windows. Output: the
/// program, whose entry is the file found, or why none was found.
pub(crate) fn resolve_in(
    folder: &Path,
    name: &str,
    places: &Places,
    windows: bool,
) -> Result<finding::Resolved, finding::Missing> {
    by_file_names(name, windows, |file| {
        finding::resolve_entry(&folder.join(file), places)
    })
}

/// Asks for a program by each of its file names in turn ([`program_names`]): the first that
/// resolves, else the first miss that is more than not found (a refused file stays the
/// answer when a later name is simply absent), else the first miss. Inputs: the name,
/// whether this is Windows and how one file name is resolved. Output: the program, or why
/// none was found.
fn by_file_names(
    name: &str,
    windows: bool,
    resolve: impl Fn(&str) -> Result<finding::Resolved, finding::Missing>,
) -> Result<finding::Resolved, finding::Missing> {
    let mut answer: Option<finding::Missing> = None;
    for file in program_names(name, windows) {
        match resolve(&file) {
            Ok(found) => return Ok(found),
            Err(missing) => {
                let replaces = answer.as_ref().is_none_or(|kept| {
                    kept.reason == finding::Reason::NotFound
                        && missing.reason != finding::Reason::NotFound
                });
                if replaces {
                    answer = Some(missing);
                }
            }
        }
    }
    Err(answer.expect("program_names gives one name at least"))
}

/// The program spelling the boundary starts: on Windows the plain drive form of the finder's
/// verbatim path (`\\?\C:\...` gives `C:\...`), none for a UNC, device or non-UTF-8 form;
/// elsewhere the program as found. Inputs: the program and whether this is Windows. Output:
/// the program, or none.
fn plain_program(program: OsString, windows: bool) -> Option<OsString> {
    if !windows {
        return Some(program);
    }
    program.to_str().and_then(windows_plain).map(OsString::from)
}

/// Whether a launch starts git: a git launch, or a pipe launch whose program as found, the
/// file Windows starts, is `git.exe` in any letter case. A program that starts git itself is
/// not seen here. Input: the pipe launch's program and first words, none for a git launch.
/// Output: the answer.
#[cfg(windows)]
fn starts_git(piped: Option<&(OsString, Vec<OsString>)>) -> bool {
    piped.is_none_or(|(program, _)| {
        Path::new(program)
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("git.exe"))
    })
}

/// The key of a run's files: the host's process id and the run's sequence number, which
/// starts at 1 and never wraps. Inputs: the process id and the sequence. Output: the key.
pub(crate) fn run_key(pid: u32, seq: u64) -> String {
    assert!((1..u64::MAX).contains(&seq), "the run key never wraps");
    format!("{pid}-{seq}")
}

/// The run key a name carries, the inverse of [`run_key`]: a process id and a sequence
/// number, spelled exactly as that key is written, so a name of any other shape is none.
/// Input: the name. Output: the key, or none.
fn key_of(name: &str) -> Option<String> {
    let (pid, seq) = name.split_once('-')?;
    let pid: u32 = pid.parse().ok()?;
    let seq: u64 = seq.parse().ok()?;
    if !(1..u64::MAX).contains(&seq) {
        return None;
    }
    let key = run_key(pid, seq);
    (key == name).then_some(key)
}

/// The names of at most [`SWEEP_ENTRIES_MAX`] entries of a folder, each one valid Unicode; a
/// folder that cannot be listed gives none, and that failure and each entry that cannot be
/// read are logged and left out. Input: the folder. Output: the names.
fn swept_names(folder: &Path) -> Vec<String> {
    let listing = match fs::read_dir(folder) {
        Ok(listing) => listing,
        Err(error) => {
            eprintln!("exec_sweep_not_listed kind={:?}", error.kind());
            return Vec::new();
        }
    };
    listing
        .take(SWEEP_ENTRIES_MAX)
        .filter_map(|entry| match entry {
            Ok(entry) => entry.file_name().into_string().ok(),
            Err(error) => {
                eprintln!("exec_sweep_entry_not_read kind={:?}", error.kind());
                None
            }
        })
        .collect()
}

/// The reparse point attribute of a Windows file, set on a link or a junction.
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// Whether the sweep acts on a run key's folder, read without following a link: a real
/// folder, or nothing there at all, which a key the profiles folder alone carries has. A
/// link, on Windows a junction or any other reparse point, a plain file, another entry kind
/// or a name that cannot be read is left alone and logged. Input: the folder. Output: the
/// answer.
fn sweepable(folder: &Path) -> bool {
    let metadata = match fs::symlink_metadata(folder) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return true,
        Err(error) => {
            eprintln!("exec_sweep_folder_not_read kind={:?}", error.kind());
            return false;
        }
    };
    #[cfg(windows)]
    let plain = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
    };
    #[cfg(not(windows))]
    let plain = true;
    let kind = metadata.file_type();
    if kind.is_dir() && !kind.is_symlink() && plain {
        return true;
    }
    eprintln!("exec_sweep_not_a_run_folder link={}", kind.is_symlink());
    false
}

/// The leftover runs of an earlier host, whatever process id a name carries, by the run keys of the
/// profiles, agents and hook folders; a name of another shape is none.
pub(crate) struct Leftovers<'a> {
    layout: &'a HostLayout,
    keys: BTreeSet<String>,
}

impl<'a> Leftovers<'a> {
    /// Reads the keys, which the host does under its instance lock before it starts a run of its
    /// own. Input: the layout, which must be the recorded one. Output: the leftovers.
    pub(crate) fn read(layout: &'a HostLayout) -> Self {
        let mut keys: BTreeSet<String> = BTreeSet::new();
        for name in swept_names(layout.profiles()) {
            let key = name
                .strip_prefix("exec-")
                .and_then(|rest| rest.strip_suffix(".sb"))
                .and_then(key_of);
            keys.extend(key);
        }
        for name in swept_names(layout.agents()) {
            keys.extend(key_of(&name));
        }
        for name in layout.hook_leftovers(SWEEP_ENTRIES_MAX) {
            keys.extend(key_of(&name));
        }
        Self { layout, keys }
    }

    /// Releases every run that ended and still has access, then removes the leftovers, each as
    /// [`torn_down`] does, but for one [`sweepable`] refuses. Runs of this host may start and end
    /// meanwhile. Output: how many keys were removed in full.
    pub(crate) fn clear(&self) -> usize {
        let staying = release::left(self.layout);
        let mut count = 0;
        for key in &self.keys {
            let folder = self.layout.agents().join(key);
            let profile = self.layout.profiles().join(format!("exec-{key}.sb"));
            if !sweepable(&folder) {
                continue;
            }
            let gone = if stays(&profile, &staying) {
                removed_after(release::Release::Failed(None), &folder, &profile)
            } else {
                torn_down(&folder, &profile)
            };
            count += usize::from(gone);
        }
        count
    }
}

/// Whether a run is one whose access was just found to stay. Inputs: its profile file and the
/// containers of those runs.
fn stays(profile: &Path, staying: &[String]) -> bool {
    #[cfg(windows)]
    let container = release::container(profile);
    #[cfg(not(windows))]
    let container: Option<String> = {
        let _ = profile;
        None
    };
    container.is_some_and(|container| staying.contains(&container))
}

/// Reads the leftover runs of an earlier host and clears them at once ([`Leftovers`]). Input: the
/// layout. Output: how many were removed in full.
#[cfg(test)]
pub(crate) fn sweep_leftovers(layout: &HostLayout) -> usize {
    Leftovers::read(layout).clear()
}

/// Holds a value under a run id the table does not hold yet; holding an id twice asserts.
/// Inputs: the table, the id and the value. Output: none.
fn held_once<T>(table: &mut HashMap<u64, T>, id: u64, value: T) {
    let earlier = table.insert(id, value);
    assert!(earlier.is_none(), "a run id is held once");
}

/// Refuses a variable off [`ENV_ALLOWED`] or one named twice, before any build.
/// Input: the variables. Output: done, or `ENV_REFUSED`.
fn allowed_env(env: &[EnvVar]) -> Result<(), &'static str> {
    for (index, var) in env.iter().enumerate() {
        let listed = ENV_ALLOWED.contains(&var.name.as_str());
        let repeated = env[..index].iter().any(|seen| seen.name == var.name);
        if !listed || repeated {
            return Err(ENV_REFUSED);
        }
    }
    Ok(())
}

/// Refuses, before any build, a working folder that is not absolute or, with every link
/// followed, not inside the bound worktree, already canonical. Inputs: the folder and the
/// worktree. Output: the folder with every link followed, which the run starts in, so a link
/// re-pointed after this check cannot move the run, or `OUTSIDE_GRANT`.
fn inside(folder: &str, worktree: &Path) -> Result<PathBuf, &'static str> {
    let folder = Path::new(folder);
    if !folder.is_absolute() {
        return Err(OUTSIDE_GRANT);
    }
    let real = canonical(folder).map_err(|_| OUTSIDE_GRANT)?;
    if !real.starts_with(worktree) {
        return Err(OUTSIDE_GRANT);
    }
    assert!(real.is_absolute());
    Ok(real)
}

/// The binding with its project and worktree in canonical form, so the boundary's roots and
/// the run's working folder are spelled the same way. Input: the binding. Output: the
/// resolved binding, or `OUTSIDE_GRANT` for a folder that does not resolve.
fn resolved(binding: &RunBinding) -> Result<RunBinding, &'static str> {
    let project_root = canonical(&binding.project_root).map_err(|_| OUTSIDE_GRANT)?;
    let worktree = canonical(&binding.worktree).map_err(|_| OUTSIDE_GRANT)?;
    Ok(RunBinding {
        project_root,
        worktree,
        paths: binding.paths.clone(),
    })
}

/// Releases a run, removes its files as [`removed_after`] does, then lets its installed sandbox go.
/// Inputs: the run, whose processes have ended, and the longest wait for other agents.
fn ended(live: Live, longest: Duration) {
    let Live { leaves, installed } = live;
    let released = release::release(&leaves.profile, longest);
    removed_after(released, &leaves.folder, &leaves.profile);
    drop(installed);
}

/// Releases a run, then removes its files in order: the agent's short temp folder while its run folder
/// still names it, its hook files, then the run folder, then the profile file. Each failure is logged
/// and the rest still run, but a run that is still there keeps every file. Inputs: the run folder,
/// which holds the agent home, and the profile file. Output: whether the run was released and every
/// removal succeeded or found nothing.
pub(crate) fn torn_down(folder: &Path, profile: &Path) -> bool {
    let released = release::release(profile, release::AT_ITS_END);
    removed_after(released, folder, profile)
}

/// The removals of [`torn_down`]. What the release could not take back in the run folder is gone with
/// that folder, so the run is released again then; of what stays after that the owner is told, once.
/// Inputs: what the release did, the run folder and the profile file.
fn removed_after(mut released: release::Release, folder: &Path, profile: &Path) -> bool {
    use release::Release;
    if released == Release::Running {
        return false;
    }
    let tmp = removed(
        "tmp",
        toolchains::remove_tmp(HOST_HOOKS.toolchain, &folder.join("home")),
    );
    let hooks = removed("hooks", remove_hooks(&folder.join("home")));
    let removal = removed("folder", (HOST_HOOKS.toolchain.remove_agent_tree)(folder));
    if let Release::Failed(Some(kept)) = &released
        && removal
        && is_below(&kept.first, folder)
    {
        released = release::release(profile, release::AT_ITS_END);
    }
    if let Release::Failed(Some(kept)) = &released {
        release::tell(profile, kept);
    }
    let profile = removed("profile", fs::remove_file(profile));
    released == Release::Done && tmp && hooks && profile && removal
}

/// Whether a path is a folder or below it, in whichever form the folder is spelled. Inputs: the path
/// in its plain form and the folder.
fn is_below(path: &str, folder: &Path) -> bool {
    let plain = folder.to_str().and_then(windows_plain).map(PathBuf::from);
    Path::new(path).starts_with(plain.as_deref().unwrap_or(folder))
}

/// Logs a removal that failed for a reason other than the file being gone already.
/// Inputs: the file's kind and the result. Output: whether the file is gone.
fn removed(kind: &str, result: io::Result<()>) -> bool {
    if let Err(error) = result
        && error.kind() != io::ErrorKind::NotFound
    {
        eprintln!("exec_leaf_not_removed leaf={kind} kind={:?}", error.kind());
        return false;
    }
    true
}

mod release;
#[cfg(test)]
mod tests;
