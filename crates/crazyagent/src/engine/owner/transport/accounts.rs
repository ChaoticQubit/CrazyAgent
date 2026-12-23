use super::*;
use crate::accounts::{AccountDraft, AccountStatus, AccountView, Field, ProviderEntry, probe};
use crate::config::{ModelAuthentication, ModelConnection, ModelEndpoint};
use crate::engine::owner::AccountSecret;
use crate::engine::owner::native_auth::NativeAuthPhase;
use crate::protocol::{CredentialRef, encode_frame};
use crate::storage::account_keys::{AccountKeys, blocking};
use crate::storage::accounts::saved_key::key_present;
use crate::storage::accounts::{Command, Listed, ResultValue};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[cfg(all(test, unix))]
#[path = "account_key_sync_tests.rs"]
mod account_key_sync_tests;
#[cfg(all(test, unix))]
#[path = "account_store_block_tests.rs"]
mod account_store_block_tests;

const SECRET_MAX: usize = 8192;
const _: () = assert!(SECRET_MAX as u64 == crate::storage::accounts::KEY_BYTES_MAX);
const LIST_PROBE: Duration = Duration::from_millis(400);
const CHECK_PROBE: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Catalog,
    List {
        after: Option<CredentialRef>,
        limit: u16,
    },
    Add {
        draft: AccountDraft,
    },
    Rename {
        id: CredentialRef,
        name: String,
    },
    Remove {
        id: CredentialRef,
    },
    ReplaceKey {
        id: CredentialRef,
    },
    Check {
        id: CredentialRef,
    },
    LocalModels {
        url: String,
    },
}

