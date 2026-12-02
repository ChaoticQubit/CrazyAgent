use crate::engine::EngineError;
use crate::engine::owner::{Admission, HostStamp};
use crate::sdk_emit::{Append, EngineEmits, TxLog};
use crate::sdk_slice::CallRecord;
use bus_gateway::{Gateway, Grants};
use host::gateway::HostRefusals;
use kernel_storage::state_log::Clock;
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::envelope;
use sdk_host::{Bound, Providers};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{cell::Cell, collections::HashMap};

/// The most UI plugin sessions the engine holds open at once.
pub(crate) const SESSIONS_MAX: usize = 32;

/// The random bytes of one session id.
const SESSION_ID_BYTES: usize = 16;

/// The refusal of a call naming a session that is closed or was never opened.
pub(crate) const SESSION_UNKNOWN: &str = "plugin_session_unknown";

/// The refusal of an open while [`SESSIONS_MAX`] sessions are open.
pub(crate) const SESSION_LIMIT: &str = "plugin_session_limit";

/// The refusal of an open when the system has no random bytes to give.
pub(crate) const SESSION_ENTROPY: &str = "plugin_session_entropy_unavailable";

/// The refusal of a call whose capability may emit while the client renders.
pub(crate) const CALL_IN_RENDER: &str = "plugin_call_in_render";

/// The refusal of a call input over one owner frame, before it is read.
const INPUT_TOO_LARGE: &str = "capability_input_too_large";

/// The refusal of an open for a plugin this engine build does not bundle, or whose bundle
/// differs from the one built in; a changed bundle needs the owner's approval.
pub(crate) const NOT_BUNDLED: &str = "plugin_ui_not_bundled";

/// One UI plugin bundled with this engine build: its id and its module source as built in.
pub(crate) struct BundledUi {
    pub(crate) plugin: &'static str,
    pub(crate) source: &'static str,
}

/// The UI plugins this engine build trusts, each only with its own built-in bundle.
#[cfg(not(test))]
pub(crate) const BUNDLED_UI: &[BundledUi] = &[];

/// The UI plugins a test build trusts: one keys help fixture bundle, so the session rows
/// open, call and log refusals through the same list the refusal log check reads.
#[cfg(test)]
pub(crate) const BUNDLED_UI: &[BundledUi] = &[BundledUi {
    plugin: "keys-help",
    source: "export default { render() {} };\n",
}];

const _: () = assert!(SESSIONS_MAX > 0);
const _: () = assert!(SESSION_ID_BYTES >= 16);

/// Which half of a UI plugin's turn a call belongs to, as the client host sets it: render
/// may only read; act follows an owner input and may write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Phase {
    Render,
    Act,
}

/// One call a client sends in a session: the owner key of the client registration that
/// sends it, the session, the capability by name, its input JSON and the phase.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Call<'a> {
    pub(crate) owner: &'a str,
    pub(crate) session: &'a str,
    pub(crate) capability: &'a str,
    pub(crate) input: &'a [u8],
    pub(crate) phase: Phase,
}

/// One open session: its random id, the owner key of the client registration that opened
/// it and the plugin it was opened for.
#[derive(Debug)]
struct Open {
    id: String,
    owner: String,
    plugin: &'static str,
}

/// The open UI plugin sessions. Each id is random, held by the client host, and names the
/// one plugin and the one client registration it was opened for; nothing a call carries
/// can change either. Ids are compared in constant time against every open session.
#[derive(Debug, Default)]
pub(crate) struct Sessions {
    open: Vec<Open>,
}

/// Whether two byte strings are equal, in time that depends only on their lengths.
/// Inputs: the two strings. Output: the answer.
fn same(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let differ = left
        .iter()
        .zip(right)
        .fold(0_u8, |differ, (one, two)| differ | (one ^ two));
    differ == 0
}

