use super::tests::{MemoryStore, over};
use super::{Dispatch, Phase};
use bus_gateway::Grants;
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use kernel_security::secret::SecretString;
use kernel_security::secrets::OwnerEntry;
use sdk::Tier;
use serde_json::{Value, json};
use std::sync::Arc;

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
