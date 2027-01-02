use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::Ipv4Addr;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use kernel_processes::exec::Containment;
use kernel_sandbox::editor::{self, Grants};
use kernel_sandbox::net::SandboxNetwork;
use kernel_sandbox::policy::{
    AgentAccess, AgentFilesRule, AgentNetwork, IdeAgentFiles, ide_network,
};
use kernel_sandbox::profile::ProfileHooks;
use kernel_sandbox::profile::command::{SANDBOX_EXEC, SESSION_SHIM};
use kernel_sandbox::profile::env::{LINEAGE_VARIABLE, LineageToken};
use kernel_sandbox::profile::warden;
use rustix::process::{Pid, Signal};

use super::bridge::{self, Bridge};
use super::git_shim::OwnGit;
use super::workspace::Section;
use super::{builtin, env, hide, lock, private, proxy, replace, token, workspace};
use crate::confined::{self, EDITOR_DATA as DATA};

mod kept;
mod left;
mod seat;
#[cfg(all(test, target_os = "macos"))]
pub(crate) mod tests;

pub(crate) use kept::Kept;
use left::{Ask, Left, group_there, there};
use seat::{Found, Holder, Seat};

const LAUNCHER: &str = "bin/codium-server";
/// The most editors one host runs at once.
const SERVERS_MAX: usize = 8;
const POLL: Duration = Duration::from_millis(20);
const WATCH: Duration = Duration::from_millis(250);
/// How long the server keeps a closed window's extension host, in seconds.
const RECONNECT_SECONDS: &str = "30";
const LOG_BYTES_MAX: usize = 4 * 1024 * 1024;
const LINE_BYTES_MAX: u64 = 16 * 1024;
/// The file that names a running Full access server, for the next host to end it.
const PID_FILE: &str = "server.pid";
const PORT_FILE: &str = "port";

/// The refusal for a stop that could not confirm every process of the editor ended.
pub const STOP_UNCONFIRMED: &str = "editor_stop_unconfirmed";

const STATE: &str = "editor_state_unavailable";
const START: &str = "editor_server_start_failed";
const CLOSED: &str = "editor_closed";
const STOPPED: &str = "editor_stopped";
const CHANGED: &str = "editor_access_changed";
/// How often one open follows a policy that keeps changing under it.
const CHANGES_MAX: usize = 16;

/// What a project's saved policy says about its editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    /// The access level.
    pub access: AgentAccess,
    /// The network choice an Own branch editor follows.
    pub network: AgentNetwork,
    /// Whether git in the editor runs the project's hooks.
    pub hooks: bool,
    /// What the editor may do to agents' files.
    pub agent_files: IdeAgentFiles,
}

impl Policy {
    /// What an editor under it reaches, which its pages are held to as well.
    fn reaches(self) -> SandboxNetwork {
        match self.access {
            AgentAccess::Full => SandboxNetwork::Open,
            access => ide_network(access, self.network),
        }
    }

    /// The parts of a policy a running server was built on: its network matters only on an
    /// Own branch, and the two switches only while a sandbox holds it.
    fn binding(
        self,
    ) -> (
        AgentAccess,
        Option<AgentNetwork>,
        Option<(bool, IdeAgentFiles)>,
    ) {
        let branch = self.access == AgentAccess::OwnBranch;
        let confined = self.access != AgentAccess::Full;
        (
            self.access,
            branch.then_some(self.network),
            confined.then_some((self.hooks, self.agent_files)),
        )
    }
}

/// Reads a project's policy and canonical folder from the host's records as they are when it
/// is called. Output: a fixed code for a project that is gone or cannot be read.
pub type Saved<'a> = &'a dyn Fn() -> Result<(Policy, PathBuf), &'static str>;

/// What one editor is started from, all of it the host's own records.
#[derive(Debug, Clone)]
pub struct Launch {
    /// The project's id.
    pub project: String,
    /// The project's canonical folder, as [`Servers::open`] last read it.
    pub root: PathBuf,
    /// The installed build's folder.
    pub build: PathBuf,
    /// The saved policy, as [`Servers::open`] last read it.
    pub policy: Policy,
    /// The agents whose worktrees the workspace lists, newest first.
    pub agents: Vec<Section>,
}

/// Where a running editor is reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Info {
    /// The proxy's address.
    pub address: String,
    /// The proxy's port, which also serves the webview hosts.
    pub port: u16,
    /// The file the launch's token is read from.
    pub token_file: PathBuf,
    /// The workspace file the page opens.
    pub workspace: PathBuf,
    /// Whether the project's network is open, so that nothing holds its pages.
    pub network_open: bool,
}

/// How long an editor may idle, take to listen and take to leave.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// Untouched this long, an editor stops.
    pub idle: Duration,
    /// The longest a start may take.
    pub start: Duration,
    /// The time between asking a server to leave and killing it.
    pub grace: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            idle: Duration::from_secs(15 * 60),
            start: Duration::from_secs(90),
            grace: Duration::from_secs(5),
        }
    }
}

struct Proxy {
    stop: tokio::sync::oneshot::Sender<()>,
    thread: std::thread::JoinHandle<()>,
}

struct Running {
    child: Child,
    /// What ends everything it started, sessions of their own included.
    ends: Option<Box<dyn Containment>>,
    /// What marks the processes of a Full access server where `ends` cannot follow them.
    lineage: Option<LineageToken>,
    proxy: Option<Proxy>,
    bridge: Option<Bridge>,
    policy: Policy,
    root: PathBuf,
    info: Info,
    folder: PathBuf,
    tmp: PathBuf,
    touched: Instant,
    taken: Arc<AtomicBool>,
    grace: Duration,
}

/// What an open answers with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The editor runs and is reached there.
    Listening(Info),
    /// A start, or the end of the editor before it, is under way.
    Starting,
}

/// How a project's last start stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// A start, a check or a stop is under way.
    Starting,
    /// An editor runs.
    Running,
    /// Nothing runs and no start was refused.
    Idle,
    /// The last start ended with this code.
    Refused(&'static str),
}

