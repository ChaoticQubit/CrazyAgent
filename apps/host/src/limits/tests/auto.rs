use std::sync::atomic::AtomicBool;

use super::*;
use crate::limits::spend;

const HOUR_MS: i64 = 3_600_000;

/// Two ChatGPT accounts in one pool, both read at their 5-hour limit with two resets each.
struct Pool {
    host: Host,
    first: i64,
    second: i64,
    server: Server,
    poller: Poller,
    full: Arc<AtomicBool>,
}

impl Pool {
    fn new(choice: &str) -> Self {
        let host = Host::new();
        let (first, _) = host.codex();
        let (second, _) = host.codex();
        host.db()
            .execute_batch(&format!(
                "INSERT INTO model_pools(id,name) VALUES ('p','P');
                 INSERT INTO model_pool_members VALUES ('p',0,{first}),('p',1,{second});
                 INSERT INTO model_settings VALUES ('all_limited','{choice}');"
            ))
            .unwrap();
        let full = Arc::new(AtomicBool::new(true));
        let served = Arc::clone(&full);
        let server = server(move |request| {
            if request.starts_with("POST ") {
                return reply("200 OK", r#"{"outcome":"reset"}"#);
            }
            let used = if served.load(Ordering::SeqCst) {
                100
            } else {
                40
            };
            let body = format!(
                r#"{{"rate_limit":{{"primary_window":{{"used_percent":{used},
                    "limit_window_seconds":18000,"reset_at":4102444800}}}},
                    "rate_limit_reset_credits":{{"available_count":2}}}}"#
            );
            reply("200 OK", &body)
        });
        let poller = host.poller(&server.url, &server.url);
        let mut pool = Self {
            host,
            first,
            second,
            server,
            poller,
            full,
        };
        pool.read();
        pool
    }

    /// Reads both accounts again, after ageing every attempt so the read is the later one.
    fn read(&mut self) {
        self.host
            .db()
            .execute_batch(
                "UPDATE model_reset_spends SET requested_ms=requested_ms-1000,
                    sent_ms=sent_ms-1000, settled_ms=settled_ms-1000",
            )
            .unwrap();
        pass(&self.host, GAP);
        for account in [self.first, self.second] {
            self.poller.source.poll(account, Provider::Codex);
        }
    }

    fn auto(&self) {
        self.auto_at(Instant::now());
    }

    fn auto_at(&self, at: Instant) {
        let fresh = self.poller.source.fresh(at);
        spend::auto(&mut self.host.db(), now_ms(), &fresh).unwrap();
    }

    fn send(&mut self) {
        if let Some(thread) = self.poller.send_next() {
            thread.join().unwrap();
        }
    }

    /// The owner's own use of a reset, sent and answered.
    fn by_hand(&mut self, account: i64) {
        spend::request(&self.host.db(), account, "confirmed", now_ms()).unwrap();
        self.send();
    }

    /// Makes every attempt `ms` older.
    fn age(&self, ms: i64) {
        self.run(&format!(
            "UPDATE model_reset_spends SET requested_ms=requested_ms-{ms},
                sent_ms=sent_ms-{ms}, settled_ms=settled_ms-{ms}"
        ));
    }

    /// Whether the owner's rule queues a reset of its own now.
    fn adds_one(&self) -> bool {
        let before = self.attempts().len();
        self.auto();
        self.attempts().len() > before
    }

    fn attempts(&self) -> Vec<(i64, String, String, Option<String>)> {
        let db = self.host.db();
        let mut statement = db
            .prepare("SELECT account, origin, state, outcome FROM model_reset_spends ORDER BY id")
            .unwrap();
        statement
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    fn posts(&self) -> usize {
        let asked = self.server.asked.try_iter();
        asked.filter(|request| request.starts_with("POST ")).count()
    }

    fn run(&self, sql: &str) {
        self.host.db().execute_batch(sql).unwrap();
    }
}

#[test]
fn only_the_auto_spend_choice_uses_a_reset_on_its_own() {
    for choice in ["notice", "no_hint"] {
        let pool = Pool::new(choice);
        pool.auto();
        assert!(pool.attempts().is_empty(), "{choice}");
    }
    let pool = Pool::new("auto_spend");
    pool.run("INSERT INTO model_settings VALUES ('spend_confirm','off')");
    pool.auto();
    assert!(pool.attempts().is_empty());
}

#[test]
fn a_limited_pool_uses_one_reset_and_no_more_within_the_hour_or_the_window() {
    let mut pool = Pool::new("auto_spend");
    pool.auto();
    pool.auto();
    pool.send();
    let one = vec![(
        pool.first,
        "auto".to_owned(),
        "settled".to_owned(),
        Some("reset".to_owned()),
    )];
    assert_eq!(pool.attempts(), one);
    assert_eq!(pool.posts(), 1);

    pool.read();
    pool.auto();
    assert_eq!(pool.attempts().len(), 1, "once an hour for a pool");

    pool.age(HOUR_MS);
    pool.auto();
    let accounts: Vec<i64> = pool.attempts().iter().map(|row| row.0).collect();
    assert_eq!(
        accounts,
        [pool.first, pool.second],
        "once a window for an account"
    );
    pool.send();
    pool.read();
    pool.age(HOUR_MS);
    pool.auto();
    assert_eq!(pool.attempts().len(), 2);
}

