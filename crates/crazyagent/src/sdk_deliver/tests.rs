use std::cell::{Cell, RefCell};

use bus_gateway::{AllOn, Caller, Gateway, Grants, Refusals, Switches};
use kernel_plugin_host::permission::{self, Permission};
use kernel_storage::plugin_emits::{DAY_MS, MINUTE_MS, TICK_PASS, TICK_PASSES_MAX};
use kernel_storage::state_log::page;
use kernel_storage::subscriptions;
use rusqlite::{Connection, TransactionBehavior};
use sdk::{Access, Capability, Refusal, Tier};

use super::*;
use crate::sdk_emit::{Append, EngineEmits, TxLog};

/// The served capability the rows emit through.
const WRITE: Capability = Capability {
    name: "note.write",
    tier: Tier::T1,
    needs: "note.call",
    access: Access::Write,
    emits: &["NoteWritten", "NoteCleared"],
};

/// The permission table of the write capability.
const TABLE: [Permission; 1] = [Permission {
    name: "note.write",
    tier: permission::Tier::T1,
    needs: "note.call",
    emits: &["NoteWritten", "NoteCleared"],
}];

/// The most events one emit transaction of the rows carries: one minute's budget.
const PER_MINUTE: usize = 600;

/// The second stem `note-p` serves in the stem rows; its capability emits `kind`.
/// Input: the kind. Output: the permission.
const fn memo(kind: &'static [&'static str]) -> Permission {
    Permission {
        name: "memo.write",
        tier: permission::Tier::T1,
        needs: "memo.call",
        emits: kind,
    }
}

/// A refusal sink that keeps nothing.
struct Silent;

impl Refusals for Silent {
    fn refused(&self, _: &'static str, _: &Capability, _: &Refusal) {}
}

/// The grant table: `note-p` serves `note`; `sub-p` holds `note.events` when `granted`,
/// `out-p` never does. Input: whether `sub-p` holds it. Output: the table.
fn table(granted: bool) -> Grants {
    let held: &'static [&'static str] = if granted {
        &["note.events"]
    } else {
        &["note.call"]
    };
    Grants::new_serving(
        &[
            ("note-p", Tier::T1, &["note.call"]),
            ("sub-p", Tier::T3, held),
            ("out-p", Tier::T3, &["note.call"]),
        ],
        &[("note", "note-p")],
        &TABLE,
    )
    .expect("the table builds")
}

/// The switches the rows flip: every plugin is on but `sub-p` while `off` is set.
#[derive(Default)]
struct Flip {
    off: Cell<bool>,
}

impl Switches for Flip {
    fn is_on(&self, plugin: &str) -> bool {
        plugin != "sub-p" || !self.off.get()
    }
}

/// One record a handler got: its seq, bare kind and body, none for a pruned record.
type Got = (u64, String, Option<Vec<u8>>);
/// A row's code run before each record a handler gets. Input: the record's seq.
type Hook = Box<dyn Fn(u64)>;

/// A handler that keeps what it got: seq, kind and body, none for a pruned record. It
/// refuses the seq in `refuse`, runs `hook` first on every record and keeps the result
/// of its caller's emit.
#[derive(Default)]
struct Book {
    got: RefCell<Vec<Got>>,
    refuse: Cell<Option<u64>>,
    hook: RefCell<Option<Hook>>,
    emitted: RefCell<Option<Result<(), Refusal>>>,
    write: Cell<bool>,
}

impl Deliver for Book {
    fn on_record(
        &self,
        caller: &Caller<'_>,
        seq: u64,
        kind: &str,
        record: Record<'_>,
    ) -> Result<(), Refused> {
        if let Some(hook) = self.hook.borrow().as_ref() {
            hook(seq);
        }
        *self.emitted.borrow_mut() = Some(caller.emit("NoteWritten", b"{}"));
        if self.write.get() {
            caller
                .serve(
                    &WRITE,
                    (),
                    |_| Ok(()),
                    |provider, ()| provider.emit("NoteCleared", b"{}"),
                    |_| Ok(()),
                )
                .expect("the write is served");
        }
        if self.refuse.get() == Some(seq) {
            return Err(Refused);
        }
        let body = match record {
            Record::Event(body) => Some(body.to_vec()),
            Record::Pruned => None,
        };
        self.got.borrow_mut().push((seq, kind.to_owned(), body));
        Ok(())
    }
}

impl Book {
    /// The seqs it got, in order. Output: the seqs.
    fn seqs(&self) -> Vec<u64> {
        self.got.borrow().iter().map(|got| got.0).collect()
    }
}

/// `sub-p`'s one subscription: the `NoteWritten` kind of `note`. Input: the handler.
/// Output: the subscription.
fn written(book: &Book) -> Subscription<'_> {
    Subscription {
        plugin: "sub-p",
        stem: "note",
        kinds: vec!["NoteWritten"],
        handler: book,
    }
}

/// A hosted engine store in memory with the log, emit, keep and cursor tables. Output:
/// the connection.
fn store() -> Connection {
    let db = crate::settings_log::tests::store();
    crate::state_log::initialize(&db).unwrap();
    db
}

