use kernel_security::secrets::OwnerEntry;
use owner_pick::Moving;
pub use owner_pick::Picking;
use paste::{Asking, Turn};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError, TryLockError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use bus_gateway::listener::REPLY_BYTES_MAX;
use bus_gateway::{Confirmed, Gateway, Grants, Switches};
use crazyagent_plugin_workflow::recovery::forget_project;
use kernel_security::net::Requests;
use kernel_storage::fs_home::home;
use kernel_storage::fs_home::ticket::Tickets;
use kernel_storage::fs_home::watch::HomeWatch;
use rusqlite::{Connection, TransactionBehavior};
use sdk::generated::envelope::call_wire;
use sdk::generated::workflow;
use sdk::wire::{CALL_BYTES_MAX, refusal_to_wire};
use sdk::{Access, CAPABILITIES, Refusal};
use sdk_host::{Bound, Providers};
use serde::Deserialize;

#[cfg(unix)]
use crate::agents::AgentCaps;
use crate::context_rows::ContextRows;
#[cfg(unix)]
use crate::editor::serve::EditorHost;
use crate::gateway::{bundled_grants, host_refusals};
use crate::generated_served::served::served;
#[cfg(unix)]
use crate::git_publish::editor::EditorGit;
use crate::layout::installed_layout;
use crate::model_rows::{ModelRows, first_pool};
use crate::project_policy::{self, PolicyCaps};
use crate::sdk_emit::HostEmits;
use crate::sdk_exec::ExecCaps;
use crate::sdk_folders::{self, COPYING, FolderCaps};
use crate::sdk_fs::FsCaps;
use crate::sdk_install::programs::HostPrograms;
use crate::sdk_install::{Counted, HOST_STOPPING, InstallCaps, Installs};
use crate::sdk_questions::{QuestionsCaps, Runs};
use crate::sdk_refusals::{self, drain_refusals};
use crate::sdk_service::{OsManager, ServiceCaps, host_service};
use crate::sdk_settings::SettingsCaps;
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::sdk_update::UpdateCaps;
use crate::security_caps::{NetCaps, SecretsCaps};
use crate::serving::{self, Serving};
use crate::session::STORE_FAILED;
use crate::store;
use crate::switches::HostSwitches;
use crate::workflow_graphs::Graphs;
use crate::workflow_graphs::WORKFLOW_PLUGIN;

use super::requests::refused;

mod folder_sweep;
#[cfg(unix)]
mod mcp_check;
mod mcp_keys;
#[cfg(test)]
mod mcp_keys_tests;
mod model_keys;
#[cfg(unix)]
mod owner_command;
#[cfg(unix)]
mod owner_ends;
#[cfg(unix)]
mod owner_move;
mod owner_pick;
mod owner_trash;
mod paste;
mod running;
#[cfg(all(test, unix))]
mod running_tests;
mod security;
mod skill_import;
pub(crate) use model_keys::LeftKeys;
#[cfg(unix)]
pub(crate) use security::SavedKeys;
pub(crate) use security::Security;

#[cfg(test)]
mod first_pool_tests;
#[cfg(test)]
mod model_keys_tests;
#[cfg(test)]
mod paste_tests;
#[cfg(test)]
mod policy_tests;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod workflow_tests;

/// The refusal of a write capability called in the render phase, before the gateway.
pub const CALL_IN_RENDER: &str = "plugin_call_in_render";

/// The namespaces and capabilities whose write calls touch programs, the owner's own folders, the
/// credential store or the network and never write the host's store through the call, so they
/// run outside its write lock.
const OUTSIDE_THE_STORE: [&str; 12] = [
    "agent_desk.",
    "app_settings.check_update",
    "agents.",
    "editor.",
    "exec.",
    "harness.sign_",
    "model.check",
    "model.local_models",
    "net.",
    "packs.find_skills",
    "packs.look_skills",
    "secrets.",
];

/// The capability that forgets a project, whose host-owned policy record goes with it.
const PROJECT_REMOVE: &str = "projects.remove";
/// The calls that end a pick of a folder of notes, whose copy goes with them.
const PICK_OVER: [&str; 2] = ["memory.import_folder", "memory.drop_folder"];
/// The plugin whose notes a removed project takes with it, on or off.
const MEMORY_PLUGIN: &str = "memory";

/// The switches of work the host does for a plugin whether the owner has it on or off.
struct Regardless;

