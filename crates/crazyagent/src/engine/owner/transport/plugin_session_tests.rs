use super::super::{Protocol, protocol};
use super::{PLUGIN_SESSION_CODES, parse};
use crate::plugin_sessions::{Action, Phase};

fn code<T: std::fmt::Debug>(result: Result<T, crate::engine::EngineError>) -> String {
    result.unwrap_err().0
}

#[test]
fn a_plugin_session_body_is_its_own_protocol() {
    let body = br#"{"plugin_session":{"kind":"close","session":"ab"}}"#;
    assert!(matches!(protocol(body), Ok(Protocol::PluginSession)));
}

#[test]
fn every_plugin_session_action_reads_from_its_json_shape() {
    let cases = [
        (
            r#"{"kind":"open","plugin":"keys-help","sha256":"00"}"#,
            Action::Open {
                plugin: "keys-help".to_owned(),
                sha256: "00".to_owned(),
            },
        ),
        (
            concat!(
                r#"{"kind":"call","session":"ab","#,
                r#""capability":"settings.save_quit","input":"{}","phase":"render"}"#
            ),
            Action::Call {
                session: "ab".to_owned(),
                capability: "settings.save_quit".to_owned(),
                input: "{}".to_owned(),
                phase: Phase::Render,
            },
        ),
        (
            r#"{"kind":"call","session":"ab","capability":"x.y","input":"{}","phase":"act"}"#,
            Action::Call {
                session: "ab".to_owned(),
                capability: "x.y".to_owned(),
                input: "{}".to_owned(),
                phase: Phase::Act,
            },
        ),
        (
            r#"{"kind":"close","session":"ab"}"#,
            Action::Close {
                session: "ab".to_owned(),
            },
        ),
    ];
    for (action, expected) in cases {
        let body = format!(r#"{{"plugin_session":{action}}}"#);
        assert_eq!(parse(body.as_bytes()).unwrap(), expected, "{action}");
    }
}

#[test]
fn a_plugin_session_body_naming_a_plugin_caller_or_unknown_field_is_refused() {
    for body in [
        r#"{"plugin_session":{"kind":"close","session":"ab"},"plugin":"x"}"#,
        concat!(
            r#"{"plugin_session":{"kind":"call","session":"ab","#,
            r#""capability":"c.d","input":"{}","phase":"act","plugin":"x"}}"#
        ),
        concat!(
            r#"{"plugin_session":{"kind":"call","session":"ab","#,
            r#""capability":"c.d","input":"{}","phase":"act","caller":"x"}}"#
        ),
        r#"{"plugin_session":{"kind":"call","session":"ab","capability":"c.d","input":"{}"}}"#,
        concat!(
            r#"{"plugin_session":{"kind":"call","session":"ab","#,
            r#""capability":"c.d","input":"{}","phase":"draw"}}"#
        ),
        r#"{"plugin_session":{"kind":"subscribe","session":"ab"}}"#,
        r#"{"plugin_session":"close"}"#,
    ] {
        assert_eq!(
            code(parse(body.as_bytes())),
            "plugin_session_request_invalid",
            "{body}"
        );
    }
}

#[test]
fn a_plugin_session_body_over_one_frame_is_refused_before_it_is_read() {
    let mut body = br#"{"plugin_session":{"kind":"close","session":"ab"}}"#.to_vec();
    body.resize(crate::protocol::FRAME_BYTES_MAX + 1, b' ');
    assert_eq!(code(parse(&body)), "plugin_session_request_bounds");
}

#[test]
fn every_plugin_session_code_is_named_once() {
    let mut seen = std::collections::BTreeSet::new();
    for code in PLUGIN_SESSION_CODES {
        assert!(seen.insert(*code), "{code}");
    }
    for code in [
        "plugin_session_request_invalid",
        "plugin_session_request_bounds",
        "plugin_session_unknown",
        "plugin_session_limit",
        "plugin_session_entropy_unavailable",
        "plugin_ui_not_bundled",
        "owner_grant_stale_or_revoked",
    ] {
        assert!(PLUGIN_SESSION_CODES.contains(&code), "{code}");
    }
}