/// A hosted engine store in WAL mode in its own temp folder, and a second connection to
/// it, both with no busy wait. Input: the row's name. Output: the folder and both
/// connections.
fn file_store(name: &str) -> (std::path::PathBuf, Connection, Connection) {
    let folder = std::env::temp_dir().join(format!("plugin-deliver-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let db = Connection::open(folder.join("engine.db")).unwrap();
    db.busy_timeout(std::time::Duration::ZERO).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL;").unwrap();
    crate::settings_log::tests::host(&db);
    crate::state_log::initialize(&db).unwrap();
    let other = Connection::open(folder.join("engine.db")).unwrap();
    other.busy_timeout(std::time::Duration::ZERO).unwrap();
    (folder, db, other)
}

/// Emits `count` `NoteWritten` events as `note-p` at `at_ms` in one committed own
/// transaction, with no prune floor. Inputs: the store, the count and the time. Output:
/// none.
fn emit_at(db: &mut Connection, count: usize, at_ms: u64) {
    assert!((1..=PER_MINUTE).contains(&count));
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    {
        let log = TxLog::new(&tx, Append::Own);
        let none = |_: &rusqlite::Transaction<'_>| Ok(None);
        let emits = EngineEmits::new(&log, at_ms).with_floor(&none);
        let grants = table(true);
        let gateway = Gateway::new(&grants, &Silent, &AllOn).with_emits(&emits);
        for _ in 0..count {
            gateway
                .bind_for("note-p", &WRITE, |caller| {
                    caller.emit("NoteWritten", b"{\"n\":1}")
                })
                .unwrap();
        }
        log.healthy().unwrap();
    }
    tx.commit().unwrap();
}

/// Emits `count` events at minute 1000, as [`emit_at`]. Inputs: the store and the count.
/// Output: none.
fn emit(db: &mut Connection, count: usize) {
    emit_at(db, count, 1_000 * MINUTE_MS);
}

/// Emits `count` events on day `day`, at most a minute's budget per minute, moving to
/// the next hour whenever the next minute would pass the hour's budget. Inputs: the store,
/// the count and the day. Output: none.
fn emit_on(db: &mut Connection, count: usize, day: u64) {
    let hour_max = kernel_storage::plugin_emits::EMITS_PER_HOUR_MAX as usize;
    let mut left = count;
    let mut minute = 0;
    let mut window = 0;
    let mut in_hour = 0;
    while left > 0 {
        let now = left.min(PER_MINUTE);
        if in_hour + now > hour_max {
            window += 60;
            minute = window;
            in_hour = 0;
        }
        emit_at(db, now, day * DAY_MS + minute * MINUTE_MS);
        in_hour += now;
        left -= now;
        minute += 1;
    }
}

/// The plugin event seqs of the log, in order. Input: the store. Output: the seqs.
fn plugin_seqs(db: &Connection) -> Vec<u64> {
    db.prepare(
        "SELECT seq FROM state_log WHERE aggregate='plugins' AND kind LIKE 'plugin.%' ORDER BY seq",
    )
    .unwrap()
    .query_map([], |row| row.get::<_, i64>(0))
    .unwrap()
    .map(|seq| u64::try_from(seq.unwrap()).unwrap())
    .collect()
}

/// `sub-p`'s `note` cursor as seq and skipped. Input: the store. Output: the cursor.
fn cursor(db: &Connection) -> Option<(u64, u64)> {
    subscriptions::read(db, "sub-p", "note")
        .unwrap()
        .map(|cursor| (cursor.seq, cursor.skipped))
}

/// Runs one delivery step under the given grants and switches. Inputs: the dispatcher,
/// the store, the grants source, the switches and the subscriptions. Output: the step's
/// result.
fn step<'g>(
    dispatcher: &mut Dispatcher,
    db: &mut Connection,
    grants: &dyn Fn() -> &'g Grants,
    switches: &dyn Switches,
    subscriptions: &[Subscription<'_>],
) -> Result<Delivered, EngineError> {
    dispatcher.deliver(db, grants, switches, subscriptions)
}

/// How many plugin event bodies are the tombstone. Input: the store. Output: the count.
fn pruned(db: &Connection) -> usize {
    db.query_row(
        "SELECT count(*) FROM state_log WHERE kind LIKE 'plugin.%' AND body = ?1",
        [kernel_storage::state_log::TOMBSTONE],
        |row| row.get::<_, i64>(0),
    )
    .map(|count| usize::try_from(count).unwrap())
    .unwrap()
}

#[test]
fn every_granted_subscription_starts_at_the_log_max_seq_once() {
    let mut db = store();
    emit(&mut db, 2);
    let book = Book::default();
    let out = Book::default();
    let subs = [
        written(&book),
        Subscription {
            plugin: "out-p",
            stem: "note",
            kinds: vec!["NoteWritten"],
            handler: &out,
        },
    ];
    assert_eq!(Dispatcher::start(&mut db, &subs, &table(true)).unwrap(), 1);
    assert_eq!(cursor(&db), Some((*plugin_seqs(&db).last().unwrap(), 0)));
    assert_eq!(subscriptions::read(&db, "out-p", "note").unwrap(), None);
    assert_eq!(Dispatcher::start(&mut db, &subs, &table(true)).unwrap(), 0);
    let granted = table(true);
    let delivered = step(
        &mut Dispatcher::default(),
        &mut db,
        &|| &granted,
        &Flip::default(),
        &subs,
    );
    assert_eq!(delivered.unwrap(), Delivered::default());
    assert!(book.seqs().is_empty());
}

#[test]
fn a_record_is_delivered_only_after_its_transaction_commits() {
    let (folder, mut db, mut other) = file_store("commit");
    let book = Book::default();
    let subs = [written(&book)];
    let granted = table(true);
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    let mut dispatcher = Dispatcher::default();
    let open = other
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    {
        let log = TxLog::new(&open, Append::Own);
        let none = |_: &rusqlite::Transaction<'_>| Ok(None);
        let emits = EngineEmits::new(&log, 1_000 * MINUTE_MS).with_floor(&none);
        let gateway = Gateway::new(&granted, &Silent, &AllOn).with_emits(&emits);
        gateway
            .bind_for("note-p", &WRITE, |caller| caller.emit("NoteWritten", b"{}"))
            .unwrap();
    }
    let flip = Flip::default();
    let _ = step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs);
    assert!(
        book.seqs().is_empty(),
        "an open transaction's record is not delivered"
    );
    open.commit().unwrap();
    step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs).unwrap();
    assert_eq!(book.seqs(), plugin_seqs(&db));
    drop((db, other));
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn records_arrive_in_seq_order() {
    let mut db = store();
    let book = Book::default();
    let subs = [written(&book)];
    let granted = table(true);
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    emit(&mut db, 3);
    emit(&mut db, 2);
    let delivered = step(
        &mut Dispatcher::default(),
        &mut db,
        &|| &granted,
        &Flip::default(),
        &subs,
    )
    .unwrap();
    let seqs = plugin_seqs(&db);
    assert_eq!(book.seqs(), seqs);
    assert!(
        book.got
            .borrow()
            .iter()
            .all(|got| got.1 == "NoteWritten" && got.2.is_some())
    );
    assert_eq!(delivered.records, 5);
    assert_eq!(cursor(&db), Some((*seqs.last().unwrap(), 0)));
}

#[test]
fn a_handler_refusal_redelivers_the_refused_record_and_keeps_the_accepted_prefix() {
    let mut db = store();
    let book = Book::default();
    let subs = [written(&book)];
    let granted = table(true);
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    emit(&mut db, 2);
    let seqs = plugin_seqs(&db);
    book.refuse.set(Some(seqs[1]));
    let mut dispatcher = Dispatcher::default();
    let flip = Flip::default();
    let delivered = step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs).unwrap();
    assert_eq!(delivered.batches, 1);
    assert_eq!(cursor(&db), Some((seqs[0], 0)));
    book.refuse.set(None);
    step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs).unwrap();
    assert_eq!(book.seqs(), [seqs[0], seqs[1]]);
    assert_eq!(cursor(&db), Some((seqs[1], 0)));
}

