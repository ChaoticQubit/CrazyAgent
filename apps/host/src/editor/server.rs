use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::Ipv4Addr;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use kernel_sandbox::editor::{self, Grants};
use kernel_sandbox::policy::{AgentAccess, AgentFilesRule, AgentNetwork, IdeAgentFiles};
use kernel_sandbox::profile::ProfileHooks;
use kernel_sandbox::profile::command::{SANDBOX_EXEC, SESSION_SHIM};
use kernel_sandbox::profile::env::{LINEAGE_VARIABLE, LineageToken};
use kernel_sandbox::profile::warden::{self, FIRE_TIME, Warden};
use rustix::process::{Pid, Signal};

use super::bridge::{self, Bridge};
use super::workspace::Section;
use super::{env, lock, private, proxy, replace, token, workspace};

#[cfg(all(test, target_os = "macos"))]
mod tests;

const LAUNCHER: &str = "bin/codium-server";
const SERVER_MAIN: &str = "out/server-main.js";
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
    /// Whether a server started under this policy still honours `saved`: the same level, the
    /// same network where the level reads it, and below Full access the same switches.
    fn holds(self, saved: Self) -> bool {
        self.access == saved.access
            && (saved.access != AgentAccess::OwnBranch || self.network == saved.network)
            && (saved.access == AgentAccess::Full
                || (self.hooks == saved.hooks && self.agent_files == saved.agent_files))
    }
}

/// What one editor is started from, all of it the host's own records.
#[derive(Debug, Clone)]
pub struct Launch {
    /// The project's id.
    pub project: String,
    /// The project's canonical folder.
    pub root: PathBuf,
    /// The installed build's folder.
    pub build: PathBuf,
    /// The saved policy.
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
    warden: Option<Warden>,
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

type Slot = Arc<Mutex<Option<Running>>>;

/// The editors of one host: at most one per project, each behind its own proxy, stopped
/// when idle, when its policy changes and when the host ends.
pub struct Servers {
    state: PathBuf,
    hooks: &'static ProfileHooks,
    timing: Timing,
    slots: Mutex<HashMap<String, Slot>>,
    unconfirmed: Mutex<HashSet<String>>,
    watching: AtomicBool,
    closed: AtomicBool,
    bridge: Option<Arc<dyn bridge::Agents>>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a project's editor runs or is being started or stopped.
fn busy(slot: &Slot) -> bool {
    slot.try_lock().map_or(true, |held| held.is_some())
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
            unconfirmed: Mutex::default(),
            watching: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            bridge: None,
        }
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

    fn slot(&self, project: &str) -> Slot {
        Arc::clone(locked(&self.slots).entry(project.to_owned()).or_default())
    }

    fn all(&self) -> Vec<(String, Slot)> {
        locked(&self.slots)
            .iter()
            .map(|(project, slot)| (project.clone(), Arc::clone(slot)))
            .collect()
    }

    /// Opens a project's editor: the running one while it honours the launch's policy and
    /// folder, else a new one. Returns once the server listens on loopback and no other
    /// process holds its port.
    ///
    /// # Errors
    ///
    /// A fixed `editor_*` code, on which nothing is left running.
    pub fn open(self: &Arc<Self>, launch: &Launch) -> Result<Info, &'static str> {
        let folder = self.folder(&launch.project)?;
        if !editor::qualified() {
            return Err("editor_platform_unqualified");
        }
        let running = self
            .all()
            .iter()
            .filter(|(project, slot)| *project != launch.project && busy(slot))
            .count();
        if running >= SERVERS_MAX {
            return Err("editor_servers_full");
        }
        let slot = self.slot(&launch.project);
        let mut held = locked(&slot);
        if self.closed.load(Ordering::SeqCst) {
            return Err("editor_closed");
        }
        if let Some(running) = held.as_mut()
            && running.holds(launch.policy, &launch.root)
            && running.alive()
        {
            running.touched = Instant::now();
            let sections = workspace::write(&running.folder, &running.root, &launch.agents)?;
            assert_eq!(sections, running.info.workspace);
            return Ok(running.info.clone());
        }
        if let Some(running) = held.take() {
            self.ended(&launch.project, running.stop())?;
        }
        *held = Some(self.start(launch, &folder)?);
        let info = held.as_ref().map(|running| running.info.clone());
        drop(held);
        self.watch();
        info.ok_or(START)
    }

