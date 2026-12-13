use super::*;

/// The project's stored setup. Takes the transaction and the project. Returns the setup, or
/// `project_setup_missing` when it has none.
pub(super) fn stored_setup(
    tx: &Transaction<'_>,
    project_id: &ProjectId,
) -> Result<crate::project_setup::StoredSetup, EngineError> {
    crate::project_setup::load_setup(tx, project_id)?.ok_or_else(|| error("project_setup_missing"))
}

/// Names why a project has no setup to read. Takes the transaction and the project. Returns
/// `project_setup_missing` for a project the store holds, made before project setup, and
/// `invalid_project` for one it does not hold.
pub(super) fn no_setup_code(
    tx: &Transaction<'_>,
    project_id: &ProjectId,
) -> Result<&'static str, EngineError> {
    let exists: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
            [project_id.as_str()],
            |row| row.get(0),
        )
        .map_err(error)?;
    Ok(if exists {
        "project_setup_missing"
    } else {
        "invalid_project"
    })
}
