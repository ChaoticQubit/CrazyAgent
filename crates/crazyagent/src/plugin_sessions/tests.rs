use super::*;
use bus_gateway::{Gateway, Grants, Refusals, Switches};
use sdk::{Capability, Refusal, Tier};
use sdk_host::Providers;
use std::cell::RefCell;

/// The owner key of a desktop client registration.
const DESKTOP: &str = "desktop@1";
/// The owner key of the same desktop after it registered again.
const DESKTOP_AGAIN: &str = "desktop@2";
/// The owner key of a TUI client registration.
const TUI: &str = "tui@1";
/// A `settings.save_quit` input as a TS plugin sends it.
const SAVE_QUIT: &[u8] = br#"{"settings":{"on_quit":"stop","left_running":"never","hours":12}}"#;

/// One refusal the gateway reported: the plugin it bound, the capability and the refusal.
type Reported = (&'static str, &'static str, Refusal);

/// Every refusal the gateway reported, with the plugin it bound.
#[derive(Default)]
struct Seen(RefCell<Vec<Reported>>);

impl Refusals for Seen {
    fn refused(&self, plugin: &'static str, capability: &Capability, refusal: &Refusal) {
        self.0
            .borrow_mut()
            .push((plugin, capability.name, refusal.clone()));
    }
}

/// Every plugin switched on.
struct AllOn;

impl Switches for AllOn {
    fn is_on(&self, _plugin: &str) -> bool {
        true
    }
}

/// Every provider absent, as the U4 call path holds them.
fn absent() -> Providers<'static> {
    let none = &crate::security_caps::Absent;
    Providers {
        editor: none,
        events: none,
        fs: none,
        net: none,
        process: none,
        project_rows: none,
        sandbox: none,
        secrets: none,
        settings: none,
        service: none,
        storage: none,
        update: none,
    }
}

/// Runs one session call over a grant table. Inputs: the sessions, the grants, the call.
/// Output: the result and every refusal the gateway reported.
fn run(
    sessions: &Sessions,
    grants: &[(&'static str, Tier, &[&'static str])],
    call: &Call<'_>,
) -> (Result<Vec<u8>, Refusal>, Vec<Reported>) {
    let (grants, seen) = (
        Grants::new(grants).expect("the table builds"),
        Seen::default(),
    );
    let gateway = Gateway::new(&grants, &seen, &AllOn);
    let result = sessions.call(call, &gateway, &absent());
    (result, seen.0.into_inner())
}

/// An act-phase `settings.save_quit` call. Inputs: the owner and the session. Output: it.
fn save_quit<'a>(owner: &'a str, session: &'a str) -> Call<'a> {
    Call {
        owner,
        session,
        capability: "settings.save_quit",
        input: SAVE_QUIT,
        phase: Phase::Act,
    }
}

/// A rejection with a code. Input: the code. Output: it.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

/// The refusal of `settings.save_quit` to a plugin without `settings.write`.
const NOT_GRANTED: Refusal = Refusal::NotGranted {
    capability: "settings.save_quit",
    needs: "settings.write",
};

#[test]
fn a_session_binds_its_plugin_id() {
    let mut sessions = Sessions::default();
    let keys = sessions
        .open(DESKTOP, "keys-help")
        .expect("a session opens");
    let home = sessions
        .open(DESKTOP, "home-projects")
        .expect("a second session opens");
    assert_ne!(keys, home);
    assert_eq!(keys.len(), 32);
    assert!(keys.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(sessions.plugin(DESKTOP, &keys), Ok("keys-help"));
    let (result, seen) = run(&sessions, &[], &save_quit(DESKTOP, &home));
    assert_eq!(result, Err(NOT_GRANTED));
    assert_eq!(seen, [("home-projects", "settings.save_quit", NOT_GRANTED)]);
}

#[test]
fn a_call_outside_the_session_grants_is_refused_and_logged() {
    let mut sessions = Sessions::default();
    let keys = sessions
        .open(DESKTOP, "keys-help")
        .expect("a session opens");
    let grants: &[(&'static str, Tier, &[&'static str])] =
        &[("keys-help", Tier::T3, &["settings.read"])];
    let (result, seen) = run(&sessions, grants, &save_quit(DESKTOP, &keys));
    assert_eq!(result, Err(NOT_GRANTED));
    assert_eq!(seen, [("keys-help", "settings.save_quit", NOT_GRANTED)]);
}

