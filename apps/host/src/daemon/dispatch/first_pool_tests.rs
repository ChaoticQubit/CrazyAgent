use super::tests::over;
use super::{Dispatch, Phase};
use crate::gateway::bundled_grants;
use crate::model_rows::{first_pool, record_sign_in};
use crate::projects_served_tests::owner_confirmed;
use crate::serving::Serving;
use crate::store;
use crate::workflow_host;
use bus_gateway::AllOn;
use crazyagent_plugin_workflow::{Delta, encode_delta, serve};
use kernel_storage::fs_home::home;
use rusqlite::{Connection, Transaction, TransactionBehavior};
use sdk::Refusal;
use sdk::generated::workflow;
use serde_json::{Value, json};
use std::fs;
use std::sync::{Arc, Barrier};

const PAGE: &str = "projects-ui";
const MODELS: &str = "models-ui";

/// A host over a store of its own and a projects folder.
struct Rig {
    root: tempfile::TempDir,
    folder: tempfile::TempDir,
    dispatch: Dispatch,
}

impl Rig {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let dispatch = over(root.path(), bundled_grants(), &Arc::new(Serving::new()));
        let mut db = store::open(root.path()).unwrap();
        let tx = db.transaction().unwrap();
        home::set_home(&tx, &folder.path().canonicalize().unwrap()).unwrap();
        tx.commit().unwrap();
        Self {
            root,
            folder,
            dispatch,
        }
    }

    fn db(&self) -> Connection {
        store::open(self.root.path()).unwrap()
    }

    fn act(&self, plugin: &'static str, capability: &str, input: &Value) -> Value {
        let confirmed = ["projects.remove", "project_policy.save"]
            .contains(&capability)
            .then(|| owner_confirmed(capability));
        let input = input.to_string();
        let reply = self
            .dispatch
            .call(plugin, Phase::Act, capability, input.as_bytes(), confirmed);
        let reply: Value = serde_json::from_slice(&reply).unwrap();
        assert!(reply.get("output").is_some(), "{capability}: {reply}");
        reply["output"].clone()
    }

    fn project(&self, name: &str) -> String {
        let folder = self.folder.path().join(name);
        if !folder.is_dir() {
            fs::create_dir(folder).unwrap();
        }
        let added = self.act(PAGE, "projects.adopt", &json!({"folder": name}));
        added["id"].as_str().unwrap().to_owned()
    }

    /// Adds an account that signs in with its maker, not signed in yet.
    fn account(&self, name: &str) -> u64 {
        let draft = json!({"draft": {"provider": "claude", "method": "subscription", "name": name,
            "url": null, "model": null, "with_key": false}});
        let added = self.act(MODELS, "model.add", &draft);
        added.as_str().unwrap().parse().unwrap()
    }

    fn signed(&self, account: u64, holds: bool) {
        record_sign_in(&self.db(), account, holds).unwrap();
    }

    fn pools(&self) -> Vec<Value> {
        let read = self.act(MODELS, "model.pools", &json!({}));
        read["pools"].as_array().unwrap().clone()
    }

    fn save(&self, pool: &Value) {
        self.act(MODELS, "model.save_pool", &json!({"pool": pool}));
    }

    fn remove(&self, capability: &str, input: &Value) {
        self.act("project-ui", capability, input);
    }

    fn start(&self) {
        first_pool::start(&self.db()).unwrap();
    }
}

fn own_pool(id: &str, members: &[u64], projects: &[&str]) -> Value {
    let members: Vec<String> = members.iter().map(u64::to_string).collect();
    json!({"id": id, "name": "Mine", "members": members, "projects": projects,
        "strategy": null, "fallback_allowed": false})
}

fn first(account: u64, projects: &[&str]) -> Value {
    json!({"id": "first-pool", "name": "Main pool", "members": [account.to_string()],
        "projects": projects, "strategy": null, "fallback_allowed": false})
}

