use super::{
    ENTROPY, Fill, KINDS_REFUSED, PLUGIN_UNKNOWN, SECRET_BYTES, SESSION_IDLE_MS, SESSION_LIMIT,
    SESSION_UNKNOWN, SESSIONS_MAX, STORE_FAILED, SessionStore, Sessions, TOKEN_LIMIT,
    TOKEN_REFUSED, TOKEN_TTL_MS, TOKENS_MAX, secret_from_hex, secret_hex, system_fill,
};
use crate::sdk_storage::HostLog;
use crate::store;
use bus_gateway::Grants;
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use kernel_storage::StorageError;
use kernel_storage::namespace::PLUGINS;
use kernel_storage::state_log::Draft;
use kernel_storage::state_log::page::{PAGE_EVENTS_MAX, PAGE_KINDS_MAX};
use rusqlite::Connection;
use sdk::Tier;

const FLOW: &str = "flow";
const WATCHER: &str = "watcher";
const QUESTIONS: &str = "questions";
const ASKER: &str = "asker";
const ENDED: &str = "WorkflowRunEnded";
const STEPPED: &str = "WorkflowStepped";
const AT: u64 = 1_000;

/// The grants the rows run under: FLOW serves `workflow`, WATCHER holds its events, ASKER
/// only calls it. Output: the table, kept for the life of the process.
fn grants() -> &'static Grants {
    Box::leak(Box::new(
        Grants::new_serving(
            &[
                (FLOW, Tier::T1, &["storage.read", "storage.write"]),
                (WATCHER, Tier::T1, &["workflow.events", "questions.events"]),
                (ASKER, Tier::T1, &["workflow.resume"]),
            ],
            &[("workflow", FLOW)],
            &PERMISSIONS,
        )
        .expect("the row grants build"),
    ))
}

/// The bundled plugin of an id. Input: the id. Output: the plugin, or none.
fn known(id: &str) -> Option<&'static str> {
    [FLOW, WATCHER, ASKER]
        .into_iter()
        .find(|plugin| *plugin == id)
}

/// A random source that always gives the same bytes.
fn constant(buffer: &mut [u8; SECRET_BYTES]) -> bool {
    buffer.fill(7);
    true
}

/// A random source that gives nothing.
fn dry(_: &mut [u8; SECRET_BYTES]) -> bool {
    false
}

/// The `events` body of a revision. Input: the revision. Output: the text.
fn body(revision: u64) -> Result<String, StorageError> {
    Ok(format!(
        r#"{{"cursor":{revision},"request_id":"r","client_id":"c"}}"#
    ))
}

/// A store, its writer and a session store over its reader.
struct Rig {
    _root: tempfile::TempDir,
    writer: Connection,
    sessions: SessionStore,
}

/// Builds a fresh store through the host's own open. Input: the random source.
fn rig(fill: Fill) -> Rig {
    let root = tempfile::tempdir().unwrap();
    let writer = store::open(root.path()).unwrap();
    let sessions = SessionStore::new(store::reader(root.path()).unwrap(), grants(), known, fill);
    Rig {
        _root: root,
        writer,
        sessions,
    }
}

impl Rig {
    /// Appends one FLOW event in its own committed request. Inputs: the bare kind and the
    /// event body. Output: its seq.
    fn emit(&mut self, kind: &'static str, event: &[u8]) -> u64 {
        self.emit_from(FLOW, kind, event)
    }

    /// Appends one event of a provider. Inputs: the provider id, the bare kind and the event
    /// body. Output: its seq.
    fn emit_from(&mut self, provider: &str, kind: &'static str, event: &[u8]) -> u64 {
        let tx = self.writer.transaction().unwrap();
        let seq = {
            let log = HostLog::writing(&tx, Box::new(|_| Ok(())), body);
            log.with(|appender| {
                appender.append_plugin(
                    provider,
                    &Draft {
                        aggregate: PLUGINS,
                        kind,
                        schema: 1,
                        at_ms: AT,
                        body: event,
                    },
                )
            })
            .unwrap()
        };
        tx.commit().unwrap();
        seq
    }

    /// An open session of a plugin. Input: the plugin. Output: its id.
    fn session(&self, plugin: &str) -> super::Secret {
        let token = self.sessions.mint(plugin, 0, AT).unwrap();
        self.sessions.open(&token, AT).unwrap()
    }
}

