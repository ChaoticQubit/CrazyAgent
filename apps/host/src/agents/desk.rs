use std::path::PathBuf;

use bus_gateway::Gateway;
use crazyagent_plugin_context::given;
use sdk::Refusal;
use sdk::generated::context_rows::{self, Edits};
use sdk_host::{Bound, Providers};

use crate::context_rows::ContextRows;
use crate::gateway::{bundled_grants, host_refusals};
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::store;
use crate::switches::HostSwitches;

/// The plugin the owner's instructions are read as.
const CONTEXT: &str = "context";

/// What the owner wants one project's agent to be told.
pub(crate) struct Briefing {
    /// The app-wide and project instructions, joined as the context plugin gives them.
    pub(crate) owner: String,
    /// How an edit reaches an agent that runs.
    pub(crate) edits: Edits,
}

/// What an agent's launch and its questions need from the host's store.
pub(crate) trait Desk: Send + Sync {
    /// The owner's instructions of a project. Input: the project id. Output: them, or the
    /// refusal, on which no agent starts.
    fn briefing(&self, project: &str) -> Result<Briefing, Refusal>;
}

/// The desk over the host's state folder.
pub(crate) struct HostDesk {
    pub(crate) state_root: PathBuf,
}

impl Desk for HostDesk {
    fn briefing(&self, project: &str) -> Result<Briefing, Refusal> {
        let unreadable = || Refusal::Failed {
            code: crate::session::STORE_FAILED.to_owned(),
        };
        let mut db = store::open(&self.state_root).map_err(|_| unreadable())?;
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
        let owner = gateway.bind_for(CONTEXT, &context_rows::TEXTS, |caller| {
            given(&Bound::new(caller, &providers), project.to_owned())
        })?;
        let stored = gateway.bind_for(CONTEXT, &context_rows::SETTINGS, |caller| {
            context_rows::settings(&Bound::new(caller, &providers), project.to_owned())
        })?;
        Ok(Briefing {
            owner,
            edits: stored.order.edits,
        })
    }
}
