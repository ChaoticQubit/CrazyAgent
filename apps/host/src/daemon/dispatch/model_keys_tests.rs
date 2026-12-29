use super::model_keys::LeftKeys;
use super::tests::{MemoryStore, over};
use super::{Dispatch, Phase};
use crate::serving::Serving;
use bus_gateway::Grants;
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use kernel_security::error::StoreError;
use kernel_security::secret::SecretString;
use kernel_security::secrets::OwnerEntry;
use kernel_security::store::{SecretRef, Store};
use rusqlite::Connection;
use sdk::Tier;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

const KEY: &str = "sk-pasted-canary-4711";

const WAIT: Duration = Duration::from_secs(30);

/// A keychain step a test holds open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Put,
    Delete,
}

struct Stall {
    op: Op,
    entered: Sender<()>,
    release: Receiver<()>,
}

/// A fake keychain whose next put or delete can be held open or made to fail.
#[derive(Default)]
struct Keys {
    items: MemoryStore,
    stall: Mutex<Option<Stall>>,
    put_fails: AtomicBool,
    delete_fails: AtomicBool,
    down: AtomicBool,
}

impl Keys {
    fn stall(&self, op: Op) -> (Receiver<()>, Sender<()>) {
        let (entered, inside) = channel();
        let (release, held) = channel();
        *self.stall.lock().unwrap() = Some(Stall {
            op,
            entered,
            release: held,
        });
        (inside, release)
    }

    fn pause(&self, op: Op) {
        let stall = self.stall.lock().unwrap().take_if(|stall| stall.op == op);
        if let Some(stall) = stall {
            stall.entered.send(()).unwrap();
            let _ = stall.release.recv();
        }
    }

    fn up(&self) -> Result<(), StoreError> {
        match self.down.load(Ordering::SeqCst) {
            true => Err(StoreError::code("credential_store_unavailable")),
            false => Ok(()),
        }
    }

    fn held(&self) -> usize {
        self.items.0.lock().unwrap().len()
    }
}

impl Store for Keys {
    fn put(
        &self,
        service: &str,
        account: &str,
        secret: &SecretString,
    ) -> Result<SecretRef, StoreError> {
        self.pause(Op::Put);
        self.up()?;
        let saved = self.items.put(service, account, secret)?;
        match self.put_fails.load(Ordering::SeqCst) {
            true => Err(StoreError::code("credential_store_unavailable")),
            false => Ok(saved),
        }
    }

    fn get(&self, found: &SecretRef) -> Result<SecretString, StoreError> {
        self.up()?;
        self.items.get(found)
    }

    fn delete(&self, found: &SecretRef) -> Result<(), StoreError> {
        self.pause(Op::Delete);
        self.up()?;
        match self.delete_fails.load(Ordering::SeqCst) {
            true => Err(StoreError::code("credential_store_unavailable")),
            false => self.items.delete(found),
        }
    }

    fn git_credential_helper(&self, _: &SecretRef, _: &str) -> Result<String, StoreError> {
        unreachable!("no call builds a git helper")
    }
}

fn grants() -> &'static Grants {
    Box::leak(Box::new(
        Grants::new_serving(
            &[
                (
                    "model-access",
                    Tier::T1,
                    &[
                        "model_rows.read",
                        "model_rows.write",
                        "secrets.find",
                        "secrets.forget",
                        "secrets.put",
                    ],
                ),
                ("viewer", Tier::T3, &["model.read", "model.write"]),
            ],
            &[("model", "model-access")],
            &PERMISSIONS,
        )
        .unwrap(),
    ))
}

struct Rig {
    root: tempfile::TempDir,
    dispatch: Arc<Dispatch>,
    keys: Arc<Keys>,
}

fn host(root: &std::path::Path, keys: &Arc<Keys>) -> Arc<Dispatch> {
    let dispatch = over(root, grants(), &Arc::new(Serving::new()));
    dispatch.security.use_store(Arc::clone(keys) as _);
    Arc::new(dispatch)
}

