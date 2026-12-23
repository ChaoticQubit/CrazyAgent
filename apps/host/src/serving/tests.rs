use super::{STOPPED, Serving, event_body, fence, writing};
use crate::store;
use kernel_storage::namespace::PLUGINS;
use kernel_storage::state_log::Draft;
use rusqlite::Connection;
use std::sync::Arc;
use std::time::Duration;

/// A wait no row reaches the end of.
const FOREVER: Duration = Duration::from_secs(3600);

/// A plugin event draft for a host write. Output: it.
fn draft() -> Draft<'static> {
    Draft {
        aggregate: PLUGINS,
        kind: "Hosted",
        schema: 1,
        at_ms: 5,
        body: b"{}",
    }
}

/// The `state` revision and every `events` row. Input: the store. Output: them.
fn published(db: &Connection) -> (i64, Vec<(i64, String)>) {
    let revision = db
        .query_row("SELECT revision FROM state WHERE id=1", [], |row| {
            row.get(0)
        })
        .unwrap();
    let events = db
        .prepare("SELECT cursor, body FROM events ORDER BY cursor")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    (revision, events)
}

#[test]
fn a_fresh_store_takes_a_host_write_while_the_host_serves_and_publishes_its_event() {
    let temp = tempfile::tempdir().unwrap();
    let mut db = store::open(temp.path()).unwrap();
    let serving = Arc::new(Serving::new());
    let tx = db.transaction().unwrap();
    {
        let log = writing(&tx, &serving);
        let seq = log
            .with(|appender| appender.append_plugin("flow", &draft()))
            .unwrap();
        assert_eq!(seq, 1);
        assert!(log.healthy().is_ok());
    }
    tx.commit().unwrap();
    let (revision, events) = published(&db);
    assert_eq!(revision, 1);
    assert_eq!(
        events,
        [(
            1,
            r#"{"cursor":1,"request_id":"host-1","client_id":"host"}"#.to_owned()
        )]
    );
}

#[test]
fn a_host_write_after_the_host_stopped_is_refused_in_its_transaction_and_writes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let mut db = store::open(temp.path()).unwrap();
    let serving = Arc::new(Serving::new());
    serving.stop();
    serving.stop();
    assert!(!serving.is_on());
    let tx = db.transaction().unwrap();
    {
        let log = writing(&tx, &serving);
        let refused = log.with(|appender| appender.append_plugin("flow", &draft()));
        assert_eq!(refused.err().map(|error| error.0), Some(STOPPED.to_owned()));
        assert!(!log.is_open());
    }
    tx.commit().unwrap();
    assert_eq!(published(&db), (0, Vec::new()));
}

#[test]
fn the_fence_follows_the_flag_on_every_check() {
    let temp = tempfile::tempdir().unwrap();
    let mut db = store::open(temp.path()).unwrap();
    let serving = Arc::new(Serving::new());
    let check = fence(Arc::clone(&serving));
    let tx = db.transaction().unwrap();
    assert!(check(&tx).is_ok());
    serving.stop();
    assert_eq!(
        check(&tx).err().map(|error| error.0),
        Some(STOPPED.to_owned())
    );
}

#[test]
fn a_wait_ends_when_the_host_stops_and_not_before() {
    let serving = Arc::new(Serving::new());
    assert!(
        serving.wait(Duration::from_millis(1)),
        "a timeout while serving"
    );
    let waiting = {
        let serving = Arc::clone(&serving);
        std::thread::spawn(move || serving.wait(FOREVER))
    };
    serving.stop();
    assert!(!waiting.join().unwrap(), "the stop woke the wait");
    assert!(!serving.wait(FOREVER), "a stopped host waits for nothing");
}

#[test]
fn the_events_row_body_names_the_revision_and_the_host() {
    let body = event_body(7).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["cursor"], 7);
    assert_eq!(parsed["request_id"], "host-7");
    assert_eq!(parsed["client_id"], "host");
}

#[test]
#[should_panic(expected = "a host write moves the revision")]
fn an_events_row_body_for_revision_zero_panics() {
    let _ = event_body(0);
}
