use super::*;
use crate::plugin_sessions::{
    Action, Answer, BUNDLED_UI, NOT_BUNDLED, Phase, SESSION_UNKNOWN, State, serve_plugin_session,
};
use crate::sdk_slice::{EngineRefusals, KIND_CALL_REFUSED, bundled_grants, call_refused_closed};
use crate::state_log::fence;
use bus_gateway::Grants;
use kernel_plugin_host::generated::permissions::{BUNDLED_GRANTS, PERMISSIONS};
use kernel_plugin_host::permission::{BundledGrant, Tier};
use rusqlite::Connection;
use sdk::generated::projects::ProjectPage;
use sha2::{Digest, Sha256};
use std::os::unix::fs::PermissionsExt;

/// The `settings.save_quit` input a plugin sends.
const SAVE_QUIT: &str = r#"{"settings":{"on_quit":"stop","left_running":"never","hours":12}}"#;

/// The `CallRefused` body of keys help refused `settings.save_quit`.
const BODY: &[u8] =
    br#"{"plugin":"keys-help","capability":"settings.save_quit","needs":"settings.write"}"#;

/// An engine store opened as the engine opens it, with its owner started.
struct Store {
    _root: tempfile::TempDir,
    db: Connection,
    _lock: EngineLock,
    admission: Admission,
}

/// Opens a fresh [`Store`]. Output: the store.
fn store() -> Store {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let (mut db, lock) = open_database(&root.path().join("db"), false).unwrap();
    let started = owner_start(&mut db).unwrap();
    fence::host_started(&started.host);
    let admission = started.owners[0].admission.clone();
    Store {
        _root: root,
        db,
        _lock: lock,
        admission,
    }
}

/// The bundle hash of keys help. Output: lowercase hex.
fn keys_sha() -> String {
    format!("{:x}", Sha256::digest(BUNDLED_UI[0].source.as_bytes()))
}

/// Opens keys help for an admission. Inputs: the store, the state, the sink and the
/// admission. Output: the session id.
fn opened(
    s: &mut Store,
    state: &mut State,
    sink: &EngineRefusals,
    admission: &Admission,
) -> String {
    let open = Action::Open {
        plugin: "keys-help".to_owned(),
        sha256: keys_sha(),
    };
    match serve_plugin_session(&mut s.db, state, bundled_grants(), sink, admission, open) {
        Ok(Answer::Opened { session }) => session,
        other => panic!("keys help opens: {other:?}"),
    }
}

/// An act-phase `settings.save_quit` call. Input: the session. Output: the action.
fn save_quit(session: &str) -> Action {
    Action::Call {
        session: session.to_owned(),
        capability: "settings.save_quit".to_owned(),
        input: SAVE_QUIT.to_owned(),
        phase: Phase::Act,
    }
}

/// Every `plugins` event kind and body, in seq order. Input: the store. Output: the rows.
fn plugin_events(db: &Connection) -> Vec<(String, Vec<u8>)> {
    let exists: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='state_log')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    if !exists {
        return Vec::new();
    }
    db.prepare("SELECT kind, body FROM state_log WHERE aggregate='plugins' ORDER BY seq")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn an_open_needs_a_bundled_plugin_with_its_own_bundle_hash() {
    let mut s = store();
    let (mut state, sink) = (State::default(), EngineRefusals::new());
    let admission = s.admission.clone();
    for (plugin, sha256) in [("keys-help", "0".repeat(64)), ("stranger", keys_sha())] {
        let open = Action::Open {
            plugin: plugin.to_owned(),
            sha256,
        };
        let answer = serve_plugin_session(
            &mut s.db,
            &mut state,
            bundled_grants(),
            &sink,
            &admission,
            open,
        );
        assert_eq!(
            answer.err().map(|error| error.0).as_deref(),
            Some(NOT_BUNDLED)
        );
    }
    let session = opened(&mut s, &mut state, &sink, &admission);
    assert_eq!(session.len(), 32);
}

