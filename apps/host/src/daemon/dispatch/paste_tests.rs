use super::paste::{Asking, Turn};
use super::tests::{MemoryStore, over};
use super::{Dispatch, Phase, secrets_of};
use bus_gateway::Grants;
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use kernel_security::error::StoreError;
use kernel_security::secret::SecretString;
use kernel_security::secrets::OwnerEntry;
use kernel_security::store::{SecretRef, Store};
use sdk::secrets;
use sdk::{Refusal, Tier};
use serde_json::{Value, json};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::serving::Serving;

const KEY: &str = "sk-pasted-canary-4711";

const DRAFT: &str = r#"{"draft":{"provider":"openrouter","method":"api_key","name":"Router","url":null,"model":"a/b","with_key":true}}"#;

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

fn rig() -> (tempfile::TempDir, Dispatch, Arc<MemoryStore>) {
    let root = tempfile::tempdir().unwrap();
    let dispatch = over(root.path(), grants(), &Arc::new(Serving::new()));
    let store = Arc::new(MemoryStore::default());
    dispatch.security.use_store(Arc::clone(&store) as _);
    (root, dispatch, store)
}

fn add(dispatch: &Dispatch) -> Value {
    let reply = dispatch.call("viewer", Phase::Act, "model.add", DRAFT.as_bytes(), None);
    serde_json::from_slice(&reply).unwrap()
}

fn accounts(dispatch: &Dispatch) -> Value {
    let input = json!({"after": null, "limit": 10}).to_string();
    let reply = dispatch.call(
        "viewer",
        Phase::Render,
        "model.accounts",
        input.as_bytes(),
        None,
    );
    serde_json::from_slice::<Value>(&reply).unwrap()["output"]["items"].clone()
}

fn pasted(dispatch: &Dispatch, plugin: &'static str) -> Value {
    let entry = OwnerEntry {
        plugin,
        hosts: vec!["openrouter.ai".to_owned()],
        value: SecretString::new(KEY.as_bytes().to_vec()).unwrap(),
    };
    let reply = dispatch.paste("viewer", "model.add", DRAFT.as_bytes(), entry);
    let text = String::from_utf8(reply).unwrap();
    assert!(!text.contains(KEY), "a reply never carries the key");
    serde_json::from_str(&text).unwrap()
}

/// A nested ask for a key is refused, names the asking plugin and the address's host and
/// keeps no account.
#[test]
fn a_call_that_needs_a_key_names_who_asks_and_where_it_may_go() {
    let (_root, dispatch, store) = rig();
    let reply = add(&dispatch);
    assert_eq!(
        reply["refusal"]["code"], "secret_owner_entry_missing",
        "{reply}"
    );
    assert_eq!(
        reply["ask"],
        json!({"plugin": "model-access", "hosts": ["openrouter.ai"]})
    );
    assert_eq!(accounts(&dispatch), json!([]));
    assert!(store.0.lock().unwrap().is_empty());
}

/// The paste is saved once, by the plugin it names, and only there.
#[test]
fn a_paste_is_saved_only_for_the_plugin_it_names() {
    let (_root, dispatch, store) = rig();
    let other = pasted(&dispatch, "viewer");
    assert_eq!(
        other["refusal"]["code"], "secret_owner_entry_missing",
        "{other}"
    );
    assert!(store.0.lock().unwrap().is_empty());
    let saved = pasted(&dispatch, "model-access");
    assert!(saved["output"].is_string(), "{saved}");
    let held = store.0.lock().unwrap();
    assert_eq!(held.len(), 1);
    let value = held.values().next().unwrap();
    assert!(value.windows(KEY.len()).any(|part| part == KEY.as_bytes()));
    drop(held);
    assert_eq!(accounts(&dispatch).as_array().map(Vec::len), Some(1));
}