fn rig() -> Rig {
    let root = tempfile::tempdir().unwrap();
    let keys = Arc::new(Keys::default());
    let dispatch = host(root.path(), &keys);
    Rig {
        root,
        dispatch,
        keys,
    }
}

fn draft(name: &str) -> String {
    json!({"draft": {"provider": "openrouter", "method": "api_key", "name": name,
        "url": null, "model": "a/b", "with_key": true}})
    .to_string()
}

fn parsed(reply: Vec<u8>) -> Value {
    let text = String::from_utf8(reply).unwrap();
    assert!(!text.contains(KEY), "a reply never carries the key");
    serde_json::from_str(&text).unwrap()
}

fn add(dispatch: &Dispatch, name: &str) -> Value {
    let entry = OwnerEntry {
        plugin: "model-access",
        hosts: vec!["openrouter.ai".to_owned()],
        value: SecretString::new(KEY.as_bytes().to_vec()).unwrap(),
    };
    parsed(dispatch.paste("viewer", "model.add", draft(name).as_bytes(), entry))
}

fn call(dispatch: &Dispatch, capability: &str, input: &Value) -> Value {
    let input = input.to_string();
    parsed(dispatch.call("viewer", Phase::Act, capability, input.as_bytes(), None))
}

fn remove(dispatch: &Dispatch, account: &str) -> Value {
    call(dispatch, "model.remove", &json!({"account": account}))
}

fn names(dispatch: &Dispatch) -> Vec<String> {
    let input = json!({"after": null, "limit": 10}).to_string();
    let reply = dispatch.call(
        "viewer",
        Phase::Render,
        "model.accounts",
        input.as_bytes(),
        None,
    );
    parsed(reply)["output"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|account| account["label"].as_str().unwrap().to_owned())
        .collect()
}

/// Runs `work` on a thread of its own and answers once the fake keychain holds its step.
fn held_at<T: Send + 'static>(
    rig: &Rig,
    op: Op,
    work: impl FnOnce(&Dispatch) -> T + Send + 'static,
) -> (JoinHandle<T>, Sender<()>) {
    let (inside, release) = rig.keys.stall(op);
    let dispatch = Arc::clone(&rig.dispatch);
    let running = std::thread::spawn(move || work(&dispatch));
    inside
        .recv_timeout(WAIT)
        .expect("the keychain step started");
    (running, release)
}

fn count(db: &Connection, table: &str) -> i64 {
    db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
        row.get(0)
    })
    .unwrap()
}

/// Asserts that no file under a folder holds the key. Input: the folder. Output: the files read.
fn scanned(folder: &std::path::Path) -> usize {
    let mut read = 0;
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            read += scanned(&path);
        } else if let Ok(bytes) = std::fs::read(&path) {
            read += 1;
            assert!(
                !bytes.windows(KEY.len()).any(|part| part == KEY.as_bytes()),
                "no row or event holds the key"
            );
        }
    }
    read
}

fn rows(rig: &Rig) -> (i64, i64) {
    assert!(scanned(rig.root.path()) > 0, "the store's files were read");
    let db = crate::store::open(rig.root.path()).unwrap();
    (count(&db, "model_accounts"), count(&db, "model_key_steps"))
}

