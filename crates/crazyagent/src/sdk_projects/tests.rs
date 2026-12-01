use super::{Kept, ListEntry, PAGE_JSON_MAX, PROJECTS_PLUGIN, RowsProvider, page_with, rows};
use crate::engine::EngineError;
use crate::engine::owner::OwnerSummary;
use crate::protocol::{ProjectId, ProjectSpec, RequestId, StoredProject};
use crate::sdk_slice::{EngineRefusals, bundled_grants};
use bus_gateway::{AllOn, Switches};
use crazyagent_plugin_projects as projects;
use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::project_rows::{self, ProjectRow, Provide, RowsPage};

/// An in-memory store with every table the engine opens and the test host's owner tables.
/// Output: the connection.
fn engine_store() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    crate::storage::initialize_authority_schemas(&db).unwrap();
    crate::state_log::fence::seed(&db);
    db
}

/// The stored body of one project. Input: its id, name and repository count. Output: the
/// JSON the engine writes.
fn body(id: &str, name: &str, repositories: usize) -> String {
    serde_json::to_string(&StoredProject {
        project_id: ProjectId::new(id).unwrap(),
        spec: ProjectSpec {
            name: name.to_owned(),
            repositories: (0..repositories).map(|n| format!("/r/{n}")).collect(),
        },
    })
    .unwrap()
}

/// Stores one project row as given. Input: the store, the row id and its body.
fn put(db: &Connection, id: &str, body: &str) {
    db.execute("INSERT INTO projects(id, body) VALUES (?1, ?2)", [id, body])
        .unwrap();
}

/// Reads one page in a fresh transaction. Input: the store, the id to read past and the
/// limit. Output: the page or its error.
fn read(db: &mut Connection, after: &str, limit: u16) -> Result<Kept, EngineError> {
    let tx = db.transaction().unwrap();
    rows(&tx, after, limit)
}

/// The SDK row of one project. Input: its id, name and count. Output: the row.
fn row(id: &str, name: &str, repository_count: u16) -> ProjectRow {
    ProjectRow {
        id: id.to_owned(),
        name: name.to_owned(),
        repository_count,
    }
}

/// The engine item of one project. Input: its id, name and count. Output: the item.
fn item(id: &str, name: &str, repository_count: usize) -> OwnerSummary {
    OwnerSummary::Project {
        project_id: ProjectId::new(id).unwrap(),
        name: name.to_owned(),
        repository_count,
    }
}

/// Two pages over three projects hold the same items, counts, order and `more` the owner
/// page read gave, and the SDK rows carry the same values.
#[test]
fn rows_page_is_the_2_4_4_projects_page() {
    let mut db = engine_store();
    put(&db, "alpha", &body("alpha", "Alpha", 0));
    put(&db, "beta", &body("beta", "Beta", 1));
    put(&db, "gamma", &body("gamma", "Gamma", 64));

    let first = read(&mut db, "", 2).unwrap();
    assert_eq!(
        first.items,
        vec![item("alpha", "Alpha", 0), item("beta", "Beta", 1)]
    );
    assert_eq!(
        first.page.rows,
        vec![row("alpha", "Alpha", 0), row("beta", "Beta", 1)]
    );
    assert!(first.page.more);

    let last = read(&mut db, "beta", 2).unwrap();
    assert_eq!(last.items, vec![item("gamma", "Gamma", 64)]);
    assert_eq!(last.page.rows, vec![row("gamma", "Gamma", 64)]);
    assert!(!last.page.more);
}