/// The grant table of the prefix row: as [`table`], with `sub-p` at tier 1 holding
/// `note.call` too, so its handler writes through `note.write`. Output: the table.
fn writer_table() -> Grants {
    Grants::new_serving(
        &[
            ("note-p", Tier::T1, &["note.call"]),
            ("sub-p", Tier::T1, &["note.events", "note.call"]),
        ],
        &[("note", "note-p")],
        &TABLE,
    )
    .expect("the table builds")
}

/// The handler writes of the prefix row: the stored `NoteCleared` records. Input: the
/// store. Output: the count.
fn cleared(db: &Connection) -> usize {
    db.query_row(
        "SELECT count(*) FROM state_log WHERE kind = 'plugin.note-p.NoteCleared'",
        [],
        |row| row.get::<_, i64>(0),
    )
    .map(|count| usize::try_from(count).unwrap())
    .unwrap()
}

/// The grant table of the stem rows: `note-p` serves `note` and `memo`, whose capability
/// emits `memo_kinds`, built with no load check. Input: the memo kinds. Output: the
/// table.
fn two_stems(memo_kinds: &'static [&'static str]) -> Grants {
    let permissions = [TABLE[0], memo(memo_kinds)];
    Grants::new_serving(
        &[
            ("note-p", Tier::T1, &["note.call", "memo.call"]),
            ("sub-p", Tier::T3, &["note.events"]),
        ],
        &[("note", "note-p"), ("memo", "note-p")],
        &permissions,
    )
    .expect("the table builds")
}

/// Emits one `kind` event as `note-p` through `memo.write` in one committed own
/// transaction. Inputs: the store, the grants and the kind. Output: none.
fn emit_memo(db: &mut Connection, grants: &Grants, kind: &'static str) {
    const MEMO: Capability = Capability {
        name: "memo.write",
        tier: Tier::T1,
        needs: "memo.call",
        access: Access::Write,
        emits: &["MemoSaved", "NoteWritten"],
    };
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    {
        let log = TxLog::new(&tx, Append::Own);
        let none = |_: &rusqlite::Transaction<'_>| Ok(None);
        let emits = EngineEmits::new(&log, 1_000 * MINUTE_MS).with_floor(&none);
        let gateway = Gateway::new(grants, &Silent, &AllOn).with_emits(&emits);
        gateway
            .bind_for("note-p", &MEMO, |caller| caller.emit(kind, b"{}"))
            .unwrap();
        log.healthy().unwrap();
    }
    tx.commit().unwrap();
}