impl Switches for Regardless {
    fn is_on(&self, _: &str) -> bool {
        true
    }
}
const PROJECT_ADOPT: &str = "projects.adopt";

/// The bytes a reply adds around a call's output: `{"output":` and `}`.
const OUTPUT_FRAME_BYTES: usize = 11;

const _: () = assert!(CALL_BYTES_MAX + OUTPUT_FRAME_BYTES <= REPLY_BYTES_MAX);

/// The move tickets the host holds, shared by every call of the process.
static TICKETS: Tickets = Tickets::new();

/// The phase a client makes a call in, set by the export of the plugin module that called:
/// `render` may only read, `act` may write.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Render,
    Act,
}

/// The `secrets` provider over the host's parts. Inputs: the parts and the owner's paste when
/// a call carried one. Output: the provider.
fn secrets_of(security: &Security, paste: Option<OwnerEntry>) -> SecretsCaps<'_> {
    SecretsCaps(security.secrets(paste))
}

/// Lends the secret store and network providers of one job the host's own GitHub worker
/// runs, built here so no other file reaches them. Inputs: the parts and the job. Output:
/// what the job answers.
pub(crate) fn lend<T>(
    security: &Security,
    job: impl FnOnce(&SecretsCaps<'_>, &NetCaps<'_>) -> T,
) -> T {
    let secrets = secrets_of(security, None);
    let net = NetCaps(Requests::new(
        &secrets.0,
        security.egress(),
        security.rules(),
    ));
    job(&secrets, &net)
}

/// The host's calls of a session's plugin through the gateway: the state root every read
/// call opens its own read connection on, the one write connection every write call takes
/// in turn, the grant table the gateway checks, the owner's plugin switches as they stood
/// when the host started and the flag its writes are fenced by.
pub struct Dispatch {
    state_root: PathBuf,
    grants: &'static Grants,
    switches: HostSwitches,
    writer: Mutex<Connection>,
    serving: Arc<Serving>,
    home_watch: Mutex<Option<Arc<HomeWatch>>>,
    security: Arc<Security>,
    exec: Option<ExecCaps>,
    #[cfg(unix)]
    agents: Option<Arc<AgentCaps>>,
    #[cfg(unix)]
    editor: Arc<EditorHost>,
    moving: Mutex<Option<Moving>>,
    copying: Arc<Mutex<Option<String>>>,
    installs: Arc<Installs>,
    owner_home: Option<PathBuf>,
    /// Whether the log was told that copies without a record are kept.
    unswept_said: AtomicBool,
}

impl Dispatch {
    /// Keeps secrets in another store, so no test reaches the owner's.
    #[cfg(all(test, unix))]
    pub(crate) fn use_store(&self, store: Arc<dyn kernel_security::store::Store>) {
        self.security.use_store(store);
    }

    /// The dispatcher. Inputs: the state root, the grants, the switches loaded at start,
    /// the store's write connection and the host's serving flag. Output: the dispatcher.
    pub fn new(
        state_root: PathBuf,
        grants: &'static Grants,
        switches: HostSwitches,
        writer: Connection,
        serving: Arc<Serving>,
    ) -> Self {
        let security = Arc::new(Security::new(&state_root));
        Self {
            exec: None,
            #[cfg(unix)]
            agents: None,
            #[cfg(unix)]
            editor: Arc::new(EditorHost::new(&state_root)),
            moving: Mutex::new(None),
            copying: Arc::default(),
            installs: Arc::default(),
            owner_home: None,
            unswept_said: AtomicBool::new(false),
            security,
            state_root,
            grants,
            switches,
            writer: Mutex::new(writer),
            serving,
            home_watch: Mutex::new(None),
        }
    }

    /// The dispatcher serving `exec` from the process's one provider, which holds the live
    /// runs. Without it `exec` answers its absent refusal.
    pub(super) fn with_exec(self, exec: ExecCaps) -> Self {
        Self {
            exec: Some(exec),
            ..self
        }
    }

    /// The dispatcher that may look for the owner's own skills in their home folder. Without
    /// one it finds none and reads nothing. Input: the home, none when it is not known.
    pub(crate) fn with_owner_home(self, owner_home: Option<PathBuf>) -> Self {
        Self { owner_home, ..self }
    }

