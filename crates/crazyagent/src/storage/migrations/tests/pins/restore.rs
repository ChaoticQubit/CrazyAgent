use super::*;

/// A step's result with the step named in its error, for the fixtures below. Inputs: the
/// result and the step. Output: the value, or the named error.
fn named<T, E: std::fmt::Display>(
    result: Result<T, E>,
    step: impl std::fmt::Display,
) -> Result<T, String> {
    result.map_err(|error| format!("{step}: {error}"))
}

/// A private folder under the canonical system temp folder, so the no-follow open accepts
/// what it holds. Input: none. Output: the folder, or the step that failed.
fn temp_root() -> Result<tempfile::TempDir, String> {
    let base = named(
        std::fs::canonicalize(std::env::temp_dir()),
        "canonicalize the temp folder",
    )?;
    named(
        tempfile::Builder::new().tempdir_in(&base),
        format!("make a folder in {}", base.display()),
    )
}

/// The P5 fixture upgraded by the probe step at a time, then given 2.5 data the way an owner
/// would after the upgrade: a second probe row. Every connection is closed on return, as the
/// restore needs. Input: the upgrade time. Output: the root and the 2.4 fixture's rows, or
/// the step that failed.
fn upgraded(at: SystemTime) -> Result<(Root, BTreeMap<String, Vec<String>>), String> {
    let (root, _) = fixture();
    let before = rows(&root.connection());
    let sources = sources(&root);
    let mut db = root.connection();
    named(
        upgrade_at(
            &mut db,
            &root.database(),
            Some(&sources),
            &steps(&[probe]),
            at,
            backup,
        ),
        "upgrade the fixture by the probe step",
    )?;
    let written = named(
        db.execute(
            "INSERT INTO migration_probe VALUES (?1)",
            [latest(STEPS) + 2],
        ),
        "write the 2.5 probe row",
    )?;
    assert_eq!(written, 1);
    assert_eq!(names(&root).len(), 1);
    Ok((root, before))
}

/// The rows each table holds. Input: every row by table. Output: the count by table.
fn counts(rows: &BTreeMap<String, Vec<String>>) -> BTreeMap<String, usize> {
    rows.iter()
        .map(|(table, values)| (table.clone(), values.len()))
        .collect()
}

/// The copies restores kept under backups/, oldest first. Input: the root. Output: the
/// folders, none for a missing backups folder, or the listing step that failed.
fn replaced(root: &Root) -> Result<Vec<PathBuf>, String> {
    let folder = root.path().join(BACKUPS);
    let Ok(entries) = std::fs::read_dir(&folder) else {
        return Ok(Vec::new());
    };
    let prefix = format!("{REPLACED}-");
    let mut found = Vec::new();
    for entry in entries {
        let path = named(entry, format!("list {}", folder.display()))?.path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| format!("{} has no UTF-8 name", path.display()))?;
        if name.starts_with(&prefix) {
            found.push(path);
        }
    }
    found.sort();
    Ok(found)
}

/// Restores the root's pinned backup at a time, as the engine does once it has stopped.
/// Inputs: the root and the time. Output: the restore's result.
fn restored(root: &Root, at: SystemTime) -> Result<PathBuf, EngineError> {
    let sources = sources(root);
    restore_pinned_at(&root.database(), Some(&sources), at)
}

#[test]
fn a_restore_after_thirty_days_is_refused_and_changes_nothing() -> Result<(), String> {
    let start = SystemTime::now();
    let (root, _) = upgraded(start)?;
    let after = rows(&root.connection());
    let taken = stamp_time(backup_time(&names(&root)[0]).unwrap()).unwrap();
    let late = taken + DAY * PINNED_DAYS;
    assert_eq!(restorable_until(root.path(), start), Some(late));
    let last = late - Duration::from_millis(1);
    assert_eq!(restorable_until(root.path(), last), Some(late));
    assert_eq!(restorable_until(root.path(), late), None);
    assert_eq!(
        restorable_until(root.path(), late + Duration::from_millis(1)),
        None
    );

    let refused = restored(&root, late).unwrap_err().0;

    assert!(refused.starts_with(RESTORE_UNAVAILABLE), "{refused}");
    assert_eq!(rows(&root.connection()), after);
    assert!(replaced(&root)?.is_empty());
    assert_eq!(names(&root).len(), 1);
    Ok(())
}

#[test]
fn a_restore_is_refused_while_an_agent_runs() -> Result<(), String> {
    let start = SystemTime::now();
    let (root, _) = upgraded(start)?;
    let db = root.connection();
    crate::team::initialize(&db).unwrap();
    drop(crate::research::jobs::ResearchJobs::open(&root.database()).unwrap());
    db.execute(
        "INSERT INTO team_agents (project, role, harness, tools, status, created_ms, \
         heartbeat_ms) VALUES ('restore-project', 'sub', 'claude', 0, 'running', 1, 1)",
        [],
    )
    .unwrap();
    drop(db);
    let after = rows(&root.connection());

    let refused = restored(&root, start + HOUR).unwrap_err().0;

    assert!(refused.starts_with(RESTORE_AGENTS_RUNNING), "{refused}");
    assert_eq!(rows(&root.connection()), after);
    assert!(replaced(&root)?.is_empty());
    let db = root.connection();
    db.execute(
        "UPDATE team_agents SET status = 'stopped' WHERE project = 'restore-project'",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO research_jobs (project, kind, harness, tools, status, created_ms) \
         VALUES ('restore-project', 'research', 'claude', 0, 'running', 1)",
        [],
    )
    .unwrap();
    drop(db);
    let refused = restored(&root, start + HOUR).unwrap_err().0;
    assert!(refused.starts_with(RESTORE_AGENTS_RUNNING), "{refused}");
    assert!(replaced(&root)?.is_empty());
    assert!(probed(&root.connection()));
    Ok(())
}

