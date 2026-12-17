use crate::gateway::HostRefusals;
use crate::sdk_storage::{HostLog, StorageCaps};
use bus_gateway::{AllOn, Gateway, Grants};
use kernel_common::names::ENGINE_DATABASE;
use kernel_plugin_host::generated::permissions::{BUNDLED_GRANTS, PERMISSIONS};
use kernel_plugin_host::permission::{BundledGrant, Tier as GrantTier};
use kernel_storage::namespace;
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::context::{self, Item, Source, SourceSpec};
use sdk::generated::context_rows::{self, StoredOrder, Texts};
use sdk::generated::storage;
use sdk_host::{Bound, Providers};

const CONTEXT: &str = "context";
const READER: &str = "reader";
const BARE: &str = "bare";
const NOTES: &str = "notes";
const LOGS: &str = "logs";
const LOW: &str = "low";
const PROJECT: &str = "process-1";
const OTHER: &str = "process-2";
const AT: u64 = 7;

/// The context plugin as it ships, then the callers the rows use.
fn table() -> Vec<BundledGrant> {
    let mut table: Vec<BundledGrant> = BUNDLED_GRANTS
        .iter()
        .filter(|grant| grant.plugin == CONTEXT)
        .map(|grant| BundledGrant { ..*grant })
        .collect();
    assert_eq!(table.len(), 1);
    for (plugin, tier, permissions) in [
        (BARE, GrantTier::T2, &[][..]),
        (READER, GrantTier::T1, &["context.read"][..]),
        (NOTES, GrantTier::T2, &["context.provide"][..]),
        (LOGS, GrantTier::T2, &["context.provide"][..]),
        (LOW, GrantTier::T1, &[][..]),
    ] {
        table.push(BundledGrant {
            plugin,
            tier,
            permissions,
            essential: false,
            capabilities: &[],
            subscribes: &[],
        });
    }
    table
}

/// A `context_rows` provider over two set-up projects with fixed texts.
struct Rows;

impl context_rows::Provide for Rows {
    fn texts(
        &self,
        _caller: &'static str,
        project: String,
        _agent: Option<u64>,
    ) -> Result<Texts, Refusal> {
        known(&project)?;
        Ok(Texts {
            app: vec!["App rule.\n".to_owned()],
            project: Vec::new(),
            agent: Vec::new(),
            mode: context_rows::Mode::Both,
            repeated: context_rows::Repeated::Keep,
        })
    }

    fn settings(&self, _caller: &'static str, project: String) -> Result<StoredOrder, Refusal> {
        known(&project)?;
        Ok(StoredOrder {
            order: context_rows::Order {
                mode: context_rows::Mode::Both,
                repeated: context_rows::Repeated::Keep,
                edits: context_rows::Edits::NextMessage,
                budget: crazyagent_plugin_context::BUDGET,
            },
            version: 1,
        })
    }

    fn save_settings(
        &self,
        _caller: &'static str,
        _project: String,
        _order: context_rows::Order,
        _version: Option<u64>,
    ) -> Result<(), Refusal> {
        Err(failed("rows_unused"))
    }
}

/// Refuses a project the rows did not set up. Input: the project. Output: nothing or the
/// refusal.
fn known(project: &str) -> Result<(), Refusal> {
    match project == PROJECT || project == OTHER {
        true => Ok(()),
        false => Err(rejected("context_rows_request")),
    }
}

/// A rejection with a code. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

/// A failure with a code. Input: the code. Output: the refusal.
fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

fn body(revision: u64) -> Result<String, kernel_storage::StorageError> {
    Ok(format!(
        r#"{{"cursor":{revision},"request_id":"row-{revision}","client_id":"row"}}"#
    ))
}

/// A real store in WAL mode with the namespace tables. Output: its folder and connection.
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

/// Runs the rows in one writing transaction through the real gateway, the generated serving
/// host and the host's `served()`. Input: the rows' body, given a `Rig`. Output: nothing.
fn rig(rows: impl FnOnce(&Rig<'_, '_, '_>)) {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    let log = HostLog::writing(&tx, Box::new(|_| Ok(())), body);
    let storage = StorageCaps::new(&log, AT);
    let table = table();
    let grants = Grants::from_table(&table, &PERMISSIONS).expect("the test grants build");
    rows(&Rig {
        storage: &storage,
        grants: &grants,
    });
}

/// The providers and grants one row calls through.
struct Rig<'s, 'l, 'g> {
    storage: &'s StorageCaps<'l, 's, 's>,
    grants: &'g Grants,
}