impl Action {
    /// The longest the engine spends on an action once it has read it: one owner wait
    /// for the account records, plus the network probes the action makes.
    /// Input: the owner wait. Output: the action's budget.
    fn time(&self, owner: Duration) -> Duration {
        match self {
            Self::Check { .. } | Self::LocalModels { .. } => owner + CHECK_PROBE,
            Self::List { .. } | Self::Add { .. } | Self::Rename { .. } => owner + LIST_PROBE,
            Self::ReplaceKey { .. } => owner * 2 + LIST_PROBE,
            Self::Catalog | Self::Remove { .. } => owner,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    accounts: Action,
    secret_present: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountPage {
    pub accounts: Vec<AccountView>,
    pub next: Option<CredentialRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountCheck {
    pub account: AccountView,
    pub models: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Reply {
    Catalog { providers: Vec<ProviderEntry> },
    Page { page: AccountPage },
    Account { account: AccountView },
    Checked { check: AccountCheck },
    Removed,
    Models { models: Vec<String> },
    Rejected { code: String },
}

impl OwnerClient {
    /// Reads the provider catalog the add-account menu renders.
    /// Output: providers in display order with their plain sign-in methods.
    pub async fn account_catalog(&self) -> Result<Vec<ProviderEntry>, EngineError> {
        match self.accounts_exchange(Action::Catalog, None).await? {
            Reply::Catalog { providers } => Ok(providers),
            _ => Err(unknown()),
        }
    }

    /// Reads one page of accounts with plain statuses. Inputs: the previous page's `next`
    /// (or none) and a page size of 1 to 200. Output: accounts and the next cursor.
    pub async fn list_accounts(
        &self,
        after: Option<CredentialRef>,
        limit: u16,
    ) -> Result<AccountPage, EngineError> {
        match self
            .accounts_exchange(Action::List { after, limit }, None)
            .await?
        {
            Reply::Page { page } => Ok(page),
            _ => Err(unknown()),
        }
    }

    /// Adds one account from a catalog choice. A key, when given, travels only as a separate
    /// socket frame and the engine keeps it in private custody. Output: the new account.
    pub async fn add_account(
        &self,
        draft: AccountDraft,
        key: Option<AccountSecret>,
    ) -> Result<AccountView, EngineError> {
        match self.accounts_exchange(Action::Add { draft }, key).await? {
            Reply::Account { account } => Ok(account),
            _ => Err(unknown()),
        }
    }

    /// Renames one account. Inputs: account id and the new plain name. Output: the account.
    pub async fn rename_account(
        &self,
        id: CredentialRef,
        name: String,
    ) -> Result<AccountView, EngineError> {
        match self
            .accounts_exchange(Action::Rename { id, name }, None)
            .await?
        {
            Reply::Account { account } => Ok(account),
            _ => Err(unknown()),
        }
    }

    /// Removes one account that is in no pool, and its saved key. Input: the account id.
    pub async fn remove_account(&self, id: CredentialRef) -> Result<(), EngineError> {
        match self.accounts_exchange(Action::Remove { id }, None).await? {
            Reply::Removed => Ok(()),
            _ => Err(unknown()),
        }
    }

    /// Replaces the saved key of one account that uses a key, in place: the account keeps
    /// its id, name and pools, and the old key file is swapped out atomically. The key
    /// travels only as a separate socket frame. Inputs: account id and new key. Output: it.
    pub async fn replace_account_key(
        &self,
        id: CredentialRef,
        key: AccountSecret,
    ) -> Result<AccountView, EngineError> {
        match self
            .accounts_exchange(Action::ReplaceKey { id }, Some(key))
            .await?
        {
            Reply::Account { account } => Ok(account),
            _ => Err(unknown()),
        }
    }

    /// Checks one account now: its address answers and, over plain HTTP, accepts the saved
    /// key on `/models`. Input: the account id. Output: fresh status and any listed models.
    pub async fn check_account(&self, id: CredentialRef) -> Result<AccountCheck, EngineError> {
        match self.accounts_exchange(Action::Check { id }, None).await? {
            Reply::Checked { check } => Ok(check),
            _ => Err(unknown()),
        }
    }

    /// Lists the models pulled on a local model server such as Ollama.
    /// Input: a loopback http address. Output: sorted model names.
    pub async fn local_models(&self, url: String) -> Result<Vec<String>, EngineError> {
        match self
            .accounts_exchange(Action::LocalModels { url }, None)
            .await?
        {
            Reply::Models { models } => Ok(models),
            _ => Err(unknown()),
        }
    }

    async fn accounts_exchange(
        &self,
        action: Action,
        key: Option<AccountSecret>,
    ) -> Result<Reply, EngineError> {
        let time = action.time(self.engine_timeout) + self.timeout;
        tokio::time::timeout(time, async {
            let read = read_kind(&action);
            let envelope = Envelope {
                accounts: action,
                secret_present: key.is_some(),
            };
            let frame = encode_frame(&envelope).map_err(|_| failure("accounts_request_bounds"))?;
            self.root.verify()?;
            let mut stream = self
                .connect_checked(|_| failure("accounts_owner_unavailable"))
                .await?;
            let packet = crate::engine::secret_frame::owner_packet(
                b"CAO1",
                crate::engine::secret_frame::client_tag(self.kind),
                &self.token,
            );
            stream
                .write_all(&**packet)
                .await
                .map_err(|_| failure("accounts_owner_unavailable"))?;
            stream
                .write_all(&frame)
                .await
                .map_err(|_| failure("accounts_owner_unavailable"))?;
            if let Some(key) = key {
                crate::engine::secret_frame::write_secret_frame(&mut stream, Some(key))
                    .await
                    .map_err(|_| failure("accounts_owner_unavailable"))?;
            }
            let frame = read_frame(&mut stream).await.map_err(|_| unknown())?;
            match serde_json::from_slice(&frame[4..])
                .map_err(|error| self.skewed_reply(&error, read, unknown))?
            {
                Reply::Rejected { code } => Err(EngineError(code)),
                reply => Ok(reply),
            }
        })
        .await
        .map_err(|_| unknown())?
    }
}

/// Encodes this protocol's refusal of a request the engine did not run.
/// Input: the refusal code. Output: the reply frame.
pub(super) fn refusal(code: &str) -> Result<Vec<u8>, EngineError> {
    encode_frame(&Reply::Rejected { code: code.into() }).map_err(|_| unknown())
}

/// Serves one accounts owner request after the owner exchange deadline: the action runs
/// under its own budget, which covers its network probes and decides each storage job just
/// before that budget cuts it, and the reply write under the owner wait. Inputs: the stream,
/// engine, authority, owner packet, admission and request bytes. Output: the reply written.
pub(super) async fn serve(
    stream: &mut Stream,
    engine: &Arc<Engine>,
    authority: &Arc<Authority>,
    packet: &[u8; 37],
    admission: &Admission,
    bytes: &[u8],
) -> Result<(), EngineError> {
    let envelope: Envelope =
        serde_json::from_slice(bytes).map_err(|_| failure("accounts_request_invalid"))?;
    let key = if envelope.secret_present {
        Some(receive_key(stream).await?)
    } else {
        None
    };
    let time = envelope.accounts.time(engine.timeout);
    let cut = tokio::time::Instant::now() + time;
    let work = handle(engine, authority, packet, admission, envelope.accounts, key);
    let outcome = tokio::time::timeout_at(cut, crate::storage::before_cut(cut, time, work))
        .await
        .unwrap_or_else(|_| Err(unknown()));
    let reply = match outcome {
        Ok(reply) => reply,
        Err(error) => Reply::Rejected {
            code: public_code(error),
        },
    };
    let frame = match encode_frame(&reply) {
        Ok(frame) => frame,
        Err(_) => encode_frame(&Reply::Rejected {
            code: "accounts_reply_bounds".into(),
        })
        .map_err(|_| unknown())?,
    };
    tokio::time::timeout(engine.timeout, stream.write_all(&frame))
        .await
        .map_err(|_| unknown())?
        .map_err(io_error)
}

async fn handle(
    engine: &Arc<Engine>,
    authority: &Arc<Authority>,
    packet: &[u8; 37],
    admission: &Admission,
    action: Action,
    key: Option<AccountSecret>,
) -> Result<Reply, EngineError> {
    authenticate(engine, authority, packet, admission).await?;
    if key.is_some() && !matches!(action, Action::Add { .. } | Action::ReplaceKey { .. }) {
        return Err(failure("accounts_key_unexpected"));
    }
    let root = &authority.root;
    Ok(match action {
        Action::Catalog => Reply::Catalog {
            providers: crate::accounts::catalog(),
        },
        Action::List { after, limit } => {
            let ResultValue::Page(items, next) =
                actor(engine, admission, Command::List(after, limit.into())).await?
            else {
                return Err(unknown());
            };
            let mut accounts = views(authority, items).await?;
            let mut next = next;
            while encode_frame(&Reply::Page {
                page: AccountPage {
                    accounts: accounts.clone(),
                    next: next.clone(),
                },
            })
            .is_err()
            {
                accounts
                    .pop()
                    .ok_or_else(|| failure("accounts_reply_bounds"))?;
                next = accounts.last().map(|account| account.id.clone());
            }
            Reply::Page {
                page: AccountPage { accounts, next },
            }
        }
        Action::Add { draft } => {
            let nonce = crate::engine::owner::random_id()?;
            let (connection, details) = draft.build(key.is_some(), &nonce)?;
            let credential = match &connection.auth {
                ModelAuthentication::ApiKey { credential_ref } => Some(credential_ref.clone()),
                _ => None,
            };
            if let (Some(credential), Some(key)) = (&credential, key) {
                let at = root.engine_root()?.to_path_buf();
                let credential = credential.clone();
                blocking(move || store_key(&at, &credential, key)).await??;
            }
            let at = root.engine_root().map(Path::to_path_buf);
            let added = engine
                .settled_job(
                    |reply| {
                        Job::Accounts(
                            admission.clone(),
                            Command::Add(Box::new(connection), details),
                            reply,
                        )
                    },
                    move |result| {
                        if let (Err(_), Some(credential), Ok(at)) = (result, credential, at) {
                            drop(tokio::task::spawn_blocking(move || {
                                remove_key(&at, &credential)
                            }));
                        }
                        Ok(())
                    },
                )
                .await?;
            let ResultValue::Account(added) = added else {
                return Err(unknown());
            };
            Reply::Account {
                account: views(authority, vec![*added]).await?.remove(0),
            }
        }
        Action::Rename { id, name } => {
            let ResultValue::Account(listed) =
                actor(engine, admission, Command::Rename(id, name)).await?
            else {
                return Err(unknown());
            };
            Reply::Account {
                account: views(authority, vec![*listed]).await?.remove(0),
            }
        }
        Action::Remove { id } => {
            let ResultValue::Removed = actor(engine, admission, Command::Remove(id)).await? else {
                return Err(unknown());
            };
            Reply::Removed
        }
        Action::ReplaceKey { id } => {
            let key = key.ok_or_else(|| failure("account_key_required"))?;
            let listed = match actor(engine, admission, Command::Get(id.clone())).await {
                Ok(ResultValue::Account(listed)) => listed,
                refused => {
                    kernel_security::secret::wipe(&mut key.into_bytes());
                    return Err(refused.err().unwrap_or_else(unknown));
                }
            };
            let ModelAuthentication::ApiKey { credential_ref } = &listed.connection.auth else {
                kernel_security::secret::wipe(&mut key.into_bytes());
                return Err(failure("account_key_not_allowed"));
            };
            let at = root.engine_root()?.to_path_buf();
            let credential = credential_ref.clone();
            blocking(move || replace_key(&at, &credential, key)).await??;
            let listed = match key_replaced(engine, admission, id, credential_ref.clone()).await {
                Ok(ResultValue::Account(current)) => current,
                Err(gone) if gone.0 == "account_not_found" => return Err(gone),
                Err(problem) if problem.0.starts_with("account_key") => return Err(problem),
                _ => return Err(unknown()),
            };
            Reply::Account {
                account: views(authority, vec![*listed]).await?.remove(0),
            }
        }
        Action::Check { id } => {
            let ResultValue::Account(listed) = actor(engine, admission, Command::Get(id)).await?
            else {
                return Err(unknown());
            };
            let (account, models) = check(authority, *listed).await?;
            Reply::Checked {
                check: AccountCheck { account, models },
            }
        }
        Action::LocalModels { url } => {
            let url = crate::accounts::local_url(&url)?;
            Reply::Models {
                models: probe::local_models(&url, CHECK_PROBE).await?,
            }
        }
    })
}

async fn actor(
    engine: &Engine,
    admission: &Admission,
    command: Command,
) -> Result<ResultValue, EngineError> {
    engine
        .native_auth_job(|reply| Job::Accounts(admission.clone(), command, reply))
        .await
}

/// Tells storage that a new key replaced an account's key. Storage deletes that key file
/// itself when the account is gone, even after the owner's wait ended, unless another
/// connection still names the key, so a key replace racing a Remove leaves no key behind
/// and takes none a sibling uses. Inputs: the engine, the admission, the account and its
/// key reference. Output: storage's answer.
pub(super) async fn key_replaced(
    engine: &Engine,
    admission: &Admission,
    id: CredentialRef,
    credential: CredentialRef,
) -> Result<ResultValue, EngineError> {
    actor(engine, admission, Command::KeyReplaced(id, credential)).await
}

async fn authenticate(
    engine: &Engine,
    authority: &Authority,
    packet: &[u8; 37],
    admission: &Admission,
) -> Result<(), EngineError> {
    let _barrier = engine.owner_egress.write().await;
    if &authority.authenticate(packet)? != admission {
        return Err(failure("owner_grant_stale_or_revoked"));
    }
    Ok(())
}

async fn receive_key(stream: &mut Stream) -> Result<AccountSecret, EngineError> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let invalid = || failure("accounts_key_frame_invalid");
        let bytes = crate::engine::secret_frame::read_secret_frame(stream, SECRET_MAX)
            .await
            .filter(|bytes| !bytes.is_empty())
            .ok_or_else(invalid)?;
        AccountSecret::new(bytes).map_err(|_| failure("account_key_invalid"))
    })
    .await
    .map_err(|_| failure("accounts_key_frame_invalid"))?
}

fn public_code(error: EngineError) -> String {
    if error.0.len() <= 96
        && error
            .0
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
    {
        error.0
    } else {
        "accounts_outcome_unknown".into()
    }
}

/// Names the requests that only read, for the log of replies this client could not read.
/// Input: the request. Output: its name, None for a request that changes something.
fn read_kind(action: &Action) -> Option<&'static str> {
    match action {
        Action::Catalog => Some("accounts.catalog"),
        Action::List { .. } => Some("accounts.list"),
        Action::LocalModels { .. } => Some("accounts.local_models"),
        _ => None,
    }
}

fn unknown() -> EngineError {
    failure("accounts_outcome_unknown")
}

/// Turns an entered account key into a store secret, zeroing it either way. Input: the
/// key. Output: the secret, `account_key_too_large` past the store's bound, or
/// `account_secret_invalid` for bytes the store refuses.
fn store_secret(key: AccountSecret) -> Result<kernel_security::secret::SecretString, EngineError> {
    let bytes = key.into_bytes();
    let too_large = bytes.len() > crate::storage::account_keys::ACCOUNT_KEY_BYTES_MAX;
    kernel_security::secret::SecretString::new(bytes).map_err(|_| {
        if too_large {
            failure("account_key_too_large")
        } else {
            failure("account_secret_invalid")
        }
    })
}

/// Saves a new account's key in the engine's secret store. Inputs: engine root, credential
/// reference and the key, which is zeroed after the put. Output: Ok, or the refusal.
fn store_key(
    root: &Path,
    credential: &CredentialRef,
    key: AccountSecret,
) -> Result<(), EngineError> {
    let secret = store_secret(key)?;
    AccountKeys::open(root).put(credential, &secret)
}

/// Swaps the saved key of one credential for a new one in the secret store, then removes a
/// key file 2.4.4 left for it, so the old key is kept nowhere. Inputs: engine root,
/// credential reference and the new key, zeroed after the put. Output: Ok, or the refusal;
/// after a refusal the old key stays, or the new key is in place and a retry puts it again.
pub(super) fn replace_key(
    root: &Path,
    credential: &CredentialRef,
    key: AccountSecret,
) -> Result<(), EngineError> {
    let secret = store_secret(key)?;
    AccountKeys::open(root).put(credential, &secret)?;
    crate::storage::accounts::remove_key_file(root, credential.as_str())
}

/// Reads the saved key of one credential, from the secret store or a key file 2.4.4 left.
/// Inputs: engine root and credential reference. Output: the key's bytes, none when no key
/// was saved, or the refusal.
fn read_key(root: &Path, credential: &CredentialRef) -> Result<Option<Vec<u8>>, EngineError> {
    let Some(key) = AccountKeys::open(root).get(credential)? else {
        return Ok(None);
    };
    let bytes = key.expose().as_bytes().to_vec();
    assert!(bytes.len() <= crate::storage::account_keys::ACCOUNT_KEY_BYTES_MAX);
    Ok(Some(bytes))
}

/// Reads the key saved for one account so the engine can hand it to a harness writer over
/// a pipe. Input: engine root and the account's credential reference. Output: the key, or
/// none when the account has no saved key.
pub(super) fn saved_key(
    root: &Path,
    credential: &CredentialRef,
) -> Result<Option<AccountSecret>, EngineError> {
    let Some(bytes) = read_key(root, credential)? else {
        return Ok(None);
    };
    AccountSecret::new(bytes)
        .map(Some)
        .map_err(|_| failure("account_key_store_unsafe"))
}

/// Removes the saved key of one credential from the secret store and any key file left.
/// Inputs: engine root and credential reference. Output: Ok when the key is gone, including
/// when it was never saved, or the refusal.
fn remove_key(root: &Path, credential: &CredentialRef) -> Result<(), EngineError> {
    AccountKeys::open(root).remove(credential)
}

/// Tells which of the given credentials have a saved key, opening the secret store once off
/// the async worker, and not at all for none. Inputs: owner root and the references. Output:
/// those with a saved key, or the root's or the store's refusal.
async fn saved_keys(
    root: &Root,
    credentials: Vec<CredentialRef>,
) -> Result<Vec<CredentialRef>, EngineError> {
    if credentials.is_empty() {
        return Ok(credentials);
    }
    let at = root.engine_root()?.to_path_buf();
    blocking(move || {
        let keys = AccountKeys::open(&at);
        let mut saved = Vec::with_capacity(credentials.len());
        for credential in credentials {
            if key_present(&keys, &credential)? {
                saved.push(credential);
            }
        }
        Ok(saved)
    })
    .await?
}

fn http_url(connection: &ModelConnection) -> Option<url::Url> {
    match &connection.endpoint {
        ModelEndpoint::Http { url } => url::Url::parse(url).ok(),
        ModelEndpoint::Native {} => None,
    }
}

fn entered_url(listed: &Listed) -> bool {
    crate::accounts::catalog()
        .into_iter()
        .find(|entry| entry.provider == listed.details.provider)
        .and_then(|entry| {
            entry.methods.into_iter().find(|method| {
                method.method
                    == crate::accounts::method_of(&listed.connection, listed.details.provider)
            })
        })
        .is_some_and(|method| method.url != Field::Hidden)
}

/// Reads an account's status before any URL probe. A sign-in an earlier engine run proved
/// reads as signing in while this run's engine-start re-proof still has it to check, so the
/// Accounts page keeps reading until it settles; one the re-proof skipped or already ended
/// reads as not signed in (SIGNOUT-AFTER-RESTART). Inputs: the listed account, whether that
/// re-proof still has it to check and whether its API key is saved. Output: the status.
fn base_status(listed: &Listed, pending: bool, key_saved: bool) -> AccountStatus {
    match &listed.connection.auth {
        ModelAuthentication::NativeManaged { .. } | ModelAuthentication::Oauth { .. } => {
            match listed.sign_in {
                Some(NativeAuthPhase::AuthenticatedObserved) if listed.launchable => {
                    AccountStatus::SignedIn
                }
                Some(NativeAuthPhase::AuthenticatedObserved) if pending && listed.rechecking => {
                    AccountStatus::SigningIn
                }
                Some(
                    NativeAuthPhase::Starting
                    | NativeAuthPhase::AwaitingOwner
                    | NativeAuthPhase::CheckingAccount
                    | NativeAuthPhase::Cancelling
                    | NativeAuthPhase::Uncertain,
                ) => AccountStatus::SigningIn,
                _ => AccountStatus::NotSignedIn,
            }
        }
        ModelAuthentication::ApiKey { .. } if !listed.rejected && key_saved => {
            AccountStatus::KeySaved
        }
        ModelAuthentication::ApiKey { .. } => AccountStatus::NotSignedIn,
        ModelAuthentication::None {} if listed.rejected => AccountStatus::NotSignedIn,
        ModelAuthentication::None {} => AccountStatus::SignedIn,
    }
}

fn view(listed: &Listed, status: AccountStatus) -> AccountView {
    let provider = listed.details.provider;
    let method = crate::accounts::method_of(&listed.connection, provider);
    let label = crate::accounts::catalog()
        .into_iter()
        .find(|entry| entry.provider == provider)
        .and_then(|entry| {
            entry
                .methods
                .into_iter()
                .find(|entry| entry.method == method)
        })
        .map(|entry| entry.label)
        .unwrap_or_default();
    let native = matches!(listed.connection.endpoint, ModelEndpoint::Native {});
    AccountView {
        id: listed.connection.id.clone(),
        name: listed.details.name.clone(),
        provider,
        provider_name: crate::accounts::provider_name(provider).into(),
        method,
        method_label: label,
        url: match &listed.connection.endpoint {
            ModelEndpoint::Http { url } => Some(url.clone()),
            ModelEndpoint::Native {} => None,
        },
        model: (!native).then(|| listed.connection.model.id.clone()),
        status,
        status_label: match &listed.sign_out_unfinished {
            Some(code) if status == AccountStatus::NotSignedIn => {
                format!("Sign-out not finished: {}", sign_out_reason(code))
            }
            _ if status == AccountStatus::NotSignedIn && listed.rejected => {
                "Sign-in rejected".into()
            }
            _ if status == AccountStatus::SigningIn
                && listed.sign_in == Some(NativeAuthPhase::AuthenticatedObserved) =>
            {
                "Checking sign-in".into()
            }
            _ => status.label().into(),
        },
    }
}

/// Says in plain words why a sign-out did not finish in the harness, for the Accounts page:
/// the profile is signed out here, but the harness may still hold its credentials.
/// Input: the stored code. Output: the reason, a fixed sentence for any code it does not
/// name, so no harness output ever reaches the page.
fn sign_out_reason(code: &str) -> &'static str {
    match code {
        crate::storage::SIGN_OUT_NOT_RUN => "the engine stopped before the harness signed out",
        "native_auth_host_unavailable" => "the sign-in helper could not run the harness",
        _ => "the harness sign-out failed",
    }
}