/// A token opens one session, and the same token a second time is refused.
#[test]
fn a_token_opens_one_session_and_a_second_use_is_refused() {
    let rig = rig(system_fill);
    let token = rig.sessions.mint(FLOW, 0, AT).unwrap();
    let id = rig.sessions.open(&token, AT).unwrap();
    assert_eq!(rig.sessions.open(&token, AT).err().unwrap(), TOKEN_REFUSED);
    assert!(rig.sessions.close(&id));
}

/// A token past its time is refused with the same code as a used one, and one a moment
/// before its time still opens.
#[test]
fn a_token_past_its_time_is_refused() {
    let mut table = Sessions::new(system_fill);
    let late = table.mint(FLOW, 0, AT).unwrap();
    let early = table.mint(FLOW, 0, AT).unwrap();
    assert!(table.open(&early, AT + TOKEN_TTL_MS - 1).is_ok());
    assert_eq!(
        table.open(&late, AT + TOKEN_TTL_MS).err().unwrap(),
        TOKEN_REFUSED
    );
}

/// A token that differs in one bit is refused and leaves the real token usable.
#[test]
fn a_token_that_differs_in_one_bit_is_refused_and_the_real_one_stays_valid() {
    let rig = rig(system_fill);
    let token = rig.sessions.mint(FLOW, 0, AT).unwrap();
    let mut wrong = secret_from_hex(&secret_hex(&token)).unwrap();
    wrong.bytes_mut()[SECRET_BYTES - 1] ^= 1;
    assert_eq!(rig.sessions.open(&wrong, AT).err().unwrap(), TOKEN_REFUSED);
    assert!(rig.sessions.open(&token, AT).is_ok());
}

/// A session id is not its token, and the token is no session id.
#[test]
fn the_session_id_is_not_the_token_and_the_token_is_no_id() {
    let rig = rig(system_fill);
    let token = rig.sessions.mint(FLOW, 0, AT).unwrap();
    let copy = secret_from_hex(&secret_hex(&token)).unwrap();
    let id = rig.sessions.open(&token, AT).unwrap();
    assert!(!id.same(&copy));
    let refusal = rig
        .sessions
        .after(&copy, "workflow", &[ENDED], 0, AT)
        .err()
        .unwrap();
    assert_eq!(refusal, SESSION_UNKNOWN);
}

/// Unused tokens are limited, and a token past its time frees its place.
#[test]
fn tokens_are_limited_and_an_expired_one_frees_its_place() {
    let mut table = Sessions::new(system_fill);
    for _ in 0..TOKENS_MAX {
        table.mint(FLOW, 0, AT).unwrap();
    }
    assert_eq!(table.mint(FLOW, 0, AT).err().unwrap(), TOKEN_LIMIT);
    assert!(table.mint(FLOW, 0, AT + TOKEN_TTL_MS).is_ok());
}

/// Open sessions are limited, a refused open uses its token up, and a close frees a place.
#[test]
fn sessions_are_limited_and_a_refused_open_uses_its_token_up() {
    let mut table = Sessions::new(system_fill);
    let mut ids = Vec::new();
    for _ in 0..SESSIONS_MAX {
        let token = table.mint(FLOW, 0, AT).unwrap();
        ids.push(table.open(&token, AT).unwrap());
    }
    let token = table.mint(FLOW, 0, AT).unwrap();
    let again = secret_from_hex(&secret_hex(&token)).unwrap();
    assert_eq!(table.open(&token, AT).err().unwrap(), SESSION_LIMIT);
    assert!(table.close(&ids[0]));
    assert_eq!(table.open(&again, AT).err().unwrap(), TOKEN_REFUSED);
    let fresh = table.mint(FLOW, 0, AT).unwrap();
    assert!(table.open(&fresh, AT).is_ok());
}

/// A closed session answers no poll, and closing it twice says so.
#[test]
fn a_closed_session_is_unknown() {
    let rig = rig(system_fill);
    let id = rig.session(FLOW);
    assert!(rig.sessions.close(&id));
    assert!(!rig.sessions.close(&id));
    assert_eq!(
        rig.sessions
            .after(&id, "workflow", &[ENDED], 0, AT)
            .err()
            .unwrap(),
        SESSION_UNKNOWN
    );
}

/// A plugin the host does not bundle gets no token.
#[test]
fn an_unknown_plugin_gets_no_token() {
    let rig = rig(system_fill);
    assert_eq!(
        rig.sessions.mint("stranger", 0, AT).err().unwrap(),
        PLUGIN_UNKNOWN
    );
}