impl Rig<'_, '_, '_> {
    /// Runs one call as a plugin. Inputs: the caller and the call. Output: its result.
    fn as_plugin<T>(
        &self,
        caller: &'static str,
        call: impl FnOnce(&dyn sdk::Host) -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        let refusals = HostRefusals::new();
        let gateway = Gateway::new(self.grants, &refusals, &AllOn);
        let providers = Providers {
            context_rows: &Rows,
            storage: self.storage,
            ..Providers::NONE
        };
        let served = crate::generated_served::served::served();
        let host = Bound::serving(gateway.bind(caller), &providers, &served);
        call(&host)
    }

    /// Registers a spec as a plugin. Inputs: the caller and the spec. Output: the result.
    fn register(&self, caller: &'static str, spec: SourceSpec) -> Result<(), Refusal> {
        self.as_plugin(caller, |host| context::register_source(host, spec))
    }

    /// Searches as the reader. Inputs: the project, the query, the sources and the budget.
    /// Output: the items or the refusal.
    fn search(
        &self,
        project: &str,
        query: &str,
        sources: Vec<Source>,
        budget: u32,
    ) -> Result<Vec<Item>, Refusal> {
        self.as_plugin(READER, |host| {
            context::search(host, project.to_owned(), query.to_owned(), sources, budget)
        })
    }

    /// Every key of the context plugin's namespace. Output: the keys in order.
    fn keys(&self) -> Vec<String> {
        self.as_plugin(CONTEXT, |host| {
            let mut all = Vec::new();
            let mut after = None;
            loop {
                let page = storage::keys(host, after.clone())?;
                all.extend(page.keys.iter().cloned());
                if !page.more {
                    return Ok(all);
                }
                after = page.keys.last().cloned();
            }
        })
        .unwrap()
    }

    /// One stored value of the context plugin's namespace. Input: the key. Output: the value.
    fn stored(&self, key: &str) -> Option<Vec<u8>> {
        self.as_plugin(CONTEXT, |host| storage::get(host, key.to_owned()))
            .unwrap()
    }

    /// Puts one synthetic item as a later source's push would. Inputs: the project, the
    /// source plugin, the id, its source and text. Output: none.
    fn put_item(&self, project: &str, from: &str, id: &str, source: Source, text: &str) {
        let key = crazyagent_plugin_context::item_key(project, from, id);
        let value = crazyagent_plugin_context::item_value(source, text);
        self.as_plugin(CONTEXT, |host| storage::put(host, key, value))
            .unwrap();
    }
}

/// A spec of a given source and weight under one name. Inputs: the name, source and weight.
/// Output: the spec.
fn spec(name: &str, source: Source, weight: u16) -> SourceSpec {
    SourceSpec {
        name: name.to_owned(),
        source,
        weight,
    }
}

/// The ids of a search's items, in order. Input: the items. Output: the ids.
fn ids(items: &[Item]) -> Vec<&str> {
    items.iter().map(|item| item.id.as_str()).collect()
}

const BUDGET: u32 = crazyagent_plugin_context::BUDGET;

#[test]
fn a_t2_source_cannot_register_as_instructions() {
    rig(|rig| {
        for caller in [NOTES, LOGS] {
            assert_eq!(
                rig.register(caller, spec("mine", Source::Instructions, 0)),
                Err(rejected("context_source_reserved"))
            );
        }
        assert_eq!(rig.keys(), Vec::<String>::new());
    });
}

#[test]
fn a_project_file_cannot_raise_its_instructions_above_the_owner() {
    rig(|rig| {
        for weight in [1, u16::MAX] {
            assert_eq!(
                rig.register(NOTES, spec("notes", Source::Files, weight)),
                Err(rejected("context_source_weight"))
            );
        }
        assert_eq!(rig.keys(), Vec::<String>::new());
        rig.register(NOTES, spec("notes", Source::Files, 0))
            .unwrap();
        assert_eq!(rig.keys(), ["source/notes"]);
    });
}