/// Each bad row fails the page with the code or text the owner page read gave, in its
/// order: the SQL bounds, the id check, the parse, then the invalid checks.
#[test]
fn rows_page_refuses_a_bad_row_like_2_4_4() {
    let not_json = "not json";
    let bad_identity = r#"{"project_id":"a/b","spec":{"name":"n","repositories":[]}}"#;
    let cases: Vec<(String, String, String)> = vec![
        (
            "a".repeat(129),
            body("x", "n", 0),
            "owner_row_bounds".to_owned(),
        ),
        (
            "big".to_owned(),
            body("big", &"n".repeat(70_000), 0),
            "owner_row_bounds".to_owned(),
        ),
        (
            "one".to_owned(),
            body("two", "n", 0),
            "owner_row_invalid".to_owned(),
        ),
        (
            "long".to_owned(),
            body("long", &"n".repeat(257), 0),
            "owner_row_invalid".to_owned(),
        ),
        (
            "many".to_owned(),
            body("many", "n", 65),
            "owner_row_invalid".to_owned(),
        ),
        (
            "junk".to_owned(),
            not_json.to_owned(),
            serde_json::from_str::<StoredProject>(not_json)
                .unwrap_err()
                .to_string(),
        ),
        (
            "a/b".to_owned(),
            body("x", "n", 0),
            RequestId::new("a/b").unwrap_err().to_string(),
        ),
        (
            "bad".to_owned(),
            bad_identity.to_owned(),
            serde_json::from_str::<StoredProject>(bad_identity)
                .unwrap_err()
                .to_string(),
        ),
    ];
    for (id, stored, expected) in cases {
        let mut db = engine_store();
        put(&db, &id, &stored);
        match read(&mut db, "", 32) {
            Err(EngineError(code)) => assert_eq!(code, expected, "row {id}"),
            Ok(kept) => panic!("row {id} read as {kept:?}"),
        }
    }
}

/// The row past the limit is only probed: an oversized second row neither fails the page
/// nor is parsed, and the page says more rows follow.
#[test]
fn rows_page_parses_only_rows_before_the_cut() {
    let mut db = engine_store();
    put(&db, "a", &body("a", "A", 0));
    put(&db, "b", &body("b", &"n".repeat(70_000), 0));

    let kept = read(&mut db, "", 1).unwrap();
    assert_eq!(kept.page.rows, vec![row("a", "A", 0)]);
    assert!(kept.page.more);
}

/// A full page of the largest items serializes to exactly `PAGE_JSON_MAX` bytes, so the
/// const bound under the frame cut holds for every page this read returns.
#[test]
fn worst_projects_page_fits_the_frame() {
    let worst: Vec<OwnerSummary> = (0..32)
        .map(|_| OwnerSummary::Project {
            project_id: ProjectId::new("a".repeat(128)).unwrap(),
            name: "\u{1}".repeat(256),
            repository_count: 64,
        })
        .collect();
    assert_eq!(serde_json::to_vec(&worst).unwrap().len(), PAGE_JSON_MAX);
}

/// Only the bundled projects plugin holds the projects read.
#[test]
fn only_the_projects_plugin_holds_project_rows_read() {
    let holders: Vec<&str> = BUNDLED_GRANTS
        .iter()
        .filter(|grant| grant.permissions.contains(&"project_rows.read"))
        .map(|grant| grant.plugin)
        .collect();
    assert_eq!(holders, ["projects"]);
}

/// Switches with only the projects plugin turned off.
struct ProjectsOff;

impl Switches for ProjectsOff {
    fn is_on(&self, plugin: &str) -> bool {
        plugin != PROJECTS_PLUGIN
    }
}

/// A list entry that calls the projects read twice for one page. Inputs: as the plugin's
/// list. Output: the second page.
fn twice(host: &dyn sdk::Host, after: Option<String>, limit: u16) -> Result<RowsPage, Refusal> {
    project_rows::page(host, after.clone(), limit)?;
    project_rows::page(host, after, limit)
}

/// A list entry that reads past `z` in place of the page it was asked for. Inputs: as the
/// plugin's list. Output: the page it read.
fn substituted_after(
    host: &dyn sdk::Host,
    _: Option<String>,
    limit: u16,
) -> Result<RowsPage, Refusal> {
    project_rows::page(host, Some("z".to_owned()), limit)
}

/// A list entry that reads one row in place of the limit it was asked for. Inputs: as the
/// plugin's list. Output: the page it read.
fn substituted_limit(
    host: &dyn sdk::Host,
    after: Option<String>,
    _: u16,
) -> Result<RowsPage, Refusal> {
    project_rows::page(host, after, 1)
}

/// Reads one page through a plugin entry with the bundled grants in a fresh transaction.
/// Inputs: the store, the entry, the switches, the sink, the id to read past and the limit.
/// Output: the page or its error.
fn through(
    db: &mut Connection,
    entry: ListEntry,
    switches: &dyn Switches,
    refusals: &EngineRefusals,
    after: &str,
    limit: u16,
) -> Result<Kept, EngineError> {
    let tx = db.transaction().unwrap();
    page_with(
        entry,
        bundled_grants(),
        switches,
        refusals,
        &tx,
        after,
        limit,
    )
}