#[test]
fn a_refusal_keeps_the_accepted_prefix_and_a_skip_never_loses_it() {
    let mut db = store();
    let book = Book::default();
    book.write.set(true);
    let subs = [written(&book)];
    let granted = writer_table();
    let flip = Flip::default();
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    emit(&mut db, 3);
    let seqs = plugin_seqs(&db);
    book.refuse.set(Some(seqs[2]));
    let mut dispatcher = Dispatcher::default();
    step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs).unwrap();
    assert_eq!(cleared(&db), 2, "the accepted prefix's writes commit");
    assert_eq!(cursor(&db), Some((seqs[1], 0)));
    for _ in 1..REFUSALS_MAX {
        step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs).unwrap();
    }
    assert_eq!(cursor(&db), Some((seqs[2], 1)));
    assert_eq!(cleared(&db), 2);
    step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs).unwrap();
    assert_eq!(book.seqs(), [seqs[0], seqs[1]]);
    assert_eq!(cursor(&db), Some((seqs[2], 1)));
}

#[test]
fn a_record_whose_kind_maps_to_another_stem_is_skipped_never_delivered() {
    let mut db = store();
    let book = Book::default();
    let subs = [Subscription {
        plugin: "sub-p",
        stem: "note",
        kinds: vec!["MemoSaved"],
        handler: &book,
    }];
    let granted = two_stems(&["MemoSaved"]);
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    emit_memo(&mut db, &granted, "MemoSaved");
    let seq = *plugin_seqs(&db).last().unwrap();
    step(
        &mut Dispatcher::default(),
        &mut db,
        &|| &granted,
        &Flip::default(),
        &subs,
    )
    .unwrap();
    assert_eq!(
        book.seqs(),
        Vec::<u64>::new(),
        "a memo record never reaches a note subscription"
    );
    assert_eq!(cursor(&db), Some((seq, 1)));
}

#[test]
fn a_kind_two_stems_of_one_provider_emit_is_skipped_never_delivered() {
    let mut db = store();
    let book = Book::default();
    let subs = [written(&book)];
    let granted = two_stems(&["NoteWritten"]);
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    emit_memo(&mut db, &granted, "NoteWritten");
    let seq = *plugin_seqs(&db).last().unwrap();
    step(
        &mut Dispatcher::default(),
        &mut db,
        &|| &granted,
        &Flip::default(),
        &subs,
    )
    .unwrap();
    assert_eq!(
        book.seqs(),
        Vec::<u64>::new(),
        "an ambiguous kind is never delivered"
    );
    assert_eq!(cursor(&db), Some((seq, 1)));
}

#[test]
fn a_restart_resumes_from_the_cursor() {
    let mut db = store();
    let book = Book::default();
    let subs = [written(&book)];
    let granted = table(true);
    let flip = Flip::default();
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    emit(&mut db, 2);
    step(
        &mut Dispatcher::default(),
        &mut db,
        &|| &granted,
        &flip,
        &subs,
    )
    .unwrap();
    emit(&mut db, 1);
    let again = Book::default();
    let subs = [written(&again)];
    assert_eq!(Dispatcher::start(&mut db, &subs, &granted).unwrap(), 0);
    step(
        &mut Dispatcher::default(),
        &mut db,
        &|| &granted,
        &flip,
        &subs,
    )
    .unwrap();
    assert_eq!(again.seqs(), [*plugin_seqs(&db).last().unwrap()]);
}

#[test]
fn a_kind_outside_the_grant_is_never_delivered() {
    let mut db = store();
    let book = Book::default();
    let out = Book::default();
    let subs = [
        written(&book),
        Subscription {
            plugin: "out-p",
            stem: "note",
            kinds: vec!["NoteWritten"],
            handler: &out,
        },
    ];
    let granted = table(true);
    Dispatcher::start(&mut db, &subs[..1], &granted).unwrap();
    emit(&mut db, 2);
    step(
        &mut Dispatcher::default(),
        &mut db,
        &|| &granted,
        &Flip::default(),
        &subs,
    )
    .unwrap();
    assert_eq!(book.seqs(), plugin_seqs(&db));
    assert!(book.got.borrow().iter().all(|got| got.1 == "NoteWritten"));
    assert!(out.seqs().is_empty());
    assert_eq!(subscriptions::read(&db, "out-p", "note").unwrap(), None);
}

#[test]
fn a_revoked_events_grant_stops_delivery_at_the_next_record() {
    let mut db = store();
    let book = Book::default();
    let granted = table(true);
    let revoked = table(false);
    let gone = std::rc::Rc::new(Cell::new(false));
    let flag = std::rc::Rc::clone(&gone);
    *book.hook.borrow_mut() = Some(Box::new(move |_| flag.set(true)));
    let subs = [written(&book)];
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    emit(&mut db, 3);
    let source = || if gone.get() { &revoked } else { &granted };
    step(
        &mut Dispatcher::default(),
        &mut db,
        &source,
        &Flip::default(),
        &subs,
    )
    .unwrap();
    assert_eq!(book.seqs(), [plugin_seqs(&db)[0]]);
    assert_eq!(cursor(&db), None, "a gone grant drops the cursor");
}