    /// The dispatcher serving `agents` from the process's one provider, which holds the
    /// running agents. Without it `agents` answers its absent refusal.
    #[cfg(unix)]
    pub(crate) fn with_agents(self, agents: impl Into<Arc<AgentCaps>>) -> Self {
        let agents = agents.into();
        agents.share();
        let git = Arc::new(EditorGit::host(
            &self.state_root,
            Arc::clone(&self.installs),
        ));
        let editor = EditorHost::bridged(&self.state_root, Arc::clone(&agents), git);
        Self {
            editor: Arc::new(editor),
            agents: Some(agents),
            ..self
        }
    }

    /// Runs one capability call as a plugin and answers the wire's JSON. In the render
    /// phase a write capability is refused `plugin_call_in_render` before the gateway. In
    /// the act phase a write capability, except one of [`OUTSIDE_THE_STORE`], runs in one transaction of
    /// the write connection that commits only when the call succeeded and its log is
    /// healthy. Every other call runs on a read connection of its own in a transaction that
    /// is never committed. The gateway refuses a capability that needs the owner as
    /// `capability_needs_owner` unless `confirmed` proves the owner's
    /// token for it. The refusals the call queued are then logged.
    ///
    /// Inputs: the session's plugin, the phase, the capability name, its input envelope and
    /// the spent owner token when the call carried one.
    /// Output: `{"output":..}`, `{"refusal":..}` when the gateway or a provider refused the
    /// call, or `{"refused":".."}` with a fixed code.
    pub fn call(
        &self,
        plugin: &'static str,
        phase: Phase,
        capability: &str,
        input: &[u8],
        confirmed: Option<Confirmed>,
    ) -> Vec<u8> {
        self.take(
            plugin,
            phase,
            capability,
            input,
            confirmed,
            &Turn::default(),
        )
    }

    /// Runs an `act` call that carries the owner's paste of a key, which only the plugin it
    /// names may save. Inputs: the session's plugin, the capability, its input and the paste.
    /// Output: as [`Self::call`].
    pub fn paste(
        &self,
        plugin: &'static str,
        capability: &str,
        input: &[u8],
        entry: OwnerEntry,
    ) -> Vec<u8> {
        let turn = Turn::pasting(entry);
        self.take(plugin, Phase::Act, capability, input, None, &turn)
    }

    /// Serves one call of [`Self::call`] or [`Self::paste`], adding to the reply what a
    /// refused call asks of the owner.
    fn take(
        &self,
        plugin: &'static str,
        phase: Phase,
        capability: &str,
        input: &[u8],
        confirmed: Option<Confirmed>,
        turn: &Turn,
    ) -> Vec<u8> {
        let task = running::task_of(capability).filter(|_| phase == Phase::Act);
        let counted = task.map(|task| self.installs.begin(task));
        if matches!(counted, Some(None)) {
            return refused(HOST_STOPPING);
        }
        if Self::moves_home(phase, capability) {
            let reply = self.move_home(plugin, capability, input, confirmed);
            self.log_refusals();
            return reply;
        }
        #[cfg(unix)]
        if capability == PROJECT_REMOVE
            && phase == Phase::Act
            && confirmed.is_some()
            && let Err(code) = self.removed_left(input)
        {
            let code = code.to_owned();
            return reply(Err(Refusal::Rejected { code }), true);
        }
        let writes = CAPABILITIES
            .iter()
            .any(|known| known.name == capability && known.access == Access::Write);
        let reply = match (writes, phase) {
            (true, Phase::Render) => return refused(CALL_IN_RENDER),
            (true, Phase::Act) if model_keys::KEYED_CALLS.contains(&capability) => {
                self.keyed(plugin, capability, input, confirmed, turn)
            }
            #[cfg(unix)]
            (true, Phase::Act) if capability == mcp_keys::CHECK => {
                self.check_server(plugin, capability, input, confirmed, turn)
            }
            #[cfg(not(unix))]
            (true, Phase::Act) if capability == mcp_keys::CHECK => refused("mcp_check_unserved"),
            (true, Phase::Act) if capability == mcp_keys::SAVE => {
                self.save_server_key(plugin, capability, input, confirmed, turn)
            }
            (true, Phase::Act) if mcp_keys::DROPS_KEYS.contains(&capability) => {
                self.dropping_keys(plugin, capability, input, confirmed, turn)
            }
            (true, Phase::Act) if capability == skill_import::IMPORT => {
                self.import_skills(plugin, input, confirmed, turn)
            }
            (true, Phase::Act) if paste::STORED_AFTER_COMMIT.contains(&capability) => {
                self.stored_after_commit(plugin, capability, input, confirmed, turn)
            }
            (true, Phase::Act)
                if !OUTSIDE_THE_STORE
                    .iter()
                    .any(|stem| capability.starts_with(stem)) =>
            {
                self.write(plugin, capability, input, confirmed, turn).0
            }
            _ => self.read(plugin, capability, input, confirmed, turn),
        };
        self.log_refusals();
        #[cfg(unix)]
        if (capability.starts_with("project_policy.save") || capability == PROJECT_REMOVE)
            && let Some(agents) = self.agents.as_deref()
        {
            agents.enforce_access();
            if capability == PROJECT_REMOVE {
                agents.forget_activity(input);
                agents.discard_removed_caches();
            }
        }
        #[cfg(unix)]
        if capability.starts_with("project_policy.save") || capability == PROJECT_REMOVE {
            self.editor.enforce();
        }
        match turn.asked() {
            Some(asker) => asking(reply, asker, &paste::hosts_of(capability, input)),
            None => reply,
        }
    }

