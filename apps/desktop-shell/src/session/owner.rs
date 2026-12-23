use super::{Lost, Phase, Session, Slot, Waiting, answer_of, failed, lock, secret_of};
use kernel_plugin_host::generated::permissions::{CONFIRMED, WORDS};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use zeroize::Zeroizing;

/// The most calls waiting for the owner at once.
pub const ASKS_MAX: usize = 8;

/// One call held until the owner answers: the plugin, its slot and release count, the session
/// that made it, and the capability and input exactly as the wire carries them.
struct Held {
    plugin: String,
    slot: Arc<Slot>,
    generation: u64,
    session: Zeroizing<String>,
    capability: String,
    input: String,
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

fn answered(reply: Value) -> Value {
    json!({ "reply": reply, "uncertain": false })
}

impl Session {
    /// Holds a call the host refused until the owner confirms it. Inputs: the call as sent,
    /// its capability and input text and the host's reply. Output: the ask for the frame, or
    /// none when the reply asks nothing of the owner or too many calls already wait.
    pub(super) fn ask_of(
        &self,
        sent: Sent,
        capability: &str,
        input: &str,
        reply: &Value,
    ) -> Option<Value> {
        if reply["refusal"]["code"] != "capability_needs_owner" || !CONFIRMED.contains(&capability)
        {
            return None;
        }
        let words = WORDS.iter().find(|(name, _)| *name == capability)?.1;
        let detail = serde_json::from_str::<Value>(input).ok()?;
        let detail = serde_json::to_string_pretty(&detail).ok()?;
        let mut asks = lock(&self.asks);
        if asks.held.len() >= ASKS_MAX {
            return None;
        }
        asks.last += 1;
        let ticket = asks.last;
        let ask = json!({
            "ticket": ticket,
            "kind": "confirm",
            "plugin": sent.plugin,
            "capability": capability,
            "words": words,
            "detail": detail,
        });
        let held = Held {
            plugin: sent.plugin,
            slot: sent.slot,
            generation: sent.generation,
            session: sent.session,
            capability: capability.to_owned(),
            input: input.to_owned(),
        };
        asks.held.insert(ticket, held);
        assert!(asks.held.len() <= ASKS_MAX);
        Some(ask)
    }

    /// Answers a held call with the owner's choice. A refused one sends nothing. An approved
    /// one mints the host's token for exactly the held capability and input and spends it on
    /// that call at once, so the token never leaves this function.
    ///
    /// Inputs: the ticket and whether the owner approved. Output: as [`Session::call`].
    pub async fn settle(&self, ticket: u64, approve: bool) -> Value {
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
        let capability = Value::from(held.capability).to_string();
        let input = Value::from(held.input).to_string();
        let id = &*held.session;
        let token = self.mint(&waiting, id, &capability, &input).await;
        let token = match token {
            Ok(token) => token,
            Err(lost) => return answered(failed(lost.code())),
        };
        let body = Zeroizing::new(format!(
            r#"{{"op":"call","session":"{id}","capability":{capability},"phase":"{}","input":{input},"confirm":"{}"}}"#,
            Phase::Act.word(),
            *token
        ));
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
