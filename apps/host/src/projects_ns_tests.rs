use std::cell::{Cell, RefCell};

use bus_gateway::{AllOn, Gateway, Grants, Refusals};
use kernel_storage::StorageError;
use kernel_storage::namespace::{self, Namespace, PLUGINS};
use kernel_storage::state_log::{AggregateName, Appender, FenceCheck};
use rusqlite::Connection;
use sdk::generated::project_rows::{ProjectRow, RowsPage};
use sdk::generated::storage::{self, KeyPage};
use sdk::{Capability, Refusal, Tier};
use sdk_host::{Bound, Providers};

/// The plugin whose namespace the rows read and whose `page` they call.
const PLUGIN: &str = "projects";

/// The code the provider's writes answer: a page read never writes.
const READ_ONLY: &str = "test_records_read_only";

/// The time every record write of the rows is logged at.
const AT_MS: u64 = 1;

/// The refusal sink of the rows: no call they make is refused at the gateway.
struct Unreached;

impl Refusals for Unreached {
    fn refused(&self, plugin: &'static str, capability: &Capability, refusal: &Refusal) {
        panic!("{plugin} was refused {}: {refusal:?}", capability.name);
    }
}

/// A `storage.*` provider over the kernel namespace on one in-memory store, listing the way
/// the engine provider does: `page_keys` keys a call, 64 unless a row sets fewer, with
/// `more`. It counts each call, refuses writes unless `writable`, and removes the key `remove_after_keys`
/// names at the first `get` after a `keys` call, before that `get` reads. With
/// `stale_after` set it lists from the first key whatever `after` names; with `endless`
/// set it lists 64 head keys past `after` that hold no record, without end.
pub(crate) struct TestStorage {
    db: RefCell<Connection>,
    pub(crate) keys_calls: Cell<u32>,
    pub(crate) get_calls: Cell<u32>,
    pub(crate) put_calls: Cell<u32>,
    pub(crate) remove_calls: Cell<u32>,
    remove_after_keys: RefCell<Option<String>>,
    page_keys: Cell<usize>,
    stale_after: Cell<bool>,
    endless: Cell<bool>,
    pub(crate) writable: Cell<bool>,
}

impl TestStorage {
    /// Opens an empty store: the `state` row and `events` table an own write moves, and
    /// `plugin_records`. The first write makes the log table. Output: the provider.
    pub(crate) fn new() -> Self {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
            CREATE TABLE events (cursor INTEGER PRIMARY KEY, body TEXT NOT NULL);
            INSERT INTO state VALUES (1,0);",
        )
        .unwrap();
        namespace::initialize(&db).unwrap();
        Self {
            db: RefCell::new(db),
            keys_calls: Cell::new(0),
            get_calls: Cell::new(0),
            put_calls: Cell::new(0),
            remove_calls: Cell::new(0),
            remove_after_keys: RefCell::new(None),
            page_keys: Cell::new(sdk::LIST_ITEMS_MAX),
            stale_after: Cell::new(false),
            endless: Cell::new(false),
            writable: Cell::new(false),
        }
    }

    /// Runs one namespace write in its own committed transaction, as a writer on its own
    /// connection does. Input: the write. Output: its result; a refused write panics.
    fn write<T>(&self, act: impl FnOnce(&mut Appender<'_, '_>) -> Result<T, StorageError>) -> T {
        let mut db = self.db.borrow_mut();
        let tx = db.transaction().unwrap();
        let mut log =
            Appender::own(&tx, passing(), known, |revision| Ok(format!("r{revision}"))).unwrap();
        let done = act(&mut log).unwrap();
        drop(log);
        tx.commit().unwrap();
        done
    }

    /// Writes one record of the projects namespace as a trusted seed, never through the
    /// gateway. Inputs: the key and the value. Output: nothing; a refused write panics.
    pub(crate) fn put_record(&self, key: &str, value: &[u8]) {
        self.write(|log| namespace::put(log, &own(PLUGIN), key, value, AT_MS));
    }

    /// Seeds the head record of the row at an index. Input: the index. Output: nothing.
    pub(crate) fn seed(&self, index: u16) {
        let row = row(index);
        let value = record(&row.id, &row.name, row.repository_count);
        self.put_record(&format!("p/{}", row.id), &value);
    }
}

impl storage::Provide for TestStorage {
    fn get(&self, caller: &'static str, key: String) -> Result<Option<Vec<u8>>, Refusal> {
        self.get_calls.set(self.get_calls.get() + 1);
        let gone = if self.keys_calls.get() > 0 {
            self.remove_after_keys.take()
        } else {
            None
        };
        if let Some(gone) = gone {
            assert!(self.write(|log| namespace::delete(log, &own(caller), &gone, AT_MS)));
        }
        let mut db = self.db.borrow_mut();
        let tx = db.transaction().unwrap();
        Ok(namespace::get(&tx, &own(caller), &key).unwrap())
    }