/// Where one project's editor stands.
#[derive(Default)]
enum Stage {
    /// None runs.
    #[default]
    Idle,
    /// One open owns the editor, to start it or to check the running one, and looks here for
    /// what others ask of it.
    Opening(Asked),
    /// One runs.
    Running(Box<Running>),
    /// One is being ended.
    Ending,
}

/// What others ask of an open that is under way.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asked {
    Nothing,
    /// Read the saved policy again.
    Reread,
    /// End it.
    Stop,
}

/// One project's editor. The lock is held to look or to move on, never during a start or a
/// stop, so nobody waits here for those unless it asks to.
#[derive(Default)]
struct Slot {
    stage: Mutex<Stage>,
    moved: Condvar,
    /// The code the last start was refused with, until another takes the editor.
    refused: Mutex<Option<&'static str>>,
}

impl Slot {
    /// Waits until no open or stop is under way. Input: whether to ask an open to end.
    fn settled(&self, stop: bool) -> MutexGuard<'_, Stage> {
        let under_way = |stage: &mut Stage| match stage {
            Stage::Opening(asked) => {
                if stop {
                    *asked = Asked::Stop;
                }
                true
            }
            Stage::Ending => true,
            Stage::Idle | Stage::Running(_) => false,
        };
        self.moved
            .wait_while(locked(&self.stage), under_way)
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Each project whose editor left something that may still run, with the name and number of each
/// program that does, none when it cannot be told which or whether one does.
pub(crate) type Remaining = Vec<(String, Vec<String>)>;

/// The editors of one host: at most one per project, each behind its own proxy, stopped
/// when idle, when its policy changes and when the host ends.
pub struct Servers {
    state: PathBuf,
    hooks: &'static ProfileHooks,
    timing: Timing,
    slots: Mutex<HashMap<String, Arc<Slot>>>,
    /// The projects whose editor runs or is being started or ended.
    seats: Mutex<BTreeSet<String>>,
    /// The projects whose editor may not open now, none for every one.
    kept: Mutex<Vec<Option<String>>>,
    left: Mutex<HashMap<String, Vec<Left>>>,
    watching: AtomicBool,
    closed: AtomicBool,
    bridge: Option<Arc<dyn bridge::Agents>>,
    git: Option<Arc<dyn OwnGit>>,
}

/// One open's hold on its project's editor. Dropping it ends the editor it still holds and
/// leaves the slot idle and the seat free, unless the open finished with a running one.
struct Opening {
    servers: Arc<Servers>,
    project: String,
    slot: Arc<Slot>,
    /// The editor that ran when the open took over.
    held: Option<Box<Running>>,
    finished: Cell<bool>,
}

impl Drop for Opening {
    fn drop(&mut self) {
        if let Some(running) = self.held.take()
            && let Err(code) = self.servers.ended(&self.project, running.stop())
        {
            eprintln!("{code}");
        }
        if !self.finished.get() {
            let mut stage = locked(&self.slot.stage);
            self.servers.vacate(&self.project, &self.slot, &mut stage);
        }
    }
}

impl Opening {
    /// What was asked since the last call; a stop stays asked.
    fn asked(&self) -> Asked {
        match &mut *locked(&self.slot.stage) {
            Stage::Opening(Asked::Reread) if self.servers.is_closed() => Asked::Stop,
            Stage::Opening(asked @ Asked::Reread) => {
                *asked = Asked::Nothing;
                Asked::Reread
            }
            Stage::Opening(Asked::Nothing) if !self.servers.is_closed() => Asked::Nothing,
            _ => Asked::Stop,
        }
    }

    /// Why a start under way must not go on. Inputs: what it was started from and the
    /// records.
    fn against(&self, launch: &Launch, saved: Saved<'_>) -> Option<&'static str> {
        match self.asked() {
            Asked::Nothing => None,
            Asked::Stop => Some(self.servers.stop_code()),
            Asked::Reread => {
                let same = saved().is_ok_and(|(policy, root)| {
                    root == launch.root && policy.binding() == launch.policy.binding()
                });
                (!same).then_some(CHANGED)
            }
        }
    }

    /// Leaves the slot with a running editor unless something was asked meanwhile. Output:
    /// the editor back in that case.
    fn finish(&self, mut running: Box<Running>) -> Result<Info, Box<Running>> {
        let mut stage = locked(&self.slot.stage);
        if !matches!(*stage, Stage::Opening(Asked::Nothing)) || self.servers.is_closed() {
            return Err(running);
        }
        self.finished.set(true);
        running.touched = Instant::now();
        let info = running.info.clone();
        *stage = Stage::Running(running);
        self.slot.moved.notify_all();
        Ok(info)
    }

    /// Carries the open to its end and keeps the code it was refused with. Inputs: the
    /// launch, the project's editor folder and the records.
    fn run(
        mut self,
        launch: Launch,
        folder: &Path,
        saved: Saved<'_>,
    ) -> Result<Info, &'static str> {
        let outcome = self.attempts(launch, folder, saved);
        if let Err(code) = outcome {
            *locked(&self.slot.refused) = Some(code);
        }
        outcome
    }