/// A system with no random bytes mints nothing and opens nothing.
#[test]
fn a_system_without_random_bytes_mints_nothing() {
    let rig = rig(dry);
    assert_eq!(rig.sessions.mint(FLOW, 0, AT).err().unwrap(), ENTROPY);
}

/// A random source that repeats trips the guard that no two secrets are equal.
#[test]
#[should_panic(expected = "a fresh secret equals no held secret")]
fn a_random_source_that_repeats_trips_the_uniqueness_assertion() {
    let mut table = Sessions::new(constant);
    table.mint(FLOW, 0, AT).unwrap();
    let _ = table.mint(FLOW, 0, AT);
}

/// Hex text round trips, either case reads, and any other text is no secret.
#[test]
fn a_secret_reads_only_from_its_exact_hex() {
    let rig = rig(system_fill);
    let token = rig.sessions.mint(FLOW, 0, AT).unwrap();
    let text = secret_hex(&token);
    assert_eq!(text.len(), SECRET_BYTES * 2);
    let upper = text.to_ascii_uppercase();
    assert!(secret_from_hex(&text).unwrap().same(&token));
    assert!(secret_from_hex(&upper).unwrap().same(&token));
    assert!(secret_from_hex(&text[1..]).is_none());
    let mut bad = text.to_vec();
    bad[0] = b'g';
    assert!(secret_from_hex(&bad).is_none());
    assert!(secret_from_hex(b"").is_none());
}

/// A poll with `after` returns only the events logged after it, in seq order.
#[test]
fn a_poll_with_after_returns_only_later_events() {
    let mut rig = rig(system_fill);
    let first = rig.emit(ENDED, b"one");
    let second = rig.emit(STEPPED, b"two");
    let third = rig.emit(ENDED, b"three");
    let id = rig.session(WATCHER);
    let seqs = |page: &kernel_storage::state_log::page::Page| -> Vec<u64> {
        page.events.iter().map(|event| event.seq).collect()
    };
    let all = rig
        .sessions
        .after(&id, "workflow", &[ENDED, STEPPED], 0, AT)
        .unwrap();
    assert_eq!(seqs(&all), [first, second, third]);
    assert_eq!(all.events[0].body, b"one");
    assert_eq!(all.events[0].kind, "plugin.flow.WorkflowRunEnded");
    let later = rig
        .sessions
        .after(&id, "workflow", &[ENDED, STEPPED], first, AT)
        .unwrap();
    assert_eq!(seqs(&later), [second, third]);
    let ended = rig
        .sessions
        .after(&id, "workflow", &[ENDED], first, AT)
        .unwrap();
    assert_eq!(seqs(&ended), [third]);
    let none = rig
        .sessions
        .after(&id, "workflow", &[ENDED, STEPPED], third, AT)
        .unwrap();
    assert!(none.events.is_empty());
    assert_eq!(none.next, third);
    assert!(!none.more);
}

/// A poll sees an event logged after the session opened, and one page ends at the page
/// bound with `more` set, so the next poll continues from `next`.
#[test]
fn a_poll_pages_and_continues_from_next() {
    let mut rig = rig(system_fill);
    let id = rig.session(FLOW);
    for _ in 0..=PAGE_EVENTS_MAX {
        rig.emit(ENDED, b"x");
    }
    let page = rig
        .sessions
        .after(&id, "workflow", &[ENDED], 0, AT)
        .unwrap();
    assert_eq!(page.events.len(), PAGE_EVENTS_MAX);
    assert!(page.more);
    let rest = rig
        .sessions
        .after(&id, "workflow", &[ENDED], page.next, AT)
        .unwrap();
    assert_eq!(rest.events.len(), 1);
    assert!(!rest.more);
}

/// A poll that names what the session's plugin may not read, or what the stem does not emit,
/// is refused with one code and no store text.
#[test]
fn a_poll_outside_the_sessions_reads_is_refused() {
    let mut rig = rig(system_fill);
    rig.emit(ENDED, b"x");
    let asker = rig.session(ASKER);
    assert_eq!(
        rig.sessions
            .after(&asker, "workflow", &[ENDED], 0, AT)
            .err()
            .unwrap(),
        KINDS_REFUSED
    );
    let watcher = rig.session(WATCHER);
    for (stem, kinds) in [
        ("nothing", vec![ENDED]),
        ("workflow", vec!["NotAKind"]),
        ("workflow", vec![ENDED, "NotAKind"]),
        ("workflow", Vec::new()),
        ("workflow", vec![ENDED; PAGE_KINDS_MAX + 1]),
    ] {
        assert_eq!(
            rig.sessions
                .after(&watcher, stem, &kinds, 0, AT)
                .err()
                .unwrap(),
            KINDS_REFUSED,
            "{stem} {kinds:?}"
        );
    }
}