impl Sessions {
    /// Opens a session for one plugin and one client registration. Inputs: the owner key
    /// and the plugin id, as the grant table names it. Output: the new session id,
    /// `plugin_session_limit` when [`SESSIONS_MAX`] are open, or
    /// `plugin_session_entropy_unavailable`.
    pub(crate) fn open(
        &mut self,
        owner: &str,
        plugin: &'static str,
    ) -> Result<String, &'static str> {
        assert!(!owner.is_empty());
        assert!(!plugin.is_empty());
        if self.open.len() >= SESSIONS_MAX {
            return Err(SESSION_LIMIT);
        }
        let mut bytes = [0_u8; SESSION_ID_BYTES];
        getrandom::fill(&mut bytes).map_err(|_| SESSION_ENTROPY)?;
        let id: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(id.len(), SESSION_ID_BYTES * 2);
        if self.find(&id).is_some() {
            return Err(SESSION_ENTROPY);
        }
        self.open.push(Open {
            id: id.clone(),
            owner: owner.to_owned(),
            plugin,
        });
        assert!(self.open.len() <= SESSIONS_MAX);
        Ok(id)
    }

    /// Opens a session for a bundled UI plugin whose client runs the very bundle built into
    /// the engine. Inputs: the owner key, the bundled list, the plugin id and the SHA-256 of
    /// the bundle the client runs, lowercase hex. Output: the session id,
    /// `plugin_ui_not_bundled` for an id not in the list or another bundle, or a refusal of
    /// [`Sessions::open`].
    pub(crate) fn open_bundled(
        &mut self,
        owner: &str,
        bundled: &[BundledUi],
        plugin: &str,
        sha256: &str,
    ) -> Result<String, &'static str> {
        let entry = bundled
            .iter()
            .find(|entry| entry.plugin == plugin)
            .ok_or(NOT_BUNDLED)?;
        let built = format!("{:x}", Sha256::digest(entry.source.as_bytes()));
        assert_eq!(built.len(), 64);
        if !same(sha256.as_bytes(), built.as_bytes()) {
            return Err(NOT_BUNDLED);
        }
        let session = self.open(owner, entry.plugin)?;
        assert_eq!(self.plugin(owner, &session), Ok(entry.plugin));
        Ok(session)
    }

    /// The index of the open session with an id, every session compared. Input: the id.
    /// Output: the index, or none.
    fn find(&self, session: &str) -> Option<usize> {
        let mut found = None;
        for (at, open) in self.open.iter().enumerate() {
            if same(open.id.as_bytes(), session.as_bytes()) {
                found = Some(at);
            }
        }
        assert!(self.open.len() <= SESSIONS_MAX);
        found
    }

    /// The open session a client registration holds. Inputs: the owner key and the id.
    /// Output: the index, or `plugin_session_unknown` for a closed, never-opened or other
    /// client's session.
    fn held(&self, owner: &str, session: &str) -> Result<usize, &'static str> {
        let at = self.find(session).ok_or(SESSION_UNKNOWN)?;
        if self.open[at].owner != owner {
            return Err(SESSION_UNKNOWN);
        }
        assert!(!self.open[at].plugin.is_empty());
        Ok(at)
    }

    /// The plugin a session was opened for. Inputs: the owner key and the session id.
    /// Output: the plugin id, or `plugin_session_unknown`.
    pub(crate) fn plugin(&self, owner: &str, session: &str) -> Result<&'static str, &'static str> {
        let at = self.held(owner, session)?;
        let plugin = self.open[at].plugin;
        assert!(!plugin.is_empty());
        Ok(plugin)
    }

    /// Closes a session. Inputs: the owner key and the session id. Output: none, or
    /// `plugin_session_unknown` when that client holds no such session.
    pub(crate) fn close(&mut self, owner: &str, session: &str) -> Result<(), &'static str> {
        let before = self.open.len();
        let at = self.held(owner, session)?;
        self.open.swap_remove(at);
        assert_eq!(self.open.len() + 1, before);
        assert!(self.find(session).is_none());
        Ok(())
    }

    /// Drops every session of one client registration, as when that client registers again.
    /// Input: the owner key. Output: how many sessions were dropped.
    pub(crate) fn drop_owner(&mut self, owner: &str) -> usize {
        let before = self.open.len();
        self.open.retain(|open| open.owner != owner);
        assert!(self.open.iter().all(|open| open.owner != owner));
        before - self.open.len()
    }

    /// Runs one call in a session through the gateway bound to the session's plugin. The
    /// input is bounded by one owner frame before it is read; a capability that may emit is
    /// refused during render; the call's own refusal comes back unchanged. Inputs: the call,
    /// the gateway and the providers. Output: the output JSON or the refusal.
    pub(crate) fn call(
        &self,
        call: &Call<'_>,
        gateway: &Gateway<'_>,
        providers: &Providers<'_>,
    ) -> Result<Vec<u8>, Refusal> {
        let rejected = |code: &str| Refusal::Rejected {
            code: code.to_owned(),
        };
        if call.input.len() > crate::protocol::FRAME_BYTES_MAX {
            return Err(rejected(INPUT_TOO_LARGE));
        }
        let plugin = self.plugin(call.owner, call.session).map_err(rejected)?;
        let facts = envelope::capability(call.capability);
        if call.phase == Phase::Render && facts.is_some_and(|facts| !facts.emits.is_empty()) {
            return Err(rejected(CALL_IN_RENDER));
        }
        let served = host::generated_served::served::served();
        let output = envelope::call_wire(
            &Bound::serving(gateway.bind(plugin), providers, &served),
            call.capability,
            call.input,
        );
        assert!(output.as_ref().is_err() || facts.is_some());
        output
    }
}