#[test]
fn a_source_name_is_1_to_64_bytes() {
    rig(|rig| {
        for name in [String::new(), "n".repeat(65)] {
            assert_eq!(
                rig.register(NOTES, spec(&name, Source::Files, 0)),
                Err(rejected("context_source_name"))
            );
        }
        assert_eq!(rig.keys(), Vec::<String>::new());
        rig.register(NOTES, spec(&"n".repeat(64), Source::Files, 0))
            .unwrap();
    });
}

#[test]
fn the_registered_spec_is_keyed_by_the_gateway_caller() {
    rig(|rig| {
        rig.register(NOTES, spec("first", Source::Files, 0))
            .unwrap();
        rig.register(LOGS, spec("notes", Source::Logs, 0)).unwrap();
        let second = spec("second", Source::Memory, 0);
        rig.register(NOTES, second.clone()).unwrap();
        assert_eq!(rig.keys(), ["source/logs", "source/notes"]);
        assert_eq!(
            rig.stored("source/notes"),
            Some(crazyagent_plugin_context::spec_value(&second))
        );
    });
}

#[test]
fn a_second_caller_cannot_replace_another_callers_source() {
    rig(|rig| {
        let first = spec("notes", Source::Files, 0);
        rig.register(NOTES, first.clone()).unwrap();
        rig.register(LOGS, spec("notes", Source::Files, 0)).unwrap();
        assert_eq!(
            rig.stored("source/notes"),
            Some(crazyagent_plugin_context::spec_value(&first))
        );
        assert_eq!(rig.keys(), ["source/logs", "source/notes"]);
    });
}

#[test]
fn a_source_needs_tier_2_and_context_provide() {
    rig(|rig| {
        assert_eq!(
            rig.register(LOW, spec("low", Source::Files, 0)),
            Err(Refusal::TierTooHigh {
                capability: "context.register_source"
            })
        );
        assert_eq!(
            rig.register(BARE, spec("bare", Source::Files, 0)),
            Err(Refusal::NotGranted {
                capability: "context.register_source",
                needs: "context.provide"
            })
        );
        assert_eq!(rig.search(PROJECT, "x", Vec::new(), 1).map(|_| ()), Ok(()));
        assert!(matches!(
            rig.as_plugin(BARE, |host| context::search(
                host,
                PROJECT.to_owned(),
                "x".to_owned(),
                Vec::new(),
                1
            )),
            Err(Refusal::NotGranted {
                capability: "context.search",
                needs: "context.read"
            })
        ));
        assert_eq!(rig.keys(), Vec::<String>::new());
    });
}

#[test]
fn weight_zero_sources_are_never_bundled() {
    rig(|rig| {
        let bundle = || {
            rig.as_plugin(READER, |host| {
                context::bundle(host, PROJECT.to_owned(), 1, BUDGET)
            })
            .unwrap()
        };
        let before = bundle();
        rig.register(NOTES, spec("notes", Source::Files, 0))
            .unwrap();
        rig.put_item(PROJECT, NOTES, "a1", Source::Files, "Note rule.\n");
        let after = bundle();
        assert_eq!(after, before);
        assert!(!after.items.concat().contains("Note rule."));
        assert!(after.items.concat().contains("App rule."));
    });
}

#[test]
fn search_reads_only_the_named_project() {
    rig(|rig| {
        rig.put_item(PROJECT, NOTES, "a1", Source::Files, "tabs here\n");
        rig.put_item(OTHER, NOTES, "b1", Source::Files, "tabs there\n");
        let found = rig.search(PROJECT, "tabs", Vec::new(), BUDGET).unwrap();
        assert_eq!(ids(&found), ["a1"]);
        assert_eq!(found[0].text, "tabs here\n");
        assert_eq!(found[0].source, Source::Files);
        let found = rig.search(OTHER, "tabs", Vec::new(), BUDGET).unwrap();
        assert_eq!(ids(&found), ["b1"]);
        for unknown in ["process-9", "Not A Project"] {
            assert_eq!(
                rig.search(unknown, "tabs", Vec::new(), BUDGET),
                Err(rejected("context_rows_request"))
            );
        }
    });
}