/// The error code of a read that must fail. Input: the read. Output: the code.
fn code(read: Result<Kept, EngineError>) -> String {
    match read {
        Err(EngineError(code)) => code,
        Ok(kept) => panic!("read as {kept:?}"),
    }
}

/// The page the bundled projects plugin returns through the gateway holds the same engine
/// items and SDK rows as the direct read, and an entry that calls the read twice for one
/// page is invalid.
#[test]
fn page_through_the_plugin_equals_the_direct_rows() {
    let mut db = engine_store();
    put(&db, "alpha", &body("alpha", "Alpha", 0));
    put(&db, "beta", &body("beta", "Beta", 1));
    put(&db, "gamma", &body("gamma", "Gamma", 64));
    for after in ["", "beta"] {
        let direct = read(&mut db, after, 2).unwrap();
        let served = through(
            &mut db,
            projects::list,
            &AllOn,
            &EngineRefusals::new(),
            after,
            2,
        )
        .unwrap();
        assert_eq!(served.items, direct.items, "after {after:?}");
        assert_eq!(served.page, direct.page, "after {after:?}");
    }
    assert_eq!(
        code(through(
            &mut db,
            twice,
            &AllOn,
            &EngineRefusals::new(),
            "",
            2
        )),
        "plugin_call_invalid"
    );
}

/// A page size outside 1 to 32 never reaches the store through the plugin: its own check
/// refuses, so no call is admitted and the page is invalid. The direct read answers the
/// owner page code for the same sizes.
#[test]
fn page_refuses_a_bad_limit_with_the_2_4_4_code() {
    let mut db = engine_store();
    put(&db, "alpha", &body("alpha", "Alpha", 0));
    for limit in [0, 33] {
        assert_eq!(code(read(&mut db, "", limit)), "owner_page_limit");
        assert_eq!(
            code(through(
                &mut db,
                projects::list,
                &AllOn,
                &EngineRefusals::new(),
                "",
                limit
            )),
            "plugin_call_invalid",
            "limit {limit}"
        );
    }
}

/// With the projects plugin turned off the page is refused, the refusal is counted, and
/// nothing is queued for the log.
#[test]
fn a_turned_off_projects_plugin_refuses_the_page_and_queues_nothing() {
    let mut db = engine_store();
    put(&db, "alpha", &body("alpha", "Alpha", 0));
    let refusals = EngineRefusals::new();
    assert_eq!(
        code(through(
            &mut db,
            projects::list,
            &ProjectsOff,
            &refusals,
            "",
            16
        )),
        "plugin_call_refused"
    );
    assert_eq!(refusals.count(PROJECTS_PLUGIN), 1);
    assert_eq!(refusals.pending_len(), 0);
}

/// The provider answers only the projects plugin: another caller is refused before any
/// read and is not counted, and the projects plugin gets the page.
#[test]
fn rows_provider_refuses_any_caller_but_projects() {
    let mut db = engine_store();
    put(&db, "alpha", &body("alpha", "Alpha", 0));
    let tx = db.transaction().unwrap();
    let provider = RowsProvider::new(&tx, "", 16);
    assert_eq!(
        provider.page("agent-quit", None, 16),
        Err(Refusal::Rejected {
            code: "project_rows_caller".to_owned()
        })
    );
    assert_eq!(provider.calls.get(), 0);
    let served = provider.page(PROJECTS_PLUGIN, None, 16).unwrap();
    assert_eq!(served.rows, vec![row("alpha", "Alpha", 0)]);
    assert!(!served.more);
    assert_eq!(provider.calls.get(), 1);
}

/// A plugin that reads another cursor or limit than the engine asked for gets no page:
/// the read is invalid, never the substituted page.
#[test]
fn a_plugin_that_reads_another_page_is_invalid() {
    let mut db = engine_store();
    put(&db, "alpha", &body("alpha", "Alpha", 0));
    put(&db, "beta", &body("beta", "Beta", 1));
    for entry in [substituted_after as ListEntry, substituted_limit] {
        assert_eq!(
            code(through(
                &mut db,
                entry,
                &AllOn,
                &EngineRefusals::new(),
                "",
                32
            )),
            "plugin_call_invalid"
        );
    }
    let tx = db.transaction().unwrap();
    let provider = RowsProvider::new(&tx, "", 32);
    assert_eq!(
        provider.page(PROJECTS_PLUGIN, Some("z".to_owned()), 32),
        Err(Refusal::Rejected {
            code: "project_rows_request".to_owned()
        })
    );
    assert_eq!(
        provider.page(PROJECTS_PLUGIN, None, 1),
        Err(Refusal::Rejected {
            code: "project_rows_request".to_owned()
        })
    );
    assert_eq!(provider.calls.get(), 0);
}