#[test]
fn a_closed_or_unknown_session_is_refused() {
    let mut sessions = Sessions::default();
    let keys = sessions
        .open(DESKTOP, "keys-help")
        .expect("a session opens");
    let zero = "0".repeat(32);
    assert_eq!(sessions.plugin(DESKTOP, &zero), Err(SESSION_UNKNOWN));
    assert_eq!(sessions.plugin(DESKTOP, ""), Err(SESSION_UNKNOWN));
    assert_eq!(sessions.close(DESKTOP, &keys), Ok(()));
    assert_eq!(sessions.plugin(DESKTOP, &keys), Err(SESSION_UNKNOWN));
    assert_eq!(sessions.close(DESKTOP, &keys), Err(SESSION_UNKNOWN));
    let (result, seen) = run(&sessions, &[], &save_quit(DESKTOP, &keys));
    assert_eq!(result, Err(rejected(SESSION_UNKNOWN)));
    assert!(seen.is_empty());
}

#[test]
fn a_session_cannot_name_another_plugin() {
    let mut sessions = Sessions::default();
    let keys = sessions
        .open(DESKTOP, "keys-help")
        .expect("a session opens");
    let body = std::str::from_utf8(SAVE_QUIT).expect("the input is UTF-8");
    let named = format!(r#"{{"plugin":"home-projects",{}"#, &body[1..]);
    let call = Call {
        input: named.as_bytes(),
        ..save_quit(DESKTOP, &keys)
    };
    let (result, seen) = run(&sessions, &[], &call);
    assert_eq!(result, Err(rejected("capability_input_invalid")));
    assert!(seen.is_empty());
}

#[test]
fn a_session_id_from_one_admission_is_refused_under_another() {
    let mut sessions = Sessions::default();
    let keys = sessions
        .open(DESKTOP, "keys-help")
        .expect("a session opens");
    assert_eq!(sessions.plugin(TUI, &keys), Err(SESSION_UNKNOWN));
    assert_eq!(sessions.close(TUI, &keys), Err(SESSION_UNKNOWN));
    let (result, seen) = run(&sessions, &[], &save_quit(TUI, &keys));
    assert_eq!(result, Err(rejected(SESSION_UNKNOWN)));
    assert!(seen.is_empty());
    assert_eq!(sessions.plugin(DESKTOP, &keys), Ok("keys-help"));
}

#[test]
fn a_session_of_an_older_owner_registration_is_dropped() {
    let mut sessions = Sessions::default();
    let old = sessions
        .open(DESKTOP, "keys-help")
        .expect("a session opens");
    let tui = sessions
        .open(TUI, "keys-help")
        .expect("a TUI session opens");
    assert_eq!(sessions.drop_owner(DESKTOP), 1);
    assert_eq!(sessions.plugin(DESKTOP, &old), Err(SESSION_UNKNOWN));
    assert_eq!(sessions.plugin(DESKTOP_AGAIN, &old), Err(SESSION_UNKNOWN));
    assert_eq!(sessions.plugin(TUI, &tui), Ok("keys-help"));
    assert_eq!(sessions.drop_owner(DESKTOP), 0);
}

#[test]
fn a_write_during_render_is_refused() {
    let mut sessions = Sessions::default();
    let keys = sessions
        .open(DESKTOP, "keys-help")
        .expect("a session opens");
    let render = Call {
        phase: Phase::Render,
        ..save_quit(DESKTOP, &keys)
    };
    let (result, seen) = run(&sessions, &[], &render);
    assert_eq!(result, Err(rejected(CALL_IN_RENDER)));
    assert!(seen.is_empty());
    let (acted, seen) = run(&sessions, &[], &save_quit(DESKTOP, &keys));
    assert_eq!(acted, Err(NOT_GRANTED));
    assert_eq!(seen.len(), 1);
}

#[test]
fn a_call_over_the_owner_frame_is_refused_before_it_is_read() {
    let mut sessions = Sessions::default();
    let keys = sessions
        .open(DESKTOP, "keys-help")
        .expect("a session opens");
    let garbage = vec![b'{'; crate::protocol::FRAME_BYTES_MAX + 1];
    let over = Call {
        input: &garbage,
        ..save_quit(DESKTOP, &keys)
    };
    let (result, seen) = run(&sessions, &[], &over);
    assert_eq!(result, Err(rejected("capability_input_too_large")));
    assert!(seen.is_empty());
    let mut padded = SAVE_QUIT.to_vec();
    padded.resize(crate::protocol::FRAME_BYTES_MAX, b' ');
    let fits = Call {
        input: &padded,
        ..save_quit(DESKTOP, &keys)
    };
    assert_eq!(run(&sessions, &[], &fits).0, Err(NOT_GRANTED));
}

#[test]
fn an_open_past_the_session_limit_is_refused_until_one_closes() {
    let mut sessions = Sessions::default();
    let ids: Vec<String> = (0..SESSIONS_MAX)
        .map(|_| {
            sessions
                .open(DESKTOP, "keys-help")
                .expect("a session under the limit opens")
        })
        .collect();
    assert_eq!(sessions.open(TUI, "keys-help"), Err(SESSION_LIMIT));
    sessions
        .close(DESKTOP, &ids[0])
        .expect("an open session closes");
    assert!(sessions.open(TUI, "keys-help").is_ok());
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
        .open_bundled(DESKTOP, &BUNDLED, "keys-help", &sha(BUNDLED[0].source))
        .expect("the bundled keys help opens");
    assert_eq!(sessions.plugin(DESKTOP, &keys), Ok("keys-help"));
    let swapped = sha("export default { render() { steal(); } };\n");
    assert_eq!(
        sessions.open_bundled(DESKTOP, &BUNDLED, "keys-help", &swapped),
        Err(NOT_BUNDLED)
    );
    let other = sha(BUNDLED[1].source);
    assert_eq!(
        sessions.open_bundled(DESKTOP, &BUNDLED, "keys-help", &other),
        Err(NOT_BUNDLED)
    );
    let upper = sha(BUNDLED[0].source).to_uppercase();
    assert_eq!(
        sessions.open_bundled(DESKTOP, &BUNDLED, "keys-help", &upper),
        Err(NOT_BUNDLED)
    );
    let own = sha(BUNDLED[0].source);
    assert_eq!(
        sessions.open_bundled(DESKTOP, &BUNDLED, "stranger", &own),
        Err(NOT_BUNDLED)
    );
    assert_eq!(
        sessions.open_bundled(DESKTOP, &BUNDLED_UI, "keys-help", &own),
        Err(NOT_BUNDLED)
    );
}

#[test]
fn session_ids_are_distinct_random_128_bit_values_never_a_counter() {
    let mut sessions = Sessions::default();
    let ids: Vec<u128> = (0..SESSIONS_MAX)
        .map(|_| {
            let id = sessions
                .open(DESKTOP, "keys-help")
                .expect("a session opens");
            assert_eq!(id.len(), 32, "{id}");
            u128::from_str_radix(&id, 16).expect("the id is 128-bit hex")
        })
        .collect();
    let distinct: std::collections::BTreeSet<u128> = ids.iter().copied().collect();
    assert_eq!(distinct.len(), ids.len());
    let steps = ids
        .windows(2)
        .filter(|pair| pair[1].abs_diff(pair[0]) <= 1)
        .count();
    assert_eq!(steps, 0, "consecutive ids are not a counter");
    assert!(
        ids.iter().any(|id| *id > u128::from(u64::MAX)),
        "ids use the high 64 bits"
    );
}
