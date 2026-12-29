use super::{demo, failed, record};
use crate::model_rows::first_pool;
use crate::project_policy::project_folder;
use crate::sdk_storage::{HostLog, StorageCaps};
use kernel_storage::StorageError;
use rusqlite::Transaction;
use sdk::Refusal;
use sdk::generated::settings::Guide;

/// The host record that says whether the owner hid the learning guide.
pub(super) const KEY: &str = "settings/guide";

/// The learning guide as the host's own rows show it. Inputs: an open transaction on the
/// host's state, and whether any agent was started and any accepted. Output: whether the
/// guide is hidden and which of its four steps
/// are done, with the project the app made for the demo.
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
    let projects = first_pool::projects(tx)?;
    Ok(Guide {
        hidden: saved.is_some_and(|bytes| serde_json::from_slice(&bytes).unwrap_or(false)),
        project: !projects.is_empty(),
        agent: agents.0,
        question,
        accepted: agents.1,
        demo: demo_of(tx, projects)?,
    })
}

/// The project whose folder is the one the app made for the demo, whatever either is called.
fn demo_of(tx: &Transaction<'_>, projects: Vec<String>) -> Result<Option<String>, Refusal> {
    let Some(made) = demo::made(tx).map_err(failed)?.and_then(|made| made.id) else {
        return Ok(None);
    };
    let log = HostLog::reading(tx);
    let storage = StorageCaps::new(&log, 0);
    Ok(projects.into_iter().find(|project| {
        project_folder(&storage, tx, project)
            .is_ok_and(|folder| demo::identity_at(&folder).as_ref() == Some(&made))
    }))
}