#[test]
fn a_restore_is_refused_while_another_connection_is_open() -> Result<(), String> {
    let start = SystemTime::now();
    let (root, _) = upgraded(start)?;
    let after = rows(&root.connection());
    let reader = root.connection();
    reader.execute_batch("BEGIN").unwrap();
    let held: i64 = reader
        .query_row("SELECT COUNT(*) FROM migration_probe", [], |row| row.get(0))
        .unwrap();
    assert_eq!(held, 2);

    let refused = restored(&root, start + HOUR).unwrap_err().0;

    assert!(refused.starts_with(RESTORE_BUSY), "{refused}");
    reader.execute_batch("COMMIT").unwrap();
    drop(reader);
    assert_eq!(rows(&root.connection()), after);
    assert!(replaced(&root)?.is_empty());
    restored(&root, start + HOUR).unwrap();
    assert_eq!(version(&root.connection()).unwrap(), V24_VERSION_MAX);
    Ok(())
}

#[test]
fn a_restore_brings_back_the_2_4_2_counts() -> Result<(), String> {
    let start = SystemTime::now();
    let (root, before) = upgraded(start)?;

    restored(&root, start + HOUR).unwrap();

    let db = root.connection();
    assert_eq!(version(&db).unwrap(), V24_VERSION_MAX);
    assert!(!probed(&db));
    let now = rows(&db);
    assert_eq!(counts(&now), counts(&before));
    assert_eq!(now, before);
    Ok(())
}

#[test]
fn a_restore_keeps_one_dated_private_copy_of_the_2_5_data_it_replaces() -> Result<(), String> {
    let start = SystemTime::now();
    let (root, _) = upgraded(start)?;
    let replaced_rows = rows(&root.connection());
    assert_eq!(replaced_rows["migration_probe"].len(), 2);
    let at = start + HOUR;

    let copy = restored(&root, at).unwrap();

    assert_eq!(replaced(&root)?, vec![copy.clone()]);
    let name = copy.file_name().unwrap().to_str().unwrap();
    assert_eq!(name, format!("{REPLACED}-{}", stamp(at).unwrap()));
    assert_eq!(backup_time(name), None);
    assert_eq!(mode(&copy), 0o700);
    assert_eq!(mode(&copy.join(DATABASE)), 0o600);
    assert_eq!(mode(&copy.join(CHECKED)), 0o600);
    let copied = Connection::open(copy.join(DATABASE)).unwrap();
    let kept_rows = rows(&copied);
    assert_eq!(counts(&kept_rows), counts(&replaced_rows));
    assert_eq!(kept_rows, replaced_rows);
    let global = std::fs::read_to_string(copy.join("global.toml")).unwrap();
    assert_eq!(global, GLOBAL);
    let project = std::fs::read_to_string(copy.join("project.toml")).unwrap();
    assert_eq!(project, PROJECT);
    assert_eq!(names(&root).len(), 1);
    Ok(())
}

#[test]
fn a_later_upgrades_rotation_leaves_the_restore_copy() -> Result<(), String> {
    let start = SystemTime::now();
    let (root, _) = upgraded(start)?;
    let copy = restored(&root, start + HOUR).unwrap();
    let sources = sources(&root);
    let mut db = root.connection();
    let extra: [StepRun; 7] = [probe, kept, kept, kept, kept, kept, kept];

    for index in 0..extra.len() {
        let now = start + HOUR * (2 + u32::try_from(index).unwrap());
        upgrade_at(
            &mut db,
            &root.database(),
            Some(&sources),
            &steps(&extra[..=index]),
            now,
            backup,
        )
        .unwrap();
    }

    let names = names(&root);
    assert_eq!(names.len(), BACKUPS_KEPT + 1, "{names:?}");
    assert_eq!(replaced(&root)?, vec![copy.clone()]);
    assert!(copy.join(CHECKED).is_file());
    assert!(copy.join(DATABASE).is_file());
    Ok(())
}

#[test]
fn a_second_restore_brings_back_the_2_4_data_written_after_the_first() -> Result<(), String> {
    let start = SystemTime::now();
    let (root, _) = upgraded(start)?;
    restored(&root, start + HOUR).unwrap();
    let mut db = root.connection();
    let removed = db
        .execute(
            "DELETE FROM projects WHERE rowid = (SELECT MIN(rowid) FROM projects)",
            [],
        )
        .unwrap();
    assert_eq!(removed, 1, "the P5 fixture holds its project");
    let used = rows(&db);
    let sources = sources(&root);
    upgrade_at(
        &mut db,
        &root.database(),
        Some(&sources),
        &steps(&[probe]),
        start + HOUR * 2,
        backup,
    )
    .unwrap();
    drop((db, sources));
    assert_eq!(names(&root).len(), 2);

    restored(&root, start + HOUR * 3).unwrap();

    let db = root.connection();
    assert_eq!(version(&db).unwrap(), V24_VERSION_MAX);
    assert!(!probed(&db));
    assert_eq!(rows(&db), used);
    assert_eq!(replaced(&root)?.len(), 2);
    Ok(())
}