#[test]
fn a_refused_call_answers_the_typed_refusal_and_logs_call_refused_once() {
    let mut s = store();
    let (mut state, sink) = (State::default(), EngineRefusals::new());
    let admission = s.admission.clone();
    let session = opened(&mut s, &mut state, &sink, &admission);
    for _ in 0..2 {
        let answer = serve_plugin_session(
            &mut s.db,
            &mut state,
            bundled_grants(),
            &sink,
            &admission,
            save_quit(&session),
        );
        let Ok(Answer::Refused { refusal }) = answer else {
            panic!("the call is refused: {answer:?}");
        };
        assert_eq!(refusal["kind"], "not_granted");
        assert_eq!(refusal["capability"], "settings.save_quit");
        assert_eq!(refusal["needs"], "settings.write");
    }
    assert_eq!(
        plugin_events(&s.db),
        vec![(KIND_CALL_REFUSED.to_owned(), BODY.to_vec())]
    );
}

#[test]
fn a_newer_registration_of_the_same_owner_drops_its_older_sessions() {
    let mut s = store();
    let (mut state, sink) = (State::default(), EngineRefusals::new());
    let old = s.admission.clone();
    let session = opened(&mut s, &mut state, &sink, &old);
    let newer = Admission {
        owner_epoch: old.owner_epoch + 1,
        ..old.clone()
    };
    let fresh = opened(&mut s, &mut state, &sink, &newer);
    for (admission, id) in [(&old, &session), (&newer, &session)] {
        let close = Action::Close {
            session: id.clone(),
        };
        let answer = serve_plugin_session(
            &mut s.db,
            &mut state,
            bundled_grants(),
            &sink,
            admission,
            close,
        );
        assert_eq!(
            answer.err().map(|error| error.0).as_deref(),
            Some(SESSION_UNKNOWN)
        );
    }
    let close = Action::Close { session: fresh };
    let answer = serve_plugin_session(
        &mut s.db,
        &mut state,
        bundled_grants(),
        &sink,
        &newer,
        close,
    );
    assert!(matches!(answer, Ok(Answer::Closed)), "{answer:?}");
}

#[test]
fn a_call_in_render_that_may_emit_is_refused_before_any_event() {
    let mut s = store();
    let (mut state, sink) = (State::default(), EngineRefusals::new());
    let admission = s.admission.clone();
    let session = opened(&mut s, &mut state, &sink, &admission);
    let Action::Call {
        session,
        capability,
        input,
        ..
    } = save_quit(&session)
    else {
        unreachable!("save_quit is a call");
    };
    let render = Action::Call {
        session,
        capability,
        input,
        phase: Phase::Render,
    };
    let answer = serve_plugin_session(
        &mut s.db,
        &mut state,
        bundled_grants(),
        &sink,
        &admission,
        render,
    );
    let Ok(Answer::Refused { refusal }) = answer else {
        panic!("the render call is refused: {answer:?}");
    };
    assert_eq!(refusal["kind"], "rejected");
    assert_eq!(refusal["code"], crate::plugin_sessions::CALL_IN_RENDER);
    assert!(plugin_events(&s.db).is_empty());
}

#[test]
fn an_id_in_neither_bundled_list_is_refused_at_open_and_never_reaches_the_refusal_log() {
    let stranger = "stranger";
    assert!(BUNDLED_GRANTS.iter().all(|grant| grant.plugin != stranger));
    assert!(BUNDLED_UI.iter().all(|ui| ui.plugin != stranger));
    let mut s = store();
    let (mut state, sink) = (State::default(), EngineRefusals::new());
    let admission = s.admission.clone();
    let source = format!("{:x}", Sha256::digest(b"export default {};\n"));
    for sha256 in [keys_sha(), source] {
        let open = Action::Open {
            plugin: stranger.to_owned(),
            sha256,
        };
        let answer = serve_plugin_session(
            &mut s.db,
            &mut state,
            bundled_grants(),
            &sink,
            &admission,
            open,
        );
        assert_eq!(
            answer.err().map(|error| error.0).as_deref(),
            Some(NOT_BUNDLED)
        );
    }
    let body =
        br#"{"plugin":"stranger","capability":"settings.save_quit","needs":"settings.write"}"#;
    assert!(!call_refused_closed(body));
    assert!(call_refused_closed(BODY));
    assert!(plugin_events(&s.db).is_empty());
}

