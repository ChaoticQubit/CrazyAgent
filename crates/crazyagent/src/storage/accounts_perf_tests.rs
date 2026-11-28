use super::*;
use crate::accounts::Provider;
use crate::config::{ModelAccess, ModelEndpoint, ModelReference};
use crate::perf_kit::{Row, SAMPLES, time};
use std::hint::black_box;

/// One engine id. Input: the text. Output: the id.
fn id(text: &str) -> CredentialRef {
    CredentialRef::new(text).unwrap()
}

/// Connection `at`: a keyless local endpoint for even `at`, and a managed sign-in with no
/// sign-in row for odd `at`, so no key file, profile or keychain is ever opened. Output:
/// the connection.
fn connection(at: usize) -> ModelConnection {
    ModelConnection {
        id: id(&format!("account-{at}")),
        provider: id("openai-compatible"),
        harness: id(if at.is_multiple_of(2) {
            "rcli"
        } else {
            "codex"
        }),
        protocol: id("openai-chat"),
        account_ref: id(&format!("ref-{at}")),
        endpoint: if at.is_multiple_of(2) {
            ModelEndpoint::Http {
                url: "http://127.0.0.1:11434/v1".into(),
            }
        } else {
            ModelEndpoint::Native {}
        },
        model: ModelReference {
            id: format!("model-{at}"),
            author: id("openai-compatible"),
        },
        auth: if at.is_multiple_of(2) {
            ModelAuthentication::None {}
        } else {
            ModelAuthentication::NativeManaged {
                profile_ref: id(&format!("profile-{at}")),
            }
        },
    }
}

/// An in-memory store with the owner tables admitting [`admission`] and `registered`
/// accounts saved in order, and a config whose catalog holds those plus `unregistered`
/// more. Inputs: the two counts. Output: the store and the config.
fn store(registered: usize, unregistered: usize) -> (Connection, EffectiveConfig) {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(&format!(
        "CREATE TABLE owner_meta (singleton INTEGER PRIMARY KEY, schema_version INTEGER,
            db_instance TEXT, engine_epoch TEXT, runtime_state TEXT);
        CREATE TABLE owner_identities (owner_id TEXT PRIMARY KEY, client_kind TEXT,
            owner_epoch INTEGER, status TEXT);
        INSERT INTO owner_meta VALUES (1,1,'{0}','{1}','active');
        INSERT INTO owner_identities VALUES ('{2}','tui',1,'active');",
        "a".repeat(64),
        "b".repeat(64),
        "c".repeat(64)
    ))
    .unwrap();
    initialize(&db).unwrap();
    let connections: Vec<ModelConnection> =
        (0..registered + unregistered).map(connection).collect();
    for connection in &connections[unregistered..] {
        let body = serde_json::to_vec(&Record {
            connection: connection.clone(),
            details: AccountDetails {
                name: format!("Name {}", connection.id.as_str()),
                provider: Provider::OpenaiCompatible,
            },
        })
        .unwrap();
        db.execute(
            "INSERT INTO accounts(id, body) VALUES (?1, ?2)",
            params![connection.id.as_str(), body],
        )
        .unwrap();
    }
    let root = tempfile::tempdir().unwrap();
    let global = root.path().join("global.toml");
    std::fs::write(&global, "").unwrap();
    let mut config =
        crate::config::resolve_config(&global, &root.path().join("project.toml")).unwrap();
    config.settings.model_access = Some(ModelAccess {
        connections,
        ..ModelAccess::default()
    });
    (db, config)
}

/// The owner admission [`store`] writes. Output: it.
fn admission() -> Admission {
    Admission {
        db_instance: "a".repeat(64),
        engine_epoch: "b".repeat(64),
        owner_id: "c".repeat(64),
        owner_epoch: 1,
    }
}

/// Whether this run times the page of `size` accounts: every size, or only the one
/// `PERF_ACCOUNTS_SIZE` names. Input: the size. Output: true when it is timed.
fn timed(size: usize) -> bool {
    match std::env::var("PERF_ACCOUNTS_SIZE") {
        Ok(only) => only == size.to_string(),
        Err(_) => true,
    }
}

/// How many times each timed row runs: 1, or the count `PERF_REPEAT` names. Output: the
/// count, at least 1.
fn repeat() -> usize {
    std::env::var("PERF_REPEAT")
        .ok()
        .and_then(|count| count.parse::<usize>().ok())
        .map_or(1, |count| count.clamp(1, 100_000))
}

/// Times one Settings > Accounts list page over 1, 15 and 64 registered accounts, and over
/// 5 catalog-only plus 10 registered, each a whole page, each row `repeat()` times. The
/// same file runs at the base for the other side. Prints one PERF line per row and asserts
/// no time.
#[test]
#[ignore = "timing row: run through scripts/perf/run.sh"]
fn list_p95_by_size() {
    let rows: [(usize, usize, &str, usize); 4] = [
        (1, 0, "accounts.list.registered_1", 100),
        (15, 0, "accounts.list.registered_15", 10),
        (64, 0, "accounts.list.registered_64", 2),
        (10, 5, "accounts.list.mixed_15", 10),
    ];
    let owner = admission();
    for (registered, unregistered, name, batch) in rows {
        let size = registered + unregistered;
        if !timed(size) {
            continue;
        }
        let (mut db, config) = store(registered, unregistered);
        let ResultValue::Page(items, next) = list(&mut db, &config, &owner, None, size).unwrap()
        else {
            panic!("the list answers a page");
        };
        assert_eq!(items.len(), size);
        assert!(next.is_none());
        let row = Row {
            layer: 3,
            module: "app",
            name,
            batch,
        };
        for _ in 0..repeat() {
            time(&row, SAMPLES, || {
                black_box(list(black_box(&mut db), &config, &owner, None, size).unwrap());
            });
        }
    }
}
