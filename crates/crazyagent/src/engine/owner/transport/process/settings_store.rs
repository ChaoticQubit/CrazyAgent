use super::*;

/// Reads one set-up project's agent instruction settings, or stores new ones whole first
/// when the version the owner's screen read is still current. A save that names no version
/// replaces stored settings the engine cannot read, which no screen could show with a
/// version, and is refused once they are readable. The setup check, the version write, the
/// save and the read back run in one transaction, taken for writing up front on a save, so
/// no other save or project removal lands between them; the owner read and the save go
/// through the context plugin. Inputs: the engine root, the project
/// and the settings to store with the version read, none to only read. Output: the settings
/// as stored with their version, `process_project_unknown` for a project with no setup,
/// `stale_revision` for a save from an older version, or a plain code.
pub(super) fn instruction_settings(
    root: &Path,
    project: &ProjectId,
    save: Option<(InstructionSettings, Option<u64>)>,
) -> Result<InstructionView, EngineError> {
    let unavailable = |_| failure("instruction_settings_unavailable");
    let mut connection = match save {
        None => read_only(root)?,
        Some(_) => {
            let connection = rusqlite::Connection::open_with_flags(
                root.join("engine.db"),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                    | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX
                    | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
            .map_err(unavailable)?;
            connection
                .busy_timeout(Duration::from_secs(5))
                .map_err(unavailable)?;
            connection
        }
    };
    let behavior = match save {
        None => rusqlite::TransactionBehavior::Deferred,
        Some(_) => rusqlite::TransactionBehavior::Immediate,
    };
    let tx = connection
        .transaction_with_behavior(behavior)
        .map_err(unavailable)?;
    let known: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM project_setups WHERE project=?1)",
            [project.as_str()],
            |row| row.get(0),
        )
        .map_err(unavailable)?;
    if !known {
        return Err(failure("process_project_unknown"));
    }
    let (expected, (stored, version)) = match save {
        None => (None, crate::sdk_context::settings::settings(&tx, project)?),
        Some((settings, version)) => {
            let (written, read) =
                crate::sdk_context::settings::save_settings(&tx, project, settings, version)?;
            (Some((written, read + 1)), stored_settings(&tx, project)?)
        }
    };
    assert!(expected.is_none_or(|expected| expected == (stored, version)));
    let repeats = repeats(&tx, project, stored);
    tx.commit().map_err(|_| match expected {
        Some(_) => unknown(),
        None => failure("instruction_settings_unavailable"),
    })?;
    Ok(InstructionView {
        settings: stored,
        version,
        repeats,
    })
}

/// Reads one project's stored instruction settings with their version in the caller's
/// transaction. Inputs: the transaction and the project. Output: both, or
/// `instruction_settings_invalid` / `instruction_settings_unavailable`.
pub(crate) fn stored_settings(
    tx: &rusqlite::Transaction<'_>,
    project: &ProjectId,
) -> Result<(InstructionSettings, u64), EngineError> {
    let stored = crate::instruction_files::load(tx, project).map_err(failure)?;
    let version = versioned::current(tx, &versioned::instruction_settings_item(project))
        .map(|current| current.version)
        .map_err(|_| failure("instruction_settings_unavailable"))?;
    Ok((stored, version))
}

/// Stores one project's instruction settings whole in the caller's immediate transaction
/// when the version the owner read is still current; a save that names no version replaces
/// settings the engine cannot read and is refused once they are readable. A mode change
/// that would leave the agents given nothing is refused after the write, which the caller
/// rolls back. Inputs: the transaction, the project, the settings and the version read.
/// Output: the version the save read, `stale_revision`, or a plain code.
pub(crate) fn save_settings_at(
    tx: &rusqlite::Transaction<'_>,
    project: &ProjectId,
    settings: InstructionSettings,
    version: Option<u64>,
) -> Result<u64, EngineError> {
    let item = versioned::instruction_settings_item(project);
    let read = match version {
        Some(version) => version,
        None if crate::instruction_files::load(tx, project).is_err() => {
            versioned::current(tx, &item)
                .map(|current| current.version)
                .map_err(|_| failure("instruction_settings_unavailable"))?
        }
        None => return Err(failure(versioned::STALE_CODE)),
    };
    let written = versioned::owner_write(tx, &item, read)
        .map_err(|_| failure("instruction_settings_unavailable"))?;
    if written.is_err() {
        return Err(failure(versioned::STALE_CODE));
    }
    let mode_kept = crate::instruction_files::load(tx, project)
        .is_ok_and(|stored| stored.mode == settings.mode);
    crate::settings_log::instruction(tx, project, settings)?;
    if !mode_kept {
        let agent = crate::launch_context::agent_project(tx, project)
            .map_err(|_| failure("instruction_settings_unavailable"))?;
        refuse_none_given(&agent, None, None)?;
    }
    Ok(read)
}

/// Reads the app-wide instruction settings, or stores them whole first. Inputs: the engine
/// root and the settings to store, none for a read. Output: the settings as stored, on when
/// never stored, `instruction_settings_save_unavailable` for a store that did not happen or
/// `instruction_settings_unavailable`.
pub(super) fn app_settings(
    root: &Path,
    save: Option<AppInstructionSettings>,
) -> Result<AppInstructionSettings, EngineError> {
    let Some(settings) = save else {
        return crate::instruction_files::load_app(&read_only(root)?).map_err(failure);
    };
    let unsaved = |_| failure("instruction_settings_save_unavailable");
    let mut connection = rusqlite::Connection::open_with_flags(
        root.join("engine.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX
            | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(unsaved)?;
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(unsaved)?;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(unsaved)?;
    crate::settings_log::instruction_app(&tx, settings)?;
    let stored = crate::instruction_files::load_app(&tx).map_err(failure)?;
    assert!(stored == settings);
    tx.commit().map_err(|_| unknown())?;
    Ok(stored)
}