#[test]
fn a_failed_restore_changes_nothing_and_keeps_no_copy() -> Result<(), String> {
    let start = SystemTime::now();
    let (root, _) = upgraded(start)?;
    let after = rows(&root.connection());
    let pin = root.backups()[0].join(DATABASE);
    let opened = Connection::open(&pin).unwrap();
    opened
        .pragma_update(None, "user_version", latest(STEPS) + 1)
        .unwrap();
    drop(opened);

    let refused = restored(&root, start + HOUR).unwrap_err().0;

    assert!(refused.starts_with(RESTORE_FAILED), "{refused}");
    assert!(!refused.contains("stays in"), "{refused}");
    assert_eq!(rows(&root.connection()), after);
    assert!(probed(&root.connection()));
    assert!(replaced(&root)?.is_empty());
    assert_eq!(names(&root).len(), 1);
    Ok(())
}

/// The names one key folder holds, in the engine root or in a restore's dated copy, sorted.
/// Inputs: the folder holding the key folders and the key folder. Output: the names, none
/// for a missing folder, or the listing step that failed.
fn key_files(base: &Path, folder: &str) -> Result<Vec<String>, String> {
    let listed = base.join(folder);
    let Ok(entries) = std::fs::read_dir(&listed) else {
        return Ok(Vec::new());
    };
    let mut names = Vec::new();
    for entry in entries {
        let name = named(entry, format!("list {}", listed.display()))?.file_name();
        let name = name.into_string().map_err(|name| {
            format!(
                "{} holds a name that is not UTF-8: {name:?}",
                listed.display()
            )
        })?;
        names.push(name);
    }
    names.sort();
    Ok(names)
}