#[test]
fn the_one_account_gets_a_pool_the_moment_its_sign_in_is_done() {
    let rig = Rig::new();
    let project = rig.project("alpha");
    let account = rig.account("Claude 1");
    rig.start();
    assert_eq!(
        rig.pools(),
        [] as [Value; 0],
        "a sign-in not finished counts for nothing"
    );
    rig.signed(account, true);
    assert_eq!(rig.pools(), [first(account, &[&project])]);
    let later = rig.project("beta");
    assert_eq!(rig.pools(), [first(account, &[&project, &later])]);
    rig.signed(account, true);
    rig.start();
    assert_eq!(rig.pools(), [first(account, &[&project, &later])], "once");
}

#[test]
fn an_account_from_before_gets_its_pool_at_the_next_start() {
    let rig = Rig::new();
    let project = rig.project("alpha");
    let account = rig.account("Claude 1");
    rig.db()
        .execute_batch(
            "UPDATE model_accounts SET signed_in=1;
             PRAGMA user_version = 0;
             DROP TABLE model_first_pool; DROP TABLE model_signed_out;",
        )
        .unwrap();
    assert_eq!(rig.pools(), [] as [Value; 0]);
    rig.start();
    assert_eq!(rig.pools(), [first(account, &[&project])]);
}

#[test]
fn an_unfinished_account_is_neither_a_member_nor_a_second_account() {
    let rig = Rig::new();
    let unfinished = rig.account("Claude 1");
    let account = rig.account("Claude 2");
    rig.signed(account, true);
    assert_eq!(rig.pools(), [first(account, &[])]);
    rig.signed(unfinished, true);
    assert_eq!(
        rig.pools(),
        [first(account, &[])],
        "a second account never joins by itself"
    );
}

#[test]
fn an_address_with_no_key_is_an_account_too() {
    let rig = Rig::new();
    let added = rig.act(
        MODELS,
        "model.add",
        &json!({"draft": {"provider": "openai_compatible", "method": "url", "name": "Here",
            "url": "http://127.0.0.1:9/v1", "model": "m", "with_key": false}}),
    );
    let account = added.as_str().unwrap().parse().unwrap();
    assert_eq!(rig.pools(), [first(account, &[])]);
}

#[test]
fn with_two_accounts_and_no_pool_nothing_is_made_until_one_is_left() {
    let rig = Rig::new();
    let project = rig.project("alpha");
    let (one, two) = (rig.account("Claude 1"), rig.account("Claude 2"));
    rig.db()
        .execute("UPDATE model_accounts SET signed_in=1", [])
        .unwrap();
    rig.start();
    rig.signed(one, false);
    rig.start();
    assert_eq!(
        rig.pools(),
        [] as [Value; 0],
        "a signed-out account is still an account"
    );
    rig.signed(one, true);
    assert_eq!(rig.pools(), [] as [Value; 0]);
    rig.act(MODELS, "model.remove", &json!({"account": two.to_string()}));
    assert_eq!(rig.pools(), [first(one, &[&project])]);
}

#[test]
fn with_two_accounts_a_new_project_gets_no_pool() {
    let rig = Rig::new();
    let account = rig.account("Claude 1");
    rig.signed(account, true);
    rig.signed(rig.account("Claude 2"), true);
    rig.project("alpha");
    assert_eq!(rig.pools(), [first(account, &[])]);
}

#[test]
fn a_project_set_to_no_pool_stays_without_one() {
    let rig = Rig::new();
    let project = rig.project("alpha");
    let account = rig.account("Claude 1");
    rig.signed(account, true);
    rig.save(&first(account, &[]));
    rig.start();
    rig.signed(account, true);
    assert_eq!(
        rig.project("alpha"),
        project,
        "added again, it is the same project"
    );
    assert_eq!(rig.pools(), [first(account, &[])]);
}