/// The grants the served rows run under: the projects plugin as it ships and keys help
/// granted `projects.read`, which the shipped keys help does not hold.
const SERVED_TABLE: [BundledGrant; 2] = [
    BundledGrant {
        plugin: "keys-help",
        tier: Tier::T3,
        permissions: &["projects.read"],
        essential: false,
        capabilities: &[],
        subscribes: &[],
    },
    BundledGrant {
        plugin: crate::sdk_projects::PROJECTS_PLUGIN,
        tier: Tier::T1,
        permissions: &["project_rows.read"],
        essential: true,
        capabilities: &["projects"],
        subscribes: &[],
    },
];

/// Builds [`SERVED_TABLE`] as the gateway reads it. Output: the grants.
fn served_grants() -> Grants {
    Grants::from_table(&SERVED_TABLE, &PERMISSIONS).expect("the served test grants build")
}

/// Adds projects with the given ids, each with two repositories. Inputs: the store and
/// the ids. Output: none.
fn with_projects(s: &Store, ids: &[&str]) {
    for id in ids {
        let body = serde_json::to_string(&crate::protocol::StoredProject {
            project_id: crate::protocol::ProjectId::new(*id).unwrap(),
            spec: crate::protocol::ProjectSpec {
                name: format!("Project {id}"),
                repositories: vec!["/r/0".to_owned(), "/r/1".to_owned()],
            },
        })
        .unwrap();
        s.db.execute(
            "INSERT INTO projects(id, body) VALUES (?1, ?2)",
            rusqlite::params![id, body],
        )
        .unwrap();
    }
}

/// A render-phase `projects.list` call. Inputs: the session, the id to read past and the
/// page size. Output: the action.
fn list_call(session: &str, after: Option<&str>, limit: u16) -> Action {
    Action::Call {
        session: session.to_owned(),
        capability: "projects.list".to_owned(),
        input: serde_json::json!({ "after": after, "limit": limit }).to_string(),
        phase: Phase::Render,
    }
}

/// Runs one served list call and reads the page it answered. Inputs: the store, the
/// state, the grants, the sink, the admission and the action. Output: the page.
fn page_of(
    s: &mut Store,
    state: &mut State,
    grants: &Grants,
    sink: &EngineRefusals,
    action: Action,
) -> ProjectPage {
    let admission = s.admission.clone();
    match serve_plugin_session(&mut s.db, state, grants, sink, &admission, action) {
        Ok(Answer::Output { output }) => serde_json::from_str(&output).unwrap(),
        other => panic!("the served call answers a page: {other:?}"),
    }
}

#[test]
fn a_session_call_of_a_served_stem_runs_through_the_projects_plugin() {
    let mut s = store();
    with_projects(&s, &["alpha", "beta", "gamma"]);
    let (mut state, sink, grants) = (State::default(), EngineRefusals::new(), served_grants());
    let admission = s.admission.clone();
    let session = opened(&mut s, &mut state, &sink, &admission);
    let page = page_of(
        &mut s,
        &mut state,
        &grants,
        &sink,
        list_call(&session, None, 2),
    );
    let tx = s.db.transaction().unwrap();
    let direct = crate::sdk_projects::rows(&tx, "", 2).unwrap().page;
    assert_eq!(page.items.len(), direct.rows.len());
    for (served, row) in page.items.iter().zip(&direct.rows) {
        assert_eq!(served.id, row.id);
        assert_eq!(served.name, row.name);
        assert_eq!(served.repository_count, row.repository_count);
    }
    assert_eq!(page.more, direct.more);
    assert!(page.more);
}

