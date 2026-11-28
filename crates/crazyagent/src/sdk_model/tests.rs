use super::{MODEL_ACCESS_PLUGIN, RowsProvider};
use crate::accounts::{AccountDetails, Provider};
use crate::config::{
    AccountPool, ModelAccess, ModelAuthentication, ModelConnection, ModelEndpoint, ModelReference,
};
use crate::engine::owner::Admission;
use crate::generated_served::served::served;
use crate::protocol::CredentialRef;
use crate::sdk_slice::EngineRefusals;
use bus_gateway::{AllOn, Gateway, Grants};
use kernel_plugin_host::generated::permissions::{BUNDLED_GRANTS, PERMISSIONS};
use kernel_plugin_host::permission::{BundledGrant, Tier};
use rusqlite::{Connection, Transaction};
use sdk::Refusal;
use sdk::generated::model::{self, AccountPage, Pick, Usage};
use sdk::generated::model_rows::{self, AccountRow};
use sdk_host::{Bound, Providers};

/// The test plugin that holds `model.read` and `model.pick`.
const READER: &str = "ctx";

/// The T2 test plugin that holds `model.pick` only.
const PICKER: &str = "harness";

/// The test plugin that holds no permission.
const BARE: &str = "bare";

/// The project every row's pool serves.
const PROJECT: &str = "project-a";

/// The clock every row reads at.
const NOW_MS: i64 = 1_800_000_000_000;

/// The grants the rows read under: model access as it ships, a reader, a T2 picker and
/// a plugin holding nothing.
const TABLE: [BundledGrant; 4] = [
    BundledGrant {
        plugin: BARE,
        tier: Tier::T1,
        permissions: &[],
        essential: false,
        capabilities: &[],
    },
    BundledGrant {
        plugin: READER,
        tier: Tier::T1,
        permissions: &["model.read", "model.pick"],
        essential: false,
        capabilities: &[],
    },
    BundledGrant {
        plugin: PICKER,
        tier: Tier::T2,
        permissions: &["model.pick"],
        essential: false,
        capabilities: &[],
    },
    BundledGrant {
        plugin: MODEL_ACCESS_PLUGIN,
        tier: Tier::T1,
        permissions: &["model_rows.read"],
        essential: true,
        capabilities: &["model"],
    },
];

/// A credential reference. Input: the text. Output: the reference.
fn reference(value: &str) -> CredentialRef {
    CredentialRef::new(value).unwrap()
}

/// A keyless local endpoint connection the `rcli` harness runs on. Input: the id. Output:
/// the connection.
fn endpoint(id: &str) -> ModelConnection {
    ModelConnection {
        id: reference(id),
        provider: reference("openai-compatible"),
        harness: reference("rcli"),
        protocol: reference("openai-chat"),
        account_ref: reference("local-account"),
        endpoint: ModelEndpoint::Http {
            url: "http://127.0.0.1:11434/v1".into(),
        },
        model: ModelReference {
            id: format!("model-{id}"),
            author: reference("openai-compatible"),
        },
        auth: ModelAuthentication::None {},
    }
}

/// A catalog of `size` endpoint connections in one pool serving [`PROJECT`]. Input: the
/// size. Output: the catalog.
fn access(size: usize) -> ModelAccess {
    let connections: Vec<ModelConnection> = (0..size)
        .map(|at| endpoint(&format!("account-{at}")))
        .collect();
    ModelAccess {
        accounts: vec![reference("local-account")],
        pools: vec![AccountPool {
            id: reference("pool-a"),
            name: None,
            members: connections.iter().map(|c| c.id.clone()).collect(),
            projects: vec![reference(PROJECT)],
            roles: Vec::new(),
            fallback_allowed: false,
            provider_quota_policy: Default::default(),
        }],
        connections,
    }
}

/// An in-memory store with the engine's schema and every connection of `access`
/// registered in catalog order, so account `at` holds seq `at + 1`. Input: the catalog.
/// Output: the connection.
fn store(access: &ModelAccess) -> Connection {
    let db = Connection::open_in_memory().unwrap();
    crate::storage::initialize_authority_schemas(&db).unwrap();
    crate::state_log::fence::seed(&db);
    for connection in &access.connections {
        let body = serde_json::to_vec(&serde_json::json!({
            "connection": connection,
            "details": AccountDetails {
                name: format!("Name {}", connection.id.as_str()),
                provider: Provider::OpenaiCompatible,
            },
        }))
        .unwrap();
        db.execute(
            "INSERT INTO accounts(id, body) VALUES (?1, ?2)",
            rusqlite::params![connection.id.as_str(), body],
        )
        .unwrap();
    }
    db
}