#[test]
fn a_deleted_pool_is_not_made_again() {
    for own in [true, false] {
        let rig = Rig::new();
        let project = rig.project("alpha");
        let account = rig.account("Claude 1");
        if own {
            rig.db()
                .execute("UPDATE model_accounts SET signed_in=1", [])
                .unwrap();
            rig.save(&own_pool("pool-1", &[account], &[&project]));
        } else {
            rig.signed(account, true);
        }
        let id = rig.pools()[0]["id"].clone();
        rig.act(MODELS, "model.remove_pool", &json!({"id": id}));
        rig.start();
        rig.signed(account, true);
        rig.project("beta");
        assert_eq!(rig.pools(), [] as [Value; 0], "{own}");
    }
}

#[test]
fn a_project_with_a_pool_of_the_owners_is_left_in_it() {
    let rig = Rig::new();
    let project = rig.project("alpha");
    let account = rig.account("Claude 1");
    let mine = own_pool("pool-1", &[account], &[&project]);
    rig.save(&mine);
    rig.signed(account, true);
    rig.start();
    rig.project("beta");
    assert_eq!(rig.pools(), [mine]);
}

#[test]
fn a_removed_project_leaves_its_pool() {
    let rig = Rig::new();
    let account = rig.account("Claude 1");
    rig.signed(account, true);
    let project = rig.project("alpha");
    assert_eq!(rig.pools(), [first(account, &[&project])]);
    rig.remove("projects.remove", &json!({"project": project}));
    assert_eq!(rig.pools(), [first(account, &[])]);
    rig.signed(rig.account("Claude 2"), true);
    rig.project("alpha");
    assert_eq!(
        rig.pools(),
        [first(account, &[])],
        "added again beside a second account"
    );
}

#[test]
fn many_projects_and_long_names_leave_a_pool_its_page_can_save() {
    let rig = Rig::new();
    for at in 0..69 {
        rig.project(&format!("{at:02}"));
    }
    let long = rig.project(&format!("00{}", "long".repeat(30)));
    assert!(long.len() > 100);
    let account = rig.account("Claude 1");
    rig.signed(account, true);
    let pool = rig.pools().remove(0);
    let held = pool["projects"].as_array().unwrap();
    assert_eq!(held.len(), 64, "as many as one pool holds");
    assert!(held.contains(&json!(long)));
    rig.save(&pool);
    rig.project("later");
    assert_eq!(rig.pools(), [pool]);
}

#[test]
fn a_store_that_fails_or_is_busy_leaves_no_pool_at_all() {
    let rig = Rig::new();
    let account = rig.account("Claude 1");
    let db = rig.db();
    let tables = ["model_pools", "model_pool_members", "model_first_pool"];
    let empty = || {
        tables.iter().all(|table| {
            let sql = format!("SELECT COUNT(*) FROM {table}");
            db.query_row(&sql, [], |row| row.get::<_, i64>(0)).unwrap() == 0
        }) && !db
            .query_row("SELECT signed_in FROM model_accounts", [], |row| {
                row.get::<_, bool>(0)
            })
            .unwrap()
    };
    for table in tables {
        db.execute_batch(&format!(
            "CREATE TEMP TRIGGER broken BEFORE INSERT ON main.{table}
             BEGIN SELECT RAISE(ABORT, 'broken'); END;"
        ))
        .unwrap();
        assert!(record_sign_in(&db, account, true).is_err(), "{table}");
        db.execute_batch("DROP TRIGGER broken;").unwrap();
        assert!(empty(), "{table}");
    }
    let other = rig.db();
    let held = Transaction::new_unchecked(&other, TransactionBehavior::Immediate).unwrap();
    assert!(record_sign_in(&db, account, true).is_err());
    drop(held);
    assert!(empty());
    rig.signed(account, true);
    assert_eq!(rig.pools(), [first(account, &[])]);
}

#[test]
fn two_events_at_once_make_one_pool() {
    let rig = Rig::new();
    let account = rig.account("Claude 1");
    let gate = Barrier::new(4);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            let db = rig.db();
            db.busy_timeout(std::time::Duration::from_secs(20)).unwrap();
            let gate = &gate;
            scope.spawn(move || {
                gate.wait();
                record_sign_in(&db, account, true).unwrap();
                first_pool::start(&db).unwrap();
            });
        }
    });
    assert_eq!(rig.pools(), [first(account, &[])]);
}

