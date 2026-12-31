use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use bus_gateway::Gateway;
use crazyagent_plugin_context::given;
use kernel_security::secret::SecretString;
use kernel_storage::questions::{self, ClosedBy, NewQuestion, Status};
use rusqlite::{Connection, TransactionBehavior};
use sdk::Refusal;
use sdk::generated::context_rows::{self, Edits};
use sdk::generated::memory::{self, MemorySettings, Recalled, Serve as _};
use sdk::launch::{Asked, Bundle, Runs, Server};
use sdk_host::{Bound, Providers};

use super::bundle;
use crate::context_rows::ContextRows;
use crate::daemon::dispatch::SavedKeys;
use crate::gateway::{bundled_grants, host_refusals};
use crate::sdk_emit::HostEmits;
use crate::sdk_questions::{agent_ask, agent_close};
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::serving::{self, Serving};
use crate::store;
use crate::switches::HostSwitches;

/// The plugin agents' notes are kept by, and the caller the host names to it.
const MEMORY: &str = "memory";
const HOST_CALLER: &str = "host";

/// The plugin the owner's instructions are read as.
const CONTEXT: &str = "context";

/// What one plugin gives a launch.
type Contribute = fn(&dyn sdk::Host, &Asked<'_>) -> Result<Bundle, Refusal>;

/// The plugins that give a launch something, each with the function that answers, called
/// with that plugin's own grants and switch.
const CONTRIBUTORS: [(&str, Contribute); 3] = [
    ("mcp", crazyagent_plugin_mcp::launch),
    ("memory", crazyagent_plugin_memory::launch),
    ("packs", crazyagent_plugin_packs::launch),
];

/// What the owner wants one project's agent to be told.
pub(crate) struct Briefing {
    /// The app-wide and project instructions, joined as the context plugin gives them.
    pub(crate) owner: String,
    /// How an edit reaches an agent that runs.
    pub(crate) edits: Edits,
}

/// How a note an agent suggested is kept.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) struct Remembered {
    /// Whether it waits for the owner.
    pub(crate) waiting: bool,
    /// Whether it is for every project.
    pub(crate) everywhere: bool,
}

/// What an agent's launch and its questions need from the host's store.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) trait Desk: Send + Sync {
    /// The saved value of one key of an approved server, none when there is none. Inputs:
    /// the server and the name the value is stored under.
    fn server_key(&self, _server: &Server, _kept: &str) -> Option<SecretString> {
        None
    }

    /// The owner's instructions of a project. Input: the project id. Output: them, or the
    /// refusal, on which no agent starts.
    fn briefing(&self, project: &str) -> Result<Briefing, Refusal>;

    /// What the plugins give one launch, joined. Input: the launch. Output: it, or the
    /// refusal, on which no agent starts.
    fn bundle(&self, _: &Asked<'_>) -> Result<Bundle, Refusal> {
        Ok(Bundle::default())
    }

    /// Keeps a note an agent suggests, waiting unless the owner chose to save directly.
    /// Inputs: the agent's project and name, both the host's own, whether it asks for every
    /// project and the words. Output: how it is kept, or the refusal.
    #[cfg_attr(not(unix), allow(dead_code))]
    fn remember(&self, _: &str, _: &str, _: bool, _: &str) -> Result<Remembered, Refusal> {
        Err(unreadable())
    }

    /// The approved notes an agent finds. Inputs: the agent's project and the words it looks
    /// for. Output: them, or the refusal.
    #[cfg_attr(not(unix), allow(dead_code))]
    fn recall(&self, _: &str, _: &str) -> Result<Recalled, Refusal> {
        Err(unreadable())
    }

    /// Logs a question for one agent. Inputs: the agent id and the question. Output: its
    /// number, or the refusal.
    fn ask(&self, agent: &str, question: &NewQuestion) -> Result<u64, Refusal>;

    /// How a question stands. Input: its number. Output: it, or the refusal.
    fn outcome(&self, question: u64) -> Result<Outcome, Refusal>;

    /// Closes a question its asker no longer waits on. Inputs: the number and why. Output:
    /// Ok, also when it was settled already, or the refusal.
    fn close(&self, question: u64, by: ClosedBy) -> Result<(), Refusal>;

    /// Closes every pending question of one agent, or of all agents for none. Output: Ok, or
    /// the refusal.
    fn end(&self, agent: Option<&str>) -> Result<(), Refusal>;
}