/// The owner admission the rows read under.
fn admission() -> Admission {
    Admission {
        db_instance: "db-a".into(),
        engine_epoch: "epoch-a".into(),
        owner_id: "owner-a".into(),
        owner_epoch: 1,
    }
}

/// The serving host one test plugin calls the SDK with: the real gateway over
/// [`TABLE`], the generated serving host and the engine's `served()`. Inputs: the
/// transaction, the `model_rows` provider and the calling plugin, then the call to make.
/// Output: what the call returns.
fn call<T>(
    tx: &Transaction<'_>,
    rows: &dyn model_rows::Provide,
    caller: &'static str,
    run: impl FnOnce(&dyn sdk::Host) -> T,
) -> T {
    let grants = Grants::from_table(&TABLE, &PERMISSIONS).expect("the test grants build");
    let refusals = EngineRefusals::new();
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let editor = crate::sdk_editor::EditorCaps::unregistered(tx);
    let providers = Providers {
        editor: &editor,
        model_rows: rows,
        net: &crate::security_caps::Absent,
        process: &crate::sdk_install::InstallCaps::UNREGISTERED,
        project_rows: &crate::security_caps::Absent,
        sandbox: &crate::security_caps::Absent,
        secrets: &crate::security_caps::Absent,
        settings: &crate::security_caps::Absent,
        service: &crate::security_caps::Absent,
        update: &crate::security_caps::Absent,
    };
    let served = served();
    let host = Bound::serving(gateway.bind(caller), &providers, &served);
    run(&host)
}

/// The serving host the engine builds runs a call under the shipped grants and sink: a
/// bundled plugin that holds no `model.*` permission is refused `model.accounts`, the
/// shipped sink records the refusal, and the `model_rows` provider reads nothing.
#[test]
fn the_serving_host_refuses_a_bundled_plugin_without_model_read() {
    let catalog = access(2);
    let mut db = store(&catalog);
    let tx = db.transaction().unwrap();
    let (owner, root) = (admission(), tempfile::tempdir().unwrap());
    assert!(BUNDLED_GRANTS.iter().any(
        |grant| grant.plugin == "agent-quit" && !grant.permissions.contains(&"model.read")
    ));
    let sink = crate::sdk_slice::engine_refusals();
    let before = sink.count("agent-quit");
    let refused = super::serving(
        &tx,
        &catalog,
        &owner,
        root.path(),
        NOW_MS,
        "agent-quit",
        |host| model::accounts(host, None, 8),
    );
    assert!(
        matches!(refused, Err(Refusal::NotGranted { .. })),
        "{refused:?}"
    );
    assert!(sink.count("agent-quit") > before);
    let provider = RowsProvider::new(&tx, &catalog, &owner, root.path(), NOW_MS);
    let again = super::serving_with(&tx, &provider, "agent-quit", |host| {
        model::accounts(host, None, 8)
    });
    assert!(
        matches!(again, Err(Refusal::NotGranted { .. })),
        "{again:?}"
    );
    assert_eq!(provider.calls(), 0);
}

/// A plugin without `model.read` is refused `model.accounts` by the gateway, and no
/// stored row is read for it.
#[test]
fn a_plugin_without_model_read_is_refused_model_accounts() {
    let catalog = access(2);
    let mut db = store(&catalog);
    let tx = db.transaction().unwrap();
    let (owner, root) = (admission(), tempfile::tempdir().unwrap());
    let provider = RowsProvider::new(&tx, &catalog, &owner, root.path(), NOW_MS);
    let refused = call(&tx, &provider, BARE, |host| model::accounts(host, None, 8));
    assert!(
        matches!(refused, Err(Refusal::NotGranted { .. })),
        "{refused:?}"
    );
    assert_eq!(provider.calls(), 0);
}

