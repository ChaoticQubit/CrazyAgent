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
        permissions: &["context.read", "context.settings_write", "context.edit"],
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

fn save(held: &Request<'_, '_>, project: Option<&str>, text: &str, version: u64) -> u64 {
    held.call(OWNER_UI, |host| {
        context::save_process_text(
            host,
            project.map(str::to_owned),
            None,
            crazyagent_plugin_context::chunks(text),
            version,
        )
    })
    .unwrap()
}

#[test]
fn a_process_text_saved_through_the_capability_shows_in_the_bundle() {
    let (_temp, mut db) = store();
    let app = "Read this first.\n".repeat(1_000);
    request(&mut db, |held| {
        assert_eq!(save(held, None, &app, 0), 1);
        assert_eq!(save(held, Some(PROJECT), "Use tabs.\n", 0), 1);
    });
    request(&mut db, |held| {
        let bundle = held.bundle(1).unwrap();
        assert_eq!(bundle.matches("Read this first.").count(), 1_000);
        assert!(bundle.contains("Use tabs."));
        let saved = held
            .call(OWNER_UI, |host| context::process_text(host, None, None))
            .unwrap();
        assert_eq!((saved.chunks.concat(), saved.version), (app.clone(), 1));
        let default = held
            .call(OWNER_UI, context::default_process)
            .unwrap()
            .concat();
        assert_eq!(default, crazyagent_plugin_context::DEFAULT_PROCESS);
        assert!(default.starts_with("# CrazyAgent default process"));
    });
}

#[test]
fn an_added_item_is_listed_searched_and_deleted_and_a_bad_id_writes_nothing() {
    let (_temp, mut db) = store();
    request(&mut db, |held| {
        let add = |id: &str| {
            held.call(OWNER_UI, |host| {
                context::add_item(host, PROJECT.to_owned(), id.to_owned(), "tabs\n".to_owned())
            })
        };
        add("notes.md").unwrap();
        add("plan.md").unwrap();
        for bad in ["a/b", "", "x\n", &"i".repeat(58)] {
            assert_eq!(
                add(bad),
                Err(Refusal::Rejected {
                    code: "context_item_id".to_owned()
                })
            );
        }
        let listed = || {
            held.call(OWNER_UI, |host| {
                context::items(host, PROJECT.to_owned(), None)
            })
            .unwrap()
        };
        let page = listed();
        assert_eq!(
            page.items
                .iter()
                .map(|item| (item.from.as_str(), item.id.as_str(), item.bytes))
                .collect::<Vec<_>>(),
            [(OWNER_UI, "notes.md", 5), (OWNER_UI, "plan.md", 5)]
        );
        let delete = || {
            held.call(OWNER_UI, |host| {
                context::delete_item(
                    host,
                    PROJECT.to_owned(),
                    OWNER_UI.to_owned(),
                    "notes.md".to_owned(),
                )
            })
        };
        assert_eq!((delete(), delete()), (Ok(true), Ok(false)));
        assert_eq!(listed().items.len(), 1);
    });
}

#[test]
fn one_item_is_read_back_only_by_its_own_project() {
    let (_temp, mut db) = store();
    request(&mut db, |held| {
        let add = |project: &str, id: &str, text: &str| {
            held.call(OWNER_UI, |host| {
                context::add_item(host, project.to_owned(), id.to_owned(), text.to_owned())
            })
            .unwrap();
        };
        let read = |project: &str, id: &str| {
            held.call(OWNER_UI, |host| {
                context::item(host, project.to_owned(), OWNER_UI.to_owned(), id.to_owned())
            })
        };
        let missing = Err(Refusal::Rejected {
            code: "context_item_missing".to_owned(),
        });
        add(PROJECT, "notes.md", "<b>tabs</b>\n");
        let found = read(PROJECT, "notes.md").unwrap();
        assert_eq!(found.chunks, ["<b>tabs</b>\n"]);
        assert!(!found.cut);
        assert_eq!(read("other", "notes.md"), missing);
        assert_eq!(read(PROJECT, "never"), missing);
        assert_eq!(
            read(PROJECT, "a/b"),
            Err(Refusal::Rejected {
                code: "context_item_id".to_owned()
            })
        );

        let long = "\u{20ac}".repeat(10_000);
        held.call("context", |host| {
            crazyagent_plugin_context::add_item(host, OWNER_UI, PROJECT, "long", &long)
        })
        .unwrap();
        let found = read(PROJECT, "long").unwrap();
        let joined = found.chunks.concat();
        assert!(found.cut);
        assert!(long.starts_with(&joined));
        assert_eq!(joined.len(), 16_383);
        assert!(found.chunks.iter().all(|chunk| chunk.len() <= 8_192));
    });
}