#[test]
fn an_auto_attempt_that_never_left_does_not_use_up_the_window() {
    let pool = Pool::new("auto_spend");
    pool.auto();
    spend::recover(&pool.host.db(), now_ms()).unwrap();
    pool.age(HOUR_MS);
    pool.auto();
    let accounts: Vec<i64> = pool.attempts().iter().map(|row| row.0).collect();
    assert_eq!(accounts, [pool.first, pool.first]);
}

#[test]
fn signing_out_and_in_while_a_manual_reset_is_out_starts_no_second_one() {
    let mut pool = Pool::new("auto_spend");
    let mut db = pool.host.db();
    spend::request(&db, pool.first, "confirmed", now_ms()).unwrap();
    let id = spend::queued(&db).unwrap().unwrap();
    let fresh = pool.poller.source.fresh(Instant::now());
    spend::claim(&mut db, id, now_ms(), &fresh)
        .unwrap()
        .unwrap();
    spend::sign_in_over(&db, pool.first).unwrap();
    drop(db);
    pool.read();
    pool.auto();
    assert_eq!(pool.attempts().len(), 1);
}

#[test]
fn a_reset_used_by_hand_counts_for_the_hour_and_for_the_window() {
    let mut pool = Pool::new("auto_spend");
    let first = pool.first;
    pool.by_hand(first);
    assert_eq!(pool.posts(), 1);
    pool.read();
    assert!(!pool.adds_one(), "the next read still says full");
    pool.poller = pool.host.poller(&pool.server.url, &pool.server.url);
    pool.read();
    assert!(!pool.adds_one(), "the host started again in between");
    pool.age(HOUR_MS);
    assert!(
        pool.adds_one(),
        "the other account may follow an hour later"
    );
    assert_eq!(pool.attempts()[1].0, pool.second, "not the same window");
}

#[test]
fn a_reset_used_by_hand_before_a_sign_out_counts_after_it() {
    let mut pool = Pool::new("auto_spend");
    let first = pool.first;
    pool.by_hand(first);
    spend::sign_in_over(&pool.host.db(), first).unwrap();
    pool.read();
    assert!(!pool.adds_one());
}

#[test]
fn a_reset_by_hand_whose_answer_never_came_holds_the_rule_back() {
    let mut pool = Pool::new("auto_spend");
    let first = pool.first;
    pool.by_hand(first);
    pool.run("UPDATE model_reset_spends SET state='unknown', outcome=NULL, settled_ms=NULL");
    pool.read();
    pool.age(3 * HOUR_MS);
    assert!(!pool.adds_one(), "while it is open");
    pool.run("UPDATE model_reset_counts SET count=1");
    pool.run("UPDATE model_reset_spends SET state='settled', outcome='usage_reset_likely_used'");
    assert!(pool.adds_one(), "the other account");
    assert_eq!(pool.attempts()[1].0, pool.second, "not the same window");
}

#[test]
fn a_try_by_hand_that_used_nothing_does_not_hold_the_rule_back() {
    for outcome in ["usage_rate_limited", "nothing_to_reset", "no_credit"] {
        let mut pool = Pool::new("auto_spend");
        let first = pool.first;
        pool.by_hand(first);
        pool.run(&format!(
            "UPDATE model_reset_spends SET outcome='{outcome}'"
        ));
        pool.read();
        assert!(pool.adds_one(), "{outcome}");
        assert_eq!(pool.attempts()[1].0, pool.first, "{outcome}");
    }
}

#[test]
fn a_waiting_use_of_its_own_does_not_leave_after_one_by_hand() {
    let mut pool = Pool::new("auto_spend");
    let second = pool.second;
    pool.auto();
    pool.run("UPDATE model_reset_spends SET id=100");
    spend::request(&pool.host.db(), second, "confirmed", now_ms()).unwrap();
    pool.run("UPDATE model_reset_spends SET id=1 WHERE origin='confirmed'");
    pool.send();
    pool.read();
    pool.send();
    assert_eq!(pool.posts(), 1);
    let own = pool.attempts().pop().unwrap();
    assert_eq!(own.3.as_deref(), Some("usage_reset_just_used"));
}

#[test]
fn a_press_while_a_use_of_its_own_waits_or_is_out_sends_no_second_one() {
    let mut pool = Pool::new("auto_spend");
    let first = pool.first;
    pool.auto();
    pool.by_hand(first);
    pool.send();
    assert_eq!((pool.posts(), pool.attempts().len()), (1, 1));
}

