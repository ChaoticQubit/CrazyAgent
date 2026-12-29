use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use bus_gateway::{Confirmed, Emits};
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use sdk::Refusal;
use sdk::generated::model_store::Provide as _;
use sdk::secrets::{self, Secret};

use super::paste::Turn;
use super::security::Security;
use super::{Dispatch, now_ms, refused, reply, secrets_of};
use crate::model_rows::{ModelRows, PLUGIN, first_pool};
use crate::sdk_emit::HostEmits;
use crate::security_caps::SecretsCaps;
use crate::serving::{self, Serving};
use crate::session::STORE_FAILED;
use crate::store;

const ADD: &str = "model.add";

/// The pause between tries of a last write the store refused.
const RETRY: Duration = Duration::from_secs(1);

/// How long a press waits for that write before it is answered.
const PATIENCE: Duration = Duration::from_secs(3);

/// The answer to an add whose key is saved and whose last write is still being tried.
const SAVING: &str = "account_busy";

/// The calls whose keychain step runs between two writes, so it holds no lock of the store.
pub(super) const KEYED_CALLS: [&str; 2] = [ADD, "model.remove"];

const CHANGED: (&str, &[u8]) = ("ModelChanged", br#"{"changed":true}"#);

/// The keychain steps one call of [`KEYED_CALLS`] asked for inside its write, noted instead
/// of run.
#[derive(Default)]
pub(super) struct Deferred {
    /// Set for such a call: the plugin its paste is for, when it carried one.
    paste: Cell<Option<Option<&'static str>>>,
    wanted: Cell<Option<(&'static str, String)>>,
}

/// A handle that stands for none, answered to a step that runs later.
fn later() -> Secret {
    Secret::from_kernel(u64::MAX)
}

impl Deferred {
    /// Notes a save. Inputs: the plugin and the name. Output: none for any other call, else
    /// the plugin's answer, `secret_owner_entry_missing` without a paste for it.
    pub(super) fn put(&self, caller: &'static str, name: &str) -> Option<Result<Secret, Refusal>> {
        if self.paste.get()? != Some(caller) {
            return Some(Err(Refusal::Rejected {
                code: "secret_owner_entry_missing".to_owned(),
            }));
        }
        self.wanted.set(Some((caller, name.to_owned())));
        Some(Ok(later()))
    }

    /// Notes a removal. Inputs: the plugin and the name. Output: none for any other call.
    pub(super) fn find(
        &self,
        caller: &'static str,
        name: &str,
    ) -> Option<Result<Option<Secret>, Refusal>> {
        self.paste.get()?;
        self.wanted.set(Some((caller, name.to_owned())));
        Some(Ok(Some(later())))
    }

    /// Output: none for any other call, else success, as the removal runs later.
    pub(super) fn forget(&self) -> Option<Result<(), Refusal>> {
        self.paste.get().map(|_| Ok(()))
    }
}

/// The keychain step a committed write left to run.
struct Step {
    caller: &'static str,
    name: String,
    account: i64,
}

/// How a keychain step ended for its account.
#[derive(Clone, Copy)]
enum End {
    Saved,
    Kept,
    Dropped,
    /// The key could not be confirmed gone: the account stays out of every read until the
    /// next start deletes both, and no longer counts as being saved.
    Left,
}

/// Deletes the key saved under a name. Inputs: the secrets, the plugin and the name. Output:
/// whether no key is left under it.
pub(super) fn forgotten(secrets: &SecretsCaps<'_>, caller: &'static str, name: &str) -> bool {
    let find = || secrets::Provide::find(secrets, caller, name.to_owned());
    match find() {
        Ok(None) => true,
        Ok(Some(secret)) => {
            secrets::Provide::forget(secrets, caller, secret).is_ok() || matches!(find(), Ok(None))
        }
        Err(_) => false,
    }
}

/// Ends an account's step in the given transaction. Inputs: the transaction, the account and
/// how it ended. Output: whether the step was still there to end, or the store's failure.
fn end_step(tx: &Transaction<'_>, account: i64, end: End) -> Result<bool, &'static str> {
    let sql = match end {
        End::Saved => "DELETE FROM model_key_steps WHERE account=?1 AND step='save'",
        End::Kept | End::Dropped => "DELETE FROM model_key_steps WHERE account=?1",
        End::Left => "UPDATE model_key_steps SET step='forget' WHERE account=?1",
    };
    let ended = tx.execute(sql, [account]).map_err(|_| STORE_FAILED)?;
    if let End::Dropped = end {
        let seq = u64::try_from(account).map_err(|_| STORE_FAILED)?;
        ModelRows::new(tx, 0)
            .discard(PLUGIN, seq)
            .map_err(|_| STORE_FAILED)?;
    }
    Ok(ended == 1)
}

/// The account an add made. Input: the call's output. Output: its seq, or none when the output
/// names no account.
fn added_account(output: &[u8]) -> Option<i64> {
    serde_json::from_slice::<String>(output).ok()?.parse().ok()
}

/// Marks the account a call wants a keychain step for. The write of a removal is taken back,
/// so the account stays whole until its key is gone. Inputs: the transaction, whether the
/// call adds and the account. Output: nothing, `account_busy` for an add already being
/// saved, or the store's failure.
fn mark(tx: &Transaction<'_>, adds: bool, account: i64) -> Result<(), Refusal> {
    let failed = |_: rusqlite::Error| Refusal::Failed {
        code: STORE_FAILED.to_owned(),
    };
    if adds {
        let twin: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM model_key_steps k
                 JOIN model_accounts a ON a.seq=k.account
                 JOIN model_accounts n ON n.seq=?1
                 WHERE k.step='save' AND a.provider=n.provider AND a.method=n.method
                 AND a.name=n.name AND a.url IS n.url AND a.model=n.model)",
                [account],
                |row| row.get(0),
            )
            .map_err(failed)?;
        if twin {
            return Err(Refusal::Rejected {
                code: "account_busy".to_owned(),
            });
        }
    } else {
        tx.execute_batch("ROLLBACK TO keyed").map_err(failed)?;
    }
    let step = if adds { "save" } else { "forget" };
    tx.execute(
        "INSERT INTO model_key_steps(account,step) VALUES (?1,?2)",
        params![account, step],
    )
    .map_err(failed)?;
    Ok(())
}

impl Dispatch {
    /// Runs a call of [`KEYED_CALLS`]: a write that marks the account, the keychain step with
    /// no lock held, then a write that ends the mark. A marked account is in no read, and one
    /// left marked by a stopped host is cleared by [`LeftKeys`]. A store that refuses the
    /// last write is tried again until it takes it or the host stops; the reply waits a
    /// bounded time for that. Inputs: as [`Self::call`]. Output: the reply. An add succeeds
    /// only once its account can be read and answers `account_busy` while its last write is
    /// still being tried; a removal succeeds once its key is gone.
    pub(super) fn keyed(
        &self,
        plugin: &'static str,
        capability: &str,
        input: &[u8],
        confirmed: Option<Confirmed>,
        turn: &Turn,
    ) -> Vec<u8> {
        let entry = turn.take_paste();
        turn.keys.paste.set(Some(entry.as_ref().map(|e| e.plugin)));
        let (done, step) = match self.staged(plugin, capability, input, confirmed, turn) {
            Ok(staged) => staged,
            Err(refused) => return refused,
        };
        let Some(Step {
            caller,
            name,
            account,
        }) = step
        else {
            return done;
        };
        let secrets = secrets_of(&self.security, entry);
        let failed = |code: &str| {
            let code = code.to_owned();
            reply(Err(Refusal::Failed { code }), true)
        };
        if capability != ADD {
            let gone = forgotten(&secrets, caller, &name);
            let end = if gone { End::Dropped } else { End::Kept };
            self.settle(account, end);
            return if gone {
                done
            } else {
                failed("account_key_kept")
            };
        }
        if secrets::Provide::put_from_owner(&secrets, caller, name.clone()).is_ok() {
            return match self.settle(account, End::Saved) {
                Some(true) => done,
                Some(false) => {
                    if forgotten(&secrets, caller, &name) {
                        self.settle(account, End::Dropped);
                    }
                    failed("account_key_unsaved")
                }
                None => failed(SAVING),
            };
        }
        let gone = forgotten(&secrets, caller, &name);
        let end = if gone { End::Dropped } else { End::Left };
        self.settle(account, end);
        failed("account_key_unsaved")
    }

    /// The first write of a keyed call. Inputs: as [`Self::call`]. Output: the call's reply
    /// and the keychain step it left, both once committed, or the reply of a refused call.
    fn staged(
        &self,
        plugin: &'static str,
        capability: &str,
        input: &[u8],
        confirmed: Option<Confirmed>,
        turn: &Turn,
    ) -> Result<(Vec<u8>, Option<Step>), Vec<u8>> {
        let unstored = |_: rusqlite::Error| refused(STORE_FAILED);
        let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(unstored)?;
        tx.execute_batch("SAVEPOINT keyed").map_err(unstored)?;
        let (result, healthy) = {
            let log = serving::writing(&tx, &self.serving);
            let result = self.run(&log, plugin, capability, input, confirmed, turn);
            (result, log.healthy().is_ok())
        };
        if result.is_err() || !healthy {
            return Err(reply(result, healthy));
        }
        let step = match turn.keys.wanted.take() {
            None => {
                let added = (capability == ADD)
                    .then(|| result.as_deref().ok().and_then(added_account))
                    .flatten();
                match added {
                    Some(account) => first_pool::arrive(&tx, account),
                    None => first_pool::make(&tx),
                }
                .map_err(|refusal| reply(Err(refusal), true))?;
                None
            }
            Some((caller, name)) => {
                let account = name
                    .strip_prefix("account-")
                    .and_then(|seq| seq.parse::<i64>().ok())
                    .ok_or_else(|| refused(STORE_FAILED))?;
                mark(&tx, capability == ADD, account)
                    .map_err(|refusal| reply(Err(refusal), true))?;
                Some(Step {
                    caller,
                    name,
                    account,
                })
            }
        };
        tx.commit().map_err(unstored)?;
        Ok((reply(result, healthy), step))
    }

    /// The second write of a keyed call, tried at once and then, while the store refuses it,
    /// on a thread and a connection of their own until the host stops. Inputs: the account
    /// and how its step ended. Output: as [`end_step`], or none when no try had committed
    /// within [`PATIENCE`].
    fn settle(&self, account: i64, end: End) -> Option<bool> {
        let first = {
            let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
            settled(&mut db, &self.serving, account, end)
        };
        if let Ok(ended) = first {
            return Some(ended);
        }
        eprintln!("host_model_account_unsettled");
        let (done, waiting) = channel();
        let state_root = self.state_root.clone();
        let serving = Arc::clone(&self.serving);
        std::thread::spawn(move || {
            let attempt = || {
                let mut db = store::open(&state_root).map_err(|_| STORE_FAILED)?;
                settled(&mut db, &serving, account, end)
            };
            if let Some(ended) = serving.until_done(RETRY, attempt, drop) {
                let _ = done.send(ended);
            }
        });
        waiting.recv_timeout(PATIENCE).ok()
    }
}

/// Ends an account's step in one write, which makes the first pool when it is due, fills it
/// when a saved key calls for that and tells watchers of the accounts. Inputs: a writing
/// connection, the serving flag, the account and how its step ended. Output: as
/// [`end_step`].
fn settled(
    db: &mut Connection,
    serving: &Arc<Serving>,
    account: i64,
    end: End,
) -> Result<bool, &'static str> {
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORE_FAILED)?;
    let ended = end_step(&tx, account, end)?;
    match end {
        End::Saved if ended => first_pool::arrive(&tx, account),
        _ => first_pool::make(&tx),
    }
    .map_err(|_| STORE_FAILED)?;
    {
        let log = serving::writing(&tx, serving);
        let told = HostEmits::bundled(&log, now_ms()).emitted(PLUGIN, &[CHANGED]);
        if told.is_err() {
            eprintln!("host_model_change_untold");
        }
        log.healthy().map_err(|_| STORE_FAILED)?;
    }
    tx.commit().map_err(|_| STORE_FAILED)?;
    Ok(ended)
}

