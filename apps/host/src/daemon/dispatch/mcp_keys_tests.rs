use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(unix)]
use std::time::{Duration, Instant};

use kernel_security::error::StoreError;
use kernel_security::secret::SecretString;
use kernel_security::secrets::OwnerEntry;
use kernel_security::store::{SecretRef, Store};
use serde_json::{Value, json};

use super::tests::{MemoryStore, over};
use super::{Dispatch, Phase};
use crate::gateway::bundled_grants;
#[cfg(unix)]
use crate::poll_support::poll_until;
#[cfg(unix)]
use crate::projects_served_tests::owner_confirmed;
use crate::serving::Serving;

const KEY: &str = "pasted-canary-4711";

struct Rig {
    root: tempfile::TempDir,
    dispatch: Dispatch,
    store: Arc<MemoryStore>,
}

impl Rig {
    fn new() -> Self {
        let store = Arc::new(MemoryStore::default());
        Self::over(Arc::clone(&store) as _, store)
    }

    /// A rig whose dispatch keeps keys through `opened`, which holds them in `store`.
    fn over(opened: Arc<dyn Store>, store: Arc<MemoryStore>) -> Self {
        let root = tempfile::tempdir().unwrap();
        let dispatch = over(root.path(), bundled_grants(), &Arc::new(Serving::new()));
        dispatch.security.use_store(opened);
        let rig = Self {
            root,
            dispatch,
            store,
        };
        let draft = json!({ "runs": ["/bin/docs", "serve"], "url": null, "keys": ["API_KEY"] });
        rig.done(
            "mcp.add",
            &json!({ "id": "docs", "project": null, "draft": draft }),
        );
        rig
    }

    fn call(&self, capability: &str, input: &Value) -> Value {
        let input = input.to_string();
        let reply = self
            .dispatch
            .call("mcp-ui", Phase::Act, capability, input.as_bytes(), None);
        serde_json::from_slice(&reply).unwrap()
    }

    fn done(&self, capability: &str, input: &Value) {
        let reply = self.call(capability, input);
        assert!(reply.get("output").is_some(), "{capability}: {reply}");
    }

    fn paste(&self, reaches: &str) -> Value {
        self.pasted(reaches, KEY)
    }

    fn pasted(&self, reaches: &str, key: &str) -> Value {
        let input = json!({ "id": "docs", "name": "API_KEY", "reaches": reaches }).to_string();
        let entry = OwnerEntry {
            plugin: "mcp",
            hosts: super::paste::hosts_of("mcp.save_secret", input.as_bytes()),
            value: SecretString::new(key.as_bytes().to_vec()).unwrap(),
        };
        let reply = self
            .dispatch
            .paste("mcp-ui", "mcp.save_secret", input.as_bytes(), entry);
        serde_json::from_slice(&reply).unwrap()
    }

    fn saved(&self) -> Value {
        self.call("mcp.servers", &json!({ "project": null }))["output"][0]["keys"][0]["saved"]
            .clone()
    }

    fn items(&self) -> Vec<Vec<u8>> {
        self.store.0.lock().unwrap().values().cloned().collect()
    }
}

#[test]
fn a_key_is_asked_for_and_stored_for_its_server_alone_and_in_no_file_of_the_state() {
    let rig = Rig::new();
    let input = json!({ "id": "docs", "name": "API_KEY", "reaches": "/bin/docs serve" });
    let asked = rig.call("mcp.save_secret", &input);
    assert_eq!(asked["refusal"]["code"], "secret_owner_entry_missing");
    assert_eq!(
        asked["ask"],
        json!({ "plugin": "mcp", "hosts": ["mcp-server:docs"] })
    );
    assert!(rig.items().is_empty());
    let saved = rig.paste("/bin/docs serve");
    assert!(saved.get("output").is_some(), "{saved}");
    let items = rig.items();
    assert_eq!(items.len(), 1);
    let item = String::from_utf8(items[0].clone()).unwrap();
    assert!(
        item.contains("mcp-server:docs|") && item.ends_with(KEY),
        "{item}"
    );
    assert_eq!(rig.saved(), true);
    assert!(!saved.to_string().contains(KEY));
    for entry in std::fs::read_dir(rig.root.path()).unwrap() {
        let path = entry.unwrap().path();
        let bytes = std::fs::read(&path).unwrap_or_default();
        assert!(
            !bytes.windows(KEY.len()).any(|part| part == KEY.as_bytes()),
            "{path:?}"
        );
    }
}

