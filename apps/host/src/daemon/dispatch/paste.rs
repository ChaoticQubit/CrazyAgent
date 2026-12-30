use super::model_keys::Deferred;
use super::{Dispatch, secrets_of};
use crate::github_worker;
use crate::security_caps::{SecretsCaps, absent};
use bus_gateway::Confirmed;
use crazyagent_plugin_model_access::catalog;
use kernel_security::net::capture::host_key;
use kernel_security::secrets::OwnerEntry;
use sdk::Refusal;
use sdk::secrets::{self, Secret};
use std::cell::Cell;

/// The refusal a provider answers when a call needs a key the owner has not pasted.
const KEY_MISSING: &str = "secret_owner_entry_missing";

/// The refusal of a paste handed over under the store's write lock.
const PASTE_UNSERVED: &str = "secret_paste_unserved";

/// The owner's side of one call's secrets: the paste the call carried, and the plugin that
/// asked for a key when it carried none.
#[derive(Default)]
pub(super) struct Turn {
    paste: Cell<Option<OwnerEntry>>,
    asked: Cell<Option<&'static str>>,
    pub(super) keys: Deferred,
    /// Set for a call of [`STORED_AFTER_COMMIT`]: whether it carried a paste.
    later: Cell<Option<bool>>,
    wanted: Cell<Option<(&'static str, String)>>,
    /// Whether the call's paste is in reach of a write that holds the store's lock.
    locked: Cell<bool>,
}

impl Turn {
    /// The turn of a call that carries the owner's paste.
    pub(super) fn pasting(entry: OwnerEntry) -> Self {
        Self {
            paste: Cell::new(Some(entry)),
            ..Self::default()
        }
    }

    /// Has a key the call saves noted instead of stored, so it is stored once the call's
    /// write has committed. Input: whether the call carried a paste.
    pub(super) fn store_later(&self, pasted: bool) {
        self.later.set(Some(pasted));
    }

    /// The plugin and name of the key such a call left to be stored.
    pub(super) fn wanted(&self) -> Option<(&'static str, String)> {
        self.wanted.take()
    }

    /// The paste, once.
    pub(super) fn take_paste(&self) -> Option<OwnerEntry> {
        self.paste.take()
    }

    /// Marks the call as running under the store's write lock, so a paste it still carries
    /// reaches no keychain.
    pub(super) fn lock_store(&self) {
        let entry = self.paste.take();
        self.locked.set(entry.is_some());
        self.paste.set(entry);
    }

    /// The plugin that asked for a key, when one did.
    pub(super) fn asked(&self) -> Option<&'static str> {
        self.asked.get()
    }
}

/// The `secrets` provider of one call, which remembers a plugin that asked for a key the call
/// did not carry.
pub(super) struct Asking<'a, 'r> {
    pub(super) inner: &'a SecretsCaps<'r>,
    pub(super) turn: &'a Turn,
}

impl secrets::Provide for Asking<'_, '_> {
    fn put_from_owner(&self, caller: &'static str, name: String) -> Result<Secret, Refusal> {
        match self.turn.later.get() {
            Some(false) => {
                self.turn.asked.set(Some(caller));
                return Err(Refusal::Rejected {
                    code: KEY_MISSING.to_owned(),
                });
            }
            Some(true) => {
                self.turn.wanted.set(Some((caller, name)));
                return Ok(Secret::from_kernel(u64::MAX));
            }
            None => {}
        }
        let put =
            self.turn
                .keys
                .put(caller, &name)
                .unwrap_or_else(|| match self.turn.locked.get() {
                    true => Err(Refusal::Rejected {
                        code: PASTE_UNSERVED.to_owned(),
                    }),
                    false => self.inner.put_from_owner(caller, name),
                });
        if matches!(&put, Err(Refusal::Rejected { code } | Refusal::Failed { code }) if code == KEY_MISSING)
        {
            self.turn.asked.set(Some(caller));
        }
        put
    }

    fn find(&self, caller: &'static str, name: String) -> Result<Option<Secret>, Refusal> {
        match self.turn.later.get() {
            Some(_) => Err(absent()),
            None => self
                .turn
                .keys
                .find(caller, &name)
                .unwrap_or_else(|| self.inner.find(caller, name)),
        }
    }

    fn forget(&self, caller: &'static str, secret: Secret) -> Result<(), Refusal> {
        match self.turn.later.get() {
            Some(_) => Err(absent()),
            None => self
                .turn
                .keys
                .forget()
                .unwrap_or_else(|| self.inner.forget(caller, secret)),
        }
    }
}