/// A T2 plugin holding `model.pick` reaches the served pick, and a plugin without the
/// grant is refused before model access reads anything.
#[test]
fn a_t2_plugin_may_call_model_pick_and_a_plugin_without_the_grant_is_refused() {
    let catalog = access(2);
    let mut db = store(&catalog);
    let tx = db.transaction().unwrap();
    let (owner, root) = (admission(), tempfile::tempdir().unwrap());
    let provider = RowsProvider::new(&tx, &catalog, &owner, root.path(), NOW_MS);
    let ask = |host: &dyn sdk::Host| {
        model::pick(
            host,
            "rcli".into(),
            None,
            Some(PROJECT.into()),
            "task".into(),
        )
    };
    let refused = call(&tx, &provider, BARE, ask);
    assert!(
        matches!(refused, Err(Refusal::NotGranted { .. })),
        "{refused:?}"
    );
    assert_eq!(provider.calls(), 0);
    let picked = call(&tx, &provider, PICKER, ask).unwrap();
    assert_eq!(
        picked,
        Pick {
            account: 1,
            model: "model-account-0".into(),
        }
    );
    assert_eq!(provider.calls(), 1);
}

/// `model_rows.read` is held by model access alone among the bundled plugins, and a
/// plugin calling `model_rows.*` itself is refused, as is any caller but model access at
/// the provider.
#[test]
fn model_rows_is_granted_to_model_access_only() {
    let holders: Vec<&str> = BUNDLED_GRANTS
        .iter()
        .filter(|grant| grant.permissions.contains(&"model_rows.read"))
        .map(|grant| grant.plugin)
        .collect();
    assert_eq!(holders, [MODEL_ACCESS_PLUGIN]);
    let catalog = access(1);
    let mut db = store(&catalog);
    let tx = db.transaction().unwrap();
    let (owner, root) = (admission(), tempfile::tempdir().unwrap());
    let provider = RowsProvider::new(&tx, &catalog, &owner, root.path(), NOW_MS);
    let direct = call(&tx, &provider, READER, |host| {
        model_rows::accounts(host, None, 8)
    });
    assert!(
        matches!(direct, Err(Refusal::NotGranted { .. })),
        "{direct:?}"
    );
    let refused = model_rows::Provide::accounts(&provider, READER, None, 8);
    assert_eq!(
        refused,
        Err(Refusal::Rejected {
            code: "model_rows_caller".into()
        })
    );
    assert_eq!(provider.calls(), 0);
}

/// The bus account pages walk every registered account in seq order, each page bounded
/// by its limit and past its cursor, and a limit outside 1 to 32 is refused before any
/// read.
#[test]
fn the_bus_accounts_page_every_registered_account_in_seq_order() {
    let catalog = access(5);
    let mut db = store(&catalog);
    let tx = db.transaction().unwrap();
    let (owner, root) = (admission(), tempfile::tempdir().unwrap());
    let provider = RowsProvider::new(&tx, &catalog, &owner, root.path(), NOW_MS);
    for limit in [0, 33] {
        let refused = call(&tx, &provider, READER, |host| {
            model::accounts(host, None, limit)
        });
        assert!(refused.is_err());
    }
    assert_eq!(provider.calls(), 0);
    let mut seen = Vec::new();
    let mut after = None;
    loop {
        let page: AccountPage = call(&tx, &provider, READER, |host| {
            model::accounts(host, after, 2)
        })
        .unwrap();
        assert!(page.items.len() <= 2);
        seen.extend(page.items.iter().map(|item| (item.id, item.label.clone())));
        after = page.items.last().map(|item| item.id);
        if !page.more {
            break;
        }
    }
    let expected: Vec<(u64, String)> = (0..5)
        .map(|at| (at + 1, format!("Name account-{at}")))
        .collect();
    assert_eq!(seen, expected);
}

/// An account row carries the seq, the id, the provider, the name, the sign-in state,
/// the plan and the stored limits, and nothing else: no key, profile ref or URL crosses.
#[test]
fn an_account_row_holds_no_key_profile_or_url() {
    let row = AccountRow {
        seq: 1,
        id: "account-0".into(),
        provider: "openai-compatible".into(),
        name: "Name".into(),
        signed_in: true,
        reserve_percent: 0,
        pin: None,
        limits: None,
    };
    let fields = serde_json::to_value(&row).unwrap();
    let names: Vec<&str> = fields
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        names,
        [
            "id",
            "limits",
            "name",
            "pin",
            "provider",
            "reserve_percent",
            "seq",
            "signed_in"
        ]
    );
}

/// Choice and pick refuse a call with no project before any stored read.
#[test]
fn a_pick_with_no_project_reads_nothing() {
    let catalog = access(2);
    let mut db = store(&catalog);
    let tx = db.transaction().unwrap();
    let (owner, root) = (admission(), tempfile::tempdir().unwrap());
    let provider = RowsProvider::new(&tx, &catalog, &owner, root.path(), NOW_MS);
    let refused = call(&tx, &provider, READER, |host| {
        model::pick(host, "rcli".into(), None, None, "task".into())
    });
    assert_eq!(
        refused,
        Err(Refusal::Rejected {
            code: "model_pick_project".into()
        })
    );
    assert_eq!(provider.calls(), 0);
    let direct = model_rows::Provide::choice(&provider, MODEL_ACCESS_PLUGIN, "rcli".into(), None);
    assert_eq!(
        direct,
        Err(Refusal::Rejected {
            code: "model_rows_project".into()
        })
    );
}

