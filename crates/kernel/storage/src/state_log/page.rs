use crate::StorageError;
use crate::state_log::appender::log_missing;
use crate::state_log::{BODY_BYTES_MAX, TOMBSTONE, error};
use rusqlite::{Connection, params, params_from_iter};
use std::collections::BTreeSet;

#[cfg(test)]
mod tests;

/// The most events one page holds.
pub const PAGE_EVENTS_MAX: usize = 64;
/// The most body bytes one page holds. A full page of the largest bodies fits it, so the
/// event count is the only cut.
pub const PAGE_BYTES_MAX: usize = 4 * 1024 * 1024;
const _: () = assert!(PAGE_EVENTS_MAX * BODY_BYTES_MAX <= PAGE_BYTES_MAX);
/// The most kinds one page read may name.
pub const PAGE_KINDS_MAX: usize = 64;
/// The partial index the page reads on: the Plugins aggregate's events by kind, then seq.
pub const PLUGIN_KINDS_INDEX: &str = "state_log_plugin_kinds";
/// The statement that makes [`PLUGIN_KINDS_INDEX`] when the store has none.
pub(crate) const PLUGIN_KINDS_INDEX_SQL: &str = "CREATE INDEX IF NOT EXISTS state_log_plugin_kinds \
     ON state_log(kind, seq) WHERE aggregate = 'plugins'";
/// The per-kind read: the seqs of one kind's Plugins events after a seq, from
/// [`PLUGIN_KINDS_INDEX`] alone. Parameters: the kind, the seq to read past and the most rows.
pub const PAGE_SQL: &str = "SELECT seq FROM state_log \
     WHERE kind = ?1 AND seq > ?2 AND aggregate = 'plugins' ORDER BY seq LIMIT ?3";

/// One event of a page: its seq, stored kind, time and body, empty when it was redacted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageEvent {
    pub seq: u64,
    pub kind: String,
    pub at_ms: u64,
    pub body: Vec<u8>,
}

/// A page of events: at most [`PAGE_EVENTS_MAX`] events and [`PAGE_BYTES_MAX`] body bytes
/// in seq order, the seq a next read starts after, and whether events were left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub events: Vec<PageEvent>,
    pub next: u64,
    pub more: bool,
}

/// Reads the Plugins aggregate's events of the given stored kinds after a seq. It runs one
/// index-only read per distinct kind for seqs, picks the first [`PAGE_EVENTS_MAX`] in seq
/// order, then reads the picked rows in one statement. The caller checks which kinds
/// a reader may name; this read checks none. Inputs: the connection, the kinds (at most
/// [`PAGE_KINDS_MAX`]) and the seq to read past. Output: the page, empty with `next` equal
/// to `after` for no kinds or no log, or the store's refusal.
pub fn read(db: &Connection, kinds: &[&str], after: u64) -> Result<Page, StorageError> {
    assert!(
        kinds.len() <= PAGE_KINDS_MAX,
        "a page read names at most {PAGE_KINDS_MAX} kinds"
    );
    let empty = Page {
        events: Vec::new(),
        next: after,
        more: false,
    };
    let kinds: BTreeSet<&str> = kinds.iter().copied().collect();
    if kinds.is_empty() {
        return Ok(empty);
    }
    let after_value = i64::try_from(after).map_err(error)?;
    let per_kind = PAGE_EVENTS_MAX as i64 + 1;
    let mut found: Vec<u64> = Vec::new();
    let mut statement = match db.prepare_cached(PAGE_SQL) {
        Err(failed) if log_missing(&failed) => return Ok(empty),
        prepared => prepared.map_err(error)?,
    };
    for kind in &kinds {
        let seqs = statement
            .query_map(params![kind, after_value, per_kind], |row| {
                row.get::<_, i64>(0)
            })
            .map_err(error)?;
        for seq in seqs {
            found.push(u64::try_from(seq.map_err(error)?).map_err(error)?);
        }
    }
    found.sort_unstable();
    assert!(found.len() <= kinds.len() * (PAGE_EVENTS_MAX + 1));
    let more = found.len() > PAGE_EVENTS_MAX;
    let picked = &found[..found.len().min(PAGE_EVENTS_MAX)];
    if picked.is_empty() {
        return Ok(empty);
    }
    let events = rows(db, picked)?;
    assert_eq!(events.len(), picked.len(), "each picked seq reads back");
    assert!(events.windows(2).all(|pair| pair[0].seq < pair[1].seq));
    let next = events.last().map_or(after, |event| event.seq);
    assert!(next > after);
    assert!(events.iter().map(|event| event.body.len()).sum::<usize>() <= PAGE_BYTES_MAX);
    Ok(Page { events, next, more })
}

/// Reads the picked events in one statement, in seq order, a redacted body read as empty.
/// Inputs: the connection and the seqs, at most [`PAGE_EVENTS_MAX`]. Output: the events.
fn rows(db: &Connection, seqs: &[u64]) -> Result<Vec<PageEvent>, StorageError> {
    assert!(!seqs.is_empty() && seqs.len() <= PAGE_EVENTS_MAX);
    let marks = vec!["?"; seqs.len()].join(",");
    let sql =
        format!("SELECT seq, kind, at_ms, body FROM state_log WHERE seq IN ({marks}) ORDER BY seq");
    let values = seqs
        .iter()
        .map(|seq| i64::try_from(*seq).map_err(error))
        .collect::<Result<Vec<i64>, StorageError>>()?;
    let mut statement = db.prepare_cached(&sql).map_err(error)?;
    let read = statement
        .query_map(params_from_iter(values), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, Vec<u8>>(3)?,
            ))
        })
        .map_err(error)?;
    let mut events = Vec::with_capacity(seqs.len());
    for row in read {
        let (seq, kind, at_ms, body) = row.map_err(error)?;
        events.push(PageEvent {
            seq: u64::try_from(seq).map_err(error)?,
            kind,
            at_ms: u64::try_from(at_ms).map_err(error)?,
            body: if body == TOMBSTONE { Vec::new() } else { body },
        });
    }
    Ok(events)
}

/// Whether the store holds the log table. Input: the connection. Output: true when it does.
pub(crate) fn logged(db: &Connection) -> Result<bool, StorageError> {
    db.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='state_log')",
    )
    .and_then(|mut statement| statement.query_row([], |row| row.get(0)))
    .map_err(error)
}

/// Makes [`PLUGIN_KINDS_INDEX`] when the store holds the log table and has no index yet.
/// Input: the connection. Output: Ok, or the store's refusal.
pub(crate) fn index(db: &Connection) -> Result<(), StorageError> {
    if logged(db)? {
        db.execute_batch(PLUGIN_KINDS_INDEX_SQL).map_err(error)?;
    }
    Ok(())
}