    /// Keeps or starts an editor that honours the policy and folder saved by the end.
    fn attempts(
        &mut self,
        mut launch: Launch,
        folder: &Path,
        saved: Saved<'_>,
    ) -> Result<Info, &'static str> {
        for _ in 0..CHANGES_MAX {
            let now = match self.asked() {
                Asked::Stop => Err(self.servers.stop_code()),
                Asked::Nothing | Asked::Reread => saved(),
            };
            if let Ok((policy, root)) = &now {
                (launch.policy, launch.root) = (*policy, root.clone());
            }
            let kept = self.held.take_if(|running| {
                now.is_ok()
                    && running.honours(launch.policy, &launch.root)
                    && workspace::write(folder, &launch.root, &launch.agents).is_ok()
            });
            if let Some(running) = self.held.take() {
                self.servers.ended(&launch.project, running.stop())?;
            }
            now?;
            let running = match kept {
                Some(running) => Ok(running),
                None => self
                    .servers
                    .start(&launch, folder, &|| self.against(&launch, saved)),
            };
            match running.map(|running| self.finish(running)) {
                Ok(Ok(info)) => {
                    self.servers.watch();
                    return Ok(info);
                }
                Ok(Err(running)) => self.held = Some(running),
                Err(CHANGED) => {}
                Err(code) => return Err(code),
            }
        }
        if let Some(running) = self.held.take() {
            self.servers.ended(&launch.project, running.stop())?;
        }
        Err(CHANGED)
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Servers {
    /// The editors under one state root, none running. Inputs: the state root, the sandbox
    /// hooks and the times.
    pub fn new(state: &Path, hooks: &'static ProfileHooks, timing: Timing) -> Self {
        Self {
            state: state.to_path_buf(),
            hooks,
            timing,
            slots: Mutex::default(),
            seats: Mutex::default(),
            kept: Mutex::default(),
            left: Mutex::default(),
            watching: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            bridge: None,
            git: None,
        }
    }

    /// The same editors, where one below Full access starts the host's program as its git, and
    /// that asks the host over the bridge. Without it such an editor's git only reads.
    #[must_use]
    pub(crate) fn with_git(mut self, git: Arc<dyn OwnGit>) -> Self {
        self.git = Some(git);
        self
    }

    /// The same editors, each started with a bridge to these agents. Without it a server is
    /// told of no socket and no capability.
    #[must_use]
    pub fn with_bridge(mut self, agents: Arc<dyn bridge::Agents>) -> Self {
        self.bridge = Some(agents);
        self
    }

    fn folder(&self, project: &str) -> Result<PathBuf, &'static str> {
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte);
        if project.is_empty()
            || project.len() > 128
            || project.starts_with('.')
            || !project.bytes().all(plain)
        {
            return Err("editor_project_invalid");
        }
        let state = fs::canonicalize(&self.state).map_err(|_| STATE)?;
        Ok(state.join("ide").join("project").join(project))
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    fn all(&self) -> Vec<(String, Arc<Slot>)> {
        let slots = locked(&self.slots);
        slots
            .iter()
            .map(|(project, slot)| (project.clone(), Arc::clone(slot)))
            .collect()
    }

    /// Takes a project's editor for one open, which no other open or stop may have, and a
    /// seat for it. Inputs: the project, its slot and its held stage.
    fn take(
        self: &Arc<Self>,
        project: &str,
        slot: &Arc<Slot>,
        mut stage: MutexGuard<'_, Stage>,
    ) -> Result<Opening, &'static str> {
        let mut seats = locked(&self.seats);
        if self.kept_closed(project) {
            return Err(kept::MOVING);
        }
        if !seats.contains(project) && seats.len() >= SERVERS_MAX {
            return Err("editor_servers_full");
        }
        seats.insert(project.to_owned());
        drop(seats);
        let held = match std::mem::replace(&mut *stage, Stage::Opening(Asked::Nothing)) {
            Stage::Running(running) => Some(running),
            _ => None,
        };
        *locked(&slot.refused) = None;
        Ok(Opening {
            servers: Arc::clone(self),
            project: project.to_owned(),
            slot: Arc::clone(slot),
            held,
            finished: Cell::new(false),
        })
    }

    /// Leaves a slot idle and its seat free. Inputs: the project, its slot and its held
    /// stage.
    fn vacate(&self, project: &str, slot: &Slot, stage: &mut Stage) {
        *stage = Stage::Idle;
        locked(&self.seats).remove(project);
        slot.moved.notify_all();
    }