#[test]
fn a_key_of_an_address_is_stored_for_that_host_and_port_and_given_out_for_no_other() {
    const URL: &str = "https://docs.example:8443/mcp?team=7";
    let rig = Rig::new();
    rig.done("mcp.remove", &json!({ "id": "docs" }));
    let draft = json!({ "runs": null, "url": URL, "keys": ["API_KEY"] });
    rig.done(
        "mcp.add",
        &json!({ "id": "docs", "project": null, "draft": draft }),
    );
    let input = json!({ "id": "docs", "name": "API_KEY", "reaches": URL });
    let asked = rig.call("mcp.save_secret", &input);
    assert_eq!(asked["ask"]["hosts"], json!(["docs.example:8443"]));
    let saved = rig.paste(URL);
    assert!(saved.get("output").is_some(), "{saved}");
    let read = |url: Option<&str>| {
        let given = super::security::server_key(&rig.dispatch.security, "docs", url, "key-1");
        given.map(|value| value.expose().to_owned())
    };
    assert_eq!(read(Some(URL)).as_deref(), Some(KEY));
    for other in [
        None,
        Some("https://docs.example/mcp"),
        Some("https://other.example:8443/mcp"),
    ] {
        assert_eq!(read(other), None, "{other:?}");
    }
}

#[test]
fn a_key_under_16_characters_is_saved_for_a_command_and_refused_for_an_address() {
    const URL: &str = "https://docs.example/mcp";
    let rig = Rig::new();
    let saved = rig.pasted("/bin/docs serve", "short-key");
    assert!(saved.get("output").is_some(), "{saved}");
    rig.done("mcp.remove", &json!({ "id": "docs" }));
    let draft = json!({ "runs": null, "url": URL, "keys": ["API_KEY"] });
    rig.done(
        "mcp.add",
        &json!({ "id": "docs", "project": null, "draft": draft }),
    );
    let refused = rig.pasted(URL, "123456789012345");
    assert_eq!(refused["refusal"]["code"], "mcp_key_short", "{refused}");
    assert!(rig.items().is_empty());
    assert_eq!(rig.saved(), false);
    let saved = rig.pasted(URL, "1234567890123456");
    assert!(saved.get("output").is_some(), "{saved}");
    assert_eq!(rig.saved(), true);
}

#[derive(Default)]
struct Read {
    kept: Arc<MemoryStore>,
    times: AtomicUsize,
}

impl Store for Read {
    fn put(
        &self,
        service: &str,
        account: &str,
        secret: &SecretString,
    ) -> Result<SecretRef, StoreError> {
        self.kept.put(service, account, secret)
    }

    fn get(&self, found: &SecretRef) -> Result<SecretString, StoreError> {
        self.times.fetch_add(1, Ordering::SeqCst);
        self.kept.get(found)
    }

    fn delete(&self, found: &SecretRef) -> Result<(), StoreError> {
        self.kept.delete(found)
    }

    fn git_credential_helper(&self, found: &SecretRef, host: &str) -> Result<String, StoreError> {
        self.kept.git_credential_helper(found, host)
    }
}

#[test]
fn a_start_reads_no_stored_key() {
    const URL: &str = "https://docs.example/mcp";
    let read = Arc::new(Read::default());
    let rig = Rig::over(Arc::clone(&read) as _, Arc::clone(&read.kept));
    rig.done("mcp.remove", &json!({ "id": "docs" }));
    let draft = json!({ "runs": null, "url": URL, "keys": ["API_KEY"] });
    rig.done(
        "mcp.add",
        &json!({ "id": "docs", "project": null, "draft": draft }),
    );
    rig.pasted(URL, "1234567890123456");
    assert_eq!(rig.saved(), true);
    let before = read.times.load(Ordering::SeqCst);
    rig.dispatch.mcp_at_start();
    assert_eq!(read.times.load(Ordering::SeqCst), before);
}