/// One plugin session request from an owner client: open a bundled UI plugin by its name
/// and the hash of the bundle it runs, call a capability by name in a session, or close a
/// session. The plugin of a call is the session's, never named by the request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    Open {
        plugin: String,
        sha256: String,
    },
    Call {
        session: String,
        capability: String,
        input: String,
        phase: Phase,
    },
    Close {
        session: String,
    },
}

/// The answer to one plugin session request: the new session, a call's output JSON, a
/// call's refusal as the TS SDK reads it, a closed session, or the request's own refusal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Answer {
    Opened { session: String },
    Output { output: String },
    Refused { refusal: serde_json::Value },
    Closed,
    Rejected { code: String },
}

/// The storage worker's plugin sessions and, per owner, the registration epoch it last
/// served, so a newer registration of that owner drops the older one's sessions.
#[derive(Debug, Default)]
pub(crate) struct State {
    sessions: Sessions,
    epochs: HashMap<String, i64>,
}

/// The key a session is held under: one owner's one registration. Input: the admission.
/// Output: the key.
fn owner_key(admission: &Admission) -> String {
    assert!(!admission.owner_id.is_empty());
    let key = format!("{}@{}", admission.owner_id, admission.owner_epoch);
    assert!(key.len() > admission.owner_id.len());
    key
}

impl State {
    /// The owner key of an admission. A newer registration of the same owner drops the
    /// sessions of the older one; an admission older than the newest seen changes nothing
    /// and gets no key. Input: the admission. Output: the key, or `None` when stale.
    fn admit(&mut self, admission: &Admission) -> Option<String> {
        let stored = self.epochs.get(&admission.owner_id).copied();
        if stored.is_some_and(|epoch| epoch > admission.owner_epoch) {
            return None;
        }
        if let Some(older) = stored.filter(|epoch| *epoch < admission.owner_epoch) {
            let older = Admission {
                owner_epoch: older,
                ..admission.clone()
            };
            self.sessions.drop_owner(&owner_key(&older));
        }
        self.epochs
            .insert(admission.owner_id.clone(), admission.owner_epoch);
        assert_eq!(
            self.epochs.get(&admission.owner_id),
            Some(&admission.owner_epoch)
        );
        assert!(stored.is_none_or(|epoch| epoch <= admission.owner_epoch));
        Some(owner_key(admission))
    }
}

/// Serves one plugin session request on the storage worker and sends its answer to the
/// requester. When the requester has gone, a session the request opened is closed before
/// the next job, so a lost answer never holds a slot. Inputs: the connection, the state,
/// the grants, the refusal sink, the admission, the request and the reply channel.
/// Output: none.
pub(crate) fn answer_plugin_session(
    db: &mut Connection,
    state: &mut State,
    grants: &Grants,
    sink: &HostRefusals,
    admission: &Admission,
    action: Action,
    reply: tokio::sync::oneshot::Sender<Result<Answer, EngineError>>,
) {
    let answer = serve_plugin_session(db, state, grants, sink, admission, action);
    let opened = match &answer {
        Ok(Answer::Opened { session }) => Some(session.clone()),
        _ => None,
    };
    let Err(_) = reply.send(answer) else {
        return;
    };
    let Some(session) = opened else {
        return;
    };
    let owner = owner_key(admission);
    let closed = state.sessions.close(&owner, &session);
    assert_eq!(
        closed,
        Ok(()),
        "a session opened in this job is held by its owner"
    );
    assert!(state.sessions.find(&session).is_none());
}