/// The page read with its limit bound per call, as the engine read it before the limit
/// became a fixed cap: the reference the capped read must equal.
const BOUND_SQL: &str = "SELECT CASE WHEN length(id)<=128 THEN id END,CASE WHEN length(CAST(body AS BLOB))<=65536 THEN body END FROM projects WHERE id>?1 ORDER BY id LIMIT ?2";

/// The page a fresh, uncached statement gives for the same arguments: the rows past
/// `after`, at most `limit`, and whether one more exists. Inputs: the transaction, the id
/// to read past and the limit. Output: the expected engine items and SDK page.
fn fresh(tx: &rusqlite::Transaction<'_>, after: &str, limit: u16) -> (Vec<OwnerSummary>, RowsPage) {
    let mut stmt = tx.prepare(BOUND_SQL).unwrap();
    let found: Vec<(String, String)> = stmt
        .query_map(rusqlite::params![after, i64::from(limit) + 1], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let more = found.len() > usize::from(limit);
    let kept = &found[..found.len().min(usize::from(limit))];
    let mut items = Vec::new();
    let mut rows = Vec::new();
    for (id, body) in kept {
        let p: StoredProject = serde_json::from_str(body).unwrap();
        let count = p.spec.repositories.len();
        items.push(item(id, &p.spec.name, count));
        rows.push(row(id, &p.spec.name, u16::try_from(count).unwrap()));
    }
    (items, RowsPage { rows, more })
}

/// On one transaction, page reads with changing arguments each give exactly the page a
/// fresh statement gives: no stale binding and no unreset statement carries over between
/// calls.
#[test]
fn the_cached_page_read_rebinds_each_call() {
    let mut db = engine_store();
    for (n, id) in ["alpha", "beta", "gamma"].iter().enumerate() {
        put(&db, id, &body(id, &format!("Project {id}"), n + 1));
    }
    let tx = db.transaction().unwrap();
    let first = rows(&tx, "", 1).unwrap();
    assert_eq!(first.page.rows.len(), 1);
    let after_first = first.page.rows[0].id.clone();
    for (after, limit) in [("", 1), (after_first.as_str(), 2), ("", 32), ("", 1)] {
        let got = rows(&tx, after, limit).unwrap();
        let (items, page) = fresh(&tx, after, limit);
        assert!(!page.rows.is_empty());
        assert_eq!(got.items, items, "items after {after:?} limit {limit}");
        assert_eq!(got.page, page, "page after {after:?} limit {limit}");
    }
}

/// The cached page read compiles once: across calls at limits 1, 2, 16 and 32 on one
/// transaction, SQLite never re-prepares the statement, so each call pays no SQL compile.
#[test]
fn the_cached_page_read_never_recompiles() {
    let mut db = engine_store();
    for n in 0..40 {
        let id = format!("p{n:02}");
        put(&db, &id, &body(&id, &format!("Project {n}"), 1));
    }
    let tx = db.transaction().unwrap();
    rows(&tx, "", 1).unwrap();
    let recompiles = |tx: &rusqlite::Transaction<'_>| {
        tx.prepare_cached(super::SQL)
            .unwrap()
            .get_status(rusqlite::StatementStatus::RePrepare)
    };
    let start = recompiles(&tx);
    for (call, limit) in [1, 2, 16, 32].into_iter().cycle().take(10).enumerate() {
        assert_eq!(
            rows(&tx, "", limit).unwrap().items.len(),
            usize::from(limit)
        );
        let now = recompiles(&tx);
        assert_eq!(
            now,
            start,
            "call {call} limit {limit}: {} re-prepares",
            now - start
        );
    }
}

