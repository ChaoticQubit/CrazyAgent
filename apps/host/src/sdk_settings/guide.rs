use super::{failed, record};
use crate::model_rows::first_pool;
use kernel_storage::StorageError;
use rusqlite::Transaction;
use sdk::Refusal;
use sdk::generated::settings::Guide;

/// The host record that says whether the owner hid the learning guide.
pub(super) const KEY: &str = "settings/guide";

/// The learning guide as the host's own rows show it. Inputs: an open transaction on the
/// host's state, and whether any agent was started and any accepted. Output: whether the
/// guide is hidden and which of its four steps are done.
pub(super) fn read(tx: &Transaction<'_>, agents: (bool, bool)) -> Result<Guide, Refusal> {
    let saved = record(tx, KEY).map_err(failed)?;
    let question = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM questions
             WHERE status IN ('answered', 'answered_in_terminal'))",
            [],
            |row| row.get(0),
        )
        .map_err(|error| failed(StorageError(error.to_string())))?;
    Ok(Guide {
        hidden: saved.is_some_and(|bytes| serde_json::from_slice(&bytes).unwrap_or(false)),
        project: !first_pool::projects(tx)?.is_empty(),
        agent: agents.0,
        question,
        accepted: agents.1,
    })
}