#[test]
fn a_pool_changes_no_projects_access() {
    let rig = Rig::new();
    let project = rig.project("alpha");
    let lowered = json!({"project": project, "policy": r#"{"access":"sandboxed","toolchains":[]}"#,
        "read_paths": [], "hidden_paths": [], "version": "1"});
    rig.act("project-ui", "project_policy.save", &lowered);
    let read = || {
        rig.act(
            "project-ui",
            "project_policy.get",
            &json!({"project": project}),
        )
    };
    let before = read();
    let account = rig.account("Claude 1");
    rig.signed(account, true);
    assert_eq!(rig.pools(), [first(account, &[&project])]);
    assert_eq!(read(), before);
}

/// Only the owner's screens hold a verb whose write the host follows with a pool, and a
/// refused or drawing call sets off nothing.
#[test]
fn no_agent_and_no_drawing_page_sets_it_off() {
    use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
    for grant in &BUNDLED_GRANTS {
        let can = ["model.write", "projects.write", "harness.write"]
            .iter()
            .any(|word| grant.permissions.contains(word));
        assert!(
            !can || grant.tier == kernel_plugin_host::permission::Tier::T3,
            "{}",
            grant.plugin
        );
    }
    let rig = Rig::new();
    fs::create_dir(rig.folder.path().join("alpha")).unwrap();
    let account = rig.account("Claude 1");
    rig.signed(account, true);
    for (plugin, phase) in [(PAGE, Phase::Render), ("agents-ui", Phase::Act)] {
        let adopt = json!({"folder": "alpha"}).to_string();
        let reply = rig
            .dispatch
            .call(plugin, phase, "projects.adopt", adopt.as_bytes(), None);
        let reply: Value = serde_json::from_slice(&reply).unwrap();
        assert!(reply.get("output").is_none(), "{reply}");
    }
    assert_eq!(rig.pools(), [first(account, &[])]);
}

impl Rig {
    fn drop_account(&self, account: u64) {
        self.act(
            MODELS,
            "model.remove",
            &json!({"account": account.to_string()}),
        );
    }

    /// Adds an address that needs no key, which can take work at once.
    fn address(&self) -> u64 {
        let draft = json!({"draft": {"provider": "openai_compatible", "method": "url",
            "name": "Here", "url": "http://127.0.0.1:9/v1", "model": "m", "with_key": false}});
        let added = self.act(MODELS, "model.add", &draft);
        added.as_str().unwrap().parse().unwrap()
    }
}

/// The pool the host made under a name of the owner's. Inputs: its members and projects.
fn renamed(members: &[u64], projects: &[&str]) -> Value {
    let mut pool = own_pool("first-pool", members, projects);
    pool["name"] = json!("Work");
    pool
}

#[test]
fn a_new_only_account_fills_the_emptied_pool_the_app_made() {
    let rig = Rig::new();
    let (alpha, _beta) = (rig.project("alpha"), rig.project("beta"));
    let old = rig.account("Claude 1");
    rig.signed(old, true);
    rig.save(&renamed(&[old], &[&alpha]));
    rig.drop_account(old);
    assert_eq!(rig.pools(), [renamed(&[], &[&alpha])]);
    let new = rig.account("Claude 2");
    rig.start();
    assert_eq!(
        rig.pools(),
        [renamed(&[], &[&alpha])],
        "a sign-in not finished counts for nothing"
    );
    rig.signed(new, true);
    assert_eq!(rig.pools(), [renamed(&[new], &[&alpha])]);
    rig.drop_account(new);
    let address = rig.address();
    assert_eq!(rig.pools(), [renamed(&[address], &[&alpha])]);
}

