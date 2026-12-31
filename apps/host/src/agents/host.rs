use crazyagent_plugin_harnesses::spec::{self, Harness};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crazyagent_plugin_harnesses::launch::Account;
use crazyagent_plugin_model_access::catalog::NATIVE_MODEL;
use crazyagent_plugin_model_access::order;
use crazyagent_plugin_model_access::serve::{first, strategy};
use kernel_storage::fs_home::home;
use rusqlite::{Connection, Transaction};
use sdk::Refusal;
use sdk::generated::model_rows::Provide as _;
use sdk::generated::model_store::Provide as _;
use sdk::generated::storage::Provide as _;

use super::{Accounts, Keys, Picked, Projects, SavedKey};
use crate::model_rows::{ModelRows, NO_POOL};
use crate::project_policy::PROJECT_UNKNOWN;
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
    let tx = db
        .transaction()
        .inspect_err(|error| {
            let code = store::sqlite_code(error);
            eprintln!("agents_store_unread stage=begin sqlite={code}");
        })
        .ok()?;
    Some(read(&tx))
}

/// The file the owner chose for a harness, as the harnesses plugin stored it, read from the
/// host's own store. Inputs: the state root and the harness. Output: the stored bytes, none
/// without a choice, or `agents_choice_unreadable`.
pub(super) fn chosen_file(
    state_root: &Path,
    harness: &Harness,
) -> Result<Option<Vec<u8>>, &'static str> {
    const UNREADABLE: &str = "agents_choice_unreadable";
    reading(state_root, |tx| {
        let log = HostLog::reading(tx);
        StorageCaps::new(&log, 0).get(spec::PLUGIN, spec::path_key(harness))
    })
    .ok_or(UNREADABLE)?
    .map_err(|refusal| {
        eprintln!("agents_store_unread stage=choice {refusal:?}");
        UNREADABLE
    })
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

    fn removed(&self, project: &str) -> bool {
        let found = reading(&self.0, |tx| {
            let log = HostLog::reading(tx);
            crate::project_policy::project_folder(&StorageCaps::new(&log, 0), tx, project)
        });
        matches!(found, Some(Err(Refusal::Rejected { code })) if code == PROJECT_UNKNOWN)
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

    fn all(&self) -> Option<Vec<String>> {
        reading(&self.0, |tx| {
            crate::model_rows::first_pool::projects(tx).ok()
        })?
    }
}

/// The providers whose saved key a harness can run on.
const KEYED: [(&str, &[&str]); 2] = [
    ("claude-code", &["claude", "anthropic_api"]),
    (
        "codex",
        &["chatgpt", "openai_api", "openrouter", "openai_compatible"],
    ),
];

/// The account of an address that needs no key. Input: the address. Output: the account, or
/// the refusal of an address no agent may reach.
fn keyless(url: Option<&str>) -> Result<Account, &'static str> {
    const REFUSED: &str = "agents_endpoint_refused";
    let url = url.ok_or(REFUSED)?.trim_end_matches('/');
    kernel_security::net::target(url, kernel_security::net::Query::Refused).map_err(|_| REFUSED)?;
    Ok(Account::Endpoint {
        base_url: url.to_owned(),
        key_file: None,
    })
}

/// The owner's model accounts as the host's store holds them, and their saved keys.
pub(crate) struct HostAccounts(pub(crate) PathBuf, pub(crate) Box<dyn Keys>);

impl HostAccounts {
    /// The key and address a keyed account runs on: the account's own address, which for
    /// Claude Code drops the version it adds itself. Inputs: the harness, the account's
    /// number, provider and address. Output: them, or a refusal code.
    pub(super) fn saved_key(
        &self,
        harness: &str,
        account: u64,
        provider: &str,
        url: Option<&str>,
    ) -> Result<SavedKey, &'static str> {
        const UNSERVED: &str = "agents_account_key_unserved";
        let served = KEYED
            .iter()
            .any(|(id, providers)| *id == harness && providers.contains(&provider));
        let url = url.filter(|_| served).ok_or(UNSERVED)?;
        let url = url.trim_end_matches('/');
        let found = kernel_security::net::target(url, kernel_security::net::Query::Refused)
            .map_err(|_| "agents_endpoint_refused")?;
        let host = kernel_security::net::capture::host_key(&found.url);
        let upstream = match harness {
            "claude-code" => url.strip_suffix("/v1").unwrap_or(url),
            _ => url,
        };
        Ok(SavedKey {
            upstream: upstream.to_owned(),
            value: Arc::new(self.1.key(account, &host)?),
        })
    }
}

/// Whether an agent of a project could be given an account now. Inputs: the host store, the
/// harness, the project and the time. Output: false while the project or the projects folder
/// is being moved, and while its pool has no account that is under its limits.
pub(crate) fn could_pick(db: &Connection, harness: &str, project: &str, now_ms: u64) -> bool {
    let still = matches!(home::pending(db), Ok(None))
        && matches!(home::project_pending_of(db, project), Ok(None));
    still
        && ModelRows::new(db, now_ms)
            .choice(MODELS, harness.to_owned(), Some(project.to_owned()))
            .is_ok_and(|choice| {
                let now_ms = i64::try_from(now_ms).unwrap_or(i64::MAX);
                first(strategy(choice.strategy), now_ms, &choice.candidates).is_some()
            })
}

impl Accounts for HostAccounts {
    fn pick(&self, harness: &str, project: &str, _: &str) -> Result<Picked, &'static str> {
        reading(&self.0, |tx| {
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_millis() as u64);
            let rows = ModelRows::new(tx, now_ms);
            let choice = rows
                .choice(MODELS, harness.to_owned(), Some(project.to_owned()))
                .map_err(|refusal| match refusal {
                    Refusal::Rejected { code } if code == NO_POOL => "agents_project_no_pool",
                    _ => "agents_account_choice_refused",
                })?;
            let order: order::Strategy = strategy(choice.strategy);
            let chosen = first(order, now_ms as i64, &choice.candidates)
                .and_then(|at| choice.candidates.into_iter().nth(at))
                .ok_or("agents_no_account")?;
            let stored = rows
                .account(MODELS, chosen.seq)
                .map_err(|_| "agents_account_choice_refused")?
                .ok_or("agents_no_account")?;
            let (account, key) = if stored.keyed {
                let url = stored.url.as_deref();
                let key = self.saved_key(harness, chosen.seq, &stored.provider, url)?;
                let account = Account::Keyed {
                    key_file: String::new(),
                    base_url: None,
                };
                (account, Some(key))
            } else if stored.method == "subscription" {
                (Account::Subscription, None)
            } else if stored.method == "url" && harness == "codex" {
                (keyless(stored.url.as_deref())?, None)
            } else {
                return Err("agents_account_key_unserved");
            };
            Ok(Picked {
                id: chosen.seq,
                account,
                model: Some(chosen.model)
                    .filter(|model| !model.is_empty() && model != NATIVE_MODEL),
                key,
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