    /// Stops a project's editor when the saved policy or folder is no longer the one it
    /// started with, or its server is gone, and when `used` keeps it from idling. Inputs:
    /// the project, its policy and folder, none for a project that is gone, and whether the
    /// owner is using it. Output: whether it still runs.
    ///
    /// # Errors
    ///
    /// [`STOP_UNCONFIRMED`].
    pub fn touch(
        &self,
        project: &str,
        saved: Option<(Policy, &Path)>,
        used: bool,
    ) -> Result<bool, &'static str> {
        let slot = self.slot(project);
        let mut held = locked(&slot);
        let Some(running) = held.as_mut() else {
            return Ok(false);
        };
        if saved.is_some_and(|(policy, root)| running.holds(policy, root)) && running.alive() {
            if used {
                running.touched = Instant::now();
            }
            return Ok(true);
        }
        match held.take() {
            Some(running) => self.ended(project, running.stop()).map(|()| false),
            None => Ok(false),
        }
    }

    /// Stops a project's editor with everything it started.
    ///
    /// # Errors
    ///
    /// [`STOP_UNCONFIRMED`].
    pub fn stop(&self, project: &str) -> Result<(), &'static str> {
        let slot = self.slot(project);
        let taken = locked(&slot).take();
        match taken {
            Some(running) => self.ended(project, running.stop()),
            None => Ok(()),
        }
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
        self.all()
            .into_iter()
            .filter(|(_, slot)| busy(slot))
            .map(|(project, _)| project)
            .collect()
    }

    /// Whether a stop of this project's editor left a process it could not end.
    pub fn unconfirmed(&self, project: &str) -> bool {
        locked(&self.unconfirmed).contains(project)
    }

    fn ended(&self, project: &str, stopped: Result<(), &'static str>) -> Result<(), &'static str> {
        if stopped.is_err() {
            locked(&self.unconfirmed).insert(project.to_owned());
        }
        stopped
    }

    /// Ends the Full access servers an earlier host recorded and left running; a confined
    /// one ends with its host by itself.
    pub fn sweep_left(&self) {
        let Ok(entries) = fs::read_dir(self.state.join("ide").join("project")) else {
            return;
        };
        for entry in entries.flatten().take(256) {
            sweep(&entry.path());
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

    fn reap(&self) {
        for (project, slot) in self.all() {
            let Ok(mut held) = slot.try_lock() else {
                continue;
            };
            let idle = self.timing.idle;
            let over = held.as_mut().is_some_and(|running| {
                !running.alive()
                    || running.taken.load(Ordering::SeqCst)
                    || running.touched.elapsed() >= idle
            });
            if over
                && let Some(running) = held.take()
                && let Err(code) = self.ended(&project, running.stop())
            {
                eprintln!("{code}");
            }
        }
    }

    fn start(&self, launch: &Launch, folder: &Path) -> Result<Running, &'static str> {
        let build = checked(&launch.build)?;
        let state = fs::canonicalize(&self.state).map_err(|_| STATE)?;
        for path in [&state.join("ide"), &state.join("ide").join("project")] {
            private(path).map_err(|_| STATE)?;
        }
        private(folder).map_err(|_| STATE)?;
        sweep(folder);
        let server_data = folder.join("server-data");
        let extensions = folder.join("extensions");
        private(&extensions).map_err(|_| STATE)?;
        let written = lock::write(folder, &server_data)?;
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
            let network = kernel_sandbox::policy::ide_network(access, launch.policy.network);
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
        let lineage = if confined {
            None
        } else {
            let lineage = LineageToken::new().ok_or(START)?;
            command.env(LINEAGE_VARIABLE, lineage.as_str());
            Some(lineage)
        };

        let (mut child, warden) = warden::spawn(&mut command).map_err(|_| START)?;
        keep_log(&mut child, folder, &token);
        let taken = Arc::new(AtomicBool::new(false));
        let info = Info {
            address: format!("http://127.0.0.1:{port}"),
            port,
            token_file,
            workspace,
        };
        let mut running = Running {
            child,
            warden,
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
        };
        let ready = if confined && running.warden.is_none() {
            Err("editor_not_contained")
        } else {
            running
                .record()
                .and_then(|()| running.ready(upstream, self.timing.start, &self.closed))
                .and_then(|()| {
                    let site = running.site(&build, upstream, token)?;
                    running.proxy = Some(serve(listener, site)?);
                    Ok(())
                })
        };
        match ready {
            Ok(()) => Ok(running),
            Err(code) => {
                let _ = self.ended(&launch.project, running.stop());
                Err(code)
            }
        }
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
                Bridge::open(folder, tmp, &launch.project, &launch.root, agents)
                    .map_err(|_| "editor_bridge_unavailable")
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

    fn holds(&self, policy: Policy, root: &Path) -> bool {
        self.policy.holds(policy) && self.root == root && !self.taken.load(Ordering::SeqCst)
    }

    fn record(&self) -> Result<(), &'static str> {
        if self.lineage.is_none() {
            return Ok(());
        }
        let text = format!("{}\n", self.child.id());
        replace(&self.folder, &self.folder.join(PID_FILE), text.as_bytes()).map_err(|_| STATE)
    }

    /// Waits until the server's own group, and no other process, listens on its port.
    fn ready(
        &mut self,
        port: u16,
        limit: Duration,
        closed: &AtomicBool,
    ) -> Result<(), &'static str> {
        let deadline = Instant::now() + limit;
        loop {
            if closed.load(Ordering::SeqCst) {
                return Err("editor_closed");
            }
            if !self.alive() {
                return Err("editor_server_exited");
            }
            match holder(port, self.group()) {
                Holder::Ours => return Ok(()),
                Holder::Another => return Err("editor_server_port_taken"),
                Holder::Nobody if Instant::now() >= deadline => {
                    return Err("editor_server_start_timeout");
                }
                Holder::Nobody => std::thread::sleep(POLL),
            }
        }
    }

    fn site(
        &self,
        build: &Path,
        upstream: u16,
        token: String,
    ) -> Result<proxy::Site, &'static str> {
        let group = self.group();
        let taken = Arc::clone(&self.taken);
        Ok(proxy::Site {
            port: self.info.port,
            upstream,
            pre: build.join(proxy::PRE),
            token,
            workspace: self.info.workspace.to_str().ok_or(STATE)?.to_owned(),
            defaults: serde_json::Value::Object(lock::page_defaults()),
            served: Box::new(move || {
                let ours = matches!(holder(upstream, group), Holder::Ours);
                if !ours {
                    taken.store(true, Ordering::SeqCst);
                }
                ours
            }),
        })
    }

    /// Ends the editor: its proxy first, then its server with a grace, then everything left
    /// in its sandbox, sessions of their own included. At Full access, which has no sandbox,
    /// a process that left the group is named, never signalled.
    fn stop(mut self) -> Result<(), &'static str> {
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
        let present = || rustix::process::test_kill_process_group(group).is_ok();
        if present() {
            let _ = rustix::process::kill_process_group(group, Signal::TERM);
        }
        let grace = Instant::now() + self.grace;
        while (self.alive() || present()) && Instant::now() < grace {
            std::thread::sleep(POLL);
        }
        let contained = self
            .warden
            .take()
            .map_or(Ok(()), |warden| warden.fire(FIRE_TIME));
        let limit = Instant::now() + Duration::from_secs(2);
        while (self.alive() || present()) && Instant::now() < limit {
            let _ = rustix::process::kill_process_group(group, Signal::KILL);
            std::thread::sleep(POLL);
        }
        let mut clean = contained.is_ok() && !self.alive() && !present();
        for pid in outside.into_iter().flatten().filter_map(Pid::from_raw) {
            if rustix::process::test_kill_process(pid).is_ok() {
                eprintln!("editor_process_left pid={}", pid.as_raw_nonzero());
                clean = false;
            }
        }
        let _ = token::remove(&self.folder);
        let _ = fs::remove_file(self.folder.join(PID_FILE));
        if clean {
            let _ = fs::remove_dir_all(&self.tmp);
            Ok(())
        } else {
            Err(STOP_UNCONFIRMED)
        }
    }
}

