use super::*;
use crate::limits::spend::{self, request};

fn reset_body(count: &str) -> String {
    format!(
        r#"{{"rate_limit":{{"primary_window":{{"used_percent":100,"limit_window_seconds":18000,
            "reset_at":4102444800}}}},"rate_limit_reset_credits":{count}}}"#
    )
}

/// A stand-in that answers the usage call with `count` resets and each consume call with
/// the next of `replies`, then the last of them again.
fn provider(count: u32, replies: &[(&'static str, &'static str)]) -> Server {
    let held = replies.to_vec();
    let spent = AtomicUsize::new(0);
    server(move |request| {
        if !request.starts_with("POST ") {
            let body = reset_body(&format!(r#"{{"available_count":{count}}}"#));
            return reply("200 OK", &body);
        }
        let at = spent.fetch_add(1, Ordering::SeqCst).min(held.len() - 1);
        match held[at] {
            ("", _) => Vec::new(),
            (status, body) => reply(status, body),
        }
    })
}

const RESET: (&str, &str) = ("200 OK", r#"{"outcome":"reset"}"#);
const LOST: (&str, &str) = ("", "");

struct Spending {
    host: Host,
    account: i64,
    server: Server,
    poller: Poller,
}

impl Spending {
    fn new(count: u32, replies: &[(&'static str, &'static str)]) -> Self {
        Self::over(provider(count, replies))
    }

    fn over(server: Server) -> Self {
        let host = Host::new();
        let (account, _) = host.codex();
        let mut poller = host.poller(&server.url, &server.url);
        ask_once(&mut poller, Duration::ZERO);
        server.asked.recv().unwrap();
        Self {
            host,
            account,
            server,
            poller,
        }
    }

    fn press(&self) -> Result<(), &'static str> {
        request(&self.host.db(), self.account, "confirmed", now_ms())
    }

    fn send(&mut self) {
        if let Some(thread) = self.poller.send_next() {
            thread.join().unwrap();
        }
    }

    fn state(&self) -> (String, Option<String>) {
        self.host
            .db()
            .query_row(
                "SELECT state, outcome FROM model_reset_spends ORDER BY id DESC LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    fn keys(&self) -> Vec<String> {
        self.server
            .asked
            .try_iter()
            .filter(|request| request.starts_with("POST "))
            .map(|request| {
                assert!(
                    request.starts_with("POST /rate-limit-reset-credits/consume "),
                    "{request}"
                );
                assert!(
                    request.contains("ChatGPT-Account-Id: acc-42\r\n"),
                    "{request}"
                );
                let line = request
                    .lines()
                    .find_map(|line| line.strip_prefix("Idempotency-Key: "));
                line.unwrap().to_owned()
            })
            .collect()
    }

    fn setting(&self, key: &str, value: &str) {
        self.host
            .db()
            .execute(
                "INSERT INTO model_settings(key,value) VALUES (?1,?2)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [key, value],
            )
            .unwrap();
    }

    fn count(&self) -> Option<i64> {
        self.host
            .db()
            .query_row(
                "SELECT count FROM model_reset_counts WHERE account=?1",
                [self.account],
                |row| row.get(0),
            )
            .ok()
    }

    /// Reads the limits again, after ageing every attempt so the read is the later one.
    fn reread(&mut self) {
        self.host
            .db()
            .execute_batch(
                "UPDATE model_reset_spends SET requested_ms=requested_ms-1000,
                    sent_ms=sent_ms-1000, settled_ms=settled_ms-1000",
            )
            .unwrap();
        pass(&self.host, GAP);
        ask_once(&mut self.poller, Duration::from_secs(24 * 60 * 60));
        drop(self.poller.step(Duration::from_secs(24 * 60 * 60 + 1)));
    }
}

fn settled(outcome: &str) -> (String, Option<String>) {
    ("settled".to_owned(), Some(outcome.to_owned()))
}

fn unknown() -> (String, Option<String>) {
    ("unknown".to_owned(), None)
}

#[test]
fn a_lost_reply_followed_by_a_second_press_sends_the_same_key() {
    let mut spending = Spending::new(2, &[LOST, ("200 OK", r#"{"outcome":"already_redeemed"}"#)]);
    spending.press().unwrap();
    spending.send();
    assert_eq!(spending.state(), unknown());
    spending.send();
    let first = spending.keys();
    assert_eq!(first.len(), 1, "nothing is sent again on its own");
    assert_eq!(first[0].len(), 36);
    spending.press().unwrap();
    spending.send();
    assert_eq!(spending.keys(), first);
    assert_eq!(spending.state(), settled("already_redeemed"));
}

#[test]
fn a_stop_in_between_sends_nothing_by_itself() {
    let mut spending = Spending::new(2, &[RESET]);
    spending.press().unwrap();
    let id = spend::queued(&spending.host.db()).unwrap().unwrap();
    assert!(
        spend::claim(&mut spending.host.db(), id, now_ms(), &BTreeSet::new())
            .unwrap()
            .is_some()
    );
    spending.poller = spending
        .host
        .poller(&spending.server.url, &spending.server.url);
    assert_eq!(spending.state(), unknown());
    spending.send();
    assert!(spending.keys().is_empty());

    spending.press().unwrap();
    spending.poller = spending
        .host
        .poller(&spending.server.url, &spending.server.url);
    spending.send();
    assert_eq!(spending.state(), unknown(), "a queued retry keeps its key");
    assert!(spending.keys().is_empty());

    spending
        .host
        .db()
        .execute("DELETE FROM model_reset_spends", [])
        .unwrap();
    spending.press().unwrap();
    spending.poller = spending
        .host
        .poller(&spending.server.url, &spending.server.url);
    assert_eq!(spending.state(), settled("usage_spend_not_sent"));
    spending.send();
    assert!(spending.keys().is_empty());
}

#[test]
fn two_workers_at_once_send_one_request() {
    let spending = Spending::new(3, &[RESET]);
    spending.press().unwrap();
    spending.press().unwrap();
    let id = spend::queued(&spending.host.db()).unwrap().unwrap();
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let source = spending
                .host
                .source(&spending.server.url, &spending.server.url);
            std::thread::spawn(move || source.spend(id))
        })
        .collect();
    workers
        .into_iter()
        .for_each(|worker| worker.join().unwrap());
    assert_eq!(spending.keys().len(), 1);
    assert_eq!(spending.state(), settled("reset"));
}

#[test]
fn the_rule_is_checked_when_the_request_leaves() {
    let mut spending = Spending::new(2, &[LOST]);
    spending.press().unwrap();
    spending.setting("spend_confirm", "off");
    spending.send();
    assert_eq!(spending.state(), settled("usage_spend_off"));
    assert!(spending.keys().is_empty());
    assert_eq!(spending.press(), Err("usage_spend_off"));

    let click =
        |spending: &Spending| request(&spending.host.db(), spending.account, "one_click", now_ms());
    spending.setting("spend_confirm", "confirm_each");
    assert_eq!(click(&spending), Err("usage_spend_unconfirmed"));
    spending.setting("spend_confirm", "one_click");
    click(&spending).unwrap();
    spending.setting("spend_confirm", "confirm_each");
    spending.send();
    assert_eq!(spending.state(), settled("usage_spend_unconfirmed"));
    assert!(spending.keys().is_empty());

    spending.press().unwrap();
    spending.send();
    assert_eq!(spending.keys().len(), 1);
    spending.press().unwrap();
    spending.setting("spend_confirm", "off");
    spending.send();
    assert_eq!(spending.state(), unknown(), "a resend refused stays open");
    assert!(spending.keys().is_empty());
}

#[test]
fn only_a_definite_answer_closes_an_attempt() {
    for (reply, outcome) in [
        (RESET, "reset"),
        (
            ("200 OK", r#"{"result":"nothingToReset"}"#),
            "nothing_to_reset",
        ),
        (("200 OK", r#"{"status":"no_credit"}"#), "no_credit"),
        (("409 Conflict", ""), "usage_spend_refused"),
        (("401 Unauthorized", ""), "usage_sign_in_lapsed"),
        (("429 Too Many Requests", ""), "usage_rate_limited"),
    ] {
        let mut spending = Spending::new(2, &[reply]);
        spending.press().unwrap();
        spending.send();
        assert_eq!(spending.state(), settled(outcome), "{reply:?}");
    }
    for reply in [
        ("500 Internal Server Error", ""),
        ("200 OK", "not json"),
        ("200 OK", r#"{"outcome":"perhaps"}"#),
    ] {
        let mut spending = Spending::new(2, &[reply, ("409 Conflict", "")]);
        spending.press().unwrap();
        spending.send();
        assert_eq!(spending.state(), unknown(), "{reply:?}");
        spending.press().unwrap();
        spending.send();
        assert_eq!(
            spending.state(),
            unknown(),
            "a refused resend proves nothing"
        );
    }
}

#[test]
fn a_second_reset_needs_a_count_read_after_the_first() {
    let mut spending = Spending::new(2, &[RESET]);
    spending.press().unwrap();
    spending.send();
    assert_eq!(spending.press(), Err("usage_reset_unknown"));
    spending.reread();
    assert_eq!(spending.count(), Some(2));
    spending.press().unwrap();
    spending.send();
    let keys = spending.keys();
    assert_eq!(keys.len(), 2);
    assert_ne!(keys[0], keys[1]);
}

/// Loses the first answer, after which the provider holds `left` resets.
fn lost_at_two(left: u32) -> Spending {
    let held = Arc::new(AtomicUsize::new(2));
    let after = Arc::clone(&held);
    let server = server(move |request| {
        if request.starts_with("POST ") {
            after.store(left as usize, Ordering::SeqCst);
            return Vec::new();
        }
        let count = held.load(Ordering::SeqCst);
        reply(
            "200 OK",
            &reset_body(&format!(r#"{{"available_count":{count}}}"#)),
        )
    });
    let mut spending = Spending::over(server);
    spending.press().unwrap();
    spending.send();
    assert_eq!(spending.state(), unknown());
    spending
}

#[test]
fn an_unknown_attempt_is_over_once_a_later_read_holds_fewer() {
    let mut spending = lost_at_two(1);
    let first = spending.keys();
    spending.reread();
    assert_eq!(spending.count(), Some(1));
    assert_eq!(spending.state(), settled("usage_reset_likely_used"));
    assert_eq!(spending.press(), Err("usage_reset_unknown"));
    spending.send();
    assert!(spending.keys().is_empty(), "nothing is sent on its own");

    spending.reread();
    spending.press().unwrap();
    spending.send();
    let second = spending.keys();
    assert_eq!((first.len(), second.len()), (1, 1));
    assert_ne!(first, second, "a press of its own uses a key of its own");
}

#[test]
fn an_unknown_attempt_stays_open_while_a_read_holds_as_many() {
    let mut spending = lost_at_two(2);
    let first = spending.keys();
    spending.reread();
    assert_eq!(spending.state(), unknown());
    spending.press().unwrap();
    spending.send();
    assert_eq!(spending.keys(), first);
}

#[test]
fn a_waiting_retry_does_not_leave_once_a_later_read_holds_fewer() {
    let mut spending = lost_at_two(1);
    spending.keys();
    spending.press().unwrap();
    spending.reread();
    spending.send();
    assert!(spending.keys().is_empty());
    assert_eq!(spending.state(), settled("usage_reset_likely_used"));
}

#[test]
fn another_sign_in_is_never_charged_for_an_open_attempt() {
    for signs_in in [false, true] {
        let mut spending = Spending::new(2, &[LOST, RESET]);
        spending.press().unwrap();
        spending.send();
        assert_eq!(spending.keys().len(), 1);
        record_sign_in(&spending.host.db(), spending.account as u64, signs_in).unwrap();
        assert_eq!(spending.state(), settled("usage_spend_signed_out_unknown"));
        record_sign_in(&spending.host.db(), spending.account as u64, true).unwrap();
        assert_eq!(spending.press(), Err("usage_reset_unknown"));

        let mut spending = Spending::new(2, &[RESET]);
        spending.press().unwrap();
        record_sign_in(&spending.host.db(), spending.account as u64, signs_in).unwrap();
        spending.send();
        assert_eq!(spending.state(), settled("usage_spend_signed_out"));
        assert!(spending.keys().is_empty());
    }
}

#[test]
fn an_unknown_count_is_not_said_to_be_none() {
    let mut spending = Spending::new(2, &[RESET]);
    spending.press().unwrap();
    let forgotten = "DELETE FROM model_reset_counts";
    spending.host.db().execute(forgotten, []).unwrap();
    spending.send();
    assert_eq!(spending.state(), settled("usage_reset_unknown"));
    assert!(spending.keys().is_empty());
}

#[test]
fn what_is_not_reported_is_never_a_number() {
    for (body, held) in [
        (r#"{"available_count":0}"#, Some(0)),
        (r#"{}"#, None),
        (r#"{"available_count":-1}"#, None),
        (r#"{"available_count":100000}"#, None),
        ("null", None),
    ] {
        let parsed = parse_codex(reset_body(body).as_bytes(), 0).unwrap();
        assert_eq!(parsed.resets.map(|resets| resets.count), held, "{body}");
    }
    let spending = Spending::new(0, &[RESET]);
    assert_eq!(spending.press(), Err("usage_no_reset"));
    spending
        .host
        .db()
        .execute("DELETE FROM model_reset_counts", [])
        .unwrap();
    assert_eq!(spending.press(), Err("usage_reset_unknown"));
    let claude = spending.host.claude(FAR_MS);
    let asked = request(&spending.host.db(), claude, "confirmed", now_ms());
    assert_eq!(asked, Err("usage_spend_not_in_app"));
    assert_eq!(
        request(&spending.host.db(), 999, "confirmed", now_ms()),
        Err("account_not_found")
    );
}

#[test]
fn a_signed_out_account_is_tried_three_times_and_nothing_is_sent() {
    let mut spending = Spending::new(2, &[RESET]);
    spending.press().unwrap();
    let home = sign_in_home(spending.host.root.path(), "codex", spending.account as u64);
    std::fs::remove_dir_all(home).unwrap();
    for _ in 0..3 {
        spending.send();
    }
    assert_eq!(spending.state(), settled("usage_spend_not_signed_in"));
    assert!(spending.keys().is_empty());
}

/// Takes the waiting attempt and records that this system had no curl to send it with.
fn sent_without_curl(spending: &Spending) {
    let mut db = spending.host.db();
    let id = spend::queued(&db).unwrap().unwrap();
    let claimed = spend::claim(&mut db, id, now_ms(), &BTreeSet::new())
        .unwrap()
        .unwrap();
    spend::record(&mut db, spending.account, id, &claimed, Err("curl_missing")).unwrap();
}

#[test]
fn an_attempt_with_no_curl_used_nothing() {
    let spending = Spending::new(2, &[]);
    spending.press().unwrap();
    sent_without_curl(&spending);
    assert_eq!(spending.state(), settled("curl_missing"));
}

#[test]
fn a_resend_with_no_curl_proves_nothing_about_the_first_send() {
    let mut spending = Spending::new(2, &[LOST]);
    spending.press().unwrap();
    spending.send();
    spending.press().unwrap();
    sent_without_curl(&spending);
    assert_eq!(spending.state(), unknown());
}