#[test]
fn a_regrant_after_revoke_starts_at_max_seq_and_never_delivers_what_was_emitted_while_revoked() {
    let mut db = store();
    let book = Book::default();
    let subs = [written(&book)];
    let granted = table(true);
    let revoked = table(false);
    let flip = Flip::default();
    let mut dispatcher = Dispatcher::default();
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    step(&mut dispatcher, &mut db, &|| &revoked, &flip, &subs).unwrap();
    assert_eq!(cursor(&db), None);
    emit(&mut db, 2);
    step(&mut dispatcher, &mut db, &|| &revoked, &flip, &subs).unwrap();
    step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs).unwrap();
    assert!(book.seqs().is_empty());
    assert_eq!(cursor(&db), Some((*plugin_seqs(&db).last().unwrap(), 0)));
    emit(&mut db, 1);
    step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs).unwrap();
    assert_eq!(book.seqs(), [*plugin_seqs(&db).last().unwrap()]);
}

#[test]
fn a_switched_off_plugin_stops_delivery_at_the_next_record() {
    let mut db = store();
    let book = Book::default();
    let flip = std::rc::Rc::new(Flip::default());
    let switch = std::rc::Rc::clone(&flip);
    *book.hook.borrow_mut() = Some(Box::new(move |_| switch.off.set(true)));
    let subs = [written(&book)];
    let granted = table(true);
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    emit(&mut db, 3);
    step(
        &mut Dispatcher::default(),
        &mut db,
        &|| &granted,
        flip.as_ref(),
        &subs,
    )
    .unwrap();
    let seqs = plugin_seqs(&db);
    assert_eq!(book.seqs(), [seqs[0]]);
    assert_eq!(
        cursor(&db),
        Some((seqs[0], 0)),
        "a switched-off cursor holds"
    );
}

#[test]
fn a_switched_off_subscriber_gets_nothing_and_its_cursor_holds() {
    let mut db = store();
    let book = Book::default();
    let subs = [written(&book)];
    let granted = table(true);
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    let start = cursor(&db);
    let flip = Flip::default();
    flip.off.set(true);
    emit(&mut db, 2);
    let mut dispatcher = Dispatcher::default();
    step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs).unwrap();
    assert!(book.seqs().is_empty());
    assert_eq!(cursor(&db), start);
    flip.off.set(false);
    step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs).unwrap();
    assert_eq!(book.seqs(), plugin_seqs(&db));
}

#[test]
fn a_returning_held_subscriber_gets_tombstones_without_bodies() {
    let mut db = store();
    let book = Book::default();
    let subs = [written(&book)];
    let granted = table(true);
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    let flip = Flip::default();
    flip.off.set(true);
    emit_on(&mut db, 2, 1);
    let ticked = prune_tick(&mut db, 40 * DAY_MS, &granted, &flip, &subs).unwrap();
    assert_eq!(ticked.tombstoned, 2, "a held cursor holds nothing back");
    flip.off.set(false);
    step(
        &mut Dispatcher::default(),
        &mut db,
        &|| &granted,
        &flip,
        &subs,
    )
    .unwrap();
    let got = book.got.borrow();
    assert_eq!(got.len(), 2);
    assert!(
        got.iter()
            .all(|got| got.1 == "NoteWritten" && got.2.is_none())
    );
}

#[test]
fn the_delivery_read_and_the_floor_use_state_log_plugin_kinds() {
    let mut db = store();
    emit(&mut db, 1);
    let mut statement = db
        .prepare(&format!("EXPLAIN QUERY PLAN {}", page::PAGE_SQL))
        .unwrap();
    let plan: Vec<String> = statement
        .query_map(
            rusqlite::params!["plugin.note-p.NoteWritten", 0, 1],
            |row| row.get(3),
        )
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(
        plan.iter()
            .any(|step| step.contains(page::PLUGIN_KINDS_INDEX)),
        "{plan:?}"
    );
    assert!(
        plan.iter().all(|step| !step.contains("TEMP B-TREE")),
        "{plan:?}"
    );
}

#[test]
fn a_handler_emit_is_bounded_by_hops_and_budget() {
    let mut db = store();
    let book = Book::default();
    let subs = [written(&book)];
    let granted = table(true);
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    emit(&mut db, 1);
    let before = plugin_seqs(&db).len();
    step(
        &mut Dispatcher::default(),
        &mut db,
        &|| &granted,
        &Flip::default(),
        &subs,
    )
    .unwrap();
    assert_eq!(book.seqs().len(), 1);
    let emitted = book.emitted.borrow().clone().expect("the handler ran");
    assert!(
        emitted.is_err(),
        "a subscriber's caller emits only inside a served call"
    );
    assert_eq!(plugin_seqs(&db).len(), before);
}

