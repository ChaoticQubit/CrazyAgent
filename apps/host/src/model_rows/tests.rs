use super::ModelRows;
use crate::daemon::dispatch::{Dispatch, Phase};
use crate::gateway::HostRefusals;
use crate::generated_served::served::served;
use crate::projects_served_tests::as_owner;
use crate::store;
use crate::switches::HostSwitches;
use bus_gateway::Gateway;
use bus_gateway::Grants;
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use sdk::Refusal;
use sdk::Tier;
use sdk::generated::envelope::call_wire;
use sdk::generated::model_rows::Provide;
use sdk::secrets::Secret;
use sdk::wire::refusal_to_wire;
use sdk_host::{Bound, Providers};
use serde_json::{Value, json};
use std::io::{Read, Write};

/// Seeds one signed-in Claude account, one keyed OpenRouter account and a pool of both for
/// the project `demo`. Input: the store's writer.
fn seed(db: &rusqlite::Connection) {
    db.execute_batch(
        "INSERT INTO model_accounts(provider,method,name,model,keyed,signed_in)
           VALUES ('claude','subscription','Work','native-default',0,1);
         INSERT INTO model_accounts(provider,method,name,url,model,keyed)
           VALUES ('openrouter','api_key','Router','https://openrouter.ai/api/v1','a/b',1);
         UPDATE model_accounts SET five_used=62.5, five_resets=99999999999999,
           week_used=88, week_resets=1 WHERE seq=1;
         INSERT INTO model_pools(id,name) VALUES ('p','P');
         INSERT INTO model_pool_members VALUES ('p',0,1),('p',1,2);
         INSERT INTO model_pool_projects VALUES ('p','demo');
         INSERT INTO model_usage VALUES (1,3600000,'demo','m',5,7,1,2,30000000);",
    )
    .unwrap();
}

/// `model.accounts`, `model.pick` and `model.usage` answer through the host's call path from
/// the host store.
#[test]
fn the_model_reads_answer_seeded_rows_through_the_host() {
    let root = tempfile::tempdir().unwrap();
    let writer = store::open(root.path()).unwrap();
    seed(&writer);
    let grants: &'static Grants = Box::leak(Box::new(
        Grants::new_serving(
            &[
                ("model-access", Tier::T1, &["model_rows.read"]),
                ("viewer", Tier::T3, &["model.read", "model.pick"]),
            ],
            &[("model", "model-access")],
            &PERMISSIONS,
        )
        .unwrap(),
    ));
    let dispatch = Dispatch::new(
        root.path().to_path_buf(),
        grants,
        HostSwitches::load(&writer),
        writer,
        std::sync::Arc::new(crate::serving::Serving::default()),
    );
    let call = |cap: &str, input: &str| -> Value {
        let reply = dispatch.call("viewer", Phase::Render, cap, input.as_bytes(), None);
        serde_json::from_slice(&reply).unwrap()
    };
    let page = call("model.accounts", r#"{"after":null,"limit":10}"#);
    assert_eq!(page["output"]["items"][0]["label"], "Work", "{page}");
    assert_eq!(page["output"]["items"][1]["signed_in"], json!(true));
    let held = &page["output"]["items"][0];
    assert_eq!(
        held["five_hour"],
        json!({"percent": 62, "resets_at_ms": "99999999999999"}),
        "{page}"
    );
    assert_eq!(
        held["weekly"],
        json!({"percent": null, "resets_at_ms": "1"}),
        "{page}"
    );
    let none = &page["output"]["items"][1];
    assert!(
        none["five_hour"].is_null() && none["weekly"].is_null(),
        "{page}"
    );
    let pick = call(
        "model.pick",
        r#"{"harness":"claude-code","role":null,"project":"demo","task":"t"}"#,
    );
    assert_eq!(pick["output"]["account"], "1", "{pick}");
    let usage = call("model.usage", r#"{"account":"1","since_ms":"0"}"#);
    assert_eq!(usage["output"]["input_tokens"], "8", "{usage}");
    assert_eq!(usage["output"]["cents"], "3");
}

/// Only model access reads the rows, and a project with no pool picks nothing.
#[test]
fn another_plugin_and_a_project_with_no_pool_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let writer = store::open(root.path()).unwrap();
    seed(&writer);
    let rows = ModelRows::new(&writer, 0);
    assert!(rows.accounts("workflow", None, 10).is_err());
    assert!(
        rows.choice("model-access", "rcli".into(), Some("none".into()))
            .is_err()
    );
    let choice = rows
        .choice("model-access", "rcli".into(), Some("demo".into()))
        .unwrap();
    assert_eq!(choice.candidates.len(), 1);
}