/// How an agent's question stands.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) enum Outcome {
    Waiting,
    Answered(String),
    Dismissed,
}

/// The asker the host stamps on an agent's question. Input: the agent id. Output: the name.
fn asker(agent: &str) -> String {
    format!("{}{agent}", questions::AGENT_ASKER_PREFIX)
}

/// The desk over the host's state folder.
pub(crate) struct HostDesk {
    state_root: PathBuf,
    serving: Arc<Serving>,
    db: Mutex<Option<Connection>>,
    keys: Option<SavedKeys>,
}

impl HostDesk {
    /// A desk over a state folder. Inputs: the folder and the serving flag its writes are
    /// fenced by. Output: the desk, which opens the store on its first use.
    pub(crate) fn new(state_root: PathBuf, serving: Arc<Serving>) -> Self {
        Self {
            state_root,
            serving,
            db: Mutex::new(None),
            keys: None,
        }
    }

    /// The desk with the reader of the owner's saved server keys.
    pub(crate) fn with_keys(mut self, keys: SavedKeys) -> Self {
        self.keys = Some(keys);
        self
    }

    /// Runs work on the desk's own connection. Input: the work. Output: its result, or the
    /// refusal of a store that does not open.
    fn with<T>(
        &self,
        work: impl FnOnce(&mut Connection) -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        let mut held = self.db.lock().unwrap_or_else(PoisonError::into_inner);
        if held.is_none() {
            *held = Some(store::open(&self.state_root).map_err(|_| unreadable())?);
        }
        work(held.as_mut().expect("opened above"))
    }

    /// Runs one write on a log of its own and commits it. Input: the write, given the log and
    /// the time. Output: its result, or the refusal, after which nothing is kept.
    fn write<T>(
        &self,
        write: impl FnOnce(&HostLog<'_, '_>, u64) -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        let at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| {
                u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
            });
        self.with(|db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| unreadable())?;
            let written = {
                let log = serving::writing(&tx, &self.serving);
                let written = write(&log, at_ms)?;
                log.healthy().map_err(|_| unreadable())?;
                written
            };
            tx.commit().map_err(|_| unreadable())?;
            Ok(written)
        })
    }
}

fn unreadable() -> Refusal {
    Refusal::Failed {
        code: crate::session::STORE_FAILED.to_owned(),
    }
}

impl Desk for HostDesk {
    fn server_key(&self, server: &Server, kept: &str) -> Option<SecretString> {
        let url = match &server.runs {
            Runs::Url(url) => Some(url.as_str()),
            Runs::Command { .. } => None,
        };
        self.keys.as_ref()?.server_key(&server.id, url, kept)
    }

    fn briefing(&self, project: &str) -> Result<Briefing, Refusal> {
        let mut db = store::reader(&self.state_root).map_err(|_| unreadable())?;
        let switches = HostSwitches::load(&db);
        let tx = db.transaction().map_err(|_| unreadable())?;
        let log = HostLog::reading(&tx);
        let storage = StorageCaps::new(&log, 0);
        let rows = ContextRows(&storage);
        let providers = Providers {
            storage: &storage,
            context_rows: &rows,
            ..Providers::NONE
        };
        let gateway = Gateway::new(bundled_grants(), host_refusals(), &switches);
        let host = Bound::new(gateway.bind(CONTEXT), &providers);
        let owner = given(&host, project.to_owned())?;
        let stored = context_rows::settings(&host, project.to_owned())?;
        Ok(Briefing {
            owner,
            edits: stored.order.edits,
        })
    }