    /// The project's editor folder and slot, where editors can run at all.
    fn place(&self, project: &str) -> Result<(PathBuf, Arc<Slot>), &'static str> {
        let folder = self.folder(project)?;
        if !editor::qualified() {
            return Err("editor_platform_unqualified");
        }
        Ok((folder, self.slot(project)))
    }

    fn slot(&self, project: &str) -> Arc<Slot> {
        let mut slots = locked(&self.slots);
        Arc::clone(slots.entry(project.to_owned()).or_default())
    }

    /// Opens a project's editor: the running one while it honours the saved policy and
    /// folder, else a new one. A policy or folder saved while it opens is followed before
    /// this returns. Returns once the server listens on loopback and no other process holds
    /// its port. Inputs: the launch, whose policy and folder are read again through `saved`
    /// after every other open and stop of this project is done.
    ///
    /// # Errors
    ///
    /// A fixed `editor_*` code, on which nothing is left running.
    pub fn open(self: &Arc<Self>, launch: &Launch, saved: Saved<'_>) -> Result<Info, &'static str> {
        let (folder, slot) = self.place(&launch.project)?;
        let opening = self.take(&launch.project, &slot, slot.settled(false))?;
        opening.run(launch.clone(), &folder, saved)
    }

    /// [`Self::open`] without the wait: the running editor when it honours the launch, else a
    /// start on a thread of its own. A second call during a start joins it. Inputs: the
    /// launch and the records, which the start reads again.
    ///
    /// # Errors
    ///
    /// A fixed `editor_*` code for what refuses before any start.
    pub fn begin(
        self: &Arc<Self>,
        launch: Launch,
        saved: impl Fn() -> Result<(Policy, PathBuf), &'static str> + Send + 'static,
    ) -> Result<Answer, &'static str> {
        let (folder, slot) = self.place(&launch.project)?;
        if self.is_closed() {
            return Err(CLOSED);
        }
        let mut stage = locked(&slot.stage);
        match &mut *stage {
            Stage::Opening(_) | Stage::Ending => return Ok(Answer::Starting),
            Stage::Running(running) => {
                if !self.kept_closed(&launch.project)
                    && running.honours(launch.policy, &launch.root)
                    && workspace::write(&folder, &launch.root, &launch.agents).is_ok()
                {
                    running.touched = Instant::now();
                    return Ok(Answer::Listening(running.info.clone()));
                }
            }
            Stage::Idle => {}
        }
        let opening = self.take(&launch.project, &slot, stage)?;
        std::thread::Builder::new()
            .name("editor-open".to_owned())
            .spawn(move || {
                if let Err(code) = opening.run(launch, &folder, &saved) {
                    eprintln!("{code}");
                }
            })
            .map_err(|_| START)?;
        Ok(Answer::Starting)
    }

    /// How the project's last start stands. It never waits for one and starts none.
    pub fn progress(&self, project: &str) -> Progress {
        let Some(slot) = self.known(project) else {
            return Progress::Idle;
        };
        match &*locked(&slot.stage) {
            Stage::Opening(_) | Stage::Ending => Progress::Starting,
            Stage::Running(_) => Progress::Running,
            Stage::Idle => locked(&slot.refused).map_or(Progress::Idle, Progress::Refused),
        }
    }

    /// Why an open that was told to end ends.
    fn stop_code(&self) -> &'static str {
        if self.is_closed() { CLOSED } else { STOPPED }
    }

    /// Stops a project's editor when the saved policy or folder is no longer the one it
    /// started with, or its server is gone, and when `used` keeps it from idling. An editor
    /// that is starting reads both again by itself, and this does not wait for it. Inputs:
    /// the project, its policy and folder, none for a project that is gone, and whether the
    /// owner is using it. Output: whether it still runs or starts.
    ///
    /// # Errors
    ///
    /// [`STOP_UNCONFIRMED`] when this stop, or an earlier one of an editor that is not running,
    /// left a process that may still be there.
    pub fn touch(
        &self,
        project: &str,
        saved: Option<(Policy, &Path)>,
        used: bool,
    ) -> Result<bool, &'static str> {
        let Some(slot) = self.known(project) else {
            return Ok(false);
        };
        let mut stage = locked(&slot.stage);
        match &mut *stage {
            Stage::Idle if !self.asked(&[project]).is_empty() => Err(STOP_UNCONFIRMED),
            Stage::Idle | Stage::Ending => Ok(false),
            Stage::Opening(asked) => {
                if *asked == Asked::Nothing {
                    *asked = Asked::Reread;
                }
                Ok(true)
            }
            Stage::Running(running) => {
                if saved.is_some_and(|(policy, root)| running.honours(policy, root)) {
                    if used {
                        running.touched = Instant::now();
                    }
                    return Ok(true);
                }
                self.end(project, &slot, stage).map(|()| false)
            }
        }
    }

    /// Where a project's running editor is reached, none while none runs.
    pub fn address(&self, project: &str) -> Option<String> {
        match &*locked(&self.known(project)?.stage) {
            Stage::Running(running) => Some(running.info.address.clone()),
            _ => None,
        }
    }

    /// Whether a project's running editor says it holds unsaved files. Output: none when no
    /// editor runs or it has said nothing.
    pub fn unsaved(&self, project: &str) -> Option<bool> {
        match &*locked(&self.known(project)?.stage) {
            Stage::Running(running) => running.bridge.as_ref()?.unsaved(),
            _ => None,
        }
    }

    /// The bridge of a project's running editor, none while none runs.
    pub(crate) fn bridge(&self, project: &str) -> Option<Arc<bridge::Served>> {
        match &*locked(&self.known(project)?.stage) {
            Stage::Running(running) => running.bridge.as_ref().map(Bridge::served),
            _ => None,
        }
    }

    /// Whether a project's running editor would go on under this policy and folder.
    pub fn would_keep(&self, project: &str, policy: Policy, root: &Path) -> bool {
        let Some(slot) = self.known(project) else {
            return false;
        };
        match &mut *locked(&slot.stage) {
            Stage::Running(running) => running.honours(policy, root),
            _ => false,
        }
    }

    /// Stops a project's editor with everything it started, a starting one too.
    ///
    /// # Errors
    ///
    /// [`STOP_UNCONFIRMED`].
    pub fn stop(&self, project: &str) -> Result<(), &'static str> {
        let Some(slot) = self.known(project) else {
            return Ok(());
        };
        let opening = matches!(*locked(&slot.stage), Stage::Opening(_));
        self.end(project, &slot, slot.settled(true))?;
        if opening && self.unconfirmed(project) {
            return Err(STOP_UNCONFIRMED);
        }
        Ok(())
    }

    /// [`Self::stop`] for a folder that is about to change, every editor at the same time. Input: the
    /// project, none for every one.
    ///
    /// # Errors
    ///
    /// What this stop or an earlier one left that may still run, asked again just now.
    pub(crate) fn leave(&self, project: Option<&str>) -> Result<(), Remaining> {
        let named = project.map(|project| vec![project.to_owned()]);
        std::thread::scope(|scope| {
            for project in named.clone().unwrap_or_else(|| self.running()) {
                scope.spawn(move || {
                    if let Err(code) = self.stop(&project) {
                        eprintln!("{code} project={project}");
                    }
                });
            }
        });
        let left = match named {
            Some(named) => self.asked_idle(named),
            None => self.asked_again(),
        };
        left.is_empty().then_some(()).ok_or(left)
    }

    /// Asks, where no editor runs, whether anything the editor of each project left still runs, and
    /// ends what it may end. Output: what is left.
    pub(crate) fn asked_again(&self) -> Remaining {
        let mut projects: Vec<String> = locked(&self.left).keys().cloned().collect();
        projects.extend(self.all().into_iter().map(|(project, _)| project));
        self.asked_idle(projects)
    }

    /// [`Self::asked_again`], for what ran under another policy or folder than the project has now.
    /// Input: both as saved now, none for a project to leave out.
    pub(crate) fn asked_after_a_change(
        &self,
        saved: impl Fn(&str) -> Option<Result<(Policy, PathBuf), String>>,
    ) -> Remaining {
        let mut remaining = self.asked_again();
        remaining.retain(|(project, _)| {
            saved(project).is_some_and(|now| {
                let now = now.ok().map(|(policy, root)| (policy.binding(), root));
                let all = locked(&self.left);
                let mut left = all.get(project).into_iter().flatten();
                left.any(|left| {
                    let under = left.under.as_ref();
                    let under = under.map(|(policy, root)| (policy.binding(), root.clone()));
                    under.is_none() || under != now
                })
            })
        });
        remaining
    }

    fn known(&self, project: &str) -> Option<Arc<Slot>> {
        locked(&self.slots).get(project).cloned()
    }

    /// Ends the editor a held stage runs, if any, with the lock released meanwhile.
    fn end(
        &self,
        project: &str,
        slot: &Slot,
        mut stage: MutexGuard<'_, Stage>,
    ) -> Result<(), &'static str> {
        let running = match std::mem::take(&mut *stage) {
            Stage::Running(running) => running,
            other => {
                *stage = other;
                return Ok(());
            }
        };
        *stage = Stage::Ending;
        drop(stage);
        let stopped = self.ended(project, running.stop());
        self.vacate(project, slot, &mut locked(&slot.stage));
        stopped
    }

    /// Stops every editor and refuses any later start.
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        for (project, _) in self.all() {
            if let Err(code) = self.stop(&project) {
                eprintln!("{code}");
            }
        }
    }

    /// The projects with a running or starting editor. It never waits for a start.
    pub fn running(&self) -> Vec<String> {
        locked(&self.seats).iter().cloned().collect()
    }

    /// Whether a stop of this project's editor left a process that may still be there, asked again
    /// just now.
    pub fn unconfirmed(&self, project: &str) -> bool {
        !self.asked_idle(vec![project.to_owned()]).is_empty()
    }

    /// [`Self::asked`] for projects whose editors may run. Where one does, nothing is asked and what a
    /// stop left is not told to have ended. What another call asks of just now is waited for.
    fn asked_idle(&self, mut projects: Vec<String>) -> Remaining {
        projects.sort();
        projects.dedup();
        let holds = |project: &String| locked(&self.left).contains_key(project);
        projects.retain(|project| holds(project) || self.known(project).is_some());
        let slots: Vec<_> = projects.iter().map(|project| self.slot(project)).collect();
        let mut stages = Vec::new();
        let mut idle = Vec::new();
        let mut remaining = Remaining::new();
        for (project, slot) in projects.iter().zip(&slots) {
            let stage = locked(&slot.stage);
            match &*stage {
                Stage::Idle => {
                    idle.push(project.as_str());
                    stages.push(stage);
                }
                _ if holds(project) => remaining.push((project.clone(), Vec::new())),
                _ => {}
            }
        }
        remaining.extend(self.asked(&idle));
        remaining.sort();
        remaining
    }

    /// Asks whether anything the stops of some projects' editors left still runs, and ends what it may
    /// end, all at once. Each one's stage must be held idle, or be held by the open that asks, since
    /// asking would end an editor that runs. Input: the projects. Output: what is left.
    fn asked(&self, projects: &[&str]) -> Remaining {
        let mut taken = Vec::new();
        for project in projects {
            let stops = locked(&self.left).remove(*project);
            let named = |left| ((*project).to_owned(), left);
            taken.extend(stops.into_iter().flatten().map(named));
        }
        let (still, named) = left::asked(taken);
        let mut all = locked(&self.left);
        for (project, left) in still {
            all.entry(project).or_default().push(left);
        }
        named.into_iter().collect()
    }

    /// Records what a stop left. Output: the stop's own answer.
    fn ended(&self, project: &str, stopped: Result<(), Left>) -> Result<(), &'static str> {
        stopped.map_err(|left| {
            let mut all = locked(&self.left);
            all.entry(project.to_owned()).or_default().push(left);
            STOP_UNCONFIRMED
        })
    }

    /// Ends the Full access servers an earlier host recorded and left running, and keeps of each
    /// project's confined editor that something of it may run, which the next ask settles.
    pub fn sweep_left(&self) {
        let Ok(entries) = fs::read_dir(self.state.join("ide").join("project")) else {
            return;
        };
        for entry in entries.flatten() {
            sweep(&entry.path());
            let project = entry.file_name().to_string_lossy().into_owned();
            if let Some(data) = confined::of_editor(&self.state, &project) {
                let left = Left::by_an_earlier_host(data);
                locked(&self.left).entry(project).or_default().push(left);
            }
        }
    }

    fn watch(self: &Arc<Self>) {
        if self.watching.swap(true, Ordering::SeqCst) {
            return;
        }
        let servers: Weak<Self> = Arc::downgrade(self);
        let spawned = std::thread::Builder::new()
            .name("editor-watch".to_owned())
            .spawn(move || {
                while let Some(servers) = servers.upgrade() {
                    if servers.closed.load(Ordering::SeqCst) {
                        break;
                    }
                    servers.reap();
                    drop(servers);
                    std::thread::sleep(WATCH);
                }
            });
        if spawned.is_err() {
            self.watching.store(false, Ordering::SeqCst);
        }
    }

    /// Ends every editor that crashed, lost its port or was left alone too long.
    fn reap(&self) {
        for (project, slot) in self.all() {
            let mut stage = locked(&slot.stage);
            let Stage::Running(running) = &mut *stage else {
                continue;
            };
            if running.serving() && running.touched.elapsed() < self.timing.idle {
                continue;
            }
            if let Err(code) = self.end(&project, &slot, stage) {
                eprintln!("{code}");
            }
        }
    }

    /// Starts a project's server and its proxy. Inputs: the launch, the project's editor
    /// folder and what says, when asked, why the start must not go on.
    fn start(
        &self,
        launch: &Launch,
        folder: &Path,
        against: &dyn Fn() -> Option<&'static str>,
    ) -> Result<Box<Running>, &'static str> {
        let build = checked(&launch.build)?;
        let state = fs::canonicalize(&self.state).map_err(|_| STATE)?;
        for path in [&state.join("ide"), &state.join("ide").join("project")] {
            private(path).map_err(|_| STATE)?;
        }
        private(folder).map_err(|_| STATE)?;
        sweep(folder);
        for (_, programs) in self.asked(&[&launch.project]) {
            eprintln!("editor_earlier_left {}", programs.len());
        }
        let server_data = folder.join(DATA);
        let extensions = folder.join("extensions");
        private(&extensions).map_err(|_| STATE)?;
        let git = self.git.as_ref().and_then(|git| git.program());
        let written = lock::write(folder, &server_data, launch.policy.access, git.as_deref())?;
        builtin::install(&extensions)?;
        let workspace = workspace::write(folder, &launch.root, &launch.agents)?;
        let (token_file, token) = token::issue(folder).map_err(|_| STATE)?;
        let listener = bind_proxy(folder)?;
        let port = listener.local_addr().map_err(|_| STATE)?.port();
        let upstream = kernel_processes::spawn_gate::bind_tcp_std((Ipv4Addr::LOCALHOST, 0))
            .and_then(|socket| socket.local_addr())
            .map_err(|_| "editor_port_unavailable")?
            .port();
        let tmp = kernel_sandbox::toolchains::make_tmp(self.hooks.toolchain, &server_data)
            .map_err(|_| STATE)?;

        let bridge = self.bridged(launch, folder, &tmp)?;
        let access = launch.policy.access;
        let confined = access != AgentAccess::Full;
        let user_data = lock::user_data(&server_data);
        let ceiling = env::ceiling(&launch.root)?;
        let git_config = folder.join("gitconfig");
        let identity = identity(&launch.root);
        let text = env::git_config(
            identity
                .as_ref()
                .map(|(name, email)| (name.as_str(), email.as_str())),
        );
        replace(folder, &git_config, text.as_bytes()).map_err(|_| STATE)?;
        let launcher = build.join(LAUNCHER);
        let mut readable = vec![&token_file, &workspace, &written.locked, &git_config]
            .into_iter()
            .map(PathBuf::as_path)
            .collect::<Vec<_>>();
        readable.extend(bridge.as_ref().map(Bridge::capability));
        let mut command = if confined {
            let machine = lock::machine_folder(&server_data);
            let grants = Grants {
                data: &state,
                root: &launch.root,
                build: &build,
                home: &server_data,
                tmp: &tmp,
                writable: &[],
                read_only: &[extensions.as_path()],
                readable: &readable,
                locked: &[machine.as_path()],
            };
            let network = ide_network(access, launch.policy.network);
            let rule = AgentFilesRule {
                choice: launch.policy.agent_files,
                older_agents: false,
            };
            let profile =
                editor::install(self.hooks, folder, &grants, upstream, network, &[], rule)
                    .map_err(|_| "editor_sandbox_invalid")?;
            let mut command = Command::new(SANDBOX_EXEC);
            command
                .arg("-f")
                .arg(profile)
                .args(SESSION_SHIM)
                .arg(&launcher);
            command
        } else {
            Command::new(&launcher)
        };
        command
            .args(["--host", "127.0.0.1", "--port"])
            .arg(upstream.to_string())
            .arg("--connection-token-file")
            .arg(&token_file)
            .arg("--server-data-dir")
            .arg(&server_data)
            .arg("--user-data-dir")
            .arg(&user_data)
            .arg("--extensions-dir")
            .arg(&extensions)
            .arg("--accept-server-license-terms")
            .args(["--telemetry-level", "off"])
            .args(["--reconnection-grace-time", RECONNECT_SECONDS]);
        if confined {
            command.arg("--disable-workspace-trust");
        }
        let git = confined.then_some(env::Git {
            ceiling: &ceiling,
            config: &git_config,
            hooks: launch.policy.hooks,
        });
        command
            .env_clear()
            .envs(env::server(
                std::env::vars_os(),
                &written.locked,
                access,
                git,
            ))
            .env("TMPDIR", &tmp)
            .current_dir(&server_data)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        if let Some(bridge) = &bridge {
            command
                .env(bridge::SOCKET_VARIABLE, bridge.socket())
                .env(bridge::CAPABILITY_VARIABLE, bridge.capability());
        }
        let lineage = if confined || cfg!(target_os = "macos") {
            None
        } else {
            let lineage = LineageToken::new().ok_or(START)?;
            command.env(LINEAGE_VARIABLE, lineage.as_str());
            Some(lineage)
        };
        let spawn = match confined {
            true => warden::contained,
            false => warden::followed,
        };
        let (mut child, ends) = spawn(&mut command).map_err(|_| START)?;
        keep_log(&mut child, folder, &token);
        let taken = Arc::new(AtomicBool::new(false));
        let info = Info {
            address: format!("http://127.0.0.1:{port}"),
            port,
            token_file,
            workspace,
            network_open: launch.policy.reaches() == SandboxNetwork::Open,
        };
        let mut running = Box::new(Running {
            child,
            ends,
            lineage,
            proxy: None,
            bridge,
            policy: launch.policy,
            root: launch.root.clone(),
            info,
            folder: folder.to_path_buf(),
            tmp,
            touched: Instant::now(),
            taken,
            grace: self.timing.grace,
        });
        let ready = if confined && running.ends.is_none() {
            Err("editor_not_contained")
        } else {
            running
                .record()
                .and_then(|()| running.ready(upstream, self.timing.start, against))
                .and_then(|seat| {
                    let site = running.site(&build, seat, upstream, token)?;
                    running.proxy = Some(serve(listener, site)?);
                    Ok(())
                })
        };
        let Err(code) = ready else {
            return Ok(running);
        };
        let stopped = self.ended(&launch.project, running.stop());
        if code == CHANGED {
            stopped?;
        }
        Err(code)
    }

    /// The launch's bridge, when these editors have one.
    fn bridged(
        &self,
        launch: &Launch,
        folder: &Path,
        tmp: &Path,
    ) -> Result<Option<Bridge>, &'static str> {
        self.bridge
            .as_ref()
            .map(|agents| {
                let agents = Arc::clone(agents);
                let bridge = Bridge::open(folder, tmp, &launch.project, &launch.root, agents)
                    .map_err(|_| "editor_bridge_unavailable")?;
                if let Some(git) = &self.git
                    && launch.policy.access != AgentAccess::Full
                {
                    bridge.serves_git(Arc::clone(git));
                }
                Ok(bridge)
            })
            .transpose()
    }
}