#[test]
fn a_key_for_a_server_the_owner_did_not_see_is_not_stored() {
    let rig = Rig::new();
    let refused = rig.paste("/bin/other");
    assert_eq!(
        refused["refusal"]["code"], "mcp_server_changed",
        "{refused}"
    );
    assert!(rig.items().is_empty());
    assert_eq!(rig.saved(), false);
}

#[test]
fn forgetting_a_key_dropping_its_name_or_removing_its_server_deletes_the_value() {
    let rig = Rig::new();
    rig.paste("/bin/docs serve");
    rig.done(
        "mcp.forget_secret",
        &json!({ "id": "docs", "name": "API_KEY" }),
    );
    assert!(rig.items().is_empty(), "forgotten");
    assert_eq!(rig.saved(), false);
    rig.paste("/bin/docs serve");
    let draft = json!({ "runs": ["/bin/docs", "serve"], "url": null, "keys": [] });
    rig.done(
        "mcp.change",
        &json!({ "id": "docs", "draft": draft, "version": "1" }),
    );
    assert!(rig.items().is_empty(), "no longer named");
    let draft = json!({ "runs": ["/bin/docs", "serve"], "url": null, "keys": ["API_KEY"] });
    rig.done(
        "mcp.change",
        &json!({ "id": "docs", "draft": draft, "version": "2" }),
    );
    rig.paste("/bin/docs serve");
    assert_eq!(rig.items().len(), 1);
    rig.done("mcp.remove", &json!({ "id": "docs" }));
    assert!(rig.items().is_empty(), "removed");
}

#[test]
fn a_changed_command_deletes_the_saved_value_from_the_credential_store() {
    let rig = Rig::new();
    rig.paste("/bin/docs serve");
    assert_eq!(rig.items().len(), 1);
    let draft = json!({ "runs": ["/bin/other", "serve"], "url": null, "keys": ["API_KEY"] });
    rig.done(
        "mcp.change",
        &json!({ "id": "docs", "draft": draft, "version": "1" }),
    );
    assert!(rig.items().is_empty(), "{:?}", rig.items().len());
    assert_eq!(rig.saved(), false);
    let shown = rig.call("mcp.servers", &json!({ "project": null }));
    assert_eq!(shown["output"][0]["keys"][0]["cleared"], true);
    rig.paste("/bin/other serve");
    assert_eq!(rig.saved(), true);
    let shown = rig.call("mcp.servers", &json!({ "project": null }));
    assert_eq!(shown["output"][0]["keys"][0]["cleared"], false);
}

#[cfg(unix)]
#[test]
fn a_check_answers_at_once_and_records_why_the_server_could_not_start() {
    let rig = Rig::new();
    let input = json!({ "id": "docs", "runs": ["/bin/docs", "serve"], "url": null, "keys": ["API_KEY"], "project": null, "version": "1" });
    let input = input.to_string();
    let approved = rig.dispatch.call(
        "mcp-ui",
        Phase::Act,
        "mcp.approve",
        input.as_bytes(),
        Some(owner_confirmed("mcp.approve")),
    );
    let approved: Value = serde_json::from_slice(&approved).unwrap();
    assert!(approved.get("output").is_some(), "{approved}");
    rig.done("mcp.check", &json!({ "id": "docs" }));
    let check =
        || rig.call("mcp.servers", &json!({ "project": null }))["output"][0]["check"].clone();
    let until = Instant::now() + Duration::from_secs(10);
    assert!(
        poll_until(until, || check()["running"] == false),
        "{}",
        check()
    );
    assert_eq!(check()["problem"], "a key it needs is not saved");
}

#[test]
fn a_check_the_last_host_left_running_ends_when_the_next_one_starts() {
    let rig = Rig::new();
    rig.dispatch.abandon_checks();
    assert!(rig.call("mcp.servers", &json!({ "project": null }))["output"][0]["check"].is_null());
}