/// V250-L5-N5: a restore moves every key file only 2.5 rows named, a plugin key a 2.5
/// binding held and a key of an account added after the upgrade, into the same key folders
/// of the dated copy it keeps of the 2.5 data (DEC-192), private as they were, and deletes
/// the staged copies in both key folders, while the key of an account the 2.4 copy holds
/// is written back from the secret store as its key file. A key no row of either copy names,
/// left by a removal, is deleted with its store item, not
/// kept in the copy (leader 05:05).
#[test]
fn a_restore_moves_the_keys_only_2_5_rows_name_into_its_copy_and_keeps_a_2_4_accounts_key()
-> Result<(), String> {
    use crate::storage::accounts::{self, ACCOUNT_KEYS, KEY_FOLDERS, PLUGIN_KEYS};
    let start = SystemTime::now();
    let (root, _) = fixture();
    let old = root.connection();
    accounts::initialize(&old).unwrap();
    let old_key = crate::protocol::CredentialRef::new("restore-old-key").unwrap();
    save_account(
        &old,
        "restore-old",
        crate::config::ModelAuthentication::ApiKey {
            credential_ref: old_key,
        },
    )?;
    drop(old);
    let sources = sources(&root);
    let mut db = root.connection();
    upgrade_at(
        &mut db,
        &root.database(),
        Some(&sources),
        &steps(&[probe]),
        start,
        backup,
    )
    .unwrap();
    crate::app_plugins::initialize(&db).unwrap();
    db.execute(
        "INSERT INTO app_plugin_secrets (plugin, secret, source, reference) \
         VALUES ('openai', 'api_key', 'key', 'plugin-key-restore')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO accounts (id, body) VALUES ('restore-new', ?1)",
        [br#"{"credential_ref":"restore-new-key"}"#.as_slice()],
    )
    .unwrap();
    drop((db, sources));
    put_store_key(&root, "restore-old-key")?;
    for (folder, name) in [
        (PLUGIN_KEYS, "plugin-key-restore"),
        (PLUGIN_KEYS, "plugin-key-orphan"),
        (ACCOUNT_KEYS, "restore-new-key"),
        (ACCOUNT_KEYS, "restore-orphan-key"),
    ] {
        let reference = crate::protocol::CredentialRef::new(name).unwrap();
        accounts::replace_key_in(root.path(), folder, &reference, b"sk-restore".to_vec()).unwrap();
    }
    for folder in KEY_FOLDERS {
        let staged = root.path().join(folder).join(".replace-restore");
        std::fs::write(&staged, "sk-staged").unwrap();
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert_eq!(
        key_files(root.path(), PLUGIN_KEYS)?,
        [
            ".replace-restore",
            "plugin-key-orphan",
            "plugin-key-restore"
        ]
    );
    assert_eq!(
        key_files(root.path(), ACCOUNT_KEYS)?,
        [".replace-restore", "restore-new-key", "restore-orphan-key"]
    );

    let copy = restored(&root, start + HOUR).unwrap();

    assert_eq!(version(&root.connection()).unwrap(), V24_VERSION_MAX);
    assert!(key_files(root.path(), PLUGIN_KEYS)?.is_empty());
    assert_eq!(key_files(root.path(), ACCOUNT_KEYS)?, ["restore-old-key"]);
    assert!(
        written_back(&root, "restore-old-key"),
        "the 2.4 account's key was not written back from the store"
    );
    assert_eq!(mode(&root.path().join(PLUGIN_KEYS)), 0o700);
    assert_eq!(key_files(&copy, PLUGIN_KEYS)?, ["plugin-key-restore"]);
    assert_eq!(key_files(&copy, ACCOUNT_KEYS)?, ["restore-new-key"]);
    for (folder, name) in [
        (PLUGIN_KEYS, "plugin-key-restore"),
        (ACCOUNT_KEYS, "restore-new-key"),
    ] {
        let moved = copy.join(folder).join(name);
        assert_eq!(mode(&copy.join(folder)), 0o700);
        assert_eq!(mode(&moved), 0o600);
        assert_eq!(std::fs::read(&moved).unwrap(), b"sk-restore");
    }

    let settings = super::sources(&root);
    let name = copy.file_name().unwrap().to_str().unwrap().to_owned();
    let finished = finish_restore(&root.database(), Some(&settings)).unwrap();
    assert_eq!(finished, name, "the second sweep runs over the same copy");
    assert!(key_files(root.path(), PLUGIN_KEYS)?.is_empty());
    assert_eq!(key_files(root.path(), ACCOUNT_KEYS)?, ["restore-old-key"]);
    assert_eq!(key_files(&copy, PLUGIN_KEYS)?, ["plugin-key-restore"]);
    assert_eq!(key_files(&copy, ACCOUNT_KEYS)?, ["restore-new-key"]);
    assert_eq!(
        kernel_storage::restore::read_restore_record(root.path()),
        Some(format!("restored {name}"))
    );
    Ok(())
}

/// Saves one account row as the accounts store writes it: a local connection with the given
/// authentication, and its details. Inputs: the database, the id and the authentication.
/// Output: none, or the step that failed.
fn save_account(
    db: &Connection,
    id: &str,
    auth: crate::config::ModelAuthentication,
) -> Result<(), String> {
    let reference = |value: &str| {
        named(
            crate::protocol::CredentialRef::new(value),
            format!("make the reference {value}"),
        )
    };
    let account = crate::config::ModelConnection {
        id: reference(id)?,
        provider: reference("openai-compatible")?,
        harness: reference("rcli")?,
        protocol: reference("openai-chat")?,
        account_ref: reference("local-account")?,
        endpoint: crate::config::ModelEndpoint::Http {
            url: "http://127.0.0.1:8000/v1".into(),
        },
        model: crate::config::ModelReference {
            id: "m".into(),
            author: reference("openai-compatible")?,
        },
        auth,
    };
    let details = crate::accounts::AccountDetails {
        name: "Lab".into(),
        provider: crate::accounts::Provider::OpenaiCompatible,
    };
    let body = named(
        serde_json::to_vec(&serde_json::json!({"connection": account, "details": details})),
        "encode the account body",
    )?;
    named(
        db.execute(
            "INSERT INTO accounts (id, body) VALUES (?1, ?2)",
            rusqlite::params![id, body],
        ),
        format!("save the account {id}"),
    )?;
    Ok(())
}

/// The folder name the engine gives an account's profile slot or generated home: the
/// SHA-256 of its reference in hex. Input: the reference. Output: the name.
fn slot_name(reference: &str) -> String {
    format!(
        "{:x}",
        <sha2::Sha256 as sha2::Digest>::digest(reference.as_bytes())
    )
}

/// Makes one private file holding a dummy secret, its 0700 folders included. Input: the
/// file. Output: none, or the step that failed.
fn private_secret(file: &Path) -> Result<(), String> {
    let parent = file
        .parent()
        .ok_or_else(|| format!("{} has no folder", file.display()))?;
    named(
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent),
        format!("make {}", parent.display()),
    )?;
    named(
        std::fs::write(file, "secret-dummy"),
        format!("write {}", file.display()),
    )?;
    named(
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600)),
        format!("make {} private", file.display()),
    )
}

