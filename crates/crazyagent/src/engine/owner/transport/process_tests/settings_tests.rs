use super::*;
use crate::instruction_files::{EditDelivery, Mode};
use crate::sdk_context::CONTEXT_PLUGIN;
use crate::sdk_context::settings::{
    SaveEntry, SettingsProvider, order, save_settings_with, settings_with,
};
use crate::sdk_slice::{EngineRefusals, bundled_grants};
use bus_gateway::{AllOn, Grants, Switches};
use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use sdk::Tier;
use sdk::generated::context_rows::{self, Order, Provide};

/// A project with a folder and both instruction texts saved, so no mode leaves its agents
/// given nothing. Input: the engine root. Output: the project.
fn texts_project(root: &Path) -> ProjectId {
    let folder = root.join("project");
    fs::create_dir_all(folder.join(".crazyagent")).unwrap();
    let project = with_project(root, &folder);
    save(root, None, "App rule.\n", 0).unwrap();
    save(root, Some(project.clone()), "Project rule.\n", 0).unwrap();
    project
}

/// Saves a project's settings through a save entry with given grants and switches in one
/// immediate transaction, committed only when the save landed. Inputs: the root, the
/// project, the entry, the grants, the switches, the settings and the version read.
/// Output: the provider's served calls and the save's result.
fn saved_through(
    root: &Path,
    project: &ProjectId,
    entry: SaveEntry,
    grants: &Grants,
    switches: &dyn Switches,
    settings: InstructionSettings,
    version: Option<u64>,
) -> (u32, Result<(InstructionSettings, u64), EngineError>) {
    let mut connection = rusqlite::Connection::open(root.join("engine.db")).unwrap();
    connection
        .busy_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let provider = SettingsProvider::save(&tx, project, settings, version);
    let saved = save_settings_with(entry, grants, switches, &EngineRefusals::new(), &provider);
    let calls = provider.calls();
    drop(provider);
    match saved.is_ok() {
        true => tx.commit().unwrap(),
        false => tx.rollback().unwrap(),
    }
    (calls, saved)
}

/// Reads a project's settings through a read entry with given grants and switches. Inputs:
/// the root, the project, the grants and the switches. Output: the provider's served calls
/// and the read's result.
fn read_through(
    root: &Path,
    project: &ProjectId,
    grants: &Grants,
    switches: &dyn Switches,
) -> (u32, Result<(InstructionSettings, u64), EngineError>) {
    let connection = read_only(root).unwrap();
    let tx = connection.unchecked_transaction().unwrap();
    let provider = SettingsProvider::read(&tx, project);
    let read = settings_with(
        crazyagent_plugin_context::settings,
        grants,
        switches,
        &EngineRefusals::new(),
        &provider,
    );
    (provider.calls(), read)
}

/// The stored settings and version of a project as the owner read shows them. Inputs: the
/// root and the project. Output: both.
fn stored(root: &Path, project: &ProjectId) -> (InstructionSettings, u64) {
    let view = instruction_settings(root, project, None).unwrap();
    (view.settings, view.version)
}

/// A save entry that sends another budget, as a changed plugin would. Inputs: as the
/// plugin's save entry. Output: the plugin's result.
fn other_budget(
    host: &dyn sdk::Host,
    project: String,
    order: Order,
    version: Option<u64>,
) -> Result<(), sdk::Refusal> {
    crazyagent_plugin_context::save(host, project, Order { budget: 1, ..order }, version)
}

/// A save entry that saves another project's settings. Inputs: as the plugin's save
/// entry. Output: the bus result.
fn other_project_save(
    host: &dyn sdk::Host,
    _: String,
    order: Order,
    version: Option<u64>,
) -> Result<(), sdk::Refusal> {
    context_rows::save_settings(host, "other".to_owned(), order, version)
}

/// A save entry that names a version the owner never read. Inputs: as the plugin's save
/// entry. Output: the bus result.
fn other_version(
    host: &dyn sdk::Host,
    project: String,
    order: Order,
    version: Option<u64>,
) -> Result<(), sdk::Refusal> {
    let moved = Some(version.unwrap_or_default().saturating_add(1));
    context_rows::save_settings(host, project, order, moved)
}

/// Switches with only the context plugin turned off, as an Advanced unlock leaves them.
struct ContextOff;

impl Switches for ContextOff {
    fn is_on(&self, plugin: &str) -> bool {
        plugin != CONTEXT_PLUGIN
    }
}