/// Serves one plugin session request on the storage worker. A call runs in a transaction
/// of its own through the given grants, the owner's plugin switches, the engine's served
/// code with a projects rows provider for any page, and every other provider absent; it
/// commits only an act call that may emit and returned output. Refusals the gateway queued
/// are appended as `CallRefused` after the call's own commit or rollback. An open trusts
/// only [`BUNDLED_UI`]. Inputs: the connection, the state, the grants, the refusal sink,
/// the admission and the request. Output: the answer, or the request's refusal code.
pub(crate) fn serve_plugin_session(
    db: &mut Connection,
    state: &mut State,
    grants: &Grants,
    sink: &HostRefusals,
    admission: &Admission,
    action: Action,
) -> Result<Answer, EngineError> {
    let refused = |code: &str| EngineError(code.to_owned());
    let Some(owner) = state.admit(admission) else {
        return Err(refused(SESSION_UNKNOWN));
    };
    let answer = match action {
        Action::Open { plugin, sha256 } => Answer::Opened {
            session: state
                .sessions
                .open_bundled(&owner, BUNDLED_UI, &plugin, &sha256)
                .map_err(refused)?,
        },
        Action::Close { session } => {
            state.sessions.close(&owner, &session).map_err(refused)?;
            Answer::Closed
        }
        Action::Call {
            session,
            capability,
            input,
            phase,
        } => {
            let call = Call {
                owner: &owner,
                session: &session,
                capability: &capability,
                input: input.as_bytes(),
                phase,
            };
            let outcome = run_call(db, &state.sessions, grants, sink, &call);
            let host = HostStamp {
                db_instance: admission.db_instance.clone(),
                engine_epoch: admission.engine_epoch.clone(),
            };
            if let Err(error) = crate::sdk_slice::drain_refusals(db, &host, sink) {
                eprintln!("plugin_call_refused_not_logged code={}", error.0);
            }
            match outcome? {
                Ok(output) => Answer::Output {
                    output: String::from_utf8(output)
                        .map_err(|_| refused("plugin_call_invalid"))?,
                },
                Err(refusal) => Answer::Refused {
                    refusal: sdk::wire::refusal_to_wire(&refusal),
                },
            }
        }
    };
    assert!(!matches!(answer, Answer::Rejected { .. }));
    Ok(answer)
}

/// Runs one session call in a transaction of its own. Inputs: the connection, the sessions,
/// the refusal sink and the call. Output: the call's output or refusal, or a storage error.
fn run_call(
    db: &mut Connection,
    sessions: &Sessions,
    grants: &Grants,
    sink: &HostRefusals,
    call: &Call<'_>,
) -> Result<Result<Vec<u8>, Refusal>, EngineError> {
    let error = |cause: rusqlite::Error| {
        eprintln!("plugin_call_storage cause={cause}");
        EngineError("plugin_call_storage".to_owned())
    };
    let tx = db.transaction().map_err(error)?;
    let writes = call.phase == Phase::Act
        && envelope::capability(call.capability).is_some_and(|facts| !facts.emits.is_empty());
    let log = TxLog::new(&tx, if writes { Append::Own } else { Append::Read });
    let record = CallRecord {
        sink,
        refused: Cell::new(false),
    };
    let emits = EngineEmits::new(&log, Clock::System.now_ms());
    let switches = crate::app_plugins::switches();
    let gateway = Gateway::new(grants, &record, switches).with_emits(&emits);
    let none = &host::security_caps::Absent;
    let rows = crate::sdk_projects::RowsProvider::any_page(&tx);
    let providers = Providers {
        context_rows: none,
        editor: none,
        events: none,
        fs: none,
        message_rows: none,
        model_rows: none,
        net: none,
        process: none,
        project_rows: &rows,
        sandbox: none,
        secrets: none,
        settings: none,
        service: none,
        storage: none,
        update: none,
        workflow_graphs: none,
    };
    let result = sessions.call(call, &gateway, &providers);
    log.healthy()?;
    drop(log);
    if writes && result.is_ok() {
        tx.commit().map_err(error)?;
    }
    assert!(!record.refused.get() || result.is_err());
    Ok(result)
}

#[cfg(test)]
mod tests;