/// Who listens on a loopback port.
enum Holder {
    Ours,
    Another,
    Nobody,
}

#[cfg(target_os = "macos")]
fn holder(port: u16, group: Pid) -> Holder {
    let Ok(listeners) = crazyagent_macos_fs::tcp_listeners(port) else {
        return Holder::Another;
    };
    let mut found = Holder::Nobody;
    for (pid, address) in listeners {
        let ours =
            Pid::from_raw(pid).is_some_and(|pid| rustix::process::getpgid(Some(pid)) == Ok(group));
        match (ours, address == Ipv4Addr::LOCALHOST) {
            (true, true) => found = Holder::Ours,
            (false, false) => {}
            _ => return Holder::Another,
        }
    }
    found
}

#[cfg(not(target_os = "macos"))]
fn holder(_port: u16, _group: Pid) -> Holder {
    Holder::Another
}

/// What a short system command printed, and whether it ended well.
fn printed(command: &mut Command) -> Option<(bool, String)> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let ran = kernel_processes::spawn_gate::output(command).ok()?;
    let text = String::from_utf8_lossy(&ran.stdout).into_owned();
    Some((ran.status.success(), text))
}

/// The processes a Full access server started that are running now: its descendants and any
/// that carry its launch's token.
fn started(leader: u32, lineage: &str) -> Vec<i32> {
    let table = |arguments: &[&str]| {
        printed(Command::new("/bin/ps").args(arguments))
            .map(|(_, text)| text)
            .unwrap_or_default()
    };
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
    let command = printed(Command::new("/bin/ps").args(arguments));
    let data = folder.join("server-data");
    let ours = command
        .zip(data.to_str())
        .is_some_and(|((_, command), data)| command.contains(data));
    if ours && let Some(group) = Pid::from_raw(pid) {
        let _ = rustix::process::kill_process_group(group, Signal::KILL);
    }
    let _ = fs::remove_file(record);
}