    fn put(&self, caller: &'static str, key: String, value: Vec<u8>) -> Result<(), Refusal> {
        self.put_calls.set(self.put_calls.get() + 1);
        if self.writable.get() {
            self.write(|log| namespace::put(log, &own(caller), &key, &value, AT_MS));
            return Ok(());
        }
        Err(Refusal::Failed {
            code: READ_ONLY.to_owned(),
        })
    }

    fn remove(&self, caller: &'static str, key: String) -> Result<bool, Refusal> {
        self.remove_calls.set(self.remove_calls.get() + 1);
        if self.writable.get() {
            return Ok(self.write(|log| namespace::delete(log, &own(caller), &key, AT_MS)));
        }
        Err(Refusal::Failed {
            code: READ_ONLY.to_owned(),
        })
    }

    fn keys(&self, caller: &'static str, after: Option<String>) -> Result<KeyPage, Refusal> {
        self.keys_calls.set(self.keys_calls.get() + 1);
        if self.endless.get() {
            return Ok(endless_keys(after.as_deref()));
        }
        let mut db = self.db.borrow_mut();
        let tx = db.transaction().unwrap();
        let size = self.page_keys.get();
        let after = if self.stale_after.get() { None } else { after };
        let mut keys = namespace::list(&tx, &own(caller), after.as_deref(), size + 1).unwrap();
        let more = keys.len() > size;
        keys.truncate(size);
        Ok(KeyPage { keys, more })
    }
}

/// The namespace of the calling plugin. Input: the caller id the bus set. Output: it.
fn own(caller: &str) -> Namespace {
    Namespace::for_plugin(caller).unwrap()
}

/// The page an endless `keys` lists: the next 64 head keys numbered past the number in
/// `after`, from 0 for the first page, each zero-padded to 6 digits, with `more`. Input:
/// the key to list past. Output: the page.
fn endless_keys(after: Option<&str>) -> KeyPage {
    let start = after
        .and_then(|key| key.strip_prefix("p/"))
        .and_then(|digits| digits.parse::<u32>().ok())
        .map_or(0, |number| number + 1);
    let keys = (start..start + 64)
        .map(|number| format!("p/{number:06}"))
        .collect();
    KeyPage { keys, more: true }
}

/// A fence that passes every check, as a running host's proof does. Output: the hook.
fn passing() -> FenceCheck {
    Box::new(|_| Ok(()))
}

/// The aggregate names the rows' writes log under: the plugins aggregate only. Input: the
/// name. Output: the aggregate, or none for another name.
fn known(name: &str) -> Option<AggregateName> {
    (name == PLUGINS.name()).then_some(PLUGINS)
}

/// Reads one page through the projects plugin's `page`, the real gateway and the provider,
/// with `projects` granted `storage.read` in the rows' grant table only. Inputs: the
/// provider, the id to read past and the page size. Output: the plugin's answer.
fn read(test: &TestStorage, after: Option<&str>, limit: u16) -> Result<RowsPage, Refusal> {
    let grants = Grants::new(&[(PLUGIN, Tier::T1, &["storage.read"])]).unwrap();
    let gateway = Gateway::new(&grants, &Unreached, &AllOn);
    let providers = Providers {
        storage: test,
        ..Providers::NONE
    };
    let host = Bound::new(gateway.bind(PLUGIN), &providers);
    crazyagent_plugin_projects::page(&host, after.map(str::to_owned), limit)
}

/// The id of the seeded row at an index, zero-padded so id order is index order. Input:
/// the index. Output: the id.
fn id(index: u16) -> String {
    format!("p{index:03}")
}

/// The row a seeded head at an index reads as. Input: the index. Output: the row.
fn row(index: u16) -> ProjectRow {
    ProjectRow {
        id: id(index),
        name: format!("Project {index}"),
        repository_count: index,
    }
}

/// The rows seeded at a range of indexes, in id order. Input: the range. Output: the rows.
fn rows(indexes: std::ops::Range<u16>) -> Vec<ProjectRow> {
    indexes.map(row).collect()
}