#[test]
fn search_over_the_budget_cap_is_context_budget_over() {
    rig(|rig| {
        for budget in [BUDGET + 1, u32::MAX] {
            assert_eq!(
                rig.search("Not A Project", "x", Vec::new(), budget),
                Err(rejected("context_budget_over"))
            );
        }
    });
}

#[test]
fn an_oversize_item_is_skipped_and_the_search_goes_on() {
    rig(|rig| {
        let big = format!("tabs {}\n", "x".repeat(sdk::TEXT_BYTES_MAX));
        rig.put_item(PROJECT, NOTES, "a1", Source::Files, "tabs one\n");
        rig.put_item(PROJECT, NOTES, "a2", Source::Files, &big);
        rig.put_item(PROJECT, NOTES, "a3", Source::Files, "tabs three\n");
        let found = rig.search(PROJECT, "tabs", Vec::new(), BUDGET).unwrap();
        assert_eq!(ids(&found), ["a1", "a3"]);
    });
}

#[test]
fn search_filters_sources_ranks_and_cuts_at_the_budget() {
    rig(|rig| {
        rig.put_item(PROJECT, NOTES, "a1", Source::Files, "Tabs.\n");
        rig.put_item(PROJECT, NOTES, "a2", Source::Files, "tabs TABS tabs\n");
        rig.put_item(PROJECT, LOGS, "b1", Source::Logs, "tabs tabs\n");
        rig.put_item(PROJECT, LOGS, "b2", Source::Logs, "spaces\n");
        let all = rig.search(PROJECT, "tabs", Vec::new(), BUDGET).unwrap();
        assert_eq!(ids(&all), ["a2", "b1", "a1"]);
        assert_eq!(
            all.iter().map(|item| item.score).collect::<Vec<_>>(),
            [3, 2, 1]
        );
        let logs = rig
            .search(PROJECT, "TABS", vec![Source::Logs], BUDGET)
            .unwrap();
        assert_eq!(ids(&logs), ["b1"]);
        let first = u32::try_from("tabs TABS tabs\n".len()).unwrap();
        let cut = rig.search(PROJECT, "tabs", Vec::new(), first).unwrap();
        assert_eq!(ids(&cut), ["a2"]);
        let none = rig.search(PROJECT, "tabs", Vec::new(), first - 1).unwrap();
        assert_eq!(ids(&none), Vec::<&str>::new());
    });
}

#[test]
fn a_search_returns_at_most_the_list_bound_in_order() {
    rig(|rig| {
        for n in 0..=sdk::LIST_ITEMS_MAX {
            rig.put_item(PROJECT, NOTES, &format!("i{n:02}"), Source::Files, "tabs\n");
        }
        let found = rig.search(PROJECT, "tabs", Vec::new(), BUDGET).unwrap();
        let want: Vec<String> = (0..sdk::LIST_ITEMS_MAX)
            .map(|n| format!("i{n:02}"))
            .collect();
        assert_eq!(
            ids(&found),
            want.iter().map(String::as_str).collect::<Vec<_>>()
        );
    });
}

#[test]
fn a_search_never_names_the_source_plugin() {
    rig(|rig| {
        rig.put_item(PROJECT, NOTES, "a1", Source::Files, "tabs\n");
        let found = rig.search(PROJECT, "tabs", Vec::new(), BUDGET).unwrap();
        assert_eq!(ids(&found), ["a1"]);
        assert!(!format!("{found:?}").contains(NOTES));
    });
}

#[test]
fn a_truncated_record_is_context_record_invalid() {
    rig(|rig| {
        let whole = crazyagent_plugin_context::item_value(Source::Files, "tabs\n");
        let mut unknown = whole.clone();
        unknown[0] = u8::MAX;
        for value in [Vec::new(), whole[..1].to_vec(), unknown] {
            let key = crazyagent_plugin_context::item_key(PROJECT, NOTES, "a1");
            rig.as_plugin(CONTEXT, |host| storage::put(host, key, value))
                .unwrap();
            assert_eq!(
                rig.search(PROJECT, "tabs", Vec::new(), BUDGET),
                Err(failed("context_record_invalid"))
            );
        }
    });
}