#[cfg(unix)]
#[test]
fn an_agent_runs_on_the_key_the_owner_pasted() {
    use crate::agents::Accounts as _;
    use crate::agents::host::HostAccounts;
    for (provider, address, harness, upstream) in [
        (
            "anthropic_api",
            "api.anthropic.com",
            "claude-code",
            "https://api.anthropic.com",
        ),
        (
            "openai_api",
            "api.openai.com",
            "codex",
            "https://api.openai.com/v1",
        ),
        (
            "openrouter",
            "openrouter.ai",
            "codex",
            "https://openrouter.ai/api/v1",
        ),
    ] {
        let (root, dispatch, store) = rig();
        let draft = DRAFT.replace("openrouter", provider);
        let entry = OwnerEntry {
            plugin: "model-access",
            hosts: vec![address.to_owned()],
            value: SecretString::new(KEY.as_bytes().to_vec()).unwrap(),
        };
        let reply = dispatch.paste("viewer", "model.add", draft.as_bytes(), entry);
        let saved: Value = serde_json::from_slice(&reply).unwrap();
        assert!(saved["output"].is_string(), "{saved}");
        let db = crate::store::open(root.path()).unwrap();
        db.execute_batch(
            "INSERT INTO model_pools(id,name) VALUES('p','P');
             INSERT INTO model_pool_projects(pool,project) VALUES('p','p1');
             INSERT INTO model_pool_members(pool,position,account)
             SELECT 'p',0,seq FROM model_accounts;",
        )
        .unwrap();
        let keys = super::SavedKeys::holding(root.path(), store);
        let accounts = HostAccounts(root.path().to_path_buf(), Box::new(keys));
        let picked = accounts.pick(harness, "p1", "look").expect("an account");
        let key = picked.key.expect("a saved key");
        assert_eq!(key.upstream, upstream);
        assert_eq!(key.value.expose(), KEY);
    }
}

#[cfg(unix)]
#[test]
fn a_local_model_reaches_codex_as_2_4_4_gave_it_and_never_claude_code() {
    use crate::agents::Accounts as _;
    use crate::agents::host::HostAccounts;
    use crazyagent_plugin_harnesses::launch::Account;
    let (root, dispatch, store) = rig();
    let draft = r#"{"draft":{"provider":"local","method":"url","name":"L","url":null,"model":"q","with_key":false}}"#;
    let reply = dispatch.call("viewer", Phase::Act, "model.add", draft.as_bytes(), None);
    let saved: Value = serde_json::from_slice(&reply).unwrap();
    assert!(saved["output"].is_string(), "{saved}");
    let db = crate::store::open(root.path()).unwrap();
    db.execute_batch(
        "INSERT INTO model_pools(id,name) VALUES('p','P');
         INSERT INTO model_pool_projects(pool,project) VALUES('p','p1');
         INSERT INTO model_pool_members(pool,position,account)
         SELECT 'p',0,seq FROM model_accounts;",
    )
    .unwrap();
    let keys = super::SavedKeys::holding(root.path(), store);
    let accounts = HostAccounts(root.path().to_path_buf(), Box::new(keys));
    let picked = accounts.pick("codex", "p1", "look").expect("an account");
    assert!(picked.key.is_none());
    let Account::Endpoint { base_url, key_file } = picked.account else {
        panic!("not an address");
    };
    assert!(base_url.starts_with("http://"), "{base_url}");
    assert_eq!(key_file, None);
    assert_eq!(
        accounts.pick("claude-code", "p1", "look").err(),
        Some("agents_no_account")
    );
}

const TOKEN: &str = "gho_PastedCanary4711";

const WAIT: Duration = Duration::from_secs(20);

/// A secret store whose write waits until the test lets it go.
struct Hung {
    inner: MemoryStore,
    entered: Sender<()>,
    release: Mutex<Receiver<()>>,
}

impl Store for Hung {
    fn put(
        &self,
        service: &str,
        name: &str,
        secret: &SecretString,
    ) -> Result<SecretRef, StoreError> {
        self.entered.send(()).unwrap();
        self.release.lock().unwrap().recv().unwrap();
        self.inner.put(service, name, secret)
    }

    fn get(&self, found: &SecretRef) -> Result<SecretString, StoreError> {
        self.inner.get(found)
    }

    fn delete(&self, found: &SecretRef) -> Result<(), StoreError> {
        self.inner.delete(found)
    }

    fn git_credential_helper(
        &self,
        found: &SecretRef,
        username: &str,
    ) -> Result<String, StoreError> {
        self.inner.git_credential_helper(found, username)
    }
}

struct Pasting {
    _root: tempfile::TempDir,
    dispatch: Arc<Dispatch>,
    store: Arc<Hung>,
    entered: Receiver<()>,
    release: Sender<()>,
}

fn hung() -> Pasting {
    let root = tempfile::tempdir().unwrap();
    let grants = Box::leak(Box::new(
        Grants::new_serving(
            &[
                (
                    "github",
                    Tier::T2,
                    &[
                        "net.request",
                        "secrets.find",
                        "secrets.forget",
                        "secrets.put",
                        "storage.read",
                        "storage.write",
                    ],
                ),
                ("screen", Tier::T3, &["github.account", "github.read"]),
            ],
            &[("github", "github")],
            &PERMISSIONS,
        )
        .unwrap(),
    ));
    let dispatch = over(root.path(), grants, &Arc::new(Serving::new()));
    let (entered_to, entered) = channel();
    let (release, released) = channel();
    let store = Arc::new(Hung {
        inner: MemoryStore::default(),
        entered: entered_to,
        release: Mutex::new(released),
    });
    dispatch.security.use_store(Arc::clone(&store) as _);
    Pasting {
        _root: root,
        dispatch: Arc::new(dispatch),
        store,
        entered,
        release,
    }
}