/// The page read walks the `id` primary key index on the engine's own schema and never
/// sorts, so a page reads at most one row past its limit.
#[test]
fn the_page_read_walks_the_id_index() {
    let db = engine_store();
    let mut stmt = db
        .prepare(&format!("EXPLAIN QUERY PLAN {}", super::SQL))
        .unwrap();
    let mut found = stmt.raw_query();
    let mut plan = Vec::new();
    while let Some(row) = found.next().unwrap() {
        plan.push(row.get::<_, String>(3).unwrap());
    }
    assert!(
        plan.iter().all(|step| !step.contains("TEMP B-TREE")),
        "{plan:?}"
    );
    assert_eq!(
        plan,
        ["SEARCH projects USING INDEX sqlite_autoindex_projects_1 (id>?)"]
    );
}

/// Over 200 projects, a capped page read at limits 1, 16 and 32 gives exactly the rows and
/// `more` a read with the limit bound gives, and SQLite never scans the table: no full
/// scan step, and the statement's VM steps grow by the same amount for every extra row.
#[test]
fn the_capped_page_read_equals_a_bound_limit_read() {
    let mut db = engine_store();
    for n in 0..200 {
        let id = format!("p{n:03}");
        put(&db, &id, &body(&id, &format!("Project {n}"), n % 3));
    }
    let tx = db.transaction().unwrap();
    let counters = |tx: &rusqlite::Transaction<'_>| {
        let stmt = tx.prepare_cached(super::SQL).unwrap();
        (
            stmt.get_status(rusqlite::StatementStatus::FullscanStep),
            stmt.get_status(rusqlite::StatementStatus::VmStep),
        )
    };
    rows(&tx, "", 1).unwrap();
    let mut steps = Vec::new();
    for limit in [1_u16, 16, 32] {
        for after in ["", "p100", "p190"] {
            let (scan0, vm0) = counters(&tx);
            let got = rows(&tx, after, limit).unwrap();
            let (scan1, vm1) = counters(&tx);
            let (items, page) = fresh(&tx, after, limit);
            assert_eq!(got.items, items, "items after {after:?} limit {limit}");
            assert_eq!(got.page, page, "page after {after:?} limit {limit}");
            assert_eq!(scan1, scan0, "full scan after {after:?} limit {limit}");
            if after.is_empty() {
                steps.push(vm1 - vm0);
            }
        }
    }
    assert_eq!(steps.len(), 3);
    assert!(steps[0] < steps[1] && steps[1] < steps[2], "{steps:?}");
    assert_eq!(
        (steps[1] - steps[0]) * 16,
        (steps[2] - steps[1]) * 15,
        "{steps:?}"
    );
}

/// Every logged kind, in seq order, none when the store has no log yet. Input: the store.
/// Output: the kinds.
fn logged_kinds(db: &Connection) -> Vec<String> {
    let exists: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='state_log')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    if !exists {
        return Vec::new();
    }
    db.prepare("SELECT kind FROM state_log ORDER BY seq")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Both engine gateways carry the engine's emit sink, and no bundled plugin emits on base:
/// a projects page read through its plugin logs nothing, and a quit save through its plugin
/// logs only the owner's own quit event, no plugin kind.
#[test]
fn the_engine_gateways_carry_the_engine_sink_and_append_nothing_on_base() {
    let mut db = engine_store();
    put(&db, "p1", &body("p1", "One", 1));
    let tx = db.transaction().unwrap();
    let page = page_with(
        projects::list,
        bundled_grants(),
        &AllOn,
        &EngineRefusals::new(),
        &tx,
        "",
        10,
    )
    .unwrap();
    assert_eq!(page.page.rows.len(), 1);
    tx.commit().unwrap();
    assert!(logged_kinds(&db).is_empty());

    let tx = db.transaction().unwrap();
    let revision: i64 = tx
        .query_row("SELECT revision FROM state WHERE id=1", [], |row| {
            row.get(0)
        })
        .unwrap();
    let settings = crate::quit_settings::QuitSettings {
        on_quit: crate::quit_settings::OnQuit::Stop,
        left_running: crate::quit_settings::LeftRunning::Never,
        hours: 12,
    };
    let saved = crate::sdk_slice::save_quit_with(
        crazyagent_plugin_agent_quit::save,
        bundled_grants(),
        &AllOn,
        &EngineRefusals::new(),
        &tx,
        u64::try_from(revision).unwrap(),
        &settings,
    );
    assert_eq!(saved.unwrap(), crate::protocol::Outcome::Applied);
    tx.commit().unwrap();
    let kinds = logged_kinds(&db);
    assert_eq!(kinds.len(), 1);
    assert!(!kinds[0].starts_with("plugin."), "{kinds:?}");
}
