use std::cell::{Cell, RefCell};

use bus_gateway::{AllOn, Gateway, Grants, Refusals};
use kernel_storage::StorageError;
use kernel_storage::namespace::{self, Namespace, PLUGINS};
use kernel_storage::state_log::{AggregateName, Appender, FenceCheck};
use rusqlite::Connection;
use sdk::generated::project_rows::RowsPage;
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
/// `more`. It counts each call, refuses writes, and removes the key `remove_after_keys`
/// names at the first `get` after a `keys` call, before that `get` reads.
struct TestStorage {
    db: RefCell<Connection>,
    keys_calls: Cell<u32>,
    get_calls: Cell<u32>,
    put_calls: Cell<u32>,
    remove_calls: Cell<u32>,
    remove_after_keys: RefCell<Option<String>>,
    page_keys: Cell<usize>,
}

impl TestStorage {
    /// Opens an empty store: the `state` row and `events` table an own write moves, and
    /// `plugin_records`. The first write makes the log table. Output: the provider.
    fn new() -> Self {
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

    fn put(&self, _caller: &'static str, _key: String, _value: Vec<u8>) -> Result<(), Refusal> {
        self.put_calls.set(self.put_calls.get() + 1);
        Err(Refusal::Failed {
            code: READ_ONLY.to_owned(),
        })
    }

    fn remove(&self, _caller: &'static str, _key: String) -> Result<bool, Refusal> {
        self.remove_calls.set(self.remove_calls.get() + 1);
        Err(Refusal::Failed {
            code: READ_ONLY.to_owned(),
        })
    }

    fn keys(&self, caller: &'static str, after: Option<String>) -> Result<KeyPage, Refusal> {
        self.keys_calls.set(self.keys_calls.get() + 1);
        let mut db = self.db.borrow_mut();
        let tx = db.transaction().unwrap();
        let size = self.page_keys.get();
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
