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