/// V250-L5-N5B: a restore moves the generated SDK home holding the key of an API key account
/// only the replaced 2.5 data holds, and the whole profile slot of a native account only it
/// holds, sign-in files included, into the same folders of its dated copy (DEC-192), private
/// as they were, while the home of an account the 2.4 copy holds stays where it is. A home
/// only the replaced data's trash still notes, of an account the owner removed in 2.5, is
/// deleted, not kept in the copy.
#[test]
fn a_restore_moves_the_sdk_home_and_sign_in_of_accounts_only_2_5_holds_into_its_copy()
-> Result<(), String> {
    use crate::config::ModelAuthentication;
    let reference = |value: &str| crate::protocol::CredentialRef::new(value).unwrap();
    let start = SystemTime::now();
    let (root, _) = fixture();
    let old = root.connection();
    crate::storage::accounts::initialize(&old).unwrap();
    let old_key = ModelAuthentication::ApiKey {
        credential_ref: reference("restore-old-key"),
    };
    save_account(&old, "restore-old", old_key)?;
    drop(old);
    let sources = sources(&root);
    let mut db = root.connection();
    upgrade_at(
        &mut db,
        &root.database(),
        Some(&sources),
        &steps(&[probe]),
        start,
        backup,
    )
    .unwrap();
    let new_key = ModelAuthentication::ApiKey {
        credential_ref: reference("restore-new-key"),
    };
    save_account(&db, "restore-new", new_key)?;
    let native = ModelAuthentication::NativeManaged {
        profile_ref: reference("restore-new-profile"),
    };
    save_account(&db, "restore-native", native)?;
    crate::storage::trash::initialize(&db).unwrap();
    crate::storage::trash::put(&db, "generated_home", "restore-gone-key").unwrap();
    drop((db, sources));
    let homes = root.path().join("configured-sdk-homes");
    let kept_home = homes.join(slot_name("restore-old-key"));
    let new_home = homes.join(slot_name("restore-new-key"));
    let gone_home = homes.join(slot_name("restore-gone-key"));
    for home in [&kept_home, &new_home, &gone_home] {
        private_secret(&home.join(".backboard/config.json"))?;
        private_secret(&home.join(".backboard/keys.json"))?;
    }
    let slot = root
        .path()
        .join("native-profiles")
        .join(slot_name("restore-new-profile"));
    let sign_ins = [
        slot.join("home/auth.json"),
        slot.join("home/.credentials.json"),
        slot.join("home/Library/Keychains/login.keychain-db"),
    ];
    let identity = slot.join("identity.json");
    for file in sign_ins.iter().chain([&identity]) {
        private_secret(file)?;
    }

    let copy = restored(&root, start + HOUR).unwrap();

    assert_eq!(version(&root.connection()).unwrap(), V24_VERSION_MAX);
    assert!(kept_home.join(".backboard/keys.json").exists());
    assert!(!new_home.exists());
    assert!(!slot.exists());
    assert!(!gone_home.exists());
    let copied_homes = copy.join("configured-sdk-homes");
    assert!(!copied_homes.join(slot_name("restore-gone-key")).exists());
    let copied_slot = copy
        .join("native-profiles")
        .join(slot_name("restore-new-profile"));
    assert_eq!(mode(&copied_homes), 0o700);
    assert_eq!(mode(&copy.join("native-profiles")), 0o700);
    assert!(!copied_homes.join(slot_name("restore-old-key")).exists());
    let moved_home = copied_homes.join(slot_name("restore-new-key"));
    let moved = sign_ins
        .iter()
        .chain([&identity])
        .map(|file| copied_slot.join(file.strip_prefix(&slot).unwrap()))
        .chain(
            [".backboard/config.json", ".backboard/keys.json"].map(|file| moved_home.join(file)),
        );
    for file in moved {
        assert_eq!(mode(&file), 0o600, "{}", file.display());
        assert_eq!(std::fs::read(&file).unwrap(), b"secret-dummy");
    }
    Ok(())
}

/// A kept copy in WAL mode, checkpointed and with its -wal and -shm files gone, as Apple's
/// SQLite can leave one, in a canonical private folder so the no-follow open accepts it.
/// Input: none. Output: the folder, holding engine.db with one row in `kept`, or the step
/// that failed.
fn kept_wal_copy() -> Result<tempfile::TempDir, String> {
    let copy = temp_root()?;
    let path = copy.path().join(DATABASE);
    let made = named(Connection::open(&path), format!("open {}", path.display()))?;
    named(
        made.execute_batch(
            "PRAGMA journal_mode = WAL; CREATE TABLE kept (value TEXT); \
             INSERT INTO kept VALUES ('one'); PRAGMA wal_checkpoint(TRUNCATE);",
        ),
        "write the kept row in WAL mode",
    )?;
    drop(made);
    let bytes = named(std::fs::read(&path), format!("read {}", path.display()))?;
    assert_eq!(
        bytes.get(18..20),
        Some(&[2u8, 2][..]),
        "the copy is in WAL mode"
    );
    for side in ["engine.db-wal", "engine.db-shm"] {
        let side = copy.path().join(side);
        if side.exists() {
            named(
                std::fs::remove_file(&side),
                format!("remove {}", side.display()),
            )?;
        }
    }
    Ok(copy)
}

/// A kept WAL copy whose `-wal` still holds a committed frame no checkpoint moved into
/// engine.db, as a crash between a write and the close leaves it. Output: the folder, or the
/// step that failed.
fn kept_copy_with_a_leftover_wal() -> Result<tempfile::TempDir, String> {
    let made = temp_root()?;
    let path = made.path().join(DATABASE);
    let writer = named(Connection::open(&path), format!("open {}", path.display()))?;
    named(
        writer.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0; \
             CREATE TABLE kept (value TEXT); INSERT INTO kept VALUES ('one'); \
             PRAGMA wal_checkpoint(TRUNCATE); INSERT INTO kept VALUES ('two');",
        ),
        "write a frame no checkpoint moves",
    )?;
    let copy = temp_root()?;
    for name in [DATABASE, "engine.db-wal"] {
        named(
            std::fs::copy(made.path().join(name), copy.path().join(name)),
            format!("copy {name}"),
        )?;
    }
    drop(writer);
    let wal = copy.path().join("engine.db-wal");
    let frames = named(std::fs::metadata(&wal), format!("stat {}", wal.display()))?.len();
    assert!(frames > 0, "the copy's -wal holds a frame");
    Ok(copy)
}

/// What the sweep must leave on disk: engine.db's bytes and the `-wal` length, if any.
/// Input: the copy's folder. Output: the two, or the read that failed.
fn on_disk(copy: &Path) -> Result<(Vec<u8>, Option<u64>), String> {
    let wal = std::fs::metadata(copy.join("engine.db-wal"))
        .ok()
        .map(|found| found.len());
    let path = copy.join(DATABASE);
    Ok((
        named(std::fs::read(&path), format!("read {}", path.display()))?,
        wal,
    ))
}