    fn bundle(&self, asked: &Asked<'_>) -> Result<Bundle, Refusal> {
        let mut db = store::reader(&self.state_root).map_err(|_| unreadable())?;
        let switches = HostSwitches::load(&db);
        let tx = db.transaction().map_err(|_| unreadable())?;
        let log = HostLog::reading(&tx);
        let storage = StorageCaps::new(&log, 0);
        let providers = Providers {
            storage: &storage,
            ..Providers::NONE
        };
        let mut parts = Vec::new();
        for (plugin, give) in CONTRIBUTORS {
            let gateway = Gateway::new(bundled_grants(), host_refusals(), &switches);
            let host = Bound::new(gateway.bind(plugin), &providers);
            match give(&host, asked) {
                Ok(part) => parts.push(part),
                Err(Refusal::PluginOff { .. }) => {}
                Err(refusal) => return Err(refusal),
            }
        }
        bundle::joined(parts)
    }

    fn remember(
        &self,
        project: &str,
        from: &str,
        everywhere: bool,
        text: &str,
    ) -> Result<Remembered, Refusal> {
        self.write(|log, at_ms| {
            let switches = HostSwitches::load(log.tx());
            let storage = StorageCaps::new(log, at_ms);
            crate::project_policy::project_name(&storage, project)?;
            let emits = HostEmits::bundled(log, at_ms);
            let gateway =
                Gateway::new(bundled_grants(), host_refusals(), &switches).with_emits(&emits);
            let providers = Providers {
                storage: &storage,
                ..Providers::NONE
            };
            let notes = &crazyagent_plugin_memory::MEMORY;
            let chosen: MemorySettings = gateway.bind_for(MEMORY, &memory::SETTINGS, |caller| {
                notes.settings(&Bound::new(caller, &providers), HOST_CALLER)
            })?;
            let kept = gateway.bind_for(MEMORY, &memory::PROPOSE, |caller| {
                let host = Bound::new(caller, &providers);
                notes.propose(
                    &host,
                    HOST_CALLER,
                    project.to_owned(),
                    from.to_owned(),
                    everywhere,
                    text.to_owned(),
                )
            })?;
            if !chosen.ask_first {
                gateway.bind_for(MEMORY, &memory::SAVE_UNCHECKED, |caller| {
                    let host = Bound::new(caller, &providers);
                    notes.save_unchecked(&host, HOST_CALLER, kept.id.clone(), kept.text.clone())
                })?;
            }
            Ok(Remembered {
                waiting: chosen.ask_first,
                everywhere: kept.everywhere,
            })
        })
    }

    fn recall(&self, project: &str, query: &str) -> Result<Recalled, Refusal> {
        let mut db = store::reader(&self.state_root).map_err(|_| unreadable())?;
        let switches = HostSwitches::load(&db);
        let tx = db.transaction().map_err(|_| unreadable())?;
        let log = HostLog::reading(&tx);
        let storage = StorageCaps::new(&log, 0);
        let providers = Providers {
            storage: &storage,
            ..Providers::NONE
        };
        let gateway = Gateway::new(bundled_grants(), host_refusals(), &switches);
        gateway.bind_for(MEMORY, &memory::RECALL, |caller| {
            let host = Bound::new(caller, &providers);
            crazyagent_plugin_memory::MEMORY.recall(
                &host,
                HOST_CALLER,
                project.to_owned(),
                query.to_owned(),
            )
        })
    }

    fn ask(&self, agent: &str, question: &NewQuestion) -> Result<u64, Refusal> {
        self.write(|log, at_ms| agent_ask(log, at_ms, &asker(agent), question))
    }

    fn outcome(&self, question: u64) -> Result<Outcome, Refusal> {
        self.with(|db| {
            let found = questions::read(db, question).map_err(|_| unreadable())?;
            Ok(match found {
                Some(found) if found.status == Status::Pending => Outcome::Waiting,
                Some(found) if found.status == Status::Answered => {
                    Outcome::Answered(found.answer.unwrap_or_default())
                }
                _ => Outcome::Dismissed,
            })
        })
    }

    fn close(&self, question: u64, by: ClosedBy) -> Result<(), Refusal> {
        self.write(|log, at_ms| agent_close(log, at_ms, question, by))
    }

    fn end(&self, agent: Option<&str>) -> Result<(), Refusal> {
        let named = asker(agent.unwrap_or_default());
        let pending =
            self.with(|db| questions::pending_of(db, &named).map_err(|_| unreadable()))?;
        for (id, by) in pending {
            if agent.is_none() || by == named {
                self.close(id, ClosedBy::RunEnded)?;
            }
        }
        Ok(())
    }
}
