use super::ModelRows;
use crate::daemon::dispatch::{Dispatch, Phase};
use crate::store;
use crate::switches::HostSwitches;
use bus_gateway::Grants;
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use sdk::Tier;
use sdk::generated::model_rows::Provide;
use serde_json::{Value, json};

/// Seeds one signed-in Claude account, one keyed OpenRouter account and a pool of both for
/// the project `demo`. Input: the store's writer.
fn seed(db: &rusqlite::Connection) {
    db.execute_batch(
        "INSERT INTO model_accounts(provider,method,name,model,keyed,signed_in)
           VALUES ('claude','subscription','Work','native-default',0,1);
         INSERT INTO model_accounts(provider,method,name,url,model,keyed)
           VALUES ('openrouter','api_key','Router','https://openrouter.ai/api/v1','a/b',1);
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
    );
    let call = |cap: &str, input: &str| -> Value {
        let reply = dispatch.call("viewer", Phase::Render, cap, input.as_bytes());
        serde_json::from_slice(&reply).unwrap()
    };
    let page = call("model.accounts", r#"{"after":null,"limit":10}"#);
    assert_eq!(page["output"]["items"][0]["label"], "Work", "{page}");
    assert_eq!(page["output"]["items"][1]["signed_in"], json!(true));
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