/// The calls whose paste is stored only after their write has committed and the store's lock
/// is free, so no credential store call holds that lock and the row that wants the secret
/// exists before the secret does.
pub(super) const STORED_AFTER_COMMIT: [&str; 1] = ["github.save_token"];

/// The refusal of a paste while the one a stopped host left behind is not yet settled.
const PASTES_HELD: &str = "github_sign_in_busy";

/// The addresses a pasted GitHub token may be sent to.
const GITHUB_ADDRESSES: [&str; 2] = ["https://api.github.com", "https://github.com"];

impl Dispatch {
    /// Runs a call of [`STORED_AFTER_COMMIT`]: its write, then the store of the paste with no
    /// lock held, then the report of how the store ended. A paste the store refuses cancels
    /// what the write queued; one kept after the owner cancelled is queued for deletion. The
    /// report is retried until it commits or the host stops, and the call is refused
    /// `github_sign_in_busy` while the report a stopped host left is still to be made. Inputs:
    /// as [`Self::call`]. Output: the reply.
    pub(super) fn stored_after_commit(
        &self,
        plugin: &'static str,
        capability: &str,
        input: &[u8],
        confirmed: Option<Confirmed>,
        turn: &Turn,
    ) -> Vec<u8> {
        let entry = turn.take_paste();
        if self.serving.pastes_held() {
            let busy = Refusal::Rejected {
                code: PASTES_HELD.to_owned(),
            };
            return super::reply(Err(busy), true);
        }
        turn.later.set(Some(entry.is_some()));
        let secrets = secrets_of(&self.security, entry);
        let (reply, committed) = self.write(plugin, capability, input, confirmed, turn);
        let Some((caller, name)) = turn.wanted.take().filter(|_| committed) else {
            return reply;
        };
        let stored = secrets::Provide::put_from_owner(&secrets, caller, name);
        github_worker::settle_paste_until_stopped(&self.parts(), stored.is_ok());
        match stored {
            Ok(_) => reply,
            Err(refusal) => super::reply(Err(refusal), true),
        }
    }

    fn parts(&self) -> github_worker::Parts<'_> {
        github_worker::Parts {
            writer: &self.writer,
            grants: self.grants,
            switches: &self.switches,
            serving: &self.serving,
        }
    }
}

/// The host keys a key pasted for a call may be sent to, from the address that call names,
/// which the owner approves with the paste. A call that names no address allows none.
/// Inputs: the capability and its input. Output: the host keys.
pub(super) fn hosts_of(capability: &str, input: &[u8]) -> Vec<String> {
    if capability == "github.save_token" {
        return GITHUB_ADDRESSES
            .iter()
            .filter_map(|address| url::Url::parse(address).ok())
            .map(|url| host_key(&url))
            .collect();
    }
    if capability == "mcp.save_secret" {
        let input = serde_json::from_slice::<serde_json::Value>(input).unwrap_or_default();
        let id = input["id"].as_str();
        let reaches = input["reaches"].as_str();
        return id
            .map(|id| vec![server_host(id, reaches)])
            .unwrap_or_default();
    }
    if capability != "model.add" {
        return Vec::new();
    }
    let Ok(input) = serde_json::from_slice::<serde_json::Value>(input) else {
        return Vec::new();
    };
    let draft = &input["draft"];
    let text = |key: &str| draft[key].as_str().map(str::to_owned);
    let (Some(provider), Some(method), Some(name)) =
        (text("provider"), text("method"), text("name"))
    else {
        return Vec::new();
    };
    let draft = sdk::generated::model::AccountDraft {
        provider,
        method,
        name,
        url: text("url"),
        model: text("model"),
        with_key: draft["with_key"] == true,
    };
    catalog::check(&draft)
        .ok()
        .and_then(|checked| checked.url)
        .and_then(|url| url::Url::parse(&url).ok())
        .filter(url::Url::has_host)
        .map(|url| vec![host_key(&url)])
        .unwrap_or_default()
}

/// The host key an MCP server's keys are stored for: its address's, or for a command, which
/// has none, the server itself, to which no request is ever sent. Inputs: the server and
/// what it reaches or runs.
pub(crate) fn server_host(id: &str, reaches: Option<&str>) -> String {
    let web = ["https://", "http://"];
    let address = reaches.filter(|text| web.iter().any(|start| text.starts_with(start)));
    match address.and_then(|text| url::Url::parse(text).ok()) {
        Some(url) if url.has_host() => host_key(&url),
        _ => format!("mcp-server:{id}"),
    }
}