#[test]
fn the_sweep_leaves_a_kept_copy_with_a_leftover_wal_unchanged_on_disk() -> Result<(), String> {
    let copy = kept_copy_with_a_leftover_wal()?;
    let before = on_disk(copy.path())?;

    let db = replaced_database(copy.path()).unwrap();
    let rows: i64 = db
        .query_row("SELECT COUNT(*) FROM kept", [], |row| row.get(0))
        .unwrap();
    drop(db);

    assert_eq!(rows, 2, "the sweep reads the leftover frame");
    assert_eq!(on_disk(copy.path())?, before);
    Ok(())
}

#[test]
fn the_sweep_leaves_a_clean_kept_copys_engine_db_unchanged() -> Result<(), String> {
    let copy = kept_wal_copy()?;
    let before = std::fs::read(copy.path().join(DATABASE)).unwrap();

    let db = replaced_database(copy.path()).unwrap();
    let rows: i64 = db
        .query_row("SELECT COUNT(*) FROM kept", [], |row| row.get(0))
        .unwrap();
    drop(db);

    assert_eq!(rows, 1);
    assert_eq!(std::fs::read(copy.path().join(DATABASE)).unwrap(), before);
    Ok(())
}

#[test]
fn the_sweep_reads_a_kept_wal_copy_that_has_no_wal_or_shm_file() -> Result<(), String> {
    let copy = kept_wal_copy()?;

    let rows: i64 = replaced_database(copy.path())
        .and_then(|db| {
            db.query_row("SELECT COUNT(*) FROM kept", [], |row| row.get(0))
                .map_err(error)
        })
        .unwrap();

    assert_eq!(rows, 1);
    Ok(())
}

#[test]
fn the_sweep_connection_refuses_a_write_to_the_kept_copy() -> Result<(), String> {
    let copy = kept_wal_copy()?;
    let db = replaced_database(copy.path()).unwrap();

    let refused = db
        .execute("INSERT INTO kept VALUES ('two')", [])
        .unwrap_err()
        .to_string();
    drop(db);

    assert!(refused.contains("readonly"), "{refused}");
    let rows: i64 = Connection::open(copy.path().join(DATABASE))
        .unwrap()
        .query_row("SELECT COUNT(*) FROM kept", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 1);
    Ok(())
}

/// A kept copy of replaced 2.5 data at `folder`, private, whose rows name one plugin key
/// and one account key. Inputs: the folder and the two key names. Output: none.
fn naming_copy(
    folder: &Path,
    plugin_key: &str,
    account_key: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    let db = Connection::open(folder.join(DATABASE))?;
    crate::app_plugins::initialize(&db)?;
    crate::storage::accounts::initialize(&db)?;
    db.execute(
        "INSERT INTO app_plugin_secrets (plugin, secret, source, reference) \
         VALUES ('acme', 'api_key', 'key', ?1)",
        [plugin_key],
    )?;
    let body = format!(r#"{{"credential_ref":"{account_key}"}}"#);
    db.execute(
        "INSERT INTO accounts (id, body) VALUES ('copy-account', ?1)",
        [body.as_bytes()],
    )?;
    Ok(())
}

/// An engine root after a second restore: live rows naming no key, an older kept copy
/// naming the `older` keys, the newest naming the `newest` keys, and in each key folder an
/// older, a newest and an orphan key. Input: whether the older copy is a link to a folder
/// rather than a copy. Output: the root and the newest copy's folder.
fn second_restore(older_is_link: bool) -> Result<(Root, PathBuf), Box<dyn std::error::Error>> {
    use crate::storage::accounts::{self, KEY_FOLDERS};
    let root = Root::new();
    let live = root.connection();
    accounts::initialize(&live)?;
    crate::app_plugins::initialize(&live)?;
    drop(live);
    let backups = root.path().join(BACKUPS);
    std::fs::DirBuilder::new().mode(0o700).create(&backups)?;
    let older = backups.join(format!("{REPLACED}-20261101T000000000Z"));
    if older_is_link {
        let elsewhere = root.path().join("elsewhere");
        naming_copy(&elsewhere, "plugin-key-older", "account-key-older")?;
        std::os::unix::fs::symlink(&elsewhere, &older)?;
    } else {
        naming_copy(&older, "plugin-key-older", "account-key-older")?;
    }
    let newest = backups.join(format!("{REPLACED}-20261102T000000000Z"));
    naming_copy(&newest, "plugin-key-newest", "account-key-newest")?;
    for folder in KEY_FOLDERS {
        let kind = folder
            .split('-')
            .next()
            .ok_or_else(|| format!("the key folder {folder} has no kind"))?;
        for which in ["older", "newest", "orphan"] {
            let name = format!("{kind}-key-{which}");
            let reference = named(
                crate::protocol::CredentialRef::new(&name),
                format!("make the reference {name}"),
            )?;
            accounts::replace_key_in(root.path(), folder, &reference, b"sk-kept".to_vec())?;
        }
    }
    Ok((root, newest))
}

/// Runs a restore's key sweep over the root's live rows with the newest copy as the one
/// it kept. Inputs: the root and the newest copy's folder. Output: none.
fn sweep_second_restore(root: &Root, newest: &Path) {
    let db = root.connection();
    let settings = sources(root);
    sweep_unbound_keys(&db, root.path(), Some(&settings), newest);
}

#[test]
fn a_plugin_key_only_an_older_replaced_copy_names_stays_after_a_later_restore()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::storage::accounts::PLUGIN_KEYS;
    let (root, newest) = second_restore(false)?;

    sweep_second_restore(&root, &newest);

    assert_eq!(key_files(root.path(), PLUGIN_KEYS)?, ["plugin-key-older"]);
    assert_eq!(key_files(&newest, PLUGIN_KEYS)?, ["plugin-key-newest"]);
    Ok(())
}