#[test]
fn a_poisoned_log_rolls_back_the_batch_and_keeps_the_cursor() {
    let mut db = store();
    let book = Book::default();
    let subs = [written(&book)];
    let granted = table(true);
    let flip = Flip::default();
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    let start = cursor(&db);
    emit(&mut db, 1);
    let mut dispatcher = Dispatcher {
        poison_next: true,
        ..Dispatcher::default()
    };
    assert_eq!(
        step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs).err(),
        Some(EngineError("plugin_emit_log_poisoned".to_owned()))
    );
    assert_eq!(cursor(&db), start);
    step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs).unwrap();
    assert_eq!(cursor(&db), Some((*plugin_seqs(&db).last().unwrap(), 0)));
}

#[test]
fn a_record_refused_three_times_is_skipped_counted_and_passed() {
    let mut db = store();
    let book = Book::default();
    let subs = [written(&book)];
    let granted = table(true);
    let flip = Flip::default();
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    let start = cursor(&db).unwrap();
    emit(&mut db, 2);
    let seqs = plugin_seqs(&db);
    book.refuse.set(Some(seqs[0]));
    let mut dispatcher = Dispatcher::default();
    for _ in 1..REFUSALS_MAX {
        assert_eq!(
            step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs)
                .unwrap()
                .skipped,
            0
        );
        assert_eq!(cursor(&db), Some(start));
    }
    assert_eq!(
        step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs)
            .unwrap()
            .skipped,
        1
    );
    assert_eq!(cursor(&db), Some((seqs[0], 1)));
    step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs).unwrap();
    assert_eq!(book.seqs(), [seqs[1]]);
    assert_eq!(cursor(&db), Some((seqs[1], 1)));
}

#[test]
fn an_owner_request_and_a_delivery_batch_contend_and_both_complete_in_order() {
    let (folder, mut db, mut other) = file_store("contend");
    let book = Book::default();
    let subs = [written(&book)];
    let granted = table(true);
    let flip = Flip::default();
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    emit(&mut db, 1);
    let mut dispatcher = Dispatcher::default();
    let held = other
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert_eq!(
        step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs).unwrap(),
        Delivered::default(),
        "a busy batch is not an error"
    );
    assert!(book.seqs().is_empty());
    held.commit().unwrap();
    emit(&mut other, 1);
    step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs).unwrap();
    assert_eq!(book.seqs(), plugin_seqs(&db));
    drop((db, other));
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn an_idle_wake_writes_nothing() {
    let mut db = store();
    let book = Book::default();
    let subs = [written(&book)];
    let granted = table(true);
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    emit(&mut db, 1);
    let flip = Flip::default();
    let mut dispatcher = Dispatcher::default();
    step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs).unwrap();
    assert_eq!(book.seqs().len(), 1);
    let before = db.total_changes();
    assert_eq!(
        step(&mut dispatcher, &mut db, &|| &granted, &flip, &subs).unwrap(),
        Delivered::default()
    );
    assert_eq!(Dispatcher::start(&mut db, &subs, &granted).unwrap(), 0);
    assert_eq!(
        prune_tick(&mut db, 1_000 * MINUTE_MS, &granted, &flip, &subs).unwrap(),
        Ticked::default()
    );
    assert_eq!(
        db.total_changes(),
        before,
        "an idle wake and tick write nothing"
    );
}

#[test]
fn a_prune_pass_runs_at_engine_start_with_no_plugin_emitting() {
    let mut db = store();
    emit_on(&mut db, 2, 1);
    let ticked = prune_tick(&mut db, 40 * DAY_MS, &table(true), &Flip::default(), &[]).unwrap();
    assert_eq!(
        ticked,
        Ticked {
            passes: 1,
            tombstoned: 2
        }
    );
    assert_eq!(pruned(&db), 2);
}

#[test]
fn a_minute_pass_off_the_emit_path_tombstones_up_to_4096() {
    let mut db = store();
    emit_on(&mut db, TICK_PASS.tombstones + 10, 1);
    let ticked = prune_tick(&mut db, 40 * DAY_MS, &table(true), &Flip::default(), &[]).unwrap();
    assert_eq!(
        ticked,
        Ticked {
            passes: 2,
            tombstoned: TICK_PASS.tombstones as u64 + 10
        }
    );
}

#[test]
fn pruning_keeps_up_with_one_plugin_at_20000_an_hour() {
    let mut db = store();
    let hour = kernel_storage::plugin_emits::EMITS_PER_HOUR_MAX as usize;
    emit_on(&mut db, hour, 1);
    let ticked = prune_tick(&mut db, 40 * DAY_MS, &table(true), &Flip::default(), &[]).unwrap();
    assert_eq!(ticked.tombstoned, hour as u64);
    assert!(ticked.passes <= TICK_PASSES_MAX);
    assert_eq!(pruned(&db), hour);
}

#[test]
fn a_backlog_of_three_passes_clears_in_one_tick() {
    let mut db = store();
    emit_on(&mut db, 3 * TICK_PASS.tombstones, 1);
    let ticked = prune_tick(&mut db, 40 * DAY_MS, &table(true), &Flip::default(), &[]).unwrap();
    assert_eq!(
        ticked,
        Ticked {
            passes: 3,
            tombstoned: 3 * TICK_PASS.tombstones as u64
        }
    );
}

