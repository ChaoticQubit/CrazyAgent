use std::path::{Component, Path, PathBuf};

use crazyagent_plugin_harnesses::launch::Account;
use crazyagent_plugin_model_access::order;
use crazyagent_plugin_model_access::serve::{first, strategy};
use kernel_storage::fs_home::home;
use rusqlite::{Connection, Transaction};
use sdk::Refusal;
use sdk::generated::model_rows::Provide as _;
use sdk::generated::model_store::Provide as _;
use sdk::generated::storage::Provide as _;

use super::{Accounts, Picked, Projects};
use crate::model_rows::ModelRows;
use crate::project_policy::{LaunchPaths, launch_paths};
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::store;

/// The plugin whose records name the owner's projects.
const PROJECTS: &str = "projects";

/// The plugin whose records hold the model accounts.
const MODELS: &str = "model-access";

/// Runs one read over a read connection of the host's store, which never holds the write
/// lock. Inputs: the state root and the read. Output: its answer, or none when the store
/// cannot be read.
fn reading<T>(state_root: &Path, read: impl FnOnce(&Transaction<'_>) -> T) -> Option<T> {
    let mut db: Connection = store::reader(state_root).ok()?;
    let tx = db.transaction().ok()?;
    Some(read(&tx))
}

/// The owner's projects as the host's store holds them.
pub(crate) struct HostProjects(pub(crate) PathBuf);

impl Projects for HostProjects {
    fn root(&self, project: &str) -> Option<PathBuf> {
        crazyagent_plugin_context::project_id(project).ok()?;
        reading(&self.0, |tx| {
            let log = HostLog::reading(tx);
            let bytes = StorageCaps::new(&log, 0)
                .get(PROJECTS, crazyagent_plugin_projects::head_key(project))
                .ok()??;
            let name = crazyagent_plugin_projects::head_name(project, &bytes).ok()?;
            let mut parts = Path::new(&name).components();
            let plain =
                matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none();
            let home = home::home(tx).ok()??;
            plain.then(|| home.join(name))
        })?
    }

    fn launch_paths(&self, project: &str) -> Result<LaunchPaths, Refusal> {
        reading(&self.0, |tx| {
            let log = HostLog::reading(tx);
            launch_paths(&StorageCaps::new(&log, 0), project)
        })
        .ok_or_else(|| Refusal::Failed {
            code: crate::session::STORE_FAILED.to_owned(),
        })?
    }
}

/// The owner's model accounts as the host's store holds them. Only a harness's own
/// sign-in is served: an account that runs on a saved key is refused, since the host has
/// no way to hand a harness a key without writing the secret to a file.
pub(crate) struct HostAccounts(pub(crate) PathBuf);

impl Accounts for HostAccounts {
    fn pick(&self, harness: &str, project: &str, _: &str) -> Result<Picked, &'static str> {
        reading(&self.0, |tx| {
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_millis() as u64);
            let rows = ModelRows::new(tx, now_ms);
            let choice = rows
                .choice(MODELS, harness.to_owned(), Some(project.to_owned()))
                .map_err(|_| "agents_account_choice_refused")?;
            let order: order::Strategy = strategy(choice.strategy);
            let chosen = first(order, now_ms as i64, &choice.candidates)
                .and_then(|at| choice.candidates.into_iter().nth(at))
                .ok_or("agents_no_account")?;
            let stored = rows
                .account(MODELS, chosen.seq)
                .map_err(|_| "agents_account_choice_refused")?
                .ok_or("agents_no_account")?;
            if stored.method != "subscription" || stored.keyed {
                return Err("agents_account_key_unserved");
            }
            Ok(Picked {
                id: chosen.seq,
                account: Account::Subscription,
                model: Some(chosen.model).filter(|model| !model.is_empty()),
            })
        })
        .ok_or("agents_store_unreadable")?
    }

    fn release(&self, _: u64) {}
}