#[test]
fn nothing_is_used_on_its_own_without_a_whole_pool_at_its_limit_and_a_fresh_count() {
    let pool = Pool::new("auto_spend");
    pool.run("DELETE FROM model_limit_polls WHERE account=(SELECT MAX(seq) FROM model_accounts)");
    pool.auto();
    assert!(
        pool.attempts().is_empty(),
        "one member is not known to be full"
    );

    let pool = Pool::new("auto_spend");
    pool.run("UPDATE model_limit_polls SET five_resets=NULL");
    pool.auto();
    assert!(pool.attempts().is_empty(), "no window to count it against");

    let pool = Pool::new("auto_spend");
    pool.run("DELETE FROM model_reset_counts");
    pool.auto();
    assert!(pool.attempts().is_empty(), "no count");

    let pool = Pool::new("auto_spend");
    pool.run(&format!(
        "INSERT INTO model_reset_spends(account,key,origin,state,requested_ms,sent_ms)
         VALUES ({},'k','confirmed','unknown',1,1)",
        pool.second
    ));
    pool.auto();
    assert_eq!(pool.attempts().len(), 1, "a member has an open attempt");
}

#[test]
fn an_auto_attempt_is_checked_again_when_it_leaves() {
    for (change, outcome) in [
        (
            "UPDATE model_settings SET value='notice' WHERE key='all_limited'",
            "usage_spend_unconfirmed",
        ),
        (
            "INSERT INTO model_settings VALUES ('spend_confirm','off')",
            "usage_spend_off",
        ),
        ("DELETE FROM model_pool_members", "usage_pool_open"),
    ] {
        let mut pool = Pool::new("auto_spend");
        pool.auto();
        pool.run(change);
        pool.send();
        assert_eq!(pool.attempts()[0].3.as_deref(), Some(outcome), "{change}");
        assert_eq!(pool.posts(), 0, "{change}");
    }
    let mut pool = Pool::new("auto_spend");
    pool.auto();
    pool.full.store(false, Ordering::SeqCst);
    pool.read();
    pool.send();
    assert_eq!(pool.attempts()[0].3.as_deref(), Some("usage_pool_open"));
    assert_eq!(pool.posts(), 0);
}

#[test]
fn a_member_not_read_since_its_last_use_does_not_count_as_full() {
    let mut pool = Pool::new("auto_spend");
    pool.auto();
    pool.send();
    pool.age(HOUR_MS);
    pool.run(&format!(
        "UPDATE model_reset_counts SET read_ms=read_ms-{HOUR_MS}"
    ));
    pool.auto();
    assert_eq!(
        pool.attempts().len(),
        1,
        "the first account was not read again"
    );
}

#[test]
fn the_pollers_own_step_uses_a_reset_for_a_limited_pool() {
    let mut pool = Pool::new("auto_spend");
    look(&mut pool.poller, Duration::ZERO);
    assert_eq!(pool.attempts().len(), 1);
}

/// Each change that leaves both accounts read as full by a reading that says nothing of now.
const OLD: [(&str, &str); 3] = [
    (
        "read an hour ago",
        "UPDATE model_limit_reads SET read_ms=read_ms-3600000",
    ),
    (
        "read before the clock was set back",
        "UPDATE model_limit_reads SET read_ms=read_ms+3600000",
    ),
    (
        "one read failed since",
        "UPDATE model_limit_polls SET code='usage_unreachable'
         WHERE account=(SELECT MAX(seq) FROM model_accounts)",
    ),
];

#[test]
fn nothing_is_used_on_its_own_by_an_old_reading_or_after_a_failed_one() {
    for (what, change) in OLD {
        let pool = Pool::new("auto_spend");
        pool.run(change);
        pool.auto();
        assert!(pool.attempts().is_empty(), "{what}");
    }
}

#[test]
fn an_auto_attempt_does_not_leave_on_a_reading_that_grew_old() {
    for (what, change) in OLD {
        let mut pool = Pool::new("auto_spend");
        pool.auto();
        pool.run(change);
        pool.send();
        let outcome = pool.attempts()[0].3.clone();
        assert_eq!(outcome.as_deref(), Some("usage_reading_old"), "{what}");
        assert_eq!(pool.posts(), 0, "{what}");
    }
}

#[test]
fn a_reading_grows_old_whatever_the_wall_clock_says() {
    let pool = Pool::new("auto_spend");
    pool.auto_at(Instant::now() + FRESH + Duration::from_secs(1));
    assert!(pool.attempts().is_empty());
    pool.auto_at(Instant::now() + EVERY);
    assert_eq!(pool.attempts().len(), 1);
}

#[test]
fn a_reading_of_an_earlier_host_run_uses_nothing_whatever_the_clock_says() {
    let mut pool = Pool::new("auto_spend");
    pool.poller = pool.host.poller(&pool.server.url, &pool.server.url);
    pool.poller.step(Duration::ZERO).map(JoinHandle::join);
    assert!(pool.attempts().is_empty());
}