#[test]
fn a_tick_stops_after_8_passes_and_the_next_tick_continues() {
    let mut db = store();
    let most = TICK_PASSES_MAX * TICK_PASS.tombstones;
    emit_on(&mut db, most + 5, 1);
    let grants = table(true);
    let flip = Flip::default();
    let first = prune_tick(&mut db, 40 * DAY_MS, &grants, &flip, &[]).unwrap();
    assert_eq!(
        first,
        Ticked {
            passes: TICK_PASSES_MAX,
            tombstoned: most as u64
        }
    );
    let next = prune_tick(&mut db, 40 * DAY_MS + MINUTE_MS, &grants, &flip, &[]).unwrap();
    assert_eq!(
        next,
        Ticked {
            passes: 1,
            tombstoned: 5
        }
    );
}

#[test]
fn a_quiet_subscriber_does_not_hold_back_pruning() {
    let mut db = store();
    let book = Book::default();
    let subs = [Subscription {
        plugin: "sub-p",
        stem: "note",
        kinds: vec!["NoteCleared"],
        handler: &book,
    }];
    let granted = table(true);
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    emit_on(&mut db, 2, 1);
    assert_eq!(floor(&db, &granted, &Flip::default(), &subs).unwrap(), None);
    let ticked = prune_tick(&mut db, 40 * DAY_MS, &granted, &Flip::default(), &subs).unwrap();
    assert_eq!(ticked.tombstoned, 2);
}

#[test]
fn an_emit_pass_keeps_a_record_an_active_subscriber_has_not_received() {
    let mut db = store();
    let book = Book::default();
    let subs = [written(&book)];
    let granted = table(true);
    let flip = Flip::default();
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    emit_on(&mut db, 2, 1);
    let pending = plugin_seqs(&db)[0];
    assert_eq!(
        floor(&db, &granted, &flip, &subs).unwrap(),
        Some(pending - 1)
    );
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    {
        let log = TxLog::new(&tx, Append::Own);
        let active = |tx: &rusqlite::Transaction<'_>| floor(tx, &granted, &flip, &subs);
        let emits = EngineEmits::new(&log, 40 * DAY_MS).with_floor(&active);
        let gateway = Gateway::new(&granted, &Silent, &AllOn).with_emits(&emits);
        gateway
            .bind_for("note-p", &WRITE, |caller| caller.emit("NoteWritten", b"{}"))
            .unwrap();
        log.healthy().unwrap();
    }
    tx.commit().unwrap();
    assert_eq!(pruned(&db), 0, "the emit pass stops under the floor");
    let ticked = prune_tick(&mut db, 40 * DAY_MS, &granted, &flip, &subs).unwrap();
    assert_eq!(ticked.tombstoned, 0, "the tick pass stops under it too");
    step(
        &mut Dispatcher::default(),
        &mut db,
        &|| &granted,
        &flip,
        &subs,
    )
    .unwrap();
    let ticked = prune_tick(&mut db, 40 * DAY_MS + MINUTE_MS, &granted, &flip, &subs).unwrap();
    assert_eq!(ticked.tombstoned, 2);
}

#[test]
fn the_thread_prunes_at_engine_start_and_stops_and_joins_on_drop() {
    let (folder, mut db, other) = file_store("thread");
    drop(other);
    emit_on(&mut db, 2, 1);
    assert_eq!(pruned(&db), 0);
    let thread = Thread::start(&folder).unwrap();
    drop(thread);
    assert_eq!(
        pruned(&db),
        2,
        "the start tick ran before the join returned"
    );
    drop(db);
    std::fs::remove_dir_all(&folder).unwrap();
}