async fn views(authority: &Authority, items: Vec<Listed>) -> Result<Vec<AccountView>, EngineError> {
    let keyed = items
        .iter()
        .filter_map(|listed| match &listed.connection.auth {
            ModelAuthentication::ApiKey { credential_ref } if !listed.rejected => {
                Some(credential_ref.clone())
            }
            _ => None,
        })
        .collect();
    let saved = saved_keys(&authority.root, keyed).await?;
    let mut probes: BTreeMap<String, Option<bool>> = BTreeMap::new();
    let mut bases = Vec::with_capacity(items.len());
    for listed in &items {
        let pending = authority.reproof_pending(&listed.connection.id);
        let key_saved = matches!(
            &listed.connection.auth,
            ModelAuthentication::ApiKey { credential_ref } if saved.contains(credential_ref)
        );
        let base = base_status(listed, pending, key_saved);
        if base != AccountStatus::NotSignedIn
            && entered_url(listed)
            && let Some(url) = http_url(&listed.connection)
        {
            probes
                .entry(url.origin().ascii_serialization())
                .or_insert(None);
        }
        bases.push(base);
    }
    let mut tasks = tokio::task::JoinSet::new();
    for origin in probes.keys().cloned() {
        tasks.spawn(async move {
            let reached = match url::Url::parse(&origin) {
                Ok(url) => probe::reachable(&url, LIST_PROBE).await,
                Err(_) => false,
            };
            (origin, reached)
        });
    }
    while let Some(result) = tasks.join_next().await {
        let (origin, reached) = result.map_err(|_| unknown())?;
        probes.insert(origin, Some(reached));
    }
    let views = items
        .iter()
        .zip(bases)
        .map(|(listed, base)| {
            let reached = http_url(&listed.connection).and_then(|url| {
                probes
                    .get(&url.origin().ascii_serialization())
                    .copied()
                    .flatten()
            });
            let status = if reached == Some(false) {
                AccountStatus::Unreachable
            } else {
                base
            };
            view(listed, status)
        })
        .collect::<Vec<_>>();
    assert_eq!(views.len(), items.len());
    Ok(views)
}

