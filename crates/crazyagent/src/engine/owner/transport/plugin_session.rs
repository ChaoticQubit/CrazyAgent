use super::*;
use crate::plugin_sessions::{Action, Answer};
use crate::protocol::encode_frame;
use serde::{Deserialize, Serialize};

/// The most bytes one plugin session request may hold: one owner frame.
const REQUEST_BYTES_MAX: usize = crate::protocol::FRAME_BYTES_MAX;

/// Every code a plugin session request can answer an owner client with besides a call's
/// own refusal: this protocol's, the session table's and the owner connection's.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the client hosts are its first readers")
)]
pub const PLUGIN_SESSION_CODES: &[&str] = &[
    "owner_actor_stopped_outcome_unknown",
    "owner_authentication_failed",
    "owner_authority_unavailable",
    "owner_busy",
    "owner_grant_stale_or_revoked",
    "owner_outcome_unknown_reconcile_same_identity",
    "owner_request_failed",
    "plugin_call_invalid",
    "plugin_call_storage",
    "plugin_emit_log_poisoned",
    "plugin_session_entropy_unavailable",
    "plugin_session_limit",
    "plugin_session_outcome_unknown",
    "plugin_session_request_bounds",
    "plugin_session_request_invalid",
    "plugin_session_unknown",
    "plugin_ui_not_bundled",
];

/// One plugin session request body: the action and nothing else, so no field can name a
/// plugin or a caller.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    plugin_session: Action,
}

fn unknown() -> EngineError {
    failure("plugin_session_outcome_unknown")
}

/// Reads one plugin session request, its size checked before it is decoded. Input: the
/// body. Output: the action, `plugin_session_request_bounds` or
/// `plugin_session_request_invalid`.
fn parse(bytes: &[u8]) -> Result<Action, EngineError> {
    if bytes.len() > REQUEST_BYTES_MAX {
        return Err(failure("plugin_session_request_bounds"));
    }
    let Envelope { plugin_session } =
        serde_json::from_slice(bytes).map_err(|_| failure("plugin_session_request_invalid"))?;
    assert!(bytes.len() <= REQUEST_BYTES_MAX);
    Ok(plugin_session)
}

/// The reply frame of a refused plugin session request. Input: the code. Output: the frame.
pub(super) fn refusal(code: &str) -> Result<Vec<u8>, EngineError> {
    assert!(!code.is_empty());
    encode_frame(&Answer::Rejected { code: code.into() }).map_err(|_| unknown())
}

/// Answers one admitted plugin session request: runs it in the storage worker under the
/// owner write barrier and writes one reply frame. Inputs: the stream, the engine, the
/// authority, the handshake, the admission and the body. Output: Ok once the reply is
/// written.
pub(super) async fn serve(
    stream: &mut Stream,
    engine: &Arc<Engine>,
    authority: &Arc<Authority>,
    packet: &[u8; 37],
    admission: &Admission,
    bytes: &[u8],
) -> Result<(), EngineError> {
    let reply = match handle(engine, authority, packet, admission, bytes).await {
        Ok(answer) => answer,
        Err(error) => Answer::Rejected { code: error.0 },
    };
    let frame = match encode_frame(&reply) {
        Ok(frame) => frame,
        Err(_) => encode_frame(&Answer::Refused {
            refusal: sdk::wire::refusal_to_wire(&sdk::Refusal::Failed {
                code: sdk::wire::CALL_OUTPUT_TOO_LARGE.to_owned(),
            }),
        })
        .map_err(|_| unknown())?,
    };
    assert!(frame.len() <= crate::protocol::FRAME_BYTES_MAX + 4);
    tokio::time::timeout(engine.timeout, stream.write_all(&frame))
        .await
        .map_err(|_| unknown())?
        .map_err(io_error)
}

/// Runs one plugin session request. Inputs: as [`serve`] without the stream. Output: the
/// answer or the request's refusal.
async fn handle(
    engine: &Arc<Engine>,
    authority: &Arc<Authority>,
    packet: &[u8; 37],
    admission: &Admission,
    bytes: &[u8],
) -> Result<Answer, EngineError> {
    let action = parse(bytes)?;
    let barrier = engine.owner_egress.write().await;
    if &authority.authenticate(packet)? != admission {
        return Err(failure("owner_grant_stale_or_revoked"));
    }
    let admitted = admission.clone();
    let answer = engine
        .owner_job(|reply| Job::PluginSession(admitted, action, reply))
        .await?;
    drop(barrier);
    assert!(!matches!(answer, Answer::Rejected { .. }));
    Ok(answer)
}

#[cfg(test)]
#[path = "plugin_session_tests.rs"]
mod tests;