/// The kinds of each subscription, keyed by plugin and stem. Input: the subscriptions.
/// Output: per subscription its plugin, stem and kinds.
fn listed(
    subscriptions: &[Subscription<'_>],
) -> Vec<(&'static str, &'static str, Vec<&'static str>)> {
    subscriptions
        .iter()
        .map(|subscription| {
            (
                subscription.plugin,
                subscription.stem,
                subscription.kinds.to_vec(),
            )
        })
        .collect()
}

#[test]
fn bundled_manifest_subscriptions_become_the_dispatcher_list() {
    use kernel_plugin_host::permission::BundledGrant;
    static GRANTS: [BundledGrant; 3] = [
        BundledGrant {
            plugin: "note-p",
            tier: permission::Tier::T1,
            permissions: &[],
            essential: false,
            capabilities: &["note"],
            subscribes: &[],
        },
        BundledGrant {
            plugin: "sub-p",
            tier: permission::Tier::T3,
            permissions: &["note.events", "tick.events"],
            essential: false,
            capabilities: &[],
            subscribes: &["note.NoteWritten", "tick.Ticked", "note.NoteCleared"],
        },
        BundledGrant {
            plugin: "out-p",
            tier: permission::Tier::T3,
            permissions: &["note.call"],
            essential: false,
            capabilities: &[],
            subscribes: &[],
        },
    ];
    let book = Book::default();
    let other = Book::default();
    let built =
        subscriptions(&GRANTS, &[("sub-p", &book)]).expect("every subscription has its handler");
    assert_eq!(
        listed(&built),
        [
            ("sub-p", "note", vec!["NoteWritten", "NoteCleared"]),
            ("sub-p", "tick", vec!["Ticked"]),
        ]
    );
    assert!(
        built
            .iter()
            .all(|subscription| std::ptr::addr_eq(subscription.handler, &book as &dyn Deliver))
    );
    assert_eq!(
        subscriptions(&GRANTS, &[]).map(|built| built.len()),
        Err("deliver_subscription_without_handler")
    );
    assert_eq!(
        subscriptions(&GRANTS, &[("sub-p", &book), ("out-p", &other)]).map(|built| built.len()),
        Err("deliver_handler_without_subscription")
    );
    let bundled = subscriptions(
        &kernel_plugin_host::generated::permissions::BUNDLED_GRANTS,
        &[],
    )
    .expect("the bundled grants subscribe to nothing yet");
    assert!(bundled.is_empty());
}

#[test]
fn a_delivered_record_never_names_the_provider_plugin_id() {
    let mut db = store();
    let book = Book::default();
    let subs = [written(&book)];
    let granted = table(true);
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    emit(&mut db, 3);
    step(
        &mut Dispatcher::default(),
        &mut db,
        &|| &granted,
        &Flip::default(),
        &subs,
    )
    .unwrap();
    let stored: Vec<String> = {
        let mut statement = db
            .prepare("SELECT kind FROM state_log WHERE kind LIKE 'plugin.%' ORDER BY seq")
            .unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(stored, ["plugin.note-p.NoteWritten"; 3]);
    let got = book.got.borrow();
    assert_eq!(got.len(), 3);
    for (_, kind, body) in got.iter() {
        assert_eq!(kind, "NoteWritten");
        assert!(!kind.contains("note-p"));
        let body = body.as_deref().expect("a live record carries its body");
        assert!(!String::from_utf8_lossy(body).contains("note-p"));
    }
}

/// A handler that answers each record by calling `note.write`, whose provider emits
/// `NoteWritten` and calls `note.write` again, as deep as the bus allows. It keeps per
/// record how many events its chain emitted and the refusal that ended the chain.
#[derive(Default)]
struct Looper {
    chains: RefCell<Vec<(usize, Option<String>)>>,
}

/// One served `note.write` call and, inside it, an emit and the next call. Inputs: the
/// caller and the count of events emitted so far. Output: nothing, or the refusal that
/// ended the chain.
fn chain(caller: &Caller<'_>, emitted: &Cell<usize>) -> Result<(), Refusal> {
    caller.serve(
        &WRITE,
        (),
        |_| Ok(()),
        |inner, ()| {
            inner.emit("NoteWritten", b"{\"n\":1}")?;
            emitted.set(emitted.get() + 1);
            chain(&inner, emitted)
        },
        |_| Ok(()),
    )
}

impl Deliver for Looper {
    fn on_record(
        &self,
        caller: &Caller<'_>,
        _seq: u64,
        _kind: &str,
        _record: Record<'_>,
    ) -> Result<(), Refused> {
        let emitted = Cell::new(0);
        let ended = chain(caller, &emitted).err().map(|refusal| match refusal {
            Refusal::Failed { code } | Refusal::Rejected { code } => code,
            other => format!("{other:?}"),
        });
        self.chains.borrow_mut().push((emitted.get(), ended));
        Ok(())
    }
}

#[test]
fn a_subscriber_whose_handler_emits_its_own_kind_is_bounded_by_hops_and_the_emit_budget() {
    let mut db = store();
    let looper = Looper::default();
    let subs = [Subscription {
        plugin: "sub-p",
        stem: "note",
        kinds: vec!["NoteWritten"],
        handler: &looper,
    }];
    let granted = Grants::new_serving(
        &[
            ("note-p", Tier::T1, &["note.call"]),
            ("sub-p", Tier::T3, &["note.events", "note.call"]),
        ],
        &[("note", "note-p")],
        &TABLE,
    )
    .expect("the table builds");
    Dispatcher::start(&mut db, &subs, &granted).unwrap();
    emit(&mut db, 1);
    let mut dispatcher = Dispatcher::default();
    let mut wakes = 0;
    loop {
        let done = step(&mut dispatcher, &mut db, &|| &granted, &AllOn, &subs).unwrap();
        wakes += 1;
        if done.records == 0 || wakes == 64 {
            break;
        }
    }
    let chains = looper.chains.borrow();
    assert_eq!(
        chains[0],
        (
            usize::from(bus_gateway::HOPS_MAX),
            Some("capability_call_too_deep".to_owned())
        ),
        "one record's chain stops at the hop bound"
    );
    assert!(
        chains
            .iter()
            .any(|(_, ended)| ended.as_deref() == Some("capability_emit_budget")),
        "the loop across wakes stops at the provider's minute budget"
    );
    assert!(wakes < 64, "the loop ends: a wake delivers nothing");
    let emitted: usize = chains.iter().map(|(count, _)| count).sum();
    assert!(emitted <= 2 * PER_MINUTE, "{emitted}");
    assert_eq!(plugin_seqs(&db).len(), 1 + emitted);
}