async fn check(
    authority: &Authority,
    listed: Listed,
) -> Result<(AccountView, Vec<String>), EngineError> {
    let pending = authority.reproof_pending(&listed.connection.id);
    let key = match &listed.connection.auth {
        ModelAuthentication::ApiKey { credential_ref } => {
            let at = authority.root.engine_root()?.to_path_buf();
            let credential = credential_ref.clone();
            blocking(move || {
                read_key(&at, &credential)
                    .map(|key| key.map(kernel_security::secret::Zeroizing::new))
            })
            .await??
        }
        _ => None,
    };
    let base = base_status(&listed, pending, key.is_some());
    let Some(url) = http_url(&listed.connection) else {
        return Ok((view(&listed, base), Vec::new()));
    };
    crate::accounts::account_url(url.as_str())?;
    if url.scheme() != "http" {
        let status = if probe::reachable(&url, CHECK_PROBE).await {
            base
        } else {
            AccountStatus::Unreachable
        };
        return Ok((view(&listed, status), Vec::new()));
    }
    let checked = probe::check(&url, key.as_ref().map(|key| key.as_slice()), CHECK_PROBE).await;
    drop(key);
    Ok(match checked {
        Err(_) => (view(&listed, AccountStatus::Unreachable), Vec::new()),
        Ok((401 | 403, _)) => (view(&listed, AccountStatus::NotSignedIn), Vec::new()),
        Ok((_, models)) => (view(&listed, base), models),
    })
}

#[cfg(test)]
mod saved_key_tests;