    /// Serves one action of the owner's terminals. Input: the action. Output: the reply.
    pub(crate) fn terminal(&self, action: serde_json::Value) -> Vec<u8> {
        #[cfg(unix)]
        return self
            .command(&action)
            .unwrap_or_else(|| crate::agents::terminal::serve(self.agents.as_ref(), action));
        #[cfg(not(unix))]
        {
            let _ = action;
            refused("terminal_unserved")
        }
    }

    /// The editor this host runs, for its start and its end.
    #[cfg(unix)]
    pub(crate) fn editor_host(&self) -> Arc<EditorHost> {
        Arc::clone(&self.editor)
    }

    /// The host's start: ends what an earlier host left running in the editors and terminals it had,
    /// without waiting for that of the sandboxed ones.
    #[cfg(unix)]
    pub(crate) fn at_start(&self) {
        self.editor.at_start();
        if let Some(agents) = &self.agents {
            agents.end_left_at_start();
        }
    }

    /// Holds the store for as long as a row's work takes. Input: the work. Output: what it returned.
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn holding_the_store<T>(&self, work: impl FnOnce() -> T) -> T {
        let _held = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        work()
    }

    /// Serves one action of the owner's editor. Input: the action. Output: the reply.
    pub(crate) fn editor(&self, action: serde_json::Value) -> Vec<u8> {
        #[cfg(unix)]
        return self
            .editor_command(&action)
            .unwrap_or_else(|| self.editor.serve(self.agents.as_deref(), action));
        #[cfg(not(unix))]
        {
            let _ = action;
            refused("editor_unserved")
        }
    }

    /// Runs a call that may not write. Inputs: as [`Self::call`]. Output: the reply.
    fn read(
        &self,
        plugin: &'static str,
        capability: &str,
        input: &[u8],
        confirmed: Option<Confirmed>,
        turn: &Turn,
    ) -> Vec<u8> {
        let Ok(mut db) = store::reader(&self.state_root) else {
            return refused(STORE_FAILED);
        };
        let Ok(tx) = db.transaction() else {
            return refused(STORE_FAILED);
        };
        let log = HostLog::reading(&tx);
        let result = self.run(&log, plugin, capability, input, confirmed, turn);
        reply(result, log.healthy().is_ok())
    }

    /// Runs a call that may write, holding the write lock of the store from its start.
    /// Inputs: as [`Self::call`]. Output: the reply, a success only once it is committed.
    fn write(
        &self,
        plugin: &'static str,
        capability: &str,
        input: &[u8],
        confirmed: Option<Confirmed>,
        turn: &Turn,
    ) -> (Vec<u8>, bool) {
        turn.lock_store();
        let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let Ok(tx) = db.transaction_with_behavior(TransactionBehavior::Immediate) else {
            return (refused(STORE_FAILED), false);
        };
        let (result, healthy) = {
            let log = serving::writing(&tx, &self.serving);
            let result = self.run(&log, plugin, capability, input, confirmed, turn);
            (result, log.healthy().is_ok())
        };
        let commits = result.is_ok() && healthy;
        let ended = if commits { tx.commit() } else { tx.rollback() };
        if commits && ended.is_err() {
            return (refused(STORE_FAILED), false);
        }
        if commits
            && capability.ends_with(".switch_plugin")
            && let Ok(switch) = serde_json::from_slice::<serde_json::Value>(input)
            && let (Some(plugin), Some(on)) = (switch["id"].as_str(), switch["on"].as_bool())
        {
            self.switches.switched(&db, plugin, on);
        }
        (reply(result, healthy), commits)
    }

