use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use sdk::generated::model::{AccountDraft, AccountProfile, CheckResult};
use sdk::generated::model_store::{self, NewAccount, StoredAccount};
use sdk::generated::net::{self, Method, Request, SecretHeader, SecretHeaderField};
use sdk::generated::secrets;
use sdk::{Host, Refusal};

use crate::catalog;

/// The most model names one check or local list answers.
const NAMES_MAX: usize = 200;

/// A refusal of the call itself with `code`. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected { code: code.into() }
}

/// The name an account's key is saved under. Input: the account seq. Output: the name.
pub fn secret_name(account: u64) -> String {
    format!("account-{account}")
}

/// Reads one account. Inputs: the host and the seq. Output: it, `account_not_found`, or
/// the refusal.
fn stored(host: &dyn Host, account: u64) -> Result<StoredAccount, Refusal> {
    model_store::account(host, account)?.ok_or_else(|| rejected("account_not_found"))
}

/// Saves a new account and, for a keyed one, asks the owner for its key under
/// [`secret_name`]; an account whose key is not saved is not kept. Inputs: the host and
/// the draft. Output: the account seq, the draft's fixed code or the refusal.
pub fn add(host: &dyn Host, draft: AccountDraft) -> Result<u64, Refusal> {
    let checked = catalog::check(&draft).map_err(rejected)?;
    let signed_in = !checked.keyed && draft.method == "url";
    let account = model_store::insert(
        host,
        NewAccount {
            provider: draft.provider,
            method: draft.method,
            name: checked.name,
            url: checked.url,
            model: checked.model,
            keyed: checked.keyed,
            signed_in,
        },
    )?;
    if checked.keyed
        && let Err(refusal) = secrets::put_from_owner(host, secret_name(account))
    {
        model_store::discard(host, account)?;
        return Err(refusal);
    }
    Ok(account)
}

/// Renames an account. Inputs: the host, the seq and the new name. Output: nothing,
/// `account_name_invalid`, `account_not_found` or the refusal.
pub fn rename(host: &dyn Host, account: u64, name: &str) -> Result<(), Refusal> {
    let name = catalog::account_name(name).map_err(rejected)?;
    if name.is_empty() {
        return Err(rejected("account_name_invalid"));
    }
    match model_store::rename(host, account, name)? {
        true => Ok(()),
        false => Err(rejected("account_not_found")),
    }
}

/// Forgets an account's key, then removes the account; a key that cannot be forgotten
/// keeps the account. Inputs: the host and the seq. Output: nothing,
/// `account_not_found` or the refusal.
pub fn remove(host: &dyn Host, account: u64) -> Result<(), Refusal> {
    if stored(host, account)?.keyed
        && let Some(secret) = secrets::find(host, secret_name(account))?
    {
        secrets::forget(host, secret)?;
    }
    match model_store::discard(host, account)? {
        true => Ok(()),
        false => Err(rejected("account_not_found")),
    }
}

/// How one account is set up, with no key or key name. Inputs: the host and the seq.
/// Output: the profile, `account_not_found` or the refusal.
pub fn profile(host: &dyn Host, account: u64) -> Result<AccountProfile, Refusal> {
    let row = stored(host, account)?;
    Ok(AccountProfile {
        account: row.seq,
        provider_name: catalog::provider_name(&row.provider).to_owned(),
        method_label: catalog::method_label(&row.provider, &row.method).to_owned(),
        provider: row.provider,
        method: row.method,
        name: row.name,
        url: row.url,
        model: row.model,
        keyed: row.keyed,
        signed_in: row.signed_in || row.keyed,
    })
}

/// The answer of a server that replied. Inputs: the status and the body. Output: it.
fn answered(status: u16, body: &[u8]) -> CheckResult {
    CheckResult {
        reachable: true,
        accepted: (200..300).contains(&status),
        status,
        models: match status {
            200 => catalog::model_names(body, NAMES_MAX),
            _ => Vec::new(),
        },
    }
}

/// Asks an account's server for its models: a server on this computer without a key
/// through the host's loopback probe, a provider of the plugin's `[net]` hosts with the
/// saved key sent as that provider reads it. Inputs: the host and the seq. Output: the
/// answer, `account_check_unsupported` for a sign-in account, a keyed server on this
/// computer or an address outside those hosts, or the refusal.
pub fn check(host: &dyn Host, account: u64) -> Result<CheckResult, Refusal> {
    let row = stored(host, account)?;
    let unsupported = || rejected("account_check_unsupported");
    let url = row.url.ok_or_else(unsupported)?;
    let base = url.trim_end_matches('/');
    let found = catalog::address(&url).map_err(rejected)?;
    if !row.keyed {
        if !found.loopback {
            return Err(unsupported());
        }
        let reply = model_store::probe_local(host, format!("{base}/models"))?;
        return Ok(answered(reply.status, &reply.body));
    }
    let secret = secrets::find(host, secret_name(account))?
        .ok_or_else(|| rejected("account_key_missing"))?;
    let (path, header) = match row.provider.as_str() {
        "claude" | "anthropic_api" => ("/models", Some(SecretHeader::XApiKey)),
        "gemini" => ("/v1beta/models", Some(SecretHeader::XGoogApiKey)),
        "chatgpt" | "openai_api" | "openrouter" => ("/models", None),
        _ => return Err(unsupported()),
    };
    let version = sdk::generated::net::Field {
        name: "anthropic-version".to_owned(),
        value: "2023-06-01".to_owned(),
    };
    let (bearer, secret_headers, headers) = match header {
        Some(name) => {
            let anthropic = matches!(name, SecretHeader::XApiKey);
            let held = Vec::from([SecretHeaderField { name, secret }]);
            (
                None,
                held,
                anthropic.then_some(version).into_iter().collect(),
            )
        }
        None => (Some(secret), Vec::new(), Vec::new()),
    };
    let reply = net::request(
        host,
        Request {
            method: Method::Get,
            url: format!("{base}{path}"),
            headers,
            bearer,
            form: Vec::new(),
            secret_form: Vec::new(),
            secret_headers,
            json: None,
            reply_headers: Vec::new(),
            capture: Vec::new(),
        },
    )?;
    Ok(answered(reply.status, &reply.body))
}

/// The models a server on this computer offers: Ollama's own list, else the
/// OpenAI-compatible one. Inputs: the host and the server's address. Output: the ids,
/// `account_local_url_required`, `account_models_unavailable` or the refusal.
pub fn local_models(host: &dyn Host, url: &str) -> Result<Vec<String>, Refusal> {
    let found = catalog::address(url).map_err(rejected)?;
    if !found.loopback || !url.starts_with("http://") {
        return Err(rejected("account_local_url_required"));
    }
    let base = url.trim_end_matches('/');
    let root = base.strip_suffix("/v1").unwrap_or(base);
    for target in [format!("{root}/api/tags"), format!("{base}/models")] {
        let reply = model_store::probe_local(host, target)?;
        if reply.status == 200 {
            return Ok(catalog::model_names(&reply.body, NAMES_MAX));
        }
    }
    Err(rejected("account_models_unavailable"))
}