/// A secrets provider that keeps names only, as the keychain cannot be used by a test.
#[derive(Default)]
struct Names(std::cell::RefCell<Vec<String>>, std::cell::Cell<bool>);

impl sdk::secrets::Provide for Names {
    fn put_from_owner(&self, _: &'static str, name: String) -> Result<Secret, Refusal> {
        if self.1.get() {
            return Err(Refusal::Rejected {
                code: "secret_owner_entry_missing".into(),
            });
        }
        self.0.borrow_mut().push(name);
        Ok(Secret::from_kernel(1))
    }

    fn find(&self, _: &'static str, name: String) -> Result<Option<Secret>, Refusal> {
        Ok(self
            .0
            .borrow()
            .contains(&name)
            .then(|| Secret::from_kernel(1)))
    }

    fn forget(&self, _: &'static str, _: Secret) -> Result<(), Refusal> {
        self.0.borrow_mut().clear();
        Ok(())
    }
}

/// Runs the act-phase calls of `run` as a plugin holding `model.write`, over the store's
/// rows and the given secrets. Inputs: the writer, the secrets and the calls.
fn acting(
    db: &rusqlite::Connection,
    secrets: &Names,
    run: impl FnOnce(&dyn Fn(&str, &str) -> Value),
) {
    acting_as("viewer", db, secrets, run);
}

fn acting_as(
    caller: &'static str,
    db: &rusqlite::Connection,
    secrets: &Names,
    run: impl FnOnce(&dyn Fn(&str, &str) -> Value),
) {
    let grants = Grants::new_serving(
        &[
            (
                "model-access",
                Tier::T1,
                &[
                    "model_rows.probe",
                    "model_rows.read",
                    "model_rows.write",
                    "secrets.find",
                    "secrets.forget",
                    "secrets.put",
                ],
            ),
            ("viewer", Tier::T3, &["model.read", "model.write"]),
            ("usage-ui", Tier::T3, &["model.read", "model.write"]),
        ],
        &[("model", "model-access")],
        &PERMISSIONS,
    )
    .unwrap();
    let rows = ModelRows::new(db, 0);
    let providers = Providers {
        model_rows: &rows,
        model_store: &rows,
        secrets,
        ..Providers::NONE
    };
    let refusals = HostRefusals::new();
    let switches = HostSwitches::load(db);
    let served = served();
    run(&|capability, input| {
        let gateway = as_owner(Gateway::new(&grants, &refusals, &switches), capability);
        let host = Bound::serving(gateway.bind(caller), &providers, &served);
        match call_wire(&host, capability, input.as_bytes()) {
            Ok(output) => json!({"output": serde_json::from_slice::<Value>(&output).unwrap()}),
            Err(refusal) => refusal_to_wire(&refusal),
        }
    });
}

const KEYED: &str = r#"{"draft":{"provider":"openrouter","method":"api_key","name":" Router ","url":null,"model":"a/b","with_key":true}}"#;