/// The bodies of the `ModelChanged` events the store holds.
fn told(rig: &Rig) -> Vec<Vec<u8>> {
    let db = crate::store::open(rig.root.path()).unwrap();
    let mut statement = db
        .prepare("SELECT body FROM state_log WHERE kind LIKE '%ModelChanged' ORDER BY seq")
        .unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn a_stalled_save_holds_up_no_other_write_and_offers_no_account() {
    let rig = rig();
    let (first, release) = held_at(&rig, Op::Put, |dispatch| add(dispatch, "First"));
    assert!(rig.dispatch.writer.try_lock().is_ok(), "the store is free");
    let second = add(&rig.dispatch, "Second");
    assert!(second["output"].is_string(), "{second}");
    assert_eq!(names(&rig.dispatch), ["Second"]);
    let profile = call(&rig.dispatch, "model.check", &json!({"account": "1"}));
    assert_eq!(profile["refusal"]["code"], "account_not_found", "{profile}");
    let before = told(&rig).len();
    release.send(()).unwrap();
    let first = first.join().unwrap();
    assert_eq!(first["output"], "1", "{first}");
    assert_eq!(names(&rig.dispatch), ["First", "Second"]);
    assert_eq!(rows(&rig), (2, 0));
    assert_eq!(rig.keys.held(), 2);
    let events = told(&rig);
    assert_eq!(
        events.len(),
        before + 1,
        "other screens hear of the account"
    );
    assert_eq!(events.last(), events.first());
}

#[test]
fn a_failed_save_leaves_no_row_and_no_key() {
    let rig = rig();
    rig.keys.put_fails.store(true, Ordering::SeqCst);
    let reply = add(&rig.dispatch, "Router");
    assert_eq!(reply["refusal"]["code"], "account_key_unsaved", "{reply}");
    assert_eq!(rows(&rig), (0, 0));
    assert_eq!(rig.keys.held(), 0);
}

#[test]
fn the_first_pool_waits_for_the_key_and_takes_the_one_account_left() {
    let rig = rig();
    let db = crate::store::open(rig.root.path()).unwrap();
    let members = || count(&db, "model_pool_members");
    rig.keys.put_fails.store(true, Ordering::SeqCst);
    add(&rig.dispatch, "Router");
    assert_eq!(members(), 0, "no key was saved");
    rig.keys.put_fails.store(false, Ordering::SeqCst);
    let (first, release) = held_at(&rig, Op::Put, |dispatch| add(dispatch, "First"));
    crate::model_rows::first_pool::start(&db).unwrap();
    assert_eq!(members(), 0, "the key is still being saved");
    release.send(()).unwrap();
    assert!(first.join().unwrap()["output"].is_string());
    assert_eq!(members(), 1);
    add(&rig.dispatch, "Second");
    assert_eq!(members(), 1, "a second account never joins by itself");
    assert_eq!(count(&db, "model_pools"), 1);
}

#[test]
fn an_emptied_first_pool_takes_a_new_only_account_once_its_key_is_saved() {
    let rig = rig();
    let db = crate::store::open(rig.root.path()).unwrap();
    let members = || count(&db, "model_pool_members");
    add(&rig.dispatch, "First");
    remove(&rig.dispatch, "1");
    assert_eq!((count(&db, "model_pools"), members()), (1, 0));
    rig.keys.put_fails.store(true, Ordering::SeqCst);
    add(&rig.dispatch, "Second");
    assert_eq!(members(), 0, "no key was saved");
    rig.keys.put_fails.store(false, Ordering::SeqCst);
    let (saving, release) = held_at(&rig, Op::Put, |dispatch| add(dispatch, "Second"));
    assert_eq!(members(), 0, "the key is still being saved");
    release.send(()).unwrap();
    assert!(saving.join().unwrap()["output"].is_string());
    assert_eq!(members(), 1);
    db.execute_batch("DELETE FROM model_pool_members").unwrap();
    rig.keys.delete_fails.store(true, Ordering::SeqCst);
    let held = names(&rig.dispatch).len();
    let seq: i64 = db
        .query_row("SELECT seq FROM model_accounts", [], |row| row.get(0))
        .unwrap();
    remove(&rig.dispatch, &seq.to_string());
    assert_eq!(names(&rig.dispatch).len(), held, "the removal was not done");
    assert_eq!(members(), 0, "an account that stays is no new one");
}

#[test]
fn removing_one_of_two_accounts_makes_the_pool_of_the_other() {
    let rig = rig();
    add(&rig.dispatch, "First");
    add(&rig.dispatch, "Second");
    let db = crate::store::open(rig.root.path()).unwrap();
    db.execute_batch(
        "DELETE FROM model_pools; DELETE FROM model_pool_members; DELETE FROM model_first_pool;",
    )
    .unwrap();
    rig.keys.delete_fails.store(true, Ordering::SeqCst);
    remove(&rig.dispatch, "1");
    assert_eq!(
        count(&db, "model_pools"),
        0,
        "both accounts are still there"
    );
    rig.keys.delete_fails.store(false, Ordering::SeqCst);
    remove(&rig.dispatch, "1");
    let member = db.query_row("SELECT account FROM model_pool_members", [], |row| {
        row.get::<_, i64>(0)
    });
    assert_eq!(member.unwrap(), 2);
}

#[test]
fn a_save_against_a_locked_keychain_can_be_tried_again() {
    let rig = rig();
    rig.keys.down.store(true, Ordering::SeqCst);
    let reply = add(&rig.dispatch, "Router");
    assert_eq!(reply["refusal"]["code"], "account_key_unsaved", "{reply}");
    assert_eq!(names(&rig.dispatch), Vec::<String>::new());
    rig.keys.down.store(false, Ordering::SeqCst);
    let again = add(&rig.dispatch, "Router");
    assert!(again["output"].is_string(), "{again}");
    assert_eq!(names(&rig.dispatch), ["Router"]);
}

#[test]
fn a_save_the_next_start_cannot_clear_does_not_block_the_same_add() {
    let rig = rig();
    let (parked, release) = held_at(&rig, Op::Put, |dispatch| add(dispatch, "Router"));
    rig.keys.down.store(true, Ordering::SeqCst);
    let left = LeftKeys::read(rig.root.path());
    left.use_store(Arc::clone(&rig.keys) as _);
    left.clear();
    rig.keys.down.store(false, Ordering::SeqCst);
    let again = add(&rig.dispatch, "Router");
    assert!(again["output"].is_string(), "{again}");
    release.send(()).unwrap();
    let late = parked.join().unwrap();
    assert_eq!(late["refusal"]["code"], "account_key_unsaved", "{late}");
    assert_eq!(names(&rig.dispatch), ["Router"]);
    assert_eq!(rows(&rig), (1, 0));
    assert_eq!(rig.keys.held(), 1);
}

#[test]
fn a_repeated_press_adds_one_account() {
    let rig = rig();
    let (first, release) = held_at(&rig, Op::Put, |dispatch| add(dispatch, "Router"));
    let again = add(&rig.dispatch, "Router");
    assert_eq!(again["refusal"]["code"], "account_busy", "{again}");
    release.send(()).unwrap();
    assert!(first.join().unwrap()["output"].is_string());
    assert_eq!(names(&rig.dispatch), ["Router"]);
    assert_eq!(rows(&rig), (1, 0));
}

#[test]
fn a_remove_that_crosses_an_add_leaves_the_account_whole() {
    let rig = rig();
    let (adding, release) = held_at(&rig, Op::Put, |dispatch| add(dispatch, "Router"));
    let crossed = remove(&rig.dispatch, "1");
    assert_eq!(crossed["refusal"]["code"], "account_not_found", "{crossed}");
    release.send(()).unwrap();
    assert_eq!(adding.join().unwrap()["output"], "1");
    assert_eq!(names(&rig.dispatch), ["Router"]);
    assert_eq!(rig.keys.held(), 1);
}

#[test]
fn a_stalled_removal_holds_up_no_other_write_and_runs_once() {
    let rig = rig();
    add(&rig.dispatch, "Router");
    let (first, release) = held_at(&rig, Op::Delete, |dispatch| remove(dispatch, "1"));
    assert!(rig.dispatch.writer.try_lock().is_ok(), "the store is free");
    assert_eq!(names(&rig.dispatch), Vec::<String>::new());
    let again = remove(&rig.dispatch, "1");
    assert_eq!(again["refusal"]["code"], "account_not_found", "{again}");
    assert!(add(&rig.dispatch, "Other")["output"].is_string());
    release.send(()).unwrap();
    let first = first.join().unwrap();
    assert!(first.get("output").is_some(), "{first}");
    assert_eq!(names(&rig.dispatch), ["Other"]);
    assert_eq!(rows(&rig), (1, 0));
    assert_eq!(rig.keys.held(), 1);
}

#[test]
fn a_key_that_cannot_be_forgotten_keeps_the_account_and_its_pool() {
    let rig = rig();
    add(&rig.dispatch, "Router");
    let db = crate::store::open(rig.root.path()).unwrap();
    assert_eq!(count(&db, "model_pool_members"), 1);
    rig.keys.delete_fails.store(true, Ordering::SeqCst);
    let reply = remove(&rig.dispatch, "1");
    assert_eq!(reply["refusal"]["code"], "account_key_kept", "{reply}");
    assert_eq!(names(&rig.dispatch), ["Router"]);
    assert_eq!(count(&db, "model_pool_members"), 1);
    assert_eq!(rows(&rig), (1, 0));
    assert_eq!(rig.keys.held(), 1);
}

/// Parks one call at its keychain step for good, as a killed host leaves it, then clears
/// what it left as the next start does. Inputs: the rig, the step and the call.
fn killed_and_started_again(
    rig: &Rig,
    op: Op,
    work: impl FnOnce(&Dispatch) -> Value + Send + 'static,
) {
    let (parked, release) = held_at(rig, op, work);
    let left = LeftKeys::read(rig.root.path());
    left.use_store(Arc::clone(&rig.keys) as _);
    left.clear();
    assert_eq!(rows(rig), (0, 0));
    assert_eq!(rig.keys.held(), 0);
    release.send(()).unwrap();
    parked.join().unwrap();
    assert_eq!(rows(rig), (0, 0), "nothing comes back");
    assert_eq!(rig.keys.held(), 0, "nothing comes back");
}

#[test]
fn a_host_stopped_while_saving_leaves_nothing_after_the_next_start() {
    let rig = rig();
    killed_and_started_again(&rig, Op::Put, |dispatch| add(dispatch, "Router"));
}

#[test]
fn a_host_stopped_while_removing_finishes_the_removal_at_the_next_start() {
    let rig = rig();
    add(&rig.dispatch, "Router");
    killed_and_started_again(&rig, Op::Delete, |dispatch| remove(dispatch, "1"));
}

/// Another connection that holds the store's write lock until it is dropped.
fn busy(rig: &Rig) -> Connection {
    let db = crate::store::open(rig.root.path()).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    db
}

/// Runs a call up to its keychain step, makes the store busy, then lets the step finish.
/// Inputs: the rig, the step and the call. Output: the holder of the store and the reply.
fn busy_after(
    rig: &Rig,
    op: Op,
    work: impl FnOnce(&Dispatch) -> Value + Send + 'static,
) -> (Connection, Value) {
    let (running, release) = held_at(rig, op, work);
    let holder = busy(rig);
    release.send(()).unwrap();
    let (answered, answer) = channel();
    std::thread::spawn(move || answered.send(running.join().unwrap()));
    let reply = answer
        .recv_timeout(WAIT)
        .expect("the press is answered while the store is busy");
    (holder, reply)
}

fn wait_until(what: &str, done: impl Fn() -> bool) {
    let start = std::time::Instant::now();
    while !done() {
        assert!(start.elapsed() < WAIT, "never: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn an_add_that_meets_a_busy_store_finishes_by_itself() {
    let rig = rig();
    let (holder, reply) = busy_after(&rig, Op::Put, |dispatch| add(dispatch, "Router"));
    assert_eq!(reply["refusal"]["code"], "account_busy", "{reply}");
    let pressed = add(&rig.dispatch, "Router");
    assert_eq!(pressed["refused"], "session_store_failed", "{pressed}");
    drop(holder);
    wait_until("the account shows", || names(&rig.dispatch) == ["Router"]);
    assert_eq!(rows(&rig), (1, 0));
    assert_eq!(rig.keys.held(), 1);
    assert_eq!(told(&rig).len(), 2, "screens hear again once it shows");
}

#[test]
fn a_removal_that_meets_a_busy_store_finishes_by_itself() {
    let rig = rig();
    add(&rig.dispatch, "Router");
    let db = crate::store::open(rig.root.path()).unwrap();
    db.execute_batch("INSERT INTO model_pool_members(pool,position,account) VALUES('p',0,1);")
        .unwrap();
    let (holder, reply) = busy_after(&rig, Op::Delete, |dispatch| remove(dispatch, "1"));
    assert!(reply.get("output").is_some(), "the key is gone: {reply}");
    assert_eq!(names(&rig.dispatch), Vec::<String>::new());
    drop(holder);
    wait_until("the account is gone", || rows(&rig) == (0, 0));
    assert_eq!(count(&db, "model_pool_members"), 0);
    assert_eq!(rig.keys.held(), 0);
}

#[test]
fn a_kept_key_that_meets_a_busy_store_shows_its_account_again() {
    let rig = rig();
    add(&rig.dispatch, "Router");
    rig.keys.delete_fails.store(true, Ordering::SeqCst);
    let (holder, reply) = busy_after(&rig, Op::Delete, |dispatch| remove(dispatch, "1"));
    assert_eq!(reply["refusal"]["code"], "account_key_kept", "{reply}");
    drop(holder);
    wait_until("the account is back", || names(&rig.dispatch) == ["Router"]);
    assert_eq!(rows(&rig), (1, 0));
}

#[test]
fn a_store_busy_only_for_a_moment_still_answers_the_add() {
    let rig = rig();
    let (adding, release) = held_at(&rig, Op::Put, |dispatch| add(dispatch, "Router"));
    let holder = busy(&rig);
    release.send(()).unwrap();
    wait_until("the last write is being tried again", || {
        Arc::strong_count(&rig.dispatch.serving) > 1
    });
    assert!(
        rig.dispatch.writer.try_lock().is_ok(),
        "no call waits behind the retry"
    );
    drop(holder);
    let reply = adding.join().unwrap();
    assert_eq!(reply["output"], "1", "{reply}");
    assert_eq!(names(&rig.dispatch), ["Router"]);
}

#[test]
fn a_stopped_host_leaves_the_retry_and_its_mark_to_the_next_start() {
    let rig = rig();
    let (holder, reply) = busy_after(&rig, Op::Put, |dispatch| add(dispatch, "Router"));
    assert_eq!(reply["refusal"]["code"], "account_busy", "{reply}");
    rig.dispatch.serving.stop();
    wait_until("the retry ends", || {
        Arc::strong_count(&rig.dispatch.serving) == 1
    });
    drop(holder);
    assert_eq!(rows(&rig), (1, 1));
    let left = LeftKeys::read(rig.root.path());
    left.use_store(Arc::clone(&rig.keys) as _);
    left.clear();
    assert_eq!(rows(&rig), (0, 0));
    assert_eq!(rig.keys.held(), 0);
}

/// The calls that change one account, each on account 1.
fn changes() -> [(&'static str, Value); 3] {
    [
        ("model.rename", json!({"account": "1", "name": "Other"})),
        (
            "model.set_plan",
            json!({"plan": {"account": "1", "rank": 3, "reserve_percent": 10,
                "pin": "never_use"}}),
        ),
        (
            "model.set_reset",
            json!({"account": "1", "window": "weekly", "at_ms": "5"}),
        ),
    ]
}

fn stored_account(rig: &Rig) -> (String, Option<i64>, i64, Option<String>, Option<i64>) {
    crate::store::open(rig.root.path())
        .unwrap()
        .query_row(
            "SELECT name, rank, reserve_percent, pin, week_reset_override FROM model_accounts",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .unwrap()
}

#[test]
fn an_account_being_saved_takes_no_change_and_is_still_added_once() {
    let rig = rig();
    let (adding, release) = held_at(&rig, Op::Put, |dispatch| add(dispatch, "Router"));
    let before = stored_account(&rig);
    for (capability, input) in changes() {
        let reply = call(&rig.dispatch, capability, &input);
        assert_eq!(
            reply["refusal"]["code"], "account_not_found",
            "{capability}: {reply}"
        );
    }
    assert_eq!(stored_account(&rig), before);
    let again = add(&rig.dispatch, "Router");
    assert_eq!(again["refusal"]["code"], "account_busy", "{again}");
    release.send(()).unwrap();
    assert!(adding.join().unwrap()["output"].is_string());
    for (capability, input) in changes() {
        let reply = call(&rig.dispatch, capability, &input);
        assert!(reply.get("output").is_some(), "{capability}: {reply}");
    }
    assert_eq!(names(&rig.dispatch), ["Other"]);
}
