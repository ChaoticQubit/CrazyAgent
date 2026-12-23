use crate::context_rows::{CALLER_REFUSED, ContextRows};
use crate::gateway::HostRefusals;
use crate::sdk_storage::{HostLog, StorageCaps};
use bus_gateway::{AllOn, Gateway, Grants};
use crazyagent_plugin_context::{Scope, write_text};
use kernel_common::names::ENGINE_DATABASE;
use kernel_plugin_host::generated::permissions::{BUNDLED_GRANTS, PERMISSIONS};
use kernel_plugin_host::permission::{BundledGrant, Tier as GrantTier};
use kernel_storage::namespace;
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::context;
use sdk::generated::context_rows;
use sdk_host::{Bound, Providers};

const CONTEXT: &str = "context";
const OWNER_UI: &str = "owner-ui";
const PROJECT: &str = "process-1";
const BUDGET: u32 = crazyagent_plugin_context::BUDGET;

/// The context plugin as it ships, then a caller that may read and change its settings.
fn table() -> Vec<BundledGrant> {
    let mut table: Vec<BundledGrant> = BUNDLED_GRANTS
        .iter()
        .filter(|grant| grant.plugin == CONTEXT)
        .map(|grant| BundledGrant { ..*grant })
        .collect();
    table.push(BundledGrant {
        plugin: OWNER_UI,
        tier: GrantTier::T3,
        permissions: &["context.read", "context.settings_write"],
        essential: false,
        capabilities: &[],
        subscribes: &[],
    });
    table
}

fn body(revision: u64) -> Result<String, kernel_storage::StorageError> {
    Ok(format!(
        r#"{{"cursor":{revision},"request_id":"row-{revision}","client_id":"row"}}"#
    ))
}

fn store() -> (tempfile::TempDir, Connection) {
    let temp = tempfile::tempdir().unwrap();
    let db = Connection::open(temp.path().join(ENGINE_DATABASE)).unwrap();
    db.pragma_update(None, "journal_mode", "WAL").unwrap();
    db.execute_batch(
        "CREATE TABLE state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
         INSERT INTO state VALUES (1, 0);
         CREATE TABLE events (cursor INTEGER PRIMARY KEY, body TEXT NOT NULL);",
    )
    .unwrap();
    namespace::initialize(&db).unwrap();
    (temp, db)
}

/// One request of the host: its records and the grants it checks.
struct Request<'r, 's> {
    rows: &'r ContextRows<'s>,
    storage: &'r dyn sdk::generated::storage::Provide,
    grants: &'r Grants,
}

impl Request<'_, '_> {
    fn call<T>(
        &self,
        caller: &'static str,
        call: impl FnOnce(&dyn sdk::Host) -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        let refusals = HostRefusals::new();
        let gateway = Gateway::new(self.grants, &refusals, &AllOn);
        let providers = Providers {
            context_rows: self.rows,
            storage: self.storage,
            ..Providers::NONE
        };
        let served = crate::generated_served::served::served();
        let host = Bound::serving(gateway.bind(caller), &providers, &served);
        call(&host)
    }

    fn bundle(&self, agent: u64) -> Result<String, Refusal> {
        self.call(OWNER_UI, |host| {
            context::bundle(host, PROJECT.to_owned(), agent, BUDGET)
        })
        .map(|found| found.items.concat())
    }
}

/// Runs a body in one request transaction and commits it, as an `act` call does.
fn request(db: &mut Connection, run: impl FnOnce(&Request<'_, '_>)) {
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::writing(&tx, Box::new(|_| Ok(())), body);
        let storage = StorageCaps::new(&log, 7);
        let rows = ContextRows(&storage);
        let table = table();
        let grants = Grants::from_table(&table, &PERMISSIONS).expect("the test grants build");
        run(&Request {
            rows: &rows,
            storage: &storage,
            grants: &grants,
        });
        log.healthy().unwrap();
    }
    tx.commit().unwrap();
}

fn order(mode: context::Mode) -> context::Order {
    context::Order {
        mode,
        repeated: context::Repeated::Keep,
        edits: context::Edits::Restart,
        budget: BUDGET,
    }
}

#[test]
fn a_bundle_reads_the_texts_saved_through_2_5_storage_and_follows_the_saved_mode() {
    let (_temp, mut db) = store();
    let long = "Project line.\n".repeat(2_000);
    request(&mut db, |held| {
        assert_eq!(held.bundle(1), Ok(String::new()));
        write_text(held.rows, Scope::App, "App line.\n", 0).unwrap();
        write_text(held.rows, Scope::Project(PROJECT), &long, 0).unwrap();
        write_text(held.rows, Scope::Agent(PROJECT, 1), "Agent line.\n", 0).unwrap();
    });
    request(&mut db, |held| {
        let both = held.bundle(1).unwrap();
        assert!(both.contains("App line."));
        assert_eq!(both.matches("Project line.").count(), 2_000);
        assert!(both.contains("Agent line."));
        assert!(!held.bundle(2).unwrap().contains("Agent line."));
        held.call(OWNER_UI, |host| {
            context::save_settings(host, PROJECT.to_owned(), order(context::Mode::AppOnly))
        })
        .unwrap();
    });
    request(&mut db, |held| {
        let app = held.bundle(2).unwrap();
        assert!(app.contains("App line.") && !app.contains("Project line."));
        assert_eq!(
            context_rows::Provide::settings(held.rows, CONTEXT, PROJECT.to_owned())
                .map(|stored| (stored.order.edits, stored.version)),
            Ok((context_rows::Edits::Restart, 1))
        );
    });
}

#[test]
fn a_shorter_save_drops_the_old_chunks_and_a_stale_or_bad_text_changes_nothing() {
    let (_temp, mut db) = store();
    request(&mut db, |held| {
        let long = "x".repeat(40_000);
        assert_eq!(write_text(held.rows, Scope::App, &long, 0), Ok(1));
        assert_eq!(write_text(held.rows, Scope::App, "short\n", 1), Ok(2));
        let code = |text: &str, version| match write_text(held.rows, Scope::App, text, version) {
            Err(Refusal::Rejected { code }) => code,
            other => panic!("{other:?}"),
        };
        assert_eq!(code("late", 1), "stale_revision");
        assert_eq!(code(&"x".repeat(65_537), 2), "process_text_too_large");
        assert_eq!(code("a\0b", 2), "process_text_invalid");
        let keys = sdk::generated::storage::Provide::keys(held.storage, CONTEXT, None).unwrap();
        assert_eq!(keys.keys, ["text/app/0", "text/app/head"]);
    });
}

#[test]
fn only_the_context_plugin_reads_the_rows_and_a_slashed_project_is_refused() {
    let (_temp, mut db) = store();
    request(&mut db, |held| {
        let refused = |code: &str| {
            Err::<(), Refusal>(Refusal::Rejected {
                code: code.to_owned(),
            })
        };
        assert_eq!(
            context_rows::Provide::texts(held.rows, OWNER_UI, PROJECT.to_owned(), None).map(drop),
            refused(CALLER_REFUSED)
        );
        assert_eq!(
            context_rows::Provide::texts(held.rows, CONTEXT, "a/b".to_owned(), None).map(drop),
            refused("context_project_invalid")
        );
    });
}