/// The keychain steps a stopped host left unfinished: an add that never ended and a removal
/// that was under way. Both end with no key and no account.
pub(crate) struct LeftKeys {
    db: Option<Connection>,
    security: Security,
    accounts: Vec<i64>,
}

/// The accounts with a step left. Input: the store. Output: their seqs.
fn marked(db: &Connection) -> rusqlite::Result<Vec<i64>> {
    db.prepare("SELECT account FROM model_key_steps")?
        .query_map([], |row| row.get(0))?
        .collect()
}

impl LeftKeys {
    /// Lists what is left, before any call is served, so no step of this host is among them.
    /// Input: the state root. Output: the list; an unreadable store lists nothing.
    pub(crate) fn read(state_root: &Path) -> Self {
        let state_root: PathBuf = state_root.to_path_buf();
        let db = store::open(&state_root).ok();
        let accounts = db.as_ref().and_then(|db| marked(db).ok());
        let abandoned = db
            .as_ref()
            .map(|db| db.execute("UPDATE model_key_steps SET step='forget'", []));
        if matches!(abandoned, Some(Err(_))) {
            eprintln!("host_model_keys_unmarked");
        }
        if accounts.is_none() {
            eprintln!("host_model_keys_unread");
        }
        Self {
            db,
            security: Security::new(&state_root),
            accounts: accounts.unwrap_or_default(),
        }
    }

    /// Reads keys from another store, so no test reaches the owner's.
    #[cfg(test)]
    pub(super) fn use_store(&self, store: std::sync::Arc<dyn kernel_security::store::Store>) {
        self.security.use_store(store);
    }

    /// Deletes each listed key, then its account. It may wait on the keychain, so it runs off
    /// the serving path and locks the store only to delete rows. A key that cannot be deleted
    /// keeps its account marked for the next start.
    pub(crate) fn clear(mut self) {
        let Some(db) = self.db.as_mut() else {
            return;
        };
        let secrets = secrets_of(&self.security, None);
        for account in self.accounts {
            if !forgotten(&secrets, PLUGIN, &format!("account-{account}")) {
                eprintln!("host_model_key_left");
                continue;
            }
            let dropped = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| STORE_FAILED)
                .and_then(|tx| {
                    end_step(&tx, account, End::Dropped)?;
                    tx.commit().map_err(|_| STORE_FAILED)
                });
            if let Err(code) = dropped {
                eprintln!("host_model_account_left {code}");
            }
        }
    }
}