    /// Runs the call through the gateway bound to the plugin, over the providers of this
    /// one call. A log that only reads refuses every write and event. Inputs: the call's
    /// log and as [`Self::call`]. Output: the output bytes, or the refusal.
    fn run(
        &self,
        log: &HostLog<'_, '_>,
        plugin: &'static str,
        capability: &str,
        input: &[u8],
        confirmed: Option<Confirmed>,
        turn: &Turn,
    ) -> Result<Vec<u8>, Refusal> {
        let at_ms = now_ms();
        let storage = StorageCaps::new(log, at_ms);
        let watch = self.live_watch(log.tx(), capability);
        let fs = FsCaps::new(log.tx(), watch.as_deref(), &TICKETS);
        let secrets = secrets_of(&self.security, turn.take_paste());
        let asking = Asking {
            inner: &secrets,
            turn,
        };
        let net = NetCaps(Requests::new(
            &secrets.0,
            self.security.egress(),
            self.security.rules(),
        ));
        #[cfg(unix)]
        let made = || self.agents.as_deref().map_or((false, false), |a| a.made());
        #[cfg(not(unix))]
        let made = || (false, false);
        let settings = SettingsCaps::new(log, at_ms).seeing(&made);
        let describe = || {
            std::env::current_exe()
                .ok()
                .and_then(|program| host_service(program, &self.state_root).ok())
        };
        let service = ServiceCaps::new(&describe, &OsManager);
        let update = UpdateCaps::new(&self.state_root);
        let runs = Runs {
            grants: self.grants,
            switches: &self.switches,
            graphs: &Graphs,
        };
        #[cfg(unix)]
        let tasks = |project: &str, agent: &str| self.agents.as_deref()?.task_of(project, agent);
        #[cfg(not(unix))]
        let tasks = |_: &str, _: &str| None;
        let questions = QuestionsCaps::new(log, at_ms, runs).naming(&tasks);
        let models = ModelRows::new(log.tx(), at_ms);
        let context_rows = ContextRows(&storage);
        let policy = PolicyCaps {
            storage: &storage,
            state: log.tx(),
            state_root: &self.state_root,
            copying: match self.copying.try_lock() {
                Ok(held) => held.clone(),
                Err(TryLockError::Poisoned(held)) => held.into_inner().clone(),
                Err(TryLockError::WouldBlock) => None,
            },
        };
        let programs = installed_layout().map(HostPrograms::new);
        #[cfg(unix)]
        let agents = self
            .agents
            .as_ref()
            .map_or(Providers::NONE.agents, |agents| agents.as_ref());
        #[cfg(not(unix))]
        let agents = Providers::NONE.agents;
        let until = Instant::now() + COPYING;
        let folders = FolderCaps::new(&self.state_root, self.owner_home.as_deref(), until);
        let providers = Providers {
            agents,
            folders: &folders,
            questions: &questions,
            model_rows: &models,
            model_store: &models,
            context_rows: &context_rows,
            project_policy: &policy,
            storage: &storage,
            fs: &fs,
            workflow_graphs: &Graphs,
            settings: &settings,
            sandbox: &settings,
            service: &service,
            update: &update,
            secrets: &asking,
            net: &net,
            exec: self.exec.as_ref().map_or(Providers::NONE.exec, |exec| exec),
            process: &Counted(InstallCaps::HOST, &self.installs),
            programs: match &programs {
                Some(programs) => programs,
                None => Providers::NONE.programs,
            },
            ..Providers::NONE
        };
        let served = served();
        let emits = HostEmits::bundled(log, at_ms);
        let mut gateway =
            Gateway::new(self.grants, host_refusals(), &self.switches).with_emits(&emits);
        if let Some(confirmed) = confirmed {
            gateway = gateway.confirming(confirmed);
        }
        let host = Bound::serving(gateway.bind(plugin), &providers, &served);
        let known = (capability == PROJECT_ADOPT)
            .then(|| first_pool::projects(log.tx()))
            .transpose()?;
        let output = call_wire(&host, capability, input)?;
        if PICK_OVER.contains(&capability) {
            let read = serde_json::from_slice::<serde_json::Value>(input).ok();
            let folder = read.as_ref().and_then(|value| value["folder"].as_str());
            sdk_folders::drop_unused(&self.state_root, &storage, folder.unwrap_or_default())?;
        }
        if capability == PROJECT_REMOVE {
            let removed = project_policy::forget(&storage, input)?;
            first_pool::leave(log.tx(), &removed)?;
            let every = Gateway::new(bundled_grants(), host_refusals(), &Regardless);
            let notes = Bound::new(every.bind(MEMORY_PLUGIN), &providers);
            crazyagent_plugin_memory::forget_project(&notes, &removed)?;
            if self.switches.is_on(WORKFLOW_PLUGIN) {
                gateway.bind_for(WORKFLOW_PLUGIN, &workflow::CANCEL, |caller| {
                    forget_project(&Bound::new(caller, &providers), &removed)
                })?;
            }
        }
        if let Some(known) = known {
            let added = project_policy::start(&storage, &output)?;
            if !known.contains(&added) {
                first_pool::join(log.tx(), &added)?;
            }
        }
        Ok(output)
    }

