use crate::gateway::{HostRefusals, Queued, REFUSALS_PENDING_MAX};
use crate::sdk_storage::{EventBody, known};
use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use kernel_storage::StorageError;
use kernel_storage::namespace::PLUGINS;
use kernel_storage::state_log::{Appender, Draft, FenceCheck};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

/// The kind of the event that logs a plugin's first refused call of a run, on the
/// `plugins` aggregate.
pub const KIND_CALL_REFUSED: &str = "CallRefused";

/// The schema of a `CallRefused` body.
const CALL_REFUSED_SCHEMA: u16 = 1;

/// The refusal of a drain whose transaction would not open.
const BEGIN: &str = "plugin_refusal_log_begin";

/// The refusal of a drain whose event body would not serialize.
const BODY: &str = "plugin_refusal_log_body";

/// The refusal of a drain whose transaction would not commit.
const COMMIT: &str = "plugin_refusal_log_commit";

/// A `CallRefused` body: the refused plugin, capability and permission, static ids only,
/// never a call input.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CallRefused {
    plugin: String,
    capability: String,
    needs: String,
}

/// Whether a body is a `CallRefused` body: exactly its three keys, a plugin id from the
/// bundled grants or from the ids the caller trusts, and a capability with its permission
/// from the generated `sdk::CAPABILITIES`, so it never holds free text. Inputs: the body
/// bytes and the plugin ids the caller trusts. Output: true when it is.
pub fn call_refused_closed(body: &[u8], trusted: &[&str]) -> bool {
    let Ok(refused) = serde_json::from_slice::<CallRefused>(body) else {
        return false;
    };
    let granted = BUNDLED_GRANTS
        .iter()
        .any(|grant| grant.plugin == refused.plugin);
    let named = trusted.iter().any(|id| *id == refused.plugin);
    (granted || named)
        && sdk::CAPABILITIES.iter().any(|capability| {
            capability.name == refused.capability && capability.needs == refused.needs
        })
}

/// What one drain committed: the `CallRefused` events it appended and the state revision
/// its own transaction moved, so a receipt can name it without a read after the commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Drained {
    pub appended: usize,
    pub revision: u64,
}

/// What a drain needs from the owner of the connection: the fence its own transaction
/// writes behind, the builder of the `events` row of the revision it moves, the time its
/// events carry, and the plugin ids it may name beside the bundled grants.
pub struct Writer<'t> {
    pub fence: FenceCheck,
    pub body: EventBody,
    pub at_ms: u64,
    pub trusted: &'t [&'t str],
}

/// Appends each first-seen refusal queued in a sink as one `CallRefused` event, in one
/// fenced transaction of its own, so the event outlives the refused request's rollback; an
/// empty queue opens no transaction. Inputs: the connection, the writer and the sink.
/// Output: what the drain committed, `None` for an empty queue, or the refusal with the
/// queue kept.
///
/// # Errors
///
/// The fence's refusal, the log's or SQLite's, after which the sink holds the queue for the
/// next drain.
///
/// # Panics
///
/// When a queued refusal names an id the writer does not trust.
pub fn drain_refusals(
    connection: &mut Connection,
    writer: Writer<'_>,
    refusals: &HostRefusals,
) -> Result<Option<Drained>, StorageError> {
    let queued = refusals.take_queued();
    if queued.is_empty() {
        return Ok(None);
    }
    let appended = append_refusals(connection, writer, &queued);
    if appended.is_err() {
        refusals.requeue(queued);
    }
    appended.map(Some)
}

/// Appends queued refusals as `CallRefused` events on the `plugins` aggregate and commits.
/// Inputs: the connection, the writer and the refusals. Output: their number and the
/// revision the transaction moved, or the fence's, the log's or SQLite's refusal.
fn append_refusals(
    connection: &mut Connection,
    writer: Writer<'_>,
    queued: &[Queued],
) -> Result<Drained, StorageError> {
    assert!(!queued.is_empty() && queued.len() <= REFUSALS_PENDING_MAX);
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| StorageError(BEGIN.to_owned()))?;
    let revision = {
        let mut appender = Appender::own(&tx, writer.fence, known, writer.body)?;
        for (plugin, capability, needs) in queued {
            let body = serde_json::to_vec(&CallRefused {
                plugin: (*plugin).to_owned(),
                capability: (*capability).to_owned(),
                needs: (*needs).to_owned(),
            })
            .map_err(|_| StorageError(BODY.to_owned()))?;
            assert!(
                call_refused_closed(&body, writer.trusted),
                "a drain names only the ids its writer trusts"
            );
            appender.append(&Draft {
                aggregate: PLUGINS,
                kind: KIND_CALL_REFUSED,
                schema: CALL_REFUSED_SCHEMA,
                at_ms: writer.at_ms,
                body: &body,
            })?;
        }
        appender.revision()
    };
    tx.commit().map_err(|_| StorageError(COMMIT.to_owned()))?;
    Ok(Drained {
        appended: queued.len(),
        revision,
    })
}