/// A version 1 head record: the version byte, the id with its `u8` length, the name with
/// its `u16` LE length and the `u16` LE repository count. Inputs: the id, the name and the
/// count. Output: the bytes.
pub(crate) fn record(id: &str, name: &str, repository_count: u16) -> Vec<u8> {
    let mut bytes = vec![1, u8::try_from(id.len()).unwrap()];
    bytes.extend_from_slice(id.as_bytes());
    bytes.extend_from_slice(&u16::try_from(name.len()).unwrap().to_le_bytes());
    bytes.extend_from_slice(name.as_bytes());
    bytes.extend_from_slice(&repository_count.to_le_bytes());
    bytes
}

/// The answer a page gives for a record out of shape. Output: the refusal.
fn record_invalid() -> Result<RowsPage, Refusal> {
    Err(Refusal::Failed {
        code: "projects_record_invalid".to_owned(),
    })
}

/// The answer a page gives for a `keys` page out of shape. Output: the refusal.
fn keys_invalid() -> Result<RowsPage, Refusal> {
    Err(Refusal::Failed {
        code: "projects_keys_invalid".to_owned(),
    })
}

/// Checks that a page read made no write call. Input: the provider. Output: nothing; a
/// write call fails the row.
fn wrote_nothing(test: &TestStorage) {
    assert_eq!(test.put_calls.get(), 0);
    assert_eq!(test.remove_calls.get(), 0);
}

#[test]
fn an_empty_registry_lists_an_empty_page() {
    let test = TestStorage::new();
    assert_eq!(
        read(&test, None, 32),
        Ok(RowsPage {
            rows: Vec::new(),
            more: false,
        })
    );
    wrote_nothing(&test);
}

#[test]
fn a_limit_outside_1_to_32_is_refused() {
    let test = TestStorage::new();
    for limit in [0, 33] {
        assert_eq!(
            read(&test, None, limit),
            Err(Refusal::Rejected {
                code: "owner_page_limit".to_owned(),
            })
        );
    }
    assert_eq!(test.keys_calls.get(), 0);
    wrote_nothing(&test);
}

#[test]
fn heads_list_in_id_order_across_pages() {
    let test = TestStorage::new();
    for index in (0..40).rev() {
        test.seed(index);
    }
    let first = read(&test, None, 32);
    assert_eq!(
        first,
        Ok(RowsPage {
            rows: rows(0..32),
            more: true,
        })
    );
    let second = read(&test, Some(&id(31)), 32);
    assert_eq!(
        second,
        Ok(RowsPage {
            rows: rows(32..40),
            more: false,
        })
    );
    wrote_nothing(&test);
}

#[test]
fn a_short_keys_page_still_reads_a_full_page() {
    for (heads, page_keys, more, keys_calls) in [
        (40, 5, true, 7),
        (40, 32, true, 2),
        (32, 32, false, 1),
        (40, 1, true, 33),
    ] {
        let test = TestStorage::new();
        for index in 0..heads {
            test.seed(index);
        }
        test.page_keys.set(page_keys);
        assert_eq!(
            read(&test, None, 32),
            Ok(RowsPage {
                rows: rows(0..32),
                more,
            }),
            "{heads} heads, {page_keys} keys a page"
        );
        assert_eq!(
            test.keys_calls.get(),
            keys_calls,
            "{heads} heads, {page_keys} keys a page"
        );
        assert_eq!(test.get_calls.get(), 32);
        wrote_nothing(&test);
    }
}

#[test]
fn chunk_keys_never_show_as_projects() {
    let test = TestStorage::new();
    test.seed(0);
    test.seed(1);
    test.put_record("c/p000/0", b"chunk");
    test.put_record("c/p001/0", b"chunk");
    test.put_record("q/after", b"later");
    assert_eq!(
        read(&test, None, 32),
        Ok(RowsPage {
            rows: rows(0..2),
            more: false,
        })
    );
    wrote_nothing(&test);
}

#[test]
fn a_record_of_another_version_refuses_the_page() {
    let test = TestStorage::new();
    let mut value = record("a", "Alpha", 0);
    value[0] = 2;
    test.put_record("p/a", &value);
    assert_eq!(read(&test, None, 32), record_invalid());
    wrote_nothing(&test);
}

#[test]
fn a_record_whose_id_differs_from_its_key_refuses_the_page() {
    let test = TestStorage::new();
    test.put_record("p/a", &record("b", "Beta", 0));
    assert_eq!(read(&test, None, 32), record_invalid());
    wrote_nothing(&test);
}

#[test]
fn a_name_out_of_bounds_refuses_the_page() {
    for name in [String::new(), "n".repeat(256), "a\nb".to_owned()] {
        let test = TestStorage::new();
        test.put_record("p/a", &record("a", &name, 0));
        assert_eq!(read(&test, None, 32), record_invalid(), "name {name:?}");
        wrote_nothing(&test);
    }
}