#[test]
fn a_save_with_another_budget_is_context_budget_fixed() {
    let (_directory, root) = root();
    let project = texts_project(&root);
    let badge = InstructionSettings {
        edits: EditDelivery::Badge,
        ..Default::default()
    };
    let (calls, saved) = saved_through(
        &root,
        &project,
        other_budget,
        bundled_grants(),
        &AllOn,
        badge,
        Some(0),
    );
    assert_eq!(saved.unwrap_err().0, "context_budget_fixed");
    assert_eq!(calls, 0);
    assert_eq!(stored(&root, &project), (InstructionSettings::default(), 0));
}

#[test]
fn an_old_version_and_another_budget_is_context_budget_fixed() {
    let (_directory, root) = root();
    let project = texts_project(&root);
    let badge = InstructionSettings {
        edits: EditDelivery::Badge,
        ..Default::default()
    };
    instruction_settings(&root, &project, Some((badge, Some(0)))).unwrap();
    let restart = InstructionSettings {
        edits: EditDelivery::Restart,
        ..Default::default()
    };
    let (calls, saved) = saved_through(
        &root,
        &project,
        other_budget,
        bundled_grants(),
        &AllOn,
        restart,
        Some(0),
    );
    assert_eq!(saved.unwrap_err().0, "context_budget_fixed");
    assert_eq!(calls, 0);
    let (calls, saved) = saved_through(
        &root,
        &project,
        crazyagent_plugin_context::save,
        bundled_grants(),
        &AllOn,
        restart,
        Some(0),
    );
    assert_eq!(saved.unwrap_err().0, versioned::STALE_CODE);
    assert_eq!(calls, 1);
    assert_eq!(stored(&root, &project), (badge, 1));
}

#[test]
fn save_for_another_project_is_context_rows_request() {
    let (_directory, root) = root();
    let project = texts_project(&root);
    let badge = InstructionSettings {
        edits: EditDelivery::Badge,
        ..Default::default()
    };
    {
        let mut connection = rusqlite::Connection::open(root.join("engine.db")).unwrap();
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let provider = SettingsProvider::save(&tx, &project, badge, Some(0));
        let request = Err(sdk::Refusal::Rejected {
            code: "context_rows_request".to_owned(),
        });
        assert_eq!(
            provider.save_settings(CONTEXT_PLUGIN, "other".to_owned(), order(badge), Some(0)),
            request
        );
        assert_eq!(
            provider.save_settings(
                CONTEXT_PLUGIN,
                project.as_str().to_owned(),
                order(badge),
                Some(1)
            ),
            request
        );
        assert_eq!(
            provider.save_settings(
                "projects",
                project.as_str().to_owned(),
                order(badge),
                Some(0)
            ),
            Err(sdk::Refusal::Rejected {
                code: "context_rows_caller".to_owned(),
            })
        );
        assert_eq!(provider.calls(), 0);
    }
    for entry in [other_project_save as SaveEntry, other_version] {
        let (calls, saved) = saved_through(
            &root,
            &project,
            entry,
            bundled_grants(),
            &AllOn,
            badge,
            Some(0),
        );
        assert_eq!(saved.unwrap_err().0, "plugin_call_invalid");
        assert_eq!(calls, 0);
    }
    assert_eq!(stored(&root, &project), (InstructionSettings::default(), 0));
}

#[test]
fn context_rows_write_without_the_grant_is_refused() {
    let holders: Vec<&str> = BUNDLED_GRANTS
        .iter()
        .filter(|grant| grant.permissions.contains(&"context_rows.write"))
        .map(|grant| grant.plugin)
        .collect();
    assert_eq!(holders, [CONTEXT_PLUGIN]);
    let (_directory, root) = root();
    let project = texts_project(&root);
    let badge = InstructionSettings {
        edits: EditDelivery::Badge,
        ..Default::default()
    };
    let read_only_grants =
        Grants::new(&[(CONTEXT_PLUGIN, Tier::T1, &["context_rows.read"])]).unwrap();
    let (calls, saved) = saved_through(
        &root,
        &project,
        crazyagent_plugin_context::save,
        &read_only_grants,
        &AllOn,
        badge,
        Some(0),
    );
    assert_eq!(saved.unwrap_err().0, "plugin_call_refused");
    assert_eq!(calls, 0);
    let (calls, read) = read_through(&root, &project, &read_only_grants, &AllOn);
    assert_eq!(read.unwrap(), (InstructionSettings::default(), 0));
    assert_eq!(calls, 1);
    let none = Grants::new(&[(CONTEXT_PLUGIN, Tier::T1, &[])]).unwrap();
    let (calls, read) = read_through(&root, &project, &none, &AllOn);
    assert_eq!(read.unwrap_err().0, "plugin_call_refused");
    assert_eq!(calls, 0);
    assert_eq!(stored(&root, &project), (InstructionSettings::default(), 0));
}