/// A cursor the store cannot take is refused with its fixed code.
#[test]
fn a_cursor_the_store_cannot_take_is_refused_with_a_fixed_code() {
    let rig = rig(system_fill);
    let id = rig.session(FLOW);
    let broken = rig.sessions.after(&id, "workflow", &[ENDED], u64::MAX, AT);
    assert_eq!(broken.err().unwrap(), STORE_FAILED);
}

/// Sessions an idle window old are dropped by the next open, before its limit check, so
/// clients that vanished without a close never fill the table for good. One a moment short of
/// the window still holds its place.
#[test]
fn thirty_two_abandoned_sessions_do_not_block_a_new_open_after_the_idle_window() {
    let mut table = Sessions::new(system_fill);
    let mut ids = Vec::new();
    for _ in 0..SESSIONS_MAX {
        let token = table.mint(FLOW, 0, AT).unwrap();
        ids.push(table.open(&token, AT).unwrap());
    }
    let near = AT + SESSION_IDLE_MS - 1;
    let token = table.mint(FLOW, 0, near).unwrap();
    assert_eq!(table.open(&token, near).err().unwrap(), SESSION_LIMIT);
    let due = AT + SESSION_IDLE_MS;
    let token = table.mint(FLOW, 0, due).unwrap();
    let fresh = table.open(&token, due).unwrap();
    assert!(table.touch(&fresh, due).is_some());
    assert!(ids.iter().all(|id| table.touch(id, due).is_none()));
}

/// A picked copy is left once no open session holds it, a session that idles out included, and
/// is named once.
#[test]
fn a_picked_copy_is_left_when_its_last_session_ends() {
    let mut table = Sessions::new(system_fill);
    let mut open = |at| {
        let token = table.mint(FLOW, 0, at).unwrap();
        table.open(&token, at).unwrap()
    };
    let due = AT + SESSION_IDLE_MS;
    let (silent, polling) = (open(AT), open(AT + 1));
    for (id, copy) in [(&silent, "a"), (&silent, "b"), (&polling, "b")] {
        table.pick(id, copy.into());
        table.pick(id, copy.into());
    }
    assert!(table.left().is_empty());
    assert!(table.touch(&polling, due).is_some());
    assert_eq!(table.left(), ["a"]);
    assert!(table.left().is_empty());
    assert!(table.close(&polling));
    assert_eq!(table.left(), ["b"]);
    table.pick(&polling, "late".into());
    assert_eq!(table.left(), ["late"]);
}

/// A poll renews its session's idle time, so a client that keeps polling is never dropped,
/// while a session beside it that stayed silent is.
#[test]
fn a_poll_renews_a_sessions_idle_time_and_a_silent_session_beside_it_expires() {
    let rig = rig(system_fill);
    let polling = rig.session(FLOW);
    let silent = rig.session(FLOW);
    let mut at = AT;
    for _ in 0..4 {
        at += SESSION_IDLE_MS - 1;
        assert!(
            rig.sessions
                .after(&polling, "workflow", &[ENDED], 0, at)
                .is_ok()
        );
    }
    assert_eq!(
        rig.sessions
            .after(&silent, "workflow", &[ENDED], 0, at)
            .err()
            .unwrap(),
        SESSION_UNKNOWN
    );
    assert!(
        rig.sessions
            .after(&polling, "workflow", &[ENDED], 0, at)
            .is_ok()
    );
}

/// A poll after the window is refused as an unknown session even when no open has run since.
#[test]
fn a_session_idle_past_the_window_answers_no_poll() {
    let rig = rig(system_fill);
    let id = rig.session(FLOW);
    let due = AT + SESSION_IDLE_MS;
    assert_eq!(
        rig.sessions
            .after(&id, "workflow", &[ENDED], 0, due)
            .err()
            .unwrap(),
        SESSION_UNKNOWN
    );
    assert!(!rig.sessions.close(&id));
}