/// The owner's commit identity as git reads it in the project.
fn identity(project: &Path) -> Option<(String, String)> {
    let read = |key: &str| {
        let mut git = Command::new("/usr/bin/git");
        git.arg("-C").arg(project).args(["config", "--get", key]);
        let (ran, text) = printed(&mut git)?;
        let value = text.trim_end().to_owned();
        (ran && !value.is_empty() && value.len() <= 256).then_some(value)
    };
    Some((read("user.name")?, read("user.email")?))
}

/// The build's canonical folder, which holds the launcher, the runtime, the server and the
/// webview files.
fn checked(build: &Path) -> Result<PathBuf, &'static str> {
    let real = fs::canonicalize(build).map_err(|_| "editor_build_missing")?;
    let file =
        |name: &str| fs::symlink_metadata(real.join(name)).is_ok_and(|found| found.is_file());
    if !file(LAUNCHER) || !file("node") || !file(SERVER_MAIN) || !real.join(proxy::PRE).is_dir() {
        return Err("editor_build_invalid");
    }
    Ok(real)
}

/// The proxy's listener: on the port this project used last while it is free, so the page
/// keeps its stored layout, else on one the system picks.
fn bind_proxy(folder: &Path) -> Result<std::net::TcpListener, &'static str> {
    let record = folder.join(PORT_FILE);
    let last = fs::read_to_string(&record)
        .ok()
        .and_then(|text| text.trim_end().parse::<u16>().ok())
        .filter(|port| *port != 0);
    let bind = |port: u16| {
        kernel_processes::spawn_gate::bind_tcp_std((Ipv4Addr::LOCALHOST, port))
            .map_err(|_| "editor_port_unavailable")
    };
    let listener = match last.map(bind) {
        Some(Ok(listener)) => listener,
        _ => bind(0)?,
    };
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