#[test]
fn a_short_record_refuses_the_page() {
    let full = record("a", "Alpha", 3);
    let mut longer = full.clone();
    longer.push(0);
    let cases = (0..full.len())
        .map(|cut| full[..cut].to_vec())
        .chain([longer]);
    for value in cases {
        let test = TestStorage::new();
        test.put_record("p/a", &value);
        assert_eq!(read(&test, None, 32), record_invalid(), "record {value:?}");
        wrote_nothing(&test);
    }
}

#[test]
fn a_key_removed_between_keys_and_get_drops_out() {
    let test = TestStorage::new();
    for index in 0..3 {
        test.seed(index);
    }
    test.remove_after_keys.replace(Some(format!("p/{}", id(1))));
    assert_eq!(
        read(&test, None, 32),
        Ok(RowsPage {
            rows: vec![row(0), row(2)],
            more: false,
        })
    );
    assert_eq!(test.remove_after_keys.take(), None);
    wrote_nothing(&test);
}

#[test]
fn an_after_that_is_not_an_id_is_refused() {
    let test = TestStorage::new();
    test.seed(0);
    for after in [
        String::new(),
        "A".to_owned(),
        "a/b".to_owned(),
        "a".repeat(129),
    ] {
        assert_eq!(
            read(&test, Some(&after), 32),
            Err(Refusal::Rejected {
                code: "projects_after_invalid".to_owned(),
            }),
            "after {after:?}"
        );
    }
    assert_eq!(test.keys_calls.get(), 0);
    wrote_nothing(&test);
}

#[test]
fn a_keys_page_with_more_and_no_keys_refuses_the_page() {
    let test = TestStorage::new();
    for index in 0..3 {
        test.seed(index);
    }
    test.page_keys.set(0);
    assert_eq!(read(&test, None, 32), keys_invalid());
    assert_eq!(test.keys_calls.get(), 1);
    assert_eq!(test.get_calls.get(), 0);
    wrote_nothing(&test);
}

#[test]
fn a_keys_page_that_does_not_advance_refuses_the_page() {
    let test = TestStorage::new();
    for index in 0..40 {
        test.seed(index);
    }
    test.page_keys.set(5);
    test.stale_after.set(true);
    assert_eq!(read(&test, None, 32), keys_invalid());
    assert_eq!(test.keys_calls.get(), 2);
    assert_eq!(test.get_calls.get(), 0);
    wrote_nothing(&test);
}

#[test]
fn a_page_whose_heads_were_all_removed_reads_on() {
    let test = TestStorage::new();
    test.seed(0);
    test.seed(1);
    test.remove_after_keys.replace(Some(format!("p/{}", id(0))));
    assert_eq!(
        read(&test, None, 1),
        Ok(RowsPage {
            rows: vec![row(1)],
            more: false,
        })
    );
    assert_eq!(test.keys_calls.get(), 2);
    assert_eq!(test.get_calls.get(), 2);
    wrote_nothing(&test);
}

#[test]
fn a_removed_head_is_refilled_from_the_next_ids() {
    let test = TestStorage::new();
    for index in 0..5 {
        test.seed(index);
    }
    test.remove_after_keys.replace(Some(format!("p/{}", id(1))));
    assert_eq!(
        read(&test, None, 2),
        Ok(RowsPage {
            rows: vec![row(0), row(2)],
            more: true,
        })
    );
    assert_eq!(test.keys_calls.get(), 2);
    assert_eq!(test.get_calls.get(), 3);
    wrote_nothing(&test);
}

#[test]
fn a_walk_past_every_head_bound_is_refused() {
    let test = TestStorage::new();
    test.endless.set(true);
    assert_eq!(read(&test, None, 32), keys_invalid());
    assert_eq!(test.keys_calls.get(), 129);
    assert_eq!(test.get_calls.get(), 4096);
    wrote_nothing(&test);
}

#[test]
fn the_heads_bound_is_the_namespace_record_bound() {
    assert_eq!(
        u64::try_from(crazyagent_plugin_projects::HEADS_MAX).unwrap(),
        namespace::RECORDS_PER_PLUGIN_MAX
    );
}

#[test]
fn a_head_key_names_its_project_and_no_other_key_does() {
    use crazyagent_plugin_projects::{head_id, head_key};
    let key = head_key("site-1").unwrap();
    assert_eq!(head_id(&key), Some("site-1"));
    for other in ["s/site-1", "p/", "p/Site", "p/a/b", "site-1"] {
        assert_eq!(head_id(other), None, "{other}");
    }
}