#[test]
fn a_replaced_link_naming_a_key_does_not_keep_it() -> Result<(), Box<dyn std::error::Error>> {
    use crate::storage::accounts::{ACCOUNT_KEYS, PLUGIN_KEYS};
    let (root, newest) = second_restore(true)?;

    sweep_second_restore(&root, &newest);

    assert!(key_files(root.path(), PLUGIN_KEYS)?.is_empty());
    assert!(key_files(root.path(), ACCOUNT_KEYS)?.is_empty());
    assert_eq!(key_files(&newest, PLUGIN_KEYS)?, ["plugin-key-newest"]);
    assert_eq!(key_files(&newest, ACCOUNT_KEYS)?, ["account-key-newest"]);
    Ok(())
}

#[test]
fn an_account_key_only_an_older_replaced_copy_names_stays_after_a_later_restore()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::storage::accounts::ACCOUNT_KEYS;
    let (root, newest) = second_restore(false)?;

    sweep_second_restore(&root, &newest);

    assert_eq!(key_files(root.path(), ACCOUNT_KEYS)?, ["account-key-older"]);
    assert_eq!(key_files(&newest, ACCOUNT_KEYS)?, ["account-key-newest"]);
    Ok(())
}

#[test]
fn an_unlisted_backups_folder_keeps_every_key() -> Result<(), Box<dyn std::error::Error>> {
    use crate::storage::accounts::{ACCOUNT_KEYS, PLUGIN_KEYS};
    let (root, newest) = second_restore(false)?;
    let backups = root.path().join(BACKUPS);
    std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o300))?;
    let listed = std::fs::read_dir(&backups).is_ok();
    if listed && rustix::process::geteuid().is_root() {
        std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o700))?;
        return Ok(());
    }

    if !listed {
        sweep_second_restore(&root, &newest);
    }
    std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o700))?;

    assert!(
        !listed,
        "this user lists a 0300 folder, so the row proves nothing"
    );
    for (folder, kind) in [(PLUGIN_KEYS, "plugin"), (ACCOUNT_KEYS, "account")] {
        let all = ["newest", "older", "orphan"].map(|which| format!("{kind}-key-{which}"));
        assert_eq!(key_files(root.path(), folder)?, all, "{folder}");
        assert!(key_files(&newest, folder)?.is_empty(), "{folder}");
    }
    Ok(())
}

/// The bytes the store holds for one key in the store rows below, never printed by a
/// failing assert. Input: the key's reference. Output: the bytes.
fn store_key(name: &str) -> Vec<u8> {
    format!("sk-store-{name}").into_bytes()
}

/// The namespace of the root's in-memory store, as `AccountKeys::open` derives it. Input:
/// the root. Output: the namespace.
fn store_namespace(root: &Root) -> String {
    crate::github::namespace(&std::fs::canonicalize(root.path()).expect("the root resolves"))
}

/// Saves one key in the root's store only, with no key file. Inputs: the root and the key's
/// reference. Output: none, or the step that failed.
fn put_store_key(root: &Root, name: &str) -> Result<(), String> {
    let reference = named(
        crate::protocol::CredentialRef::new(name),
        format!("make the reference {name}"),
    )?;
    let key = named(
        kernel_security::secret::SecretString::new(store_key(name)),
        "make the key",
    )?;
    named(
        crate::storage::account_keys::AccountKeys::open(root.path()).put(&reference, &key),
        format!("put the key {name}"),
    )
}

/// How many items of the root's store hold one key's bytes. Inputs: the root and the
/// key's reference. Output: the count.
fn store_items(root: &Root, name: &str) -> usize {
    crate::storage::account_keys::memory_store::holding(&store_namespace(root), &store_key(name))
}

/// Saves an API-key account in the root's live rows in the shape 2.4.2 and 2.4.4 store it.
/// Inputs: the root, the account id and the key's reference. Output: none, or the step
/// that failed.
fn save_keyed(root: &Root, id: &str, key: &str) -> Result<(), String> {
    let credential_ref = named(
        crate::protocol::CredentialRef::new(key),
        format!("make the reference {key}"),
    )?;
    save_account(
        &root.connection(),
        id,
        crate::config::ModelAuthentication::ApiKey { credential_ref },
    )
}

/// Whether one written-back key file holds the store's bytes, read without printing them.
/// Inputs: the root and the key's reference. Output: the answer.
fn written_back(root: &Root, name: &str) -> bool {
    let file = root
        .path()
        .join(crate::storage::accounts::ACCOUNT_KEYS)
        .join(name);
    std::fs::read(file).is_ok_and(|bytes| bytes == store_key(name))
}