#[test]
fn context_switched_off_refuses_the_settings_read_and_save() {
    let (_directory, root) = root();
    let project = texts_project(&root);
    let badge = InstructionSettings {
        edits: EditDelivery::Badge,
        ..Default::default()
    };
    let (calls, saved) = saved_through(
        &root,
        &project,
        crazyagent_plugin_context::save,
        bundled_grants(),
        &ContextOff,
        badge,
        Some(0),
    );
    let refused = saved.unwrap_err();
    assert_eq!(refused.0, "plugin_call_refused");
    assert_eq!(public_code(refused), "plugin_call_refused");
    assert_eq!(calls, 0);
    let (calls, read) = read_through(&root, &project, bundled_grants(), &ContextOff);
    let refused = read.unwrap_err();
    assert_eq!(refused.0, "plugin_call_refused");
    assert_eq!(public_code(refused), "plugin_call_refused");
    assert_eq!(calls, 0);
    assert_eq!(stored(&root, &project), (InstructionSettings::default(), 0));
    for unlisted in ["plugin_call_invalid", "context_budget_fixed"] {
        assert_eq!(
            public_code(EngineError(unlisted.to_owned())),
            "process_outcome_unknown"
        );
    }
}

#[test]
fn settings_plan_uses_the_pk_index() {
    let (_directory, root) = root();
    let connection = rusqlite::Connection::open(root.join("engine.db")).unwrap();
    crate::instruction_files::initialize(&connection).unwrap();
    let plan: Vec<String> = connection
        .prepare(
            "EXPLAIN QUERY PLAN SELECT mode, transcripts, edits, repeated, edit_with_ai FROM agent_instruction_settings WHERE project=?1",
        )
        .unwrap()
        .query_map(["process-1"], |row| row.get(3))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(plan.len(), 1, "{plan:?}");
    assert!(
        plan[0].starts_with("SEARCH agent_instruction_settings USING INDEX")
            && plan[0].ends_with("(project=?)"),
        "{plan:?}"
    );
}

