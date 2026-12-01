use super::*;

#[test]
fn a_session_binds_its_plugin_id() {
    let mut sessions = Sessions::default();
    let keys = sessions.open("keys-help").expect("a session opens");
    let home = sessions
        .open("home-projects")
        .expect("a second session opens");
    assert_ne!(keys, home);
    assert_eq!(keys.len(), 32);
    assert!(keys.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(sessions.plugin(&keys), Ok("keys-help"));
    assert_eq!(sessions.plugin(&home), Ok("home-projects"));
}

#[test]
fn a_closed_or_unknown_session_is_refused() {
    let mut sessions = Sessions::default();
    let keys = sessions.open("keys-help").expect("a session opens");
    assert_eq!(
        sessions.plugin("0".repeat(32).as_str()),
        Err(SESSION_UNKNOWN)
    );
    assert_eq!(sessions.plugin(""), Err(SESSION_UNKNOWN));
    assert_eq!(sessions.close(&keys), Ok(()));
    assert_eq!(sessions.plugin(&keys), Err(SESSION_UNKNOWN));
    assert_eq!(sessions.close(&keys), Err(SESSION_UNKNOWN));
    let again = sessions.open("keys-help").expect("a session opens again");
    sessions.close_all();
    assert_eq!(sessions.plugin(&again), Err(SESSION_UNKNOWN));
}

#[test]
fn an_open_past_the_session_limit_is_refused_until_one_closes() {
    let mut sessions = Sessions::default();
    let ids: Vec<String> = (0..SESSIONS_MAX)
        .map(|_| {
            sessions
                .open("keys-help")
                .expect("a session under the limit opens")
        })
        .collect();
    assert_eq!(sessions.open("keys-help"), Err(SESSION_LIMIT));
    sessions.close(&ids[0]).expect("an open session closes");
    assert!(sessions.open("keys-help").is_ok());
}

/// A bundled list of two UI plugins with small sources.
const BUNDLED: [BundledUi; 2] = [
    BundledUi {
        plugin: "keys-help",
        source: "export default { render() {} };\n",
    },
    BundledUi {
        plugin: "home-projects",
        source: "export default { render() { return 1; } };\n",
    },
];

/// The SHA-256 of a text, lowercase hex. Input: the text. Output: the hex.
fn sha(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

#[test]
fn a_bundled_ui_plugin_opens_only_with_its_own_bundle_hash() {
    let mut sessions = Sessions::default();
    let keys = sessions
        .open_bundled(&BUNDLED, "keys-help", &sha(BUNDLED[0].source))
        .expect("the bundled keys help opens");
    assert_eq!(sessions.plugin(&keys), Ok("keys-help"));
    let swapped = sha("export default { render() { steal(); } };\n");
    assert_eq!(
        sessions.open_bundled(&BUNDLED, "keys-help", &swapped),
        Err(NOT_BUNDLED)
    );
    let other = sha(BUNDLED[1].source);
    assert_eq!(
        sessions.open_bundled(&BUNDLED, "keys-help", &other),
        Err(NOT_BUNDLED)
    );
    let upper = sha(BUNDLED[0].source).to_uppercase();
    assert_eq!(
        sessions.open_bundled(&BUNDLED, "keys-help", &upper),
        Err(NOT_BUNDLED)
    );
    let own = sha(BUNDLED[0].source);
    assert_eq!(
        sessions.open_bundled(&BUNDLED, "stranger", &own),
        Err(NOT_BUNDLED)
    );
    assert_eq!(
        sessions.open_bundled(&BUNDLED_UI, "keys-help", &own),
        Err(NOT_BUNDLED)
    );
}
