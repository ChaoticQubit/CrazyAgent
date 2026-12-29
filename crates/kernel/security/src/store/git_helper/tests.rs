use std::collections::BTreeMap;
use std::sync::Mutex;

use super::*;
use crate::secret::SecretString;
use crate::store::reference;

const TOKEN: &str = "gho_token-0123456789";

/// Stored items by reference, holding the bytes exactly as `secrets` frames them.
#[derive(Default)]
struct Items(Mutex<BTreeMap<SecretRef, Vec<u8>>>);

impl Store for Items {
    fn put(&self, _: &str, _: &str, _: &SecretString) -> Result<SecretRef, StoreError> {
        unreachable!("the helper never writes")
    }

    fn get(&self, found: &SecretRef) -> Result<SecretString, StoreError> {
        let item = self.0.lock().unwrap().get(found).cloned();
        SecretString::stored(item.ok_or_else(|| StoreError::code("credential_missing"))?)
    }

    fn delete(&self, _: &SecretRef) -> Result<(), StoreError> {
        unreachable!("the helper never deletes")
    }

    fn git_credential_helper(&self, _: &SecretRef, _: &str) -> Result<String, StoreError> {
        unreachable!("the helper builds no helper")
    }
}

/// What the helper prints for one operation and request over one stored item.
fn answered(item: &str, operation: &str, request: &str) -> String {
    let found = reference("dev.crazyagent.git.github", "token").unwrap();
    let store = Items::default();
    store
        .0
        .lock()
        .unwrap()
        .insert(found.clone(), item.as_bytes().to_vec());
    let mut output = Vec::new();
    answer_git_credential(
        &store,
        &found,
        "x-access-token",
        operation,
        request.as_bytes(),
        &mut output,
    )
    .unwrap();
    String::from_utf8(output).unwrap()
}

#[test]
fn get_answers_the_bare_token_for_a_stored_host_over_https_only() {
    let item = format!(" ca-hosts1|github.com,api.github.com|{TOKEN}");
    assert_eq!(
        answered(&item, "get", "protocol=https\nhost=github.com\n\n"),
        format!("username=x-access-token\npassword={TOKEN}\n")
    );
    for request in [
        "protocol=https\nhost=evil.example\n\n",
        "protocol=https\nhost=github.com.evil.example\n\n",
        "protocol=https\nhost=github.com:8443\n\n",
        "protocol=http\nhost=github.com\n\n",
        "protocol=ssh\nhost=github.com\n\n",
        "host=github.com\n\n",
        "protocol=https\n\n",
        "protocol=https\nhost=evil.example\nhost=github.com\n\n",
        "protocol=http\nprotocol=https\nhost=github.com\n\n",
        "protocol=https\n\nhost=github.com\n\n",
    ] {
        assert_eq!(answered(&item, "get", request), "", "{request:?}");
    }
    for operation in ["store", "erase", "capability"] {
        assert_eq!(
            answered(&item, operation, "protocol=https\nhost=github.com\n\n"),
            "",
            "{operation}"
        );
    }
}

#[test]
fn http_is_answered_for_a_stored_loopback_host_alone() {
    let item = format!(" ca-hosts1|127.0.0.1:9,[::1]:9|{TOKEN}");
    for host in ["127.0.0.1:9", "[::1]:9"] {
        let request = format!("protocol=http\nhost={host}\n\n");
        assert!(answered(&item, "get", &request).contains(TOKEN), "{host}");
    }
}

#[test]
fn an_item_stored_with_no_hosts_is_never_answered() {
    assert_eq!(
        answered(TOKEN, "get", "protocol=https\nhost=github.com\n\n"),
        ""
    );
}

#[test]
fn the_helper_value_names_the_item_and_refuses_what_a_shell_would_read() {
    let found = reference("dev.crazyagent.git.github", "token").unwrap();
    let program = Path::new(if cfg!(windows) {
        r"C:\Program Files\host.exe"
    } else {
        "/opt/Crazy Agent/host"
    });
    let shown = if cfg!(windows) {
        "C:/Program Files/host.exe"
    } else {
        "/opt/Crazy Agent/host"
    };
    let built = |program: &Path, username: &str, keychain: Option<&Path>| {
        helper_value(program, "dev.crazyagent.git", &found, username, keychain)
    };
    assert_eq!(
        built(program, "x-access-token", None).unwrap(),
        format!(
            "!'{shown}' git-credential 'dev.crazyagent.git' 'dev.crazyagent.git.github:token' \
             'x-access-token'"
        )
    );
    assert!(
        built(program, "x-access-token", Some(program))
            .unwrap()
            .ends_with(&format!(
                " 'x-access-token' '{}'",
                program.to_str().unwrap()
            ))
    );
    let quoted = program.with_file_name("o'host");
    assert!(built(&quoted, "x-access-token", None).is_err());
    assert!(built(program, "x-access-token", Some(&quoted)).is_err());
    assert!(built(Path::new("host"), "x-access-token", None).is_err());
    assert!(built(program, "a'b", None).is_err());
    assert!(built(program, "", None).is_err());
}