    /// The process's watch of the saved home for a call that may read it, started on the
    /// first such call and again when the saved home changed or stopped being readable.
    /// None for any other capability, for no saved home and when the OS refuses the watch;
    /// the provider then scans.
    fn live_watch(&self, db: &Connection, capability: &str) -> Option<Arc<HomeWatch>> {
        if !capability.starts_with("fs.") && !capability.starts_with("projects.") {
            return None;
        }
        let saved = home::home(db).ok()??;
        if !saved.is_absolute() {
            return None;
        }
        let mut held = self
            .home_watch
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let covers = held
            .as_ref()
            .is_some_and(|live| live.home() == saved && live.watching());
        if !covers {
            *held = HomeWatch::start(&saved).ok().map(Arc::new);
        }
        held.clone()
    }

    /// Writes the queued first refusals to the log in a transaction of their own. A busy
    /// write connection is left to the call that holds it, so a read never waits on a
    /// write; a refused write keeps the queue for the next call.
    fn log_refusals(&self) {
        let mut db = match self.writer.try_lock() {
            Ok(db) => db,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return,
        };
        let writer = sdk_refusals::Writer {
            fence: serving::fence(Arc::clone(&self.serving)),
            body: serving::event_body,
            at_ms: now_ms(),
            trusted: &[],
        };
        if let Err(error) = drain_refusals(&mut db, writer, host_refusals()) {
            eprintln!("host_refusal_log_failed {}", error.0);
        }
    }
}

/// A refused call's reply with what it asks of the owner: the plugin that wants a key and the
/// hosts the key could be sent to. Inputs: the reply, the plugin and the hosts. Output: the
/// reply, unchanged when it is no refusal.
fn asking(reply: Vec<u8>, plugin: &str, hosts: &[String]) -> Vec<u8> {
    let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(&reply) else {
        return reply;
    };
    if !value["refusal"].is_object() {
        return reply;
    }
    value["ask"] = serde_json::json!({ "plugin": plugin, "hosts": hosts });
    value.to_string().into_bytes()
}

/// The reply of a call that reached the gateway. Inputs: its result and whether its log is
/// still healthy. Output: the JSON.
fn reply(result: Result<Vec<u8>, Refusal>, healthy: bool) -> Vec<u8> {
    match (result, healthy) {
        (Ok(output), true) => output_reply(&output),
        (Ok(_), false) => refused(STORE_FAILED),
        (Err(refusal), _) => format!(r#"{{"refusal":{}}}"#, refusal_to_wire(&refusal)).into_bytes(),
    }
}

/// The reply of a successful call, the output embedded as the raw JSON `call_wire` wrote.
/// Input: the output. Output: the JSON.
fn output_reply(output: &[u8]) -> Vec<u8> {
    let mut reply = Vec::with_capacity(output.len() + OUTPUT_FRAME_BYTES);
    reply.extend_from_slice(br#"{"output":"#);
    reply.extend_from_slice(output);
    reply.push(b'}');
    reply
}

/// The wall clock in milliseconds since the epoch. Output: the time, 0 before the epoch.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}