#[test]
fn an_account_taken_out_by_hand_does_not_come_back() {
    let rig = Rig::new();
    let account = rig.account("Claude 1");
    rig.signed(account, true);
    let emptied = renamed(&[], &[]);
    rig.save(&emptied);
    rig.signed(account, true);
    rig.signed(account, false);
    rig.signed(account, true);
    rig.start();
    rig.project("alpha");
    assert_eq!(rig.pools(), std::slice::from_ref(&emptied));
    let second = rig.address();
    assert_eq!(rig.pools(), std::slice::from_ref(&emptied), "one of two");
    rig.drop_account(second);
    assert_eq!(rig.pools(), [emptied]);
}

#[test]
fn an_account_that_came_as_the_second_does_not_fill_the_pool_later() {
    let rig = Rig::new();
    let (one, two) = (rig.account("Claude 1"), rig.account("Claude 2"));
    rig.signed(one, true);
    rig.signed(two, true);
    rig.drop_account(one);
    rig.signed(two, false);
    rig.signed(two, true);
    rig.start();
    assert_eq!(rig.pools()[0]["members"], json!([]));
}

#[test]
fn a_new_only_account_goes_in_no_pool_of_the_owners_and_brings_none_back() {
    for deleted in [false, true] {
        let rig = Rig::new();
        let project = rig.project("alpha");
        let old = rig.account("Claude 1");
        rig.signed(old, true);
        rig.act(MODELS, "model.remove_pool", &json!({"id": "first-pool"}));
        let mut left = Vec::new();
        if !deleted {
            rig.save(&own_pool("pool-1", &[old], &[&project]));
            left.push(own_pool("pool-1", &[], &[&project]));
        }
        rig.drop_account(old);
        rig.signed(rig.account("Claude 2"), true);
        rig.start();
        assert_eq!(rig.pools(), left, "{deleted}");
    }
}

#[test]
fn filling_the_pool_happens_whole_and_once() {
    let rig = Rig::new();
    let old = rig.account("Claude 1");
    rig.signed(old, true);
    rig.drop_account(old);
    let new = rig.account("Claude 2");
    let db = rig.db();
    db.execute_batch(
        "CREATE TEMP TRIGGER broken BEFORE INSERT ON main.model_pool_members
         BEGIN SELECT RAISE(ABORT, 'broken'); END;",
    )
    .unwrap();
    assert!(record_sign_in(&db, new, true).is_err());
    db.execute_batch("DROP TRIGGER broken;").unwrap();
    let signed_in: bool = db
        .query_row("SELECT signed_in FROM model_accounts", [], |row| row.get(0))
        .unwrap();
    assert!(!signed_in, "the next try arrives again");
    let gate = Barrier::new(4);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            let db = rig.db();
            db.busy_timeout(std::time::Duration::from_secs(20)).unwrap();
            let gate = &gate;
            scope.spawn(move || {
                gate.wait();
                record_sign_in(&db, new, true).unwrap();
            });
        }
    });
    assert_eq!(rig.pools(), [first(new, &[])]);
}

#[test]
fn a_project_added_while_the_only_account_is_signed_out_uses_it() {
    let rig = Rig::new();
    let account = rig.account("Claude 1");
    rig.signed(account, true);
    let before = rig.project("alpha");
    rig.signed(account, false);
    let during = rig.project("beta");
    rig.signed(account, true);
    rig.start();
    assert_eq!(rig.pools(), [first(account, &[&before, &during])]);
}

#[test]
fn removing_a_project_ends_its_workflow_runs() {
    let rig = Rig::new();
    let project = rig.project("alpha");
    let serving = Arc::new(Serving::new());
    let mut db = rig.db();
    let run = workflow_host::write(&mut db, &AllOn, &serving, &workflow::START, |host| {
        let input = encode_delta(&Delta { sets: Vec::new() });
        serve::start(host, project.clone(), "planning".to_owned(), input)
    })
    .unwrap();

    rig.remove("projects.remove", &json!({"project": project}));

    let status = workflow_host::write(&mut db, &AllOn, &serving, &workflow::RESUME, |host| {
        serve::status(host, run)
    });
    assert_eq!(
        status.map(|_| ()),
        Err(Refusal::Rejected {
            code: "workflow_run_unknown".to_owned()
        })
    );
}