impl Drop for Servers {
    fn drop(&mut self) {
        self.close();
    }
}

impl Running {
    fn group(&self) -> Pid {
        Pid::from_child(&self.child)
    }

    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Whether it still runs with its own port.
    fn serving(&mut self) -> bool {
        self.alive() && !self.taken.load(Ordering::SeqCst)
    }

    /// Whether it still serves what a saved policy and folder say.
    fn honours(&mut self, policy: Policy, root: &Path) -> bool {
        self.root == root && self.policy.binding() == policy.binding() && self.serving()
    }

    fn record(&self) -> Result<(), &'static str> {
        if self.policy.access != AgentAccess::Full {
            return Ok(());
        }
        let text = format!("{}\n", self.child.id());
        replace(&self.folder, &self.folder.join(PID_FILE), text.as_bytes()).map_err(|_| STATE)
    }

    /// Waits until the server's own group listens on its port. Inputs: the port, the longest
    /// wait and what says why the start must not go on. Output: the listener's seat.
    fn ready(
        &mut self,
        port: u16,
        limit: Duration,
        against: &dyn Fn() -> Option<&'static str>,
    ) -> Result<Seat, &'static str> {
        let began = Instant::now();
        loop {
            if let Some(code) = against() {
                return Err(code);
            }
            match seat::find(port, self.group()) {
                Found::Ours(seat) => return Ok(seat),
                Found::Another => return Err("editor_server_port_taken"),
                Found::Nobody | Found::Unread => {}
            }
            if !self.alive() {
                return Err("editor_server_exited");
            }
            if began.elapsed() >= limit {
                return Err("editor_server_start_timeout");
            }
            std::thread::sleep(POLL);
        }
    }

    fn site(
        &self,
        build: &Path,
        seat: Seat,
        upstream: u16,
        token: String,
    ) -> Result<proxy::Site, &'static str> {
        let taken = Arc::clone(&self.taken);
        let mut sealing = [0_u8; proxy::KEY_BYTES];
        getrandom::fill(&mut sealing).map_err(|_| STATE)?;
        Ok(proxy::Site {
            sealing,
            port: self.info.port,
            upstream,
            pre: build.join(proxy::PRE),
            token,
            workspace: self.info.workspace.to_str().ok_or(STATE)?.to_owned(),
            defaults: serde_json::Value::Object(lock::page_defaults()),
            network: self.policy.reaches(),
            served: Box::new(move || {
                let holds = seat.holds();
                if holds == Holder::Lost {
                    taken.store(true, Ordering::SeqCst);
                }
                holds == Holder::Ours
            }),
        })
    }

    /// Ends the editor: its proxy first, then its server with a grace, then everything it
    /// started, sessions of their own included. Where nothing follows what a Full access server
    /// starts, a process that left the group is named, never signalled.
    fn stop(mut self) -> Result<(), Left> {
        drop(self.bridge.take());
        if let Some(proxy) = self.proxy.take() {
            let _ = proxy.stop.send(());
            let _ = proxy.thread.join();
        }
        let group = self.group();
        let outside = self
            .lineage
            .as_ref()
            .map(|lineage| started(self.child.id(), lineage.as_str()));
        let present = || group_there(group);
        if present() {
            let _ = rustix::process::kill_process_group(group, Signal::TERM);
        }
        let grace = Instant::now() + self.grace;
        while (self.alive() || present()) && Instant::now() < grace {
            std::thread::sleep(POLL);
        }
        let ask = self.ended();
        let limit = Instant::now() + Duration::from_secs(2);
        while (self.alive() || present()) && Instant::now() < limit {
            let _ = rustix::process::kill_process_group(group, Signal::KILL);
            std::thread::sleep(POLL);
        }
        let _ = token::remove(&self.folder);
        let _ = fs::remove_file(self.folder.join(PID_FILE));
        let outside = outside.into_iter().flatten().filter_map(Pid::from_raw);
        let left = Left {
            processes: outside.filter(|pid| there(*pid)).collect(),
            group: (self.alive() || present()).then_some(group),
            ask,
            under: Some((self.policy, self.root.clone())),
        };
        for pid in &left.processes {
            eprintln!("editor_process_left pid={}", pid.as_raw_nonzero());
        }
        if left.ask.is_some() || left.group.is_some() || !left.processes.is_empty() {
            return Err(left);
        }
        let _ = fs::remove_dir_all(&self.tmp);
        Ok(())
    }

    /// Ends what the server started where its group does not reach. Output: what to ask again, none
    /// once all of it has ended.
    fn ended(&mut self) -> Option<Ask> {
        let confined = self.policy.access != AgentAccess::Full;
        let ends = self.ends.take();
        if !confined {
            let (cause, kept) = ends?.end_or_keep().err()?;
            eprintln!("editor_not_ended {cause}");
            return Some(Ask::Followed(kept));
        }
        let cause = match ends.map(Containment::end) {
            Some(Ok(())) => return None,
            Some(Err(cause)) => cause,
            None => "not_contained",
        };
        eprintln!("editor_not_ended {cause}");
        let home = self.folder.join(DATA);
        let left = confined::ended(&[Some(home.clone())]).remove(0).is_err();
        left.then_some(Ask::Sandbox(home))
    }
}

