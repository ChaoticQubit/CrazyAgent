use super::*;
use crate::accounts::Provider;
use crate::config::{ModelAccess, ModelEndpoint, ModelReference};

/// One engine id. Input: the text. Output: the id.
fn id(text: &str) -> CredentialRef {
    CredentialRef::new(text).unwrap()
}

/// Connection `at`, cycling a keyless local endpoint, a managed sign-in with no sign-in
/// row and an API key, so every kind the list shows is read. Output: the connection.
fn connection(at: usize) -> ModelConnection {
    let (harness, endpoint, auth) = match at % 3 {
        0 => (
            "rcli",
            ModelEndpoint::Http {
                url: "http://127.0.0.1:11434/v1".into(),
            },
            ModelAuthentication::None {},
        ),
        1 => (
            "codex",
            ModelEndpoint::Native {},
            ModelAuthentication::NativeManaged {
                profile_ref: id(&format!("profile-{at}")),
            },
        ),
        _ => (
            "rcli",
            ModelEndpoint::Http {
                url: "https://models.example.invalid/v1".into(),
            },
            ModelAuthentication::ApiKey {
                credential_ref: id(&format!("key-{at}")),
            },
        ),
    };
    ModelConnection {
        id: id(&format!("account-{at}")),
        provider: id("openai-compatible"),
        harness: id(harness),
        protocol: id("openai-chat"),
        account_ref: id(&format!("ref-{at}")),
        endpoint,
        model: ModelReference {
            id: format!("model-{at}"),
            author: id("openai-compatible"),
        },
        auth,
    }
}

/// An in-memory store with the owner tables seeded and `count` accounts registered in
/// order, and the catalog holding them. Input: the count. Output: the store and catalog.
fn store(count: usize) -> (Connection, ModelAccess) {
    let db = Connection::open_in_memory().unwrap();
    crate::storage::initialize_authority_schemas(&db).unwrap();
    crate::state_log::fence::seed(&db);
    let connections: Vec<ModelConnection> = (0..count).map(connection).collect();
    for connection in &connections {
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
    (
        db,
        ModelAccess {
            connections,
            ..ModelAccess::default()
        },
    )
}

/// The owner admission [`crate::state_log::fence::seed`] admits. Output: it.
fn admission() -> Admission {
    crate::state_log::fence::test_owner()
}

/// The fields of one listed account a reader compares. Input: the listed account.
/// Output: its id, name, sign-in, launch, rejection and re-check state.
fn shown(listed: &Listed) -> (String, String, Option<NativeAuthPhase>, bool, bool, bool) {
    (
        listed.connection.id.as_str().to_owned(),
        listed.details.name.clone(),
        listed.sign_in,
        listed.launchable,
        listed.rejected,
        listed.rechecking,
    )
}

/// The desktop list's registered accounts and the bus account page read the same rows:
/// the same ids, names and states in seq order, page by page, for a page size of 1, 2 and
/// the whole store. Output: none.
#[test]
fn the_accounts_list_and_the_bus_page_read_the_same_registered_rows() {
    let (mut db, catalog) = store(7);
    let owner = admission();
    let root = tempfile::tempdir().unwrap();
    let global = root.path().join("global.toml");
    std::fs::write(&global, "").unwrap();
    let mut config =
        crate::config::resolve_config(&global, &root.path().join("project.toml")).unwrap();
    config.settings.model_access = Some(catalog.clone());
    let ResultValue::Page(listed, next) = list(&mut db, &config, &owner, None, 7).unwrap() else {
        panic!("the list answers a page");
    };
    assert!(next.is_none());
    let tx = db.transaction().unwrap();
    for limit in [1, 2, 7] {
        let mut paged = Vec::new();
        let mut after = 0;
        loop {
            let (page, more) = registered_page(&tx, &owner, &catalog, after, limit).unwrap();
            assert!(page.len() <= limit);
            after = page
                .last()
                .map_or(after, |(seq, _)| i64::try_from(*seq).unwrap());
            paged.extend(page.iter().map(|(_, listed)| shown(listed)));
            if !more {
                break;
            }
        }
        assert_eq!(
            paged,
            listed.iter().map(shown).collect::<Vec<_>>(),
            "{limit}"
        );
    }
}

/// The account list and the bus choice read one launch state: for each kind, the
/// sign-in, rejection and launch values `listed` shows are the ones `launch_state` gives.
/// Output: none.
#[test]
fn listed_and_the_bus_sign_in_read_one_launch_state() {
    let (mut db, catalog) = store(3);
    let owner = admission();
    let tx = db.transaction().unwrap();
    let mut kinds = 0;
    for connection in &catalog.connections {
        let (sign_in, rejected, launchable) = launch_state(&tx, &owner, connection).unwrap();
        let listed = listed(&tx, &owner, connection.clone(), fallback(connection)).unwrap();
        assert_eq!(
            (listed.sign_in, listed.rejected, listed.launchable),
            (sign_in, rejected, launchable)
        );
        kinds += 1;
    }
    assert_eq!(kinds, 3);
}