/// A touch names the session's plugin and moves its idle clock, so a session touched inside
/// each window outlives one that is not, while a closed, expired or unknown id names none.
#[test]
fn a_touch_moves_the_idle_clock_and_an_expired_or_unknown_id_names_no_plugin() {
    let rig = rig(system_fill);
    let touched = rig.session(FLOW);
    let silent = rig.session(WATCHER);
    let mut at = AT;
    for _ in 0..3 {
        at += SESSION_IDLE_MS - 1;
        assert_eq!(rig.sessions.touch(&touched, at), Some(FLOW));
    }
    assert_eq!(rig.sessions.touch(&silent, at), None);
    assert!(!rig.sessions.close(&silent));
    let never = super::secret_from_hex(&[b'0'; 64]).unwrap();
    assert_eq!(rig.sessions.touch(&never, at), None);
    assert!(rig.sessions.close(&touched));
    assert_eq!(rig.sessions.touch(&touched, at), None);
}

/// A confirm token belongs to its session: it dies with a close or an idle expiry.
#[test]
fn a_closed_or_expired_sessions_confirm_tokens_are_dropped() {
    let rig = rig(system_fill);
    let cap = "workflow.cancel";
    let closed = rig.session(FLOW);
    let (token, _) = rig.sessions.confirm(&closed, cap, b"{}", AT).unwrap();
    assert!(rig.sessions.close(&closed));
    assert!(rig.sessions.spend(&closed, &token, cap, b"{}", AT).is_err());
    let idle = rig.session(FLOW);
    let due = AT + SESSION_IDLE_MS;
    let (token, _) = rig.sessions.confirm(&idle, cap, b"{}", due - 1).unwrap();
    assert_eq!(rig.sessions.touch(&idle, due * 2), None);
    assert!(
        rig.sessions
            .spend(&idle, &token, cap, b"{}", due - 1)
            .is_err()
    );
}

/// A stem the host serves itself is polled like a plugin-served one, under its own id.
#[test]
fn a_host_served_stem_is_polled_by_a_plugin_holding_its_events() {
    let mut rig = rig(system_fill);
    rig.emit_from(QUESTIONS, "QuestionAsked", b"x");
    let watcher = rig.session(WATCHER);
    let page = rig
        .sessions
        .after(&watcher, "questions", &["QuestionAsked"], 0, AT)
        .unwrap();
    assert_eq!(page.events.len(), 1);
    let asker = rig.session(ASKER);
    assert_eq!(
        rig.sessions
            .after(&asker, "questions", &["QuestionAsked"], 0, AT)
            .err()
            .unwrap(),
        KINDS_REFUSED
    );
}

/// The process id of a child that has ended and been waited for.
#[cfg(unix)]
fn ended_process() -> u32 {
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let process = child.id();
    child.wait().unwrap();
    process
}

/// Opens one session for a client process. Inputs: the table and the process.
#[cfg(unix)]
fn opened_by(table: &mut Sessions, process: u32) -> Result<super::Secret, &'static str> {
    let token = table.mint(FLOW, 0, AT)?;
    table.open_by(&token, AT, Some(process))
}

/// A client that ended without a close gives its places back to the next open.
#[cfg(unix)]
#[test]
fn an_ended_clients_sessions_are_given_back_to_the_next_open() {
    let mut table = Sessions::new(system_fill);
    let gone = ended_process();
    let ids: Vec<_> = (0..SESSIONS_MAX)
        .map(|_| opened_by(&mut table, gone).unwrap())
        .collect();
    let fresh = opened_by(&mut table, std::process::id()).unwrap();
    assert!(table.touch(&fresh, AT).is_some());
    assert!(ids.iter().all(|id| table.touch(id, AT).is_none()));
}

/// A client that still runs keeps every place it took, so its own opens stay limited.
#[cfg(unix)]
#[test]
fn a_running_client_stays_held_to_the_limit() {
    let mut table = Sessions::new(system_fill);
    let own = std::process::id();
    let ids: Vec<_> = (0..SESSIONS_MAX)
        .map(|_| opened_by(&mut table, own).unwrap())
        .collect();
    assert_eq!(opened_by(&mut table, own).err().unwrap(), SESSION_LIMIT);
    assert!(ids.iter().all(|id| table.touch(id, AT).is_some()));
}

/// Giving back one client's places leaves a running client's session open.
#[cfg(unix)]
#[test]
fn a_running_clients_session_outlives_another_clients_end() {
    let mut table = Sessions::new(system_fill);
    let kept = opened_by(&mut table, std::process::id()).unwrap();
    let gone = ended_process();
    for _ in 1..SESSIONS_MAX {
        opened_by(&mut table, gone).unwrap();
    }
    opened_by(&mut table, std::process::id()).unwrap();
    assert!(table.touch(&kept, AT).is_some());
}