/// What a short system command wrote. Inputs: the program and its arguments. Output: its
/// text, or none when it did not start or ended badly.
pub(super) fn said(program: &str, arguments: &[&str]) -> Option<String> {
    let mut asked = Command::new(program);
    asked.args(arguments).stdin(Stdio::null());
    asked.stdout(Stdio::piped()).stderr(Stdio::null());
    let ended = kernel_processes::spawn_gate::output(&mut asked).ok()?;
    let text = String::from_utf8_lossy(&ended.stdout);
    ended.status.success().then(|| text.into())
}

/// The processes a Full access server started that are running now: its descendants and any
/// that carry its launch's token.
fn started(leader: u32, lineage: &str) -> Vec<i32> {
    let table = |arguments: &[&str]| said("/bin/ps", arguments).unwrap_or_default();
    let parents: Vec<(i32, i32)> = table(&["-axo", "pid=,ppid="])
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            Some((words.next()?.parse().ok()?, words.next()?.parse().ok()?))
        })
        .collect();
    let mut found: Vec<i32> = vec![i32::try_from(leader).unwrap_or(0)];
    let mut read = 0;
    while read < found.len() {
        let parent = found[read];
        for (pid, _) in parents.iter().filter(|(_, above)| *above == parent) {
            if !found.contains(pid) {
                found.push(*pid);
            }
        }
        read += 1;
    }
    let mark = format!("{LINEAGE_VARIABLE}={lineage}");
    for line in table(&["-axEww", "-o", "pid=,command="]).lines() {
        let pid = line
            .split_whitespace()
            .next()
            .and_then(|word| word.parse().ok());
        if let Some(pid) = pid
            && line.contains(&mark)
            && !found.contains(&pid)
        {
            found.push(pid);
        }
    }
    found.remove(0);
    found
}