#[test]
fn a_restore_writes_back_the_key_file_of_a_2_4_account_whose_key_is_in_the_store()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::storage::accounts::ACCOUNT_KEYS;
    let (root, newest) = second_restore(false)?;
    save_keyed(&root, "restore-24-account", "account-key-24")?;
    put_store_key(&root, "account-key-24")?;
    let file = root.path().join(ACCOUNT_KEYS).join("account-key-24");
    assert!(!file.exists());

    sweep_second_restore(&root, &newest);

    assert!(
        file.is_file(),
        "the 2.4 account's key file was not written back"
    );
    assert!(
        written_back(&root, "account-key-24"),
        "the key file differs from the store's key"
    );
    assert_eq!(mode(&file), 0o600);
    assert_eq!(mode(&root.path().join(ACCOUNT_KEYS)), 0o700);
    assert_eq!(store_items(&root, "account-key-24"), 1);
    let moved = crate::storage::account_keys::AccountKeys::open(root.path()).move_files();
    assert!(moved.lines.is_empty(), "{:?}", moved.lines);
    assert!(!file.exists(), "the next 2.5 move left the key file");
    assert_eq!(store_items(&root, "account-key-24"), 1);
    Ok(())
}

#[test]
fn a_restore_with_no_store_keeps_the_2_4_account_keyless_and_a_rerun_writes_it_back()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::storage::account_keys::memory_store;
    use crate::storage::accounts::ACCOUNT_KEYS;
    let (root, newest) = second_restore(false)?;
    save_keyed(&root, "restore-24-account", "account-key-24")?;
    put_store_key(&root, "account-key-24")?;
    let namespace = store_namespace(&root);
    let file = root.path().join(ACCOUNT_KEYS).join("account-key-24");

    memory_store::set_opens(&namespace, false);
    sweep_second_restore(&root, &newest);
    memory_store::set_opens(&namespace, true);

    assert!(!file.exists(), "a key file was written with no store");
    assert_eq!(store_items(&root, "account-key-24"), 1);
    sweep_second_restore(&root, &newest);
    assert!(
        written_back(&root, "account-key-24"),
        "the next sweep with the store open did not write the key back"
    );
    Ok(())
}

#[test]
fn a_restore_removes_the_store_item_of_a_key_no_row_or_copy_names()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::storage::accounts::ACCOUNT_KEYS;
    let (root, newest) = second_restore(false)?;
    put_store_key(&root, "account-key-orphan")?;
    assert_eq!(store_items(&root, "account-key-orphan"), 1);

    sweep_second_restore(&root, &newest);

    assert!(!key_files(root.path(), ACCOUNT_KEYS)?.contains(&"account-key-orphan".to_owned()));
    assert_eq!(
        store_items(&root, "account-key-orphan"),
        0,
        "the store item of a key nobody names outlived its deleted file"
    );
    Ok(())
}

#[test]
fn a_restore_keeps_the_store_item_of_a_key_only_the_replaced_copy_names()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::storage::accounts::ACCOUNT_KEYS;
    let (root, newest) = second_restore(false)?;
    put_store_key(&root, "account-key-newest")?;

    sweep_second_restore(&root, &newest);

    assert_eq!(key_files(&newest, ACCOUNT_KEYS)?, ["account-key-newest"]);
    assert_eq!(store_items(&root, "account-key-newest"), 1);
    Ok(())
}

#[test]
fn a_restore_keeps_the_store_item_of_a_key_only_an_older_copy_names()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::storage::accounts::ACCOUNT_KEYS;
    let (root, newest) = second_restore(false)?;
    put_store_key(&root, "account-key-older")?;

    sweep_second_restore(&root, &newest);

    assert_eq!(key_files(root.path(), ACCOUNT_KEYS)?, ["account-key-older"]);
    assert_eq!(store_items(&root, "account-key-older"), 1);
    Ok(())
}

#[test]
fn a_restore_writes_back_a_2_4_account_whose_body_the_2_5_decode_refuses()
-> Result<(), Box<dyn std::error::Error>> {
    let (root, newest) = second_restore(false)?;
    let body = r#"{"connection":{"id":"restore-24-odd","provider":"openai-compatible","harness":"rcli","protocol":"openai-chat","account_ref":"local-account","endpoint":{"kind":"http","url":"http://127.0.0.1:8000/v1"},"model":{"id":"m","author":"openai-compatible"},"auth":{"method":"api_key","credential_ref":"account-key-odd"}},"details":{"name":"Lab","provider":"openai_compatible"},"unknown_to_2_5":1}"#;
    root.connection().execute(
        "INSERT INTO accounts (id, body) VALUES ('restore-24-odd', ?1)",
        [body.as_bytes()],
    )?;
    assert!(
        crate::storage::accounts::api_key_account(
            &root.connection(),
            &named(
                crate::protocol::CredentialRef::new("restore-24-odd"),
                "make the account id",
            )?
        )
        .is_err()
    );
    put_store_key(&root, "account-key-odd")?;

    sweep_second_restore(&root, &newest);

    assert!(
        written_back(&root, "account-key-odd"),
        "a 2.4 row the 2.5 decode refuses was skipped by the write-back"
    );
    Ok(())
}

#[test]
fn a_restore_with_no_store_deletes_an_unnamed_key_file_and_keeps_its_item()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::storage::account_keys::memory_store;
    use crate::storage::accounts::ACCOUNT_KEYS;
    let (root, newest) = second_restore(false)?;
    put_store_key(&root, "account-key-orphan")?;
    let namespace = store_namespace(&root);

    memory_store::set_opens(&namespace, false);
    sweep_second_restore(&root, &newest);
    memory_store::set_opens(&namespace, true);

    assert!(!key_files(root.path(), ACCOUNT_KEYS)?.contains(&"account-key-orphan".to_owned()));
    assert_eq!(store_items(&root, "account-key-orphan"), 1);
    Ok(())
}