fn github(dispatch: &Dispatch, verb: &str) -> Value {
    let reply = dispatch.call("screen", Phase::Act, verb, b"{}", None);
    serde_json::from_slice(&reply).unwrap()
}

fn state(dispatch: &Dispatch) -> Value {
    let reply = dispatch.call("screen", Phase::Render, "github.status", b"{}", None);
    serde_json::from_slice::<Value>(&reply).unwrap()["output"]["state"].clone()
}

fn paste_token(pasting: &Pasting) -> std::thread::JoinHandle<Value> {
    let dispatch = Arc::clone(&pasting.dispatch);
    std::thread::spawn(move || {
        let entry = OwnerEntry {
            plugin: "github",
            hosts: super::paste::hosts_of("github.save_token", b"{}"),
            value: SecretString::new(TOKEN.as_bytes().to_vec()).unwrap(),
        };
        let reply = dispatch.paste("screen", "github.save_token", b"{}", entry);
        serde_json::from_slice(&reply).unwrap()
    })
}

#[test]
fn a_paste_asks_for_a_token_that_may_go_only_to_github() {
    let pasting = hung();
    let asked = github(&pasting.dispatch, "github.save_token");
    if cfg!(target_os = "linux") {
        assert_eq!(
            asked["refusal"]["code"], "github_sign_in_unavailable",
            "{asked}"
        );
        assert_eq!(state(&pasting.dispatch), "signed_out");
        return;
    }
    assert_eq!(
        asked["ask"],
        json!({"plugin": "github", "hosts": ["api.github.com", "github.com"]}),
        "{asked}"
    );
    assert_eq!(state(&pasting.dispatch), "signed_out");
}

#[test]
fn a_secret_store_that_hangs_on_a_paste_stops_no_other_write() {
    let pasting = hung();
    let pasted = paste_token(&pasting);
    if cfg!(target_os = "linux") {
        let reply = pasted.join().expect("the paste ends");
        assert_eq!(
            reply["refusal"]["code"], "github_sign_in_unavailable",
            "{reply}"
        );
        assert!(
            pasting.entered.try_recv().is_err(),
            "no secret store is reached"
        );
        assert_eq!(state(&pasting.dispatch), "signed_out");
        return;
    }
    pasting
        .entered
        .recv_timeout(WAIT)
        .expect("the store is reached");
    assert_eq!(
        state(&pasting.dispatch),
        "checking",
        "the row is there first"
    );
    let dispatch = Arc::clone(&pasting.dispatch);
    let (done, finished) = channel();
    std::thread::spawn(move || done.send(github(&dispatch, "github.sign_out")));
    let other = finished.recv_timeout(WAIT).expect("the other write ends");
    assert!(other["output"].is_null(), "{other}");
    assert!(other["refusal"].is_null(), "{other}");
    pasting.release.send(()).unwrap();
    let reply = pasted.join().unwrap();
    assert!(reply["refusal"].is_null(), "{reply}");
    assert_eq!(state(&pasting.dispatch), "signed_out");
    let kept = pasting.store.inner.0.lock().unwrap();
    assert_eq!(kept.len(), 1, "queued to be deleted by the worker");
    let value = String::from_utf8_lossy(kept.values().next().unwrap()).into_owned();
    assert!(value.contains("api.github.com,github.com") && value.ends_with(TOKEN));
}

#[test]
fn a_paste_under_the_store_lock_reaches_no_keychain() {
    let (_root, dispatch, store) = rig();
    let entry = || OwnerEntry {
        plugin: "model-access",
        hosts: vec!["openrouter.ai".to_owned()],
        value: SecretString::new(KEY.as_bytes().to_vec()).unwrap(),
    };
    let put = |turn: &Turn| {
        let secrets = secrets_of(&dispatch.security, Some(entry()));
        let asking = Asking {
            inner: &secrets,
            turn,
        };
        secrets::Provide::put_from_owner(&asking, "model-access", "account-1".to_owned())
    };
    let turn = Turn::pasting(entry());
    let rename = br#"{"account":"1","name":"Other"}"#;
    dispatch.write("viewer", "model.rename", rename, None, &turn);
    let refused = put(&turn).err();
    assert!(
        matches!(&refused, Some(Refusal::Rejected { code }) if code == "secret_paste_unserved"),
        "{refused:?}"
    );
    assert!(store.0.lock().unwrap().is_empty());
    assert!(
        put(&Turn::pasting(entry())).is_ok(),
        "a paste outside the lock is stored"
    );
    assert_eq!(store.0.lock().unwrap().len(), 1);
}