/// Ends a Full access server an earlier host left, when the recorded process still runs that
/// project's server: its command names the project's server data folder.
fn sweep(folder: &Path) {
    let record = folder.join(PID_FILE);
    let pid = fs::read_to_string(&record)
        .ok()
        .and_then(|text| text.trim_end().parse::<i32>().ok())
        .filter(|pid| *pid > 1);
    let Some(pid) = pid else {
        return;
    };
    let arguments = ["-ww", "-o", "command=", "-p", &pid.to_string()];
    let command = said("/bin/ps", &arguments);
    let data = folder.join(DATA);
    let ours = command
        .zip(data.to_str())
        .is_some_and(|(command, data)| command.contains(data));
    if ours && let Some(group) = Pid::from_raw(pid) {
        let _ = rustix::process::kill_process_group(group, Signal::KILL);
    }
    let _ = fs::remove_file(record);
}

/// The owner's commit identity as git reads it in the project.
fn identity(project: &Path) -> Option<(String, String)> {
    let folder = project.to_str()?;
    let read = |key: &str| {
        let value = said("/usr/bin/git", &["-C", folder, "config", "--get", key])?;
        let value = value.trim_end().to_owned();
        (!value.is_empty() && value.len() <= 256).then_some(value)
    };
    Some((read("user.name")?, read("user.email")?))
}