#[test]
fn a_session_call_of_a_served_stem_without_its_permission_is_refused_and_logged_once() {
    let mut s = store();
    with_projects(&s, &["alpha"]);
    let (mut state, sink) = (State::default(), EngineRefusals::new());
    let admission = s.admission.clone();
    let session = opened(&mut s, &mut state, &sink, &admission);
    let grants = bundled_grants();
    for _ in 0..2 {
        let call = list_call(&session, None, 1);
        let answer = serve_plugin_session(&mut s.db, &mut state, grants, &sink, &admission, call);
        let Ok(Answer::Refused { refusal }) = answer else {
            panic!("the call is refused: {answer:?}");
        };
        assert_eq!(refusal["kind"], "not_granted");
        assert_eq!(refusal["capability"], "projects.list");
        assert_eq!(refusal["needs"], "projects.read");
    }
    let body = br#"{"plugin":"keys-help","capability":"projects.list","needs":"projects.read"}"#;
    assert_eq!(
        plugin_events(&s.db),
        vec![(KIND_CALL_REFUSED.to_owned(), body.to_vec())]
    );
}

#[test]
fn a_session_served_call_reads_past_its_cursor_with_its_own_limit() {
    let mut s = store();
    with_projects(&s, &["alpha", "beta", "gamma"]);
    let (mut state, sink, grants) = (State::default(), EngineRefusals::new(), served_grants());
    let admission = s.admission.clone();
    let session = opened(&mut s, &mut state, &sink, &admission);
    let first = page_of(
        &mut s,
        &mut state,
        &grants,
        &sink,
        list_call(&session, None, 2),
    );
    let ids: Vec<&str> = first.items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(ids, ["alpha", "beta"]);
    assert!(first.more);
    let call = list_call(&session, Some("beta"), 2);
    let next = page_of(&mut s, &mut state, &grants, &sink, call);
    let ids: Vec<&str> = next.items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(ids, ["gamma"]);
    assert!(!next.more);
}

#[test]
fn a_session_served_call_over_the_max_limit_is_refused() {
    let mut s = store();
    with_projects(&s, &["alpha"]);
    let (mut state, sink, grants) = (State::default(), EngineRefusals::new(), served_grants());
    let admission = s.admission.clone();
    let session = opened(&mut s, &mut state, &sink, &admission);
    for limit in [0, 33, u16::MAX] {
        let call = list_call(&session, None, limit);
        let answer = serve_plugin_session(&mut s.db, &mut state, &grants, &sink, &admission, call);
        let Ok(Answer::Refused { refusal }) = answer else {
            panic!("the call is refused: {answer:?}");
        };
        assert_eq!(refusal["kind"], "rejected");
        assert_eq!(refusal["code"], "owner_page_limit");
    }
    assert!(plugin_events(&s.db).is_empty());
}
#[test]
fn an_open_whose_answer_is_lost_closes_its_session_so_every_slot_stays_usable() {
    let mut s = store();
    let (mut state, sink) = (State::default(), EngineRefusals::new());
    let admission = s.admission.clone();
    let (reply, gone) = oneshot::channel();
    drop(gone);
    let open = Action::Open {
        plugin: "keys-help".to_owned(),
        sha256: keys_sha(),
    };
    crate::plugin_sessions::answer_plugin_session(
        &mut s.db,
        &mut state,
        bundled_grants(),
        &sink,
        &admission,
        open,
        reply,
    );
    let ids: Vec<String> = (0..crate::plugin_sessions::SESSIONS_MAX)
        .map(|_| opened(&mut s, &mut state, &sink, &admission))
        .collect();
    assert_eq!(ids.len(), crate::plugin_sessions::SESSIONS_MAX);
    let open = Action::Open {
        plugin: "keys-help".to_owned(),
        sha256: keys_sha(),
    };
    let answer = serve_plugin_session(
        &mut s.db,
        &mut state,
        bundled_grants(),
        &sink,
        &admission,
        open,
    );
    assert_eq!(
        answer.err().map(|error| error.0).as_deref(),
        Some(crate::plugin_sessions::SESSION_LIMIT)
    );
}
