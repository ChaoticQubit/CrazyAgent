use super::{Lost, Phase, Session, Slot, Waiting, answer_of, failed, lock, secret_of};
use kernel_plugin_host::generated::permissions::{CONFIRMED, WORDS};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use zeroize::Zeroizing;

/// The most calls waiting for the owner at once.
pub const ASKS_MAX: usize = 8;

/// The most bytes of a key the owner types, the kernel's own cap on a secret.
pub const KEY_BYTES_MAX: usize = 1_024;

/// The capability whose words name a request for a key.
const PUT_KEY: &str = "secrets.put_from_owner";

/// What the owner is asked for: a confirmation, or a key for the plugin that asked, with the
/// hosts it may be sent to.
enum Want {
    Confirm,
    Key { asker: String, hosts: Vec<String> },
}

/// What the host's reply asks of the owner for one capability, if anything. Inputs: the
/// capability and the reply. Output: the want.
fn want(capability: &str, reply: &Value) -> Option<Want> {
    match reply["refusal"]["code"].as_str()? {
        "capability_needs_owner" => CONFIRMED.contains(&capability).then_some(Want::Confirm),
        "secret_owner_entry_missing" => {
            let asker = reply["ask"]["plugin"].as_str()?;
            let hosts = reply["ask"]["hosts"]
                .as_array()?
                .iter()
                .map(|host| host.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()?;
            super::is_plugin_name(asker).then(|| Want::Key {
                asker: asker.to_owned(),
                hosts,
            })
        }
        _ => None,
    }
}

/// One call held until the owner answers: the plugin, its slot and release count, the session
/// that made it, and the capability and input exactly as the wire carries them.
struct Held {
    plugin: String,
    slot: Arc<Slot>,
    generation: u64,
    session: Zeroizing<String>,
    capability: String,
    input: String,
    want: Want,
}

/// The calls waiting for the owner, by ticket. A ticket names one held call, is used once and
/// only the frame ever learns it.
#[derive(Default)]
pub(super) struct Asks {
    last: u64,
    held: BTreeMap<u64, Held>,
}

impl Asks {
    /// Drops every call of one plugin.
    pub(super) fn forget(&mut self, plugin: &str) {
        self.held.retain(|_, held| held.plugin != plugin);
    }
}

/// What one sent call was: the plugin, its slot and release count and the session it used.
pub(super) struct Sent {
    pub(super) plugin: String,
    pub(super) slot: Arc<Slot>,
    pub(super) generation: u64,
    pub(super) session: Zeroizing<String>,
}

/// The paste request: the head, then the key in hex, built in one buffer sized up front so no
/// copy of the key is left behind by a growth. Inputs: the head and the key. Output: the body.
fn paste_body(head: String, key: &str) -> Zeroizing<String> {
    let size = head.len() + key.len() * 2 + 2;
    let mut body = Zeroizing::new(String::with_capacity(size));
    body.push_str(&head);
    for byte in key.bytes() {
        for nibble in [byte >> 4, byte & 15] {
            body.push(char::from_digit(u32::from(nibble), 16).expect("a nibble is a digit"));
        }
    }
    body.push_str(r#""}"#);
    assert_eq!(body.len(), size);
    body
}

fn answered(reply: Value) -> Value {
    json!({ "reply": reply, "uncertain": false })
}

impl Session {
    /// Holds a call the host refused until the owner confirms it or types its key. Inputs: the call as sent,
    /// its capability and input text and the host's reply. Output: the ask for the frame, or
    /// none when the reply asks nothing of the owner or too many calls already wait.
    pub(super) fn ask_of(
        &self,
        sent: Sent,
        capability: &str,
        input: &str,
        reply: &Value,
    ) -> Option<Value> {
        let want = want(capability, reply)?;
        let named = match want {
            Want::Confirm => capability,
            Want::Key { .. } => PUT_KEY,
        };
        let words = WORDS.iter().find(|(name, _)| *name == named)?.1;
        let detail = serde_json::from_str::<Value>(input).ok()?;
        let detail = serde_json::to_string_pretty(&detail).ok()?;
        let mut asks = lock(&self.asks);
        if asks.held.len() >= ASKS_MAX {
            return None;
        }
        asks.last += 1;
        let ticket = asks.last;
        let mut ask = json!({
            "ticket": ticket,
            "kind": "confirm",
            "plugin": sent.plugin,
            "capability": capability,
            "words": words,
            "detail": detail,
        });
        if let Want::Key { asker, hosts } = &want {
            ask["kind"] = Value::from("secret");
            ask["asker"] = Value::from(asker.as_str());
            ask["hosts"] = Value::from(hosts.clone());
        }
        let held = Held {
            plugin: sent.plugin,
            slot: sent.slot,
            generation: sent.generation,
            session: sent.session,
            capability: capability.to_owned(),
            input: input.to_owned(),
            want,
        };
        asks.held.insert(ticket, held);
        assert!(asks.held.len() <= ASKS_MAX);
        Some(ask)
    }

    /// Answers a held call with the owner's choice. A refused one sends nothing. An approved
    /// confirmation mints the host's token for exactly the held capability and input and spends
    /// it on that call at once, so the token never leaves this function. A typed key goes to
    /// the host on a request of its own, for the plugin and hosts the owner was shown.
    ///
    /// Inputs: the ticket, whether the owner approved and the typed key, wiped before this
    /// returns. Output: as [`Session::call`].
    pub async fn settle(
        &self,
        ticket: u64,
        approve: bool,
        key: Option<Zeroizing<String>>,
    ) -> Value {
        let Some(held) = lock(&self.asks).held.remove(&ticket) else {
            return answered(failed("owner_ask_gone"));
        };
        if !approve {
            return answered(failed("owner_declined"));
        }
        let waiting = Waiting {
            slot: Arc::clone(&held.slot),
            generation: held.generation,
        };
        if held.slot.generation.load(Ordering::SeqCst) != held.generation {
            return answered(failed("sdk_call_ended"));
        }
        let capability = Value::from(held.capability.as_str()).to_string();
        let input = Value::from(held.input.as_str()).to_string();
        let id = &*held.session;
        let body = match &held.want {
            Want::Confirm => {
                let token = match self.mint(&waiting, id, &capability, &input).await {
                    Ok(token) => token,
                    Err(lost) => return answered(failed(lost.code())),
                };
                Zeroizing::new(format!(
                    r#"{{"op":"call","session":"{id}","capability":{capability},"phase":"{}","input":{input},"confirm":"{}"}}"#,
                    Phase::Act.word(),
                    *token
                ))
            }
            Want::Key { asker, hosts } => {
                let Some(key) = key.filter(|key| (1..=KEY_BYTES_MAX).contains(&key.len())) else {
                    return answered(failed("owner_key_invalid"));
                };
                let head = format!(
                    r#"{{"op":"paste","session":"{id}","capability":{capability},"input":{input},"plugin":{},"hosts":{},"secret":""#,
                    Value::from(asker.as_str()),
                    Value::from(hosts.clone())
                );
                paste_body(head, &key)
            }
        };
        answer_of(self.act_once(&body, &waiting).await)
    }

    /// Asks the host for the owner's token. Inputs: the held call's wait, session, and
    /// capability and input as JSON strings. Output: the token.
    async fn mint(
        &self,
        waiting: &Waiting,
        id: &str,
        capability: &str,
        input: &str,
    ) -> Result<Zeroizing<String>, Lost> {
        let body = Zeroizing::new(format!(
            r#"{{"op":"confirm","session":"{id}","capability":{capability},"input":{input}}}"#
        ));
        let reply = self.send(body.as_bytes(), Some(waiting)).await?;
        secret_of(&reply, "confirm").map(|token| Zeroizing::new(token.to_owned()))
    }
}

#[cfg(all(test, unix))]
#[path = "owner_tests.rs"]
mod tests;