/// The bus pick reads stored state only: work running on the first account in the
/// runtime never moves it, since the choice rows carry no live load, so the bus pick is
/// the order's first unpaused account with no load and no running work.
#[test]
fn the_bus_pick_never_claims_live_workers() {
    let catalog = access(3);
    let mut db = store(&catalog);
    let tx = db.transaction().unwrap();
    let (owner, root) = (admission(), tempfile::tempdir().unwrap());
    let provider = RowsProvider::new(&tx, &catalog, &owner, root.path(), NOW_MS);
    let rows = model_rows::Provide::choice(
        &provider,
        MODEL_ACCESS_PLUGIN,
        "rcli".into(),
        Some(PROJECT.into()),
    )
    .unwrap();
    assert_eq!(rows.candidates.len(), 3);
    let first = crazyagent_plugin_model_access::serve::first(
        crazyagent_plugin_model_access::order::Strategy::Balanced,
        NOW_MS,
        &rows.candidates,
    );
    let candidates: Vec<crate::scheduling::Candidate> = catalog
        .connections
        .iter()
        .map(|c| crate::scheduling::Candidate {
            connection: c.id.clone(),
            load: 0,
            current: false,
        })
        .collect();
    let choice = crate::scheduling::Choice::read(
        &tx,
        &catalog,
        Some(PROJECT),
        &[&catalog.pools[0].id],
        NOW_MS,
    )
    .unwrap();
    let engine = choice.order(&candidates).ready.first().copied();
    assert_eq!(first, engine);
    assert_eq!(first, Some(0));
}

/// The bus usage of one account equals the usage report's row for it, through the one
/// read both take, and its start rounds down to the hour.
#[test]
fn model_usage_equals_the_report_row_and_rounds_since_down_to_its_hour() {
    let catalog = access(1);
    let mut db = store(&catalog);
    let tx = db.transaction().unwrap();
    let (owner, root) = (admission(), tempfile::tempdir().unwrap());
    let provider = RowsProvider::new(&tx, &catalog, &owner, root.path(), NOW_MS);
    let hour = 1_799_996_400_000_u64;
    let usage: Usage = call(&tx, &provider, READER, |host| {
        model::usage(host, 1, hour + 1_234)
    })
    .unwrap();
    let report = crate::usage::report::account_row(&tx, "account-0", hour as i64).unwrap();
    let tokens = report.as_ref().map_or((0, 0), |row| {
        (
            row.tokens.input + row.tokens.cache_read + row.tokens.cache_write,
            row.tokens.output,
        )
    });
    assert_eq!((usage.input_tokens, usage.output_tokens), tokens);
    assert_eq!(usage.account, 1);
    let unknown = model_rows::Provide::usage(&provider, MODEL_ACCESS_PLUGIN, 99, hour);
    assert_eq!(
        unknown,
        Err(Refusal::Rejected {
            code: "model_rows_account".into()
        })
    );
}

/// Every window crosses losslessly: the used percent's bits and each signed time come
/// back equal, a negative time included, and a used percent that is not finite is
/// refused at the read.
#[test]
fn every_choice_row_round_trips_its_floats_and_times() {
    for used in [0.0, 12.25, 99.999_999, 100.0, f64::MIN_POSITIVE, 1e300] {
        for resets in [
            None,
            Some(0),
            Some(-1),
            Some(i64::MIN),
            Some(i64::MAX),
            Some(NOW_MS),
        ] {
            let row = super::window(crate::usage::LimitWindow {
                used_percent: used,
                resets_at_ms: resets,
            })
            .unwrap();
            assert_eq!(
                f64::from_bits(row.used_percent_bits).to_bits(),
                used.to_bits()
            );
            assert_eq!(row.resets_at_ms.map(|at| at as i64), resets);
        }
    }
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let refused = super::window(crate::usage::LimitWindow {
            used_percent: bad,
            resets_at_ms: None,
        });
        assert_eq!(
            refused,
            Err(Refusal::Rejected {
                code: "model_rows_reading".into()
            })
        );
    }
}