/// The build's canonical folder, which holds the launcher, the runtime, the server and the
/// webview files.
fn checked(build: &Path) -> Result<PathBuf, &'static str> {
    let real = fs::canonicalize(build).map_err(|_| "editor_build_missing")?;
    let file =
        |name: &str| fs::symlink_metadata(real.join(name)).is_ok_and(|found| found.is_file());
    if !file(LAUNCHER) || !file("node") || !file(hide::SERVER) || !real.join(proxy::PRE).is_dir() {
        return Err("editor_build_invalid");
    }
    Ok(real)
}

/// The proxy's listener: on the port this project's page is recorded at, so the page keeps
/// its stored layout, else on one the system picks. The record is made once: while another
/// process has the port, the page is served elsewhere and the record waits for it.
fn bind_proxy(folder: &Path) -> Result<std::net::TcpListener, &'static str> {
    let bind = |port: u16| {
        kernel_processes::spawn_gate::bind_tcp_std((Ipv4Addr::LOCALHOST, port))
            .map_err(|_| "editor_port_unavailable")
    };
    let record = folder.join(PORT_FILE);
    let recorded: Option<std::num::NonZeroU16> = fs::read_to_string(&record)
        .ok()
        .and_then(|text| text.trim_end().parse().ok());
    if let Some(port) = recorded {
        return bind(port.get()).or_else(|_| bind(0));
    }
    let listener = bind(0)?;
    let port = listener.local_addr().map_err(|_| STATE)?.port();
    replace(folder, &record, format!("{port}\n").as_bytes()).map_err(|_| STATE)?;
    Ok(listener)
}

/// Serves the proxy on a thread of its own, whose end ends every connection.
fn serve(listener: std::net::TcpListener, site: proxy::Site) -> Result<Proxy, &'static str> {
    listener.set_nonblocking(true).map_err(|_| STATE)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .map_err(|_| STATE)?;
    let listener = {
        let _inside = runtime.enter();
        tokio::net::TcpListener::from_std(listener).map_err(|_| STATE)?
    };
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let thread = std::thread::Builder::new()
        .name("editor-proxy".to_owned())
        .spawn(move || {
            runtime.block_on(async {
                tokio::spawn(proxy::serve(listener, site));
                let _ = stopped.await;
            });
            runtime.shutdown_timeout(Duration::from_secs(1));
        })
        .map_err(|_| STATE)?;
    Ok(Proxy { stop, thread })
}

/// Copies the server's output into `server.log`, new each launch and bounded, with the token
/// taken out of every line. A line too long to hold a whole token safely is left out.
fn keep_log(child: &mut Child, folder: &Path, token: &str) {
    let log = fs::File::create(folder.join("server.log")).ok();
    let log = Arc::new(Mutex::new((log, 0_usize)));
    let outputs: [Option<Box<dyn Read + Send>>; 2] = [
        child.stdout.take().map(|out| Box::new(out) as _),
        child.stderr.take().map(|out| Box::new(out) as _),
    ];
    for output in outputs.into_iter().flatten() {
        let (log, token) = (Arc::clone(&log), token.to_owned());
        let _ = std::thread::Builder::new()
            .name("editor-log".to_owned())
            .spawn(move || {
                let mut reader = BufReader::new(output);
                let mut line = Vec::new();
                let mut cut = false;
                loop {
                    line.clear();
                    match (&mut reader)
                        .take(LINE_BYTES_MAX)
                        .read_until(b'\n', &mut line)
                    {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    let whole = line.ends_with(b"\n");
                    let keep = whole && !cut;
                    cut = !whole;
                    if !keep {
                        continue;
                    }
                    let text = String::from_utf8_lossy(&line).replace(&token, "<redacted>");
                    let mut log = locked(&log);
                    let (file, kept) = &mut *log;
                    if *kept + text.len() <= LOG_BYTES_MAX
                        && let Some(file) = file
                        && file.write_all(text.as_bytes()).is_ok()
                    {
                        *kept += text.len();
                    }
                }
            });
    }
}