/// Add saves the account and its key under a secret name, rename and profile read it back
/// with no key or key name, and remove forgets the secret.
#[test]
fn an_added_account_is_listed_and_remove_forgets_its_secret() {
    let root = tempfile::tempdir().unwrap();
    let db = store::open(root.path()).unwrap();
    let secrets = Names::default();
    acting(&db, &secrets, |call| {
        assert_eq!(call("model.add", KEYED)["output"], "1");
        assert_eq!(*secrets.0.borrow(), ["account-1"]);
        call("model.rename", r#"{"account":"1","name":"Mine"}"#);
        let page = call("model.accounts", r#"{"after":null,"limit":10}"#);
        assert_eq!(page["output"]["items"][0]["label"], "Mine", "{page}");
        let profile = call("model.profile", r#"{"account":"1"}"#);
        assert_eq!(profile["output"]["keyed"], true, "{profile}");
        assert!(!profile.to_string().contains("account-1"));
        call("model.remove", r#"{"account":"1"}"#);
        assert!(secrets.0.borrow().is_empty());
        let gone = call("model.profile", r#"{"account":"1"}"#);
        assert_eq!(gone["code"], "account_not_found", "{gone}");
    });
}

/// A key the owner did not give leaves no account, and an address away from this computer
/// is never probed.
#[test]
fn a_refused_key_keeps_no_account_and_a_probe_stays_on_this_computer() {
    let root = tempfile::tempdir().unwrap();
    let db = store::open(root.path()).unwrap();
    let secrets = Names::default();
    secrets.1.set(true);
    acting(&db, &secrets, |call| {
        assert_eq!(
            call("model.add", KEYED)["code"],
            "secret_owner_entry_missing"
        );
        let page = call("model.accounts", r#"{"after":null,"limit":10}"#);
        assert_eq!(page["output"]["items"], json!([]));
        let far = call("model.local_models", r#"{"url":"https://example.com/v1"}"#);
        assert_eq!(far["code"], "account_local_url_required", "{far}");
    });
}

/// The loopback probe reads a local server's model list.
#[test]
fn local_models_lists_what_a_server_on_this_computer_answers() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let serving = std::thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        let mut asked = [0u8; 512];
        let read = stream.read(&mut asked).unwrap();
        stream
            .write_all(b"HTTP/1.0 200 OK\r\n\r\n{\"models\":[{\"name\":\"qwen:1b\"}]}")
            .unwrap();
        String::from_utf8_lossy(&asked[..read]).into_owned()
    });
    let root = tempfile::tempdir().unwrap();
    let db = store::open(root.path()).unwrap();
    acting(&db, &Names::default(), |call| {
        let input = format!(r#"{{"url":"http://127.0.0.1:{port}/v1"}}"#);
        let names = call("model.local_models", &input);
        assert_eq!(names["output"]["models"], json!(["qwen:1b"]), "{names}");
    });
    assert!(serving.join().unwrap().starts_with("GET /api/tags "));
}

/// A pool saved with two accounts reads back in order, a replace reorders it, and the
/// ranking and retry choice answer from what was saved.
#[test]
fn a_replaced_pool_keeps_its_new_order() {
    let root = tempfile::tempdir().unwrap();
    let db = store::open(root.path()).unwrap();
    seed(&db);
    acting(&db, &Names::default(), |call| {
        let pool = |members: &str| {
            format!(
                r#"{{"pool":{{"id":"p","name":"P","members":{members},"projects":["demo"],"strategy":"manual_rank","fallback_allowed":false}}}}"#
            )
        };
        call("model.save_pool", &pool(r#"["2","1"]"#));
        let read = call("model.pools", "{}");
        assert_eq!(
            read["output"]["pools"][0]["members"],
            json!(["2", "1"]),
            "{read}"
        );
        call(
            "model.set_plan",
            r#"{"plan":{"account":"2","rank":1,"reserve_percent":0,"pin":"never_use"}}"#,
        );
        let ranked = call("model.ranking", "{}");
        assert_eq!(
            ranked["output"]["pools"][0]["ready"],
            json!(["1"]),
            "{ranked}"
        );
        assert_eq!(
            ranked["output"]["pools"][0]["held"][0]["reason"],
            "never_use"
        );
        let schedule = call("model.schedule", "{}");
        assert_eq!(schedule["output"]["accounts"][1]["rank"], 1, "{schedule}");
        let bad = call("model.save_pool", &pool(r#"["9"]"#));
        assert_eq!(bad["code"], "account_not_found", "{bad}");
        call("model.set_provider_retry", r#"{"choice":"stop_at_once"}"#);
        assert_eq!(call("model.provider_retry", "{}")["output"], "stop_at_once");
    });
}

/// Asked for one project, usage sums that project's rows alone, and a project name that is
/// empty or over the kept length is refused.
#[test]
fn usage_of_one_project_sums_only_its_rows() {
    let root = tempfile::tempdir().unwrap();
    let db = store::open(root.path()).unwrap();
    seed(&db);
    db.execute_batch("INSERT INTO model_usage VALUES (1,3600000,'other','m',100,200,0,0,0);")
        .unwrap();
    acting(&db, &Names::default(), |call| {
        let all = call("model.usage_table", r#"{"since_ms":"0"}"#);
        assert_eq!(all["output"]["rows"][0]["output_tokens"], "207", "{all}");
        let one = call(
            "model.project_usage",
            r#"{"project":"demo","since_ms":"0"}"#,
        );
        let row = &one["output"]["rows"][0];
        assert_eq!(row["input_tokens"], "8", "{one}");
        assert_eq!(row["output_tokens"], "7", "{one}");
        assert_eq!(row["cents"], "3", "{one}");
        assert_eq!(one["output"]["rows"].as_array().unwrap().len(), 1);
        for name in [String::new(), "p".repeat(129)] {
            let input = json!({"project": name, "since_ms": "0"}).to_string();
            let bad = call("model.project_usage", &input);
            assert_eq!(bad["code"], "usage_project_invalid", "{bad}");
        }
    });
}

/// A spending choice saved reads back, usage sums draw per account and model, and prices
/// off leaves no cost.
#[test]
fn a_spending_choice_round_trips_and_usage_reads_per_model() {
    let root = tempfile::tempdir().unwrap();
    let db = store::open(root.path()).unwrap();
    seed(&db);
    acting(&db, &Names::default(), |call| {
        call(
            "model.set_money",
            r#"{"field":"project_limits","value":"shown"}"#,
        );
        let money = call("model.money", "{}");
        assert_eq!(money["output"]["project_limits"], "shown", "{money}");
        assert_eq!(money["output"]["spend_confirm"], "confirm_each");
        let table = call("model.usage_table", r#"{"since_ms":"0"}"#);
        assert_eq!(table["output"]["rows"][0]["cents"], "3", "{table}");
        call("model.set_money", r#"{"field":"prices","value":"off"}"#);
        let table = call("model.usage_table", r#"{"since_ms":"0"}"#);
        assert_eq!(table["output"]["rows"][0]["cents"], "0", "{table}");
        call(
            "model.set_reset",
            r#"{"account":"1","window":"weekly","at_ms":"5"}"#,
        );
        let bad = call("model.set_money", r#"{"field":"prices","value":"x"}"#);
        assert_eq!(bad["code"], "money_choice_invalid", "{bad}");
    });
    let at: i64 = db
        .query_row(
            "SELECT week_reset_override FROM model_accounts WHERE seq=1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(at, 5);
}

/// A pool of as many projects as a reply lists, with ids as long as a project's may be, is
/// saved and read back whole.
#[test]
fn a_pool_takes_64_projects_and_the_longest_project_id() {
    let root = tempfile::tempdir().unwrap();
    let db = store::open(root.path()).unwrap();
    acting(&db, &Names::default(), |call| {
        let save = |count: usize, length: usize| {
            let projects: Vec<String> = (0..count).map(|at| format!("{at:0>length$}")).collect();
            let pool = json!({"id": "p", "name": "P", "members": [], "projects": projects,
                "strategy": null, "fallback_allowed": false});
            let saved = call("model.save_pool", &json!({"pool": pool}).to_string());
            (saved, pool)
        };
        let (_, pool) = save(64, 128);
        assert_eq!(call("model.pools", "{}")["output"]["pools"][0], pool);
        assert_eq!(save(1, 129).0["code"], "pool_projects_invalid");
    });
}

fn seed_resets(db: &rusqlite::Connection) {
    db.execute_batch(
        "INSERT INTO model_accounts(provider,method,name,model,keyed,signed_in)
           VALUES ('chatgpt','subscription','Home','native-default',0,1);
         INSERT INTO model_reset_counts VALUES (1,2,NULL,5);",
    )
    .unwrap();
}

fn attempts(db: &rusqlite::Connection) -> i64 {
    db.query_row("SELECT COUNT(*) FROM model_reset_spends", [], |row| {
        row.get(0)
    })
    .unwrap()
}

/// A click spends only while the owner chose One click, only for the Free resets screen,
/// and only the owner's confirmed verb may loosen a spend setting.
#[cfg(unix)]
#[test]
fn a_reset_is_used_only_by_the_owners_choice() {
    let root = tempfile::tempdir().unwrap();
    let db = store::open(root.path()).unwrap();
    seed_resets(&db);
    let spend = r#"{"account":"1"}"#;
    let secrets = Names::default();
    acting_as("usage-ui", &db, &secrets, |call| {
        let refused = call("model.spend_reset_now", spend);
        assert_eq!(refused["code"], "usage_spend_unconfirmed", "{refused}");
        for (field, value) in [
            ("spend_confirm", "one_click"),
            ("all_limited", "auto_spend"),
        ] {
            let input = json!({"field": field, "value": value}).to_string();
            let loose = call("model.set_money", &input);
            assert_eq!(loose["code"], "money_needs_owner", "{loose}");
        }
        let other = call("model.allow_spend", r#"{"field":"prices","value":"off"}"#);
        assert_eq!(other["code"], "money_choice_invalid", "{other}");
        call(
            "model.set_money",
            r#"{"field":"spend_confirm","value":"off"}"#,
        );
        let off = call("model.spend_reset_now", spend);
        assert_eq!(off["code"], "usage_spend_off", "{off}");
        let asked = call("model.spend_reset", spend);
        assert_eq!(asked["code"], "usage_spend_off", "{asked}");
        assert_eq!(attempts(&db), 0);
        call(
            "model.allow_spend",
            r#"{"field":"spend_confirm","value":"one_click"}"#,
        );
    });
    acting(&db, &secrets, |call| {
        let outside = call("model.spend_reset_now", spend);
        assert_eq!(outside["code"], "model_spend_caller", "{outside}");
        assert_eq!(attempts(&db), 0);
    });
    acting_as("usage-ui", &db, &secrets, |call| {
        let held = call("model.resets", "{}")["output"]["items"][0].clone();
        assert_eq!(held["count"], 2, "{held}");
        assert_eq!(held["ready"], json!(true));
        let used = call("model.spend_reset_now", spend);
        assert_eq!(used["output"], json!(null), "{used}");
        let held = call("model.resets", "{}")["output"]["items"][0].clone();
        assert_eq!(held["state"], "queued", "{held}");
    });
    assert_eq!(attempts(&db), 1);
}

/// The host runs neither confirmed spend verb for a call the owner did not confirm.
#[test]
fn a_spend_with_a_sheet_needs_the_owners_confirm() {
    let root = tempfile::tempdir().unwrap();
    let writer = store::open(root.path()).unwrap();
    seed_resets(&writer);
    let grants: &'static Grants = Box::leak(Box::new(
        Grants::new_serving(
            &[
                (
                    "model-access",
                    Tier::T1,
                    &["model_rows.read", "model_rows.write"],
                ),
                ("usage-ui", Tier::T3, &["model.write"]),
            ],
            &[("model", "model-access")],
            &PERMISSIONS,
        )
        .unwrap(),
    ));
    let dispatch = Dispatch::new(
        root.path().to_path_buf(),
        grants,
        HostSwitches::load(&writer),
        writer,
        std::sync::Arc::new(crate::serving::Serving::default()),
    );
    for (verb, input) in [
        ("model.spend_reset", r#"{"account":"1"}"#),
        (
            "model.allow_spend",
            r#"{"field":"spend_confirm","value":"one_click"}"#,
        ),
    ] {
        let reply = dispatch.call("usage-ui", Phase::Act, verb, input.as_bytes(), None);
        let reply: Value = serde_json::from_slice(&reply).unwrap();
        assert_eq!(
            reply["refusal"]["code"], "capability_needs_owner",
            "{reply}"
        );
    }
    assert_eq!(attempts(&store::open(root.path()).unwrap()), 0);
}

/// A host that spends no free reset refuses a spend and records none, and still lets no screen
/// loosen a spend setting.
#[cfg(not(unix))]
#[test]
fn a_host_that_spends_no_reset_refuses_one_and_keeps_the_owners_choices() {
    let root = tempfile::tempdir().unwrap();
    let db = store::open(root.path()).unwrap();
    seed_resets(&db);
    acting_as("usage-ui", &db, &Names::default(), |call| {
        let refused = call("model.spend_reset_now", r#"{"account":"1"}"#);
        assert_eq!(refused["code"], "usage_spend_unserved", "{refused}");
        for (field, value) in [
            ("spend_confirm", "one_click"),
            ("all_limited", "auto_spend"),
        ] {
            let input = json!({"field": field, "value": value}).to_string();
            let loose = call("model.set_money", &input);
            assert_eq!(loose["code"], "money_needs_owner", "{loose}");
        }
        let other = call("model.allow_spend", r#"{"field":"prices","value":"off"}"#);
        assert_eq!(other["code"], "money_choice_invalid", "{other}");
    });
    assert_eq!(attempts(&db), 0);
}

/// Choosing where Claude free resets are read from asks for every limit again.
#[cfg(unix)]
#[test]
fn a_new_resets_source_asks_for_the_limits_again() {
    let root = tempfile::tempdir().unwrap();
    let db = store::open(root.path()).unwrap();
    seed_resets(&db);
    acting(&db, &Names::default(), |call| {
        call(
            "model.set_money",
            r#"{"field":"resets_source","value":"as_claude_code"}"#,
        );
    });
    let asked: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM model_limit_reads WHERE asked=1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(asked > 0);
}