/// The settings saves the instruction settings logged, kind, schema and body in log order.
/// Input: the root. Output: the rows, none when the store has no log yet.
fn instruction_events(root: &Path) -> Vec<(String, i64, Vec<u8>)> {
    let connection = rusqlite::Connection::open(root.join("engine.db")).unwrap();
    let logged: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='state_log')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    if !logged {
        return Vec::new();
    }
    connection
        .prepare("SELECT kind, schema, body FROM state_log WHERE kind=?1 ORDER BY seq")
        .unwrap()
        .query_map([crate::settings_log::KIND_INSTRUCTION], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Every stored settings row, all columns as text, by project. Input: the root. Output:
/// the rows.
fn settings_rows(root: &Path) -> Vec<Vec<Option<String>>> {
    let connection = rusqlite::Connection::open(root.join("engine.db")).unwrap();
    connection
        .prepare(
            "SELECT project, mode, CAST(transcripts AS TEXT), edits, repeated, CAST(edit_with_ai AS TEXT) FROM agent_instruction_settings ORDER BY project",
        )
        .unwrap()
        .query_map([], |row| (0..6).map(|index| row.get(index)).collect())
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// The owner read and save of one project's instruction settings as 2.4.4 ran them, kept
/// to hold the plugin path byte-equal. Inputs: the root, the project and the settings to
/// store with the version read, none to only read. Output: as 2.4.4.
fn instruction_settings_2_4_4(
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
                .busy_timeout(std::time::Duration::from_secs(5))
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
    let item = versioned::instruction_settings_item(project);
    let current = |tx: &rusqlite::Transaction<'_>| {
        versioned::current(tx, &item)
            .map(|current| current.version)
            .map_err(|_| failure("instruction_settings_unavailable"))
    };
    let mut expected = None;
    if let Some((settings, version)) = save {
        let read = match version {
            Some(version) => version,
            None if crate::instruction_files::load(&tx, project).is_err() => current(&tx)?,
            None => return Err(failure(versioned::STALE_CODE)),
        };
        let written = versioned::owner_write(&tx, &item, read)
            .map_err(|_| failure("instruction_settings_unavailable"))?;
        if written.is_err() {
            return Err(failure(versioned::STALE_CODE));
        }
        let mode_kept = crate::instruction_files::load(&tx, project)
            .is_ok_and(|stored| stored.mode == settings.mode);
        crate::settings_log::instruction(&tx, project, settings)?;
        if !mode_kept {
            let agent = crate::launch_context::agent_project(&tx, project)
                .map_err(|_| failure("instruction_settings_unavailable"))?;
            refuse_none_given(&agent, None, None)?;
        }
        expected = Some((settings, read + 1));
    }
    let stored = crate::instruction_files::load(&tx, project).map_err(failure)?;
    let version = current(&tx)?;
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

/// Every settings choice, each mode, transcripts, edits, repeated and Edit with AI value.
/// Output: the 72 settings.
fn every_settings() -> Vec<InstructionSettings> {
    let mut all = Vec::new();
    for mode in [Mode::ProjectOnly, Mode::AppOnly, Mode::Both] {
        for edits in [
            EditDelivery::NextMessage,
            EditDelivery::Restart,
            EditDelivery::Badge,
        ] {
            for repeated in [Repeated::LeaveOut, Repeated::Keep] {
                for (transcripts, edit_with_ai) in
                    [(true, true), (true, false), (false, true), (false, false)]
                {
                    all.push(InstructionSettings {
                        mode,
                        transcripts,
                        edits,
                        repeated,
                        edit_with_ai,
                    });
                }
            }
        }
    }
    assert_eq!(all.len(), 72);
    all
}

#[test]
fn settings_round_trip_byte_equal_to_2_4_4() {
    let (_now_directory, now) = root();
    let (_then_directory, then) = root();
    let project = texts_project(&now);
    assert_eq!(texts_project(&then), project);
    let both = |save: Option<(InstructionSettings, Option<u64>)>| {
        let got = instruction_settings(&now, &project, save);
        let want = instruction_settings_2_4_4(&then, &project, save);
        assert_eq!(got, want, "{save:?}");
        got
    };
    both(None).unwrap();
    for settings in every_settings() {
        let read = both(None).unwrap();
        both(Some((settings, Some(read.version)))).unwrap();
        let stale = Some(versioned::STALE_CODE.to_owned());
        assert_eq!(
            both(Some((settings, Some(read.version))))
                .err()
                .map(|e| e.0),
            stale
        );
        assert_eq!(both(Some((settings, None))).err().map(|e| e.0), stale);
    }
    for root in [&now, &then] {
        rusqlite::Connection::open(root.join("engine.db"))
            .unwrap()
            .execute(
                "UPDATE agent_instruction_settings SET mode='unknown' WHERE project=?1",
                [project.as_str()],
            )
            .unwrap();
    }
    assert_eq!(
        both(None).err().map(|e| e.0),
        Some("instruction_settings_invalid".to_owned())
    );
    both(Some((InstructionSettings::default(), None))).unwrap();
    both(None).unwrap();
    assert_eq!(settings_rows(&now), settings_rows(&then));
    let events = instruction_events(&now);
    assert_eq!(events.len(), 73);
    assert_eq!(events, instruction_events(&then));
}

#[test]
fn a_mode_change_that_leaves_none_given_rolls_back_as_2_4_4() {
    let (_now_directory, now) = root();
    let (_then_directory, then) = root();
    let mut project = None;
    for root in [&now, &then] {
        let folder = root.join("project");
        fs::create_dir_all(folder.join(".crazyagent")).unwrap();
        project = Some(with_project(root, &folder));
        save(root, None, "App rule.\n", 0).unwrap();
    }
    let project = project.unwrap();
    let project_only = InstructionSettings {
        mode: Mode::ProjectOnly,
        ..Default::default()
    };
    let got = instruction_settings(&now, &project, Some((project_only, Some(0))));
    let want = instruction_settings_2_4_4(&then, &project, Some((project_only, Some(0))));
    assert_eq!(got, want);
    assert_eq!(got.unwrap_err().0, "process_instructions_would_be_empty");
    for root in [&now, &then] {
        assert_eq!(stored(root, &project), (InstructionSettings::default(), 0));
        assert!(instruction_events(root).is_empty());
    }
}
