use std::path::{Path, PathBuf};

use crazyagent_plugin_harnesses::launch::Account;
use crazyagent_plugin_model_access::order;
use crazyagent_plugin_model_access::serve::{first, strategy};
use rusqlite::{Connection, Transaction};
use sdk::Refusal;
use sdk::generated::model_rows::Provide as _;
use sdk::generated::model_store::Provide as _;

use super::{Accounts, Picked, Projects};
use crate::model_rows::ModelRows;
use crate::project_policy::{LaunchPaths, launch_paths};
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::store;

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
            crate::project_policy::project_folder(&StorageCaps::new(&log, 0), tx, project).ok()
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

    fn subscription(&self, harness: &str, account: u64) -> Result<(), &'static str> {
        let provider = match harness {
            "claude-code" => "claude",
            "codex" => "chatgpt",
            _ => return Err("agents_account_harness"),
        };
        reading(&self.0, |tx| {
            let stored = ModelRows::new(tx, 0)
                .account(MODELS, account)
                .map_err(|_| "agents_account_choice_refused")?
                .ok_or("agents_no_account")?;
            if stored.method != "subscription" || stored.keyed || stored.provider != provider {
                return Err("agents_account_harness");
            }
            Ok(())
        })
        .ok_or("agents_store_unreadable")?
    }

    fn record_sign_in(&self, account: u64, signed_in: bool) {
        let written = store::open(&self.0)
            .ok()
            .and_then(|db| crate::model_rows::record_sign_in(&db, account, signed_in).ok());
        if written.is_none() {
            eprintln!("agents_sign_in_unrecorded");
        }
    }
}
