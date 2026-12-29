use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use kernel_security::secret::Zeroizing;
use serde_json::{Value, json};

use super::*;
use crate::model_rows::record::{RunSource, record_output};
use crate::model_rows::{ModelRows, record_sign_in};
use sdk::generated::model_rows::{AccountRow, Provide, Window as RowWindow};
use sdk::generated::model_store::{LimitReadRow, Provide as _};

mod auto;
mod claude;
mod spend;

const TOKEN: &str = "sk-test-token-7f3a";
const FAR_MS: u64 = 4_102_444_800_000;

type Answerer = Box<dyn Fn(&str) -> Vec<u8> + Send + Sync>;

/// A loopback stand-in for a provider, which hands on every request it reads.
struct Server {
    url: String,
    asked: Receiver<String>,
    count: Arc<AtomicUsize>,
}

fn server(answer: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/usage", listener.local_addr().unwrap());
    let (sent, asked) = channel();
    let count = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&count);
    let answer: Arc<Answerer> = Arc::new(Box::new(answer));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            counted.fetch_add(1, Ordering::SeqCst);
            let (sent, answer): (Sender<String>, _) = (sent.clone(), Arc::clone(&answer));
            std::thread::spawn(move || {
                let mut request = Vec::new();
                let mut part = [0; 1024];
                while !request.windows(4).any(|end| end == b"\r\n\r\n") {
                    match stream.read(&mut part) {
                        Ok(0) | Err(_) => return,
                        Ok(read) => request.extend_from_slice(&part[..read]),
                    }
                }
                let request = String::from_utf8_lossy(&request).into_owned();
                let _ = sent.send(request.clone());
                let _ = stream.write_all(&answer(&request));
            });
        }
    });
    Server { url, asked, count }
}

fn reply(status: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn claude_body(used: u32) -> String {
    format!(
        r#"{{"five_hour":{{"utilization":{used},"resets_at":"2100-01-01T00:00:00.000000+00:00"}},
            "seven_day":{{"utilization":12.5,"resets_at":null}}}}"#
    )
}

fn codex_body() -> String {
    r#"{"plan_type":"pro","rate_limit":{"primary_window":
        {"used_percent":41,"limit_window_seconds":18000,"reset_at":4102444800},
        "secondary_window":{"used_percent":7,"limit_window_seconds":604800,
        "reset_after_seconds":60}}}"#
        .to_owned()
}

fn jwt(expires: u64) -> String {
    let claims = URL_SAFE_NO_PAD.encode(json!({ "exp": expires }).to_string());
    format!("eyJh.{claims}.sig")
}

struct Host {
    root: tempfile::TempDir,
    serving: Arc<Serving>,
}

impl Host {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        drop(store::open(root.path()).unwrap());
        Self {
            root,
            serving: Arc::new(Serving::new()),
        }
    }

    fn db(&self) -> Connection {
        store::open(self.root.path()).unwrap()
    }

    fn account(&self, provider: &str) -> i64 {
        let db = self.db();
        db.execute(
            "INSERT INTO model_accounts(provider,method,name,model,keyed,signed_in,url)
             VALUES (?1,'subscription','one','m',0,1,'http://127.0.0.1:1/never')",
            [provider],
        )
        .unwrap();
        db.last_insert_rowid()
    }

    fn file(&self, harness: &str, account: i64, name: &str, record: &Value) {
        let home = sign_in_home(self.root.path(), harness, account as u64);
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(name), record.to_string()).unwrap();
    }

    fn claude(&self, expires_ms: u64) -> i64 {
        let account = self.account("claude");
        let record = json!({"claudeAiOauth": {"accessToken": TOKEN, "expiresAt": expires_ms,
            "refreshToken": "never-sent", "scopes": ["user:inference"]}});
        self.file("claude-code", account, ".credentials.json", &record);
        account
    }

    fn codex(&self) -> (i64, String) {
        let account = self.account("chatgpt");
        let token = jwt(FAR_MS / 1000);
        let record = json!({"tokens": {"access_token": token, "account_id": "acc-42",
            "id_token": "a.b.c", "refresh_token": "never-sent"}});
        self.file("codex", account, "auth.json", &record);
        (account, token)
    }

    fn source(&self, claude: &str, codex: &str) -> Source {
        Source {
            state_root: self.root.path().to_path_buf(),
            endpoints: Endpoints {
                claude: claude.to_owned(),
                codex: codex.to_owned(),
                loopback: true,
            },
            record: STORED_SIGN_IN,
            serving: Arc::clone(&self.serving),
            read: Mutex::default(),
        }
    }

    fn poller(&self, claude: &str, codex: &str) -> Poller {
        Poller::open(self.source(claude, codex)).unwrap()
    }

    fn row(&self, account: i64) -> AccountRow {
        let db = self.db();
        let page = ModelRows::new(&db, 0)
            .accounts(crate::model_rows::PLUGIN, None, 32)
            .unwrap();
        page.rows
            .into_iter()
            .find(|row| row.seq == account as u64)
            .unwrap()
    }

    fn code(&self, account: i64) -> Option<String> {
        self.db()
            .query_row(
                "SELECT code FROM model_limit_polls WHERE account=?1",
                [account],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn polls(&self) -> i64 {
        self.db()
            .query_row("SELECT COUNT(*) FROM model_limit_polls", [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    fn told(&self) -> i64 {
        self.db()
            .query_row(
                "SELECT COUNT(*) FROM state_log WHERE kind='plugin.model-access.ModelChanged'",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0)
    }

    /// Every value of every table, as text.
    fn everything(&self) -> String {
        let db = self.db();
        let mut names = db
            .prepare("SELECT name FROM sqlite_master WHERE type='table'")
            .unwrap();
        let names: Vec<String> = names
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let mut all = String::new();
        for name in names {
            let mut statement = db.prepare(&format!("SELECT * FROM \"{name}\"")).unwrap();
            let columns = statement.column_count();
            let mut rows = statement.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                for at in 0..columns {
                    let value: rusqlite::types::Value = row.get(at).unwrap();
                    match value {
                        rusqlite::types::Value::Blob(bytes) => {
                            all.push_str(&String::from_utf8_lossy(&bytes));
                        }
                        other => all.push_str(&format!("{other:?}")),
                    }
                }
            }
        }
        all
    }
}

fn ask_once(poller: &mut Poller, at: Duration) {
    poller.step(at).expect("an account is due").join().unwrap();
}

fn used(window: Option<RowWindow>) -> Option<f64> {
    window.map(|window| f64::from_bits(window.used_percent_bits))
}

fn listing(home: &Path) -> Vec<(PathBuf, Vec<u8>, SystemTime)> {
    let mut found: Vec<_> = std::fs::read_dir(home)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            let changed = std::fs::metadata(&path).unwrap().modified().unwrap();
            (path.clone(), std::fs::read(&path).unwrap(), changed)
        })
        .collect();
    found.sort();
    found
}

#[test]
fn both_reply_shapes_parse() {
    let claude = parse_claude(claude_body(62).as_bytes()).unwrap();
    assert_eq!(
        claude.five_hour,
        Some(Window {
            used_percent: 62.0,
            resets_at_ms: Some(FAR_MS)
        })
    );
    assert_eq!(claude.weekly.map(|week| week.resets_at_ms), Some(None));
    let codex = parse_codex(codex_body().as_bytes(), 1_000).unwrap();
    assert_eq!(
        codex.five_hour.map(|five| five.resets_at_ms),
        Some(Some(FAR_MS))
    );
    assert_eq!(
        codex.weekly.map(|week| week.resets_at_ms),
        Some(Some(61_000))
    );
    assert_eq!(rfc3339_ms("2024-02-29T23:59:59Z"), Some(1_709_251_199_000));
    assert_eq!(rfc3339_ms("1970-01-01T01:00:00+01:00"), Some(0));
}

#[test]
fn an_unknown_shape_is_refused() {
    for body in [
        "",
        "[]",
        "{}",
        r#"{"five_hour":{"utilization":"9"}}"#,
        r#"{"five_hour":{"utilization":9,"resets_at":"soon"}}"#,
    ] {
        assert_eq!(parse_claude(body.as_bytes()), None, "{body}");
    }
    for body in [
        "{}",
        r#"{"rate_limit":{}}"#,
        r#"{"rate_limit":{"primary_window":{"used_percent":1,"limit_window_seconds":60}}}"#,
        r#"{"rate_limit":{"primary_window":{"used_percent":1,"reset_at":-1}}}"#,
    ] {
        assert_eq!(parse_codex(body.as_bytes(), 0), None, "{body}");
    }
}

#[test]
fn a_reading_fills_the_row_and_tells_the_pages_once_per_change() {
    let host = Host::new();
    let account = host.claude(FAR_MS);
    let home = sign_in_home(host.root.path(), "claude-code", account as u64);
    let before = listing(&home);
    let used_now = Arc::new(AtomicUsize::new(62));
    let served = Arc::clone(&used_now);
    let claude = server(move |_| {
        let used = served.load(Ordering::SeqCst) as u32;
        reply("200 OK", &claude_body(used))
    });
    let mut poller = host.poller(&claude.url, &claude.url);
    ask_once(&mut poller, Duration::ZERO);
    assert_eq!(host.told(), 0);
    assert!(poller.step(Duration::from_secs(1)).is_none());
    assert_eq!(host.told(), 1);

    let limits = host.row(account).limits.unwrap();
    assert_eq!(used(limits.five_hour), Some(62.0));
    assert_eq!(used(limits.polled_five_hour), Some(62.0));
    assert_eq!(used(limits.weekly), Some(12.5));
    assert_eq!(host.code(account), None);
    let request = claude.asked.recv().unwrap();
    assert!(request.starts_with("GET /usage "), "{request}");
    assert!(request.contains(&format!("Authorization: Bearer {TOKEN}\r\n")));
    assert!(request.contains("anthropic-beta: oauth-2025-04-20\r\n"));
    assert!(!request.contains("never-sent"));
    assert_eq!(listing(&home), before);
    assert!(!host.everything().contains(TOKEN));

    pass(&host, GAP);
    ask_once(&mut poller, EVERY + Duration::from_secs(2));
    assert!(poller.step(EVERY + Duration::from_secs(3)).is_none());
    assert_eq!(host.told(), 2);
    pass(&host, GAP);
    used_now.store(90, Ordering::SeqCst);
    ask_once(&mut poller, EVERY * 2 + Duration::from_secs(9));
    assert!(poller.step(EVERY * 2 + Duration::from_secs(10)).is_none());
    assert_eq!(host.told(), 3);
}

#[test]
fn a_reading_a_running_agent_stored_tells_the_pages() {
    let host = Host::new();
    let account = host.account("claude");
    host.db()
        .execute("UPDATE model_accounts SET signed_in=0", [])
        .unwrap();
    let mut poller = host.poller("", "");
    assert!(poller.step(Duration::ZERO).is_none());
    assert_eq!(host.told(), 0);
    let reading = Reading {
        span: Span::FiveHour,
        used_percent: Some(100.0),
        resets_at_ms: Some(FAR_MS),
    };
    observe(&host.db(), account, &reading).unwrap();
    assert!(poller.step(Duration::from_secs(5)).is_none());
    assert_eq!(host.told(), 1);
}

#[test]
fn usage_a_run_wrote_tells_the_pages_once_per_look() {
    let host = Host::new();
    let account = host.account("claude");
    host.db()
        .execute("UPDATE model_accounts SET signed_in=0", [])
        .unwrap();
    let mut poller = host.poller("", "");
    let spent = |tokens: u64| {
        let line = json!({"type": "result", "session_id": "s1", "modelUsage": {
            "claude-opus-4": {"inputTokens": tokens, "outputTokens": 1, "costUSD": 0.01},
            "claude-haiku-4": {"inputTokens": tokens, "outputTokens": 1, "costUSD": 0.01},
        }});
        let run = RunSource {
            account: account as u64,
            project: "demo",
            run: "agent-1",
            model: None,
        };
        record_output(
            &host.db(),
            FAR_MS,
            &run,
            format!("{line}\n{line}\n").as_bytes(),
        )
        .unwrap();
    };
    let mut told = |at: u64| {
        assert!(poller.step(Duration::from_secs(at)).is_none());
        host.told()
    };
    assert_eq!(told(0), 0);
    spent(10);
    assert_eq!(told(5), 1);
    assert_eq!(told(10), 1);
    spent(10);
    assert_eq!(told(15), 1);
    spent(20);
    assert_eq!(told(20), 2);
}

#[test]
fn codex_is_asked_with_its_account_id_and_the_command_holds_no_secret() {
    let host = Host::new();
    let (account, token) = host.codex();
    let codex = server(|_| reply("200 OK", &codex_body()));
    ask_once(&mut host.poller("", &codex.url), Duration::ZERO);
    let request = codex.asked.recv().unwrap();
    assert!(request.contains(&format!("Authorization: Bearer {token}\r\n")));
    assert!(request.contains("ChatGPT-Account-Id: acc-42\r\n"));
    assert_eq!(used(host.row(account).limits.unwrap().weekly), Some(7.0));
    assert!(!host.everything().contains(&token));
    let built = format!("{:?}", command(false));
    assert!(
        !built.contains("://") && !built.contains("Bearer"),
        "{built}"
    );
}

#[test]
fn the_providers_addresses_are_fixed_https_ones() {
    let fixed = Endpoints::providers();
    assert_eq!(fixed.claude, "https://api.anthropic.com/api/oauth/usage");
    assert_eq!(fixed.codex, "https://chatgpt.com/backend-api/wham/usage");
    assert!(!fixed.loopback);
}

#[test]
fn a_refused_answer_stores_a_code_and_changes_no_reading() {
    let huge = format!(
        r#"{{"five_hour":{{"utilization":1}},"pad":"{}"}}"#,
        "x".repeat(REPLY_BYTES_MAX)
    );
    let unsized_huge = format!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{huge}");
    let elsewhere = server(|_| reply("200 OK", &claude_body(1)));
    let redirect = format!(
        "HTTP/1.1 302 Found\r\nLocation: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        elsewhere.url
    );
    for (answer, code) in [
        (reply("200 OK", "nonsense"), INVALID),
        (reply("200 OK", &huge), INVALID),
        (unsized_huge.into_bytes(), INVALID),
        (redirect.into_bytes(), FAILED),
        (reply("401 Unauthorized", TOKEN), LAPSED),
        (reply("403 Forbidden", ""), LAPSED),
        (reply("429 Too Many Requests", ""), RATE_LIMITED),
        (reply("500 Oops", &claude_body(1)), FAILED),
        (b"not http".to_vec(), UNREACHABLE),
        (Vec::new(), UNREACHABLE),
    ] {
        let host = Host::new();
        let account = host.claude(FAR_MS);
        host.db()
            .execute(
                "UPDATE model_accounts SET five_used=3, five_resets=?1",
                [1_i64],
            )
            .unwrap();
        let claude = server(move |_| answer.clone());
        ask_once(&mut host.poller(&claude.url, ""), Duration::ZERO);
        assert_eq!(host.code(account).as_deref(), Some(code));
        let limits = host.row(account).limits.unwrap();
        assert_eq!(used(limits.five_hour), Some(3.0), "{code}");
        assert_eq!(limits.polled_five_hour, None, "{code}");
        assert!(!host.everything().contains(TOKEN));
        assert!(host.row(account).signed_in);
    }
    assert_eq!(elsewhere.count.load(Ordering::SeqCst), 0);
}

#[test]
fn a_lapsed_or_missing_sign_in_sends_nothing() {
    let host = Host::new();
    let lapsed = host.claude(1);
    let missing = host.account("claude");
    let claude = server(|_| reply("200 OK", &claude_body(1)));
    let mut poller = host.poller(&claude.url, "");
    ask_once(&mut poller, Duration::ZERO);
    ask_once(&mut poller, Duration::ZERO);
    assert_eq!(host.code(lapsed).as_deref(), Some(LAPSED));
    assert_eq!(host.code(missing).as_deref(), Some(LAPSED));
    assert_eq!(claude.count.load(Ordering::SeqCst), 0);
}

fn keychain_double(_: &Path, _: bool) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let record =
        json!({"claudeAiOauth": {"accessToken": "from-the-keychain", "expiresAt": FAR_MS}});
    Ok(Zeroizing::new(record.to_string().into_bytes()))
}

#[test]
fn a_sign_in_held_elsewhere_is_read_through_the_given_reader() {
    let host = Host::new();
    host.account("claude");
    let claude = server(|_| reply("200 OK", &claude_body(1)));
    let mut source = host.source(&claude.url, "");
    source.record = keychain_double;
    ask_once(&mut Poller::open(source).unwrap(), Duration::ZERO);
    let request = claude.asked.recv().unwrap();
    assert!(request.contains("Bearer from-the-keychain\r\n"));
    assert!(!host.everything().contains("from-the-keychain"));
}

#[test]
fn a_reading_takes_the_place_of_a_manual_reset_that_passed() {
    let host = Host::new();
    let account = host.claude(FAR_MS);
    host.db()
        .execute(
            "UPDATE model_accounts SET five_reset_override=1, week_reset_override=?1",
            [FAR_MS as i64],
        )
        .unwrap();
    let claude = server(|_| reply("200 OK", &claude_body(100)));
    ask_once(&mut host.poller(&claude.url, ""), Duration::ZERO);
    let limits = host.row(account).limits.unwrap();
    assert_eq!(limits.five_hour_reset_override_ms, None);
    assert_eq!(limits.weekly_reset_override_ms, Some(FAR_MS));
}

#[test]
fn a_cleared_manual_reset_tells_the_pages() {
    let host = Host::new();
    let account = host.claude(FAR_MS);
    let reading = Reading {
        span: Span::FiveHour,
        used_percent: Some(1.0),
        resets_at_ms: Some(FAR_MS),
    };
    observe(&host.db(), account, &reading).unwrap();
    host.db()
        .execute("UPDATE model_accounts SET five_reset_override=1", [])
        .unwrap();
    let mut poller = host.poller("", "");
    host.db()
        .execute(
            "UPDATE model_accounts SET five_reset_override=NULL, signed_in=0",
            [],
        )
        .unwrap();
    assert!(poller.step(Duration::ZERO).is_none());
    assert_eq!(host.told(), 1);
}

#[test]
fn the_store_is_free_while_the_provider_answers() {
    let host = Host::new();
    host.claude(FAR_MS);
    let path = host.root.path().to_path_buf();
    let wrote = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&wrote);
    let claude = server(move |_| {
        let mut db = store::open(&path).unwrap();
        db.busy_timeout(Duration::ZERO).unwrap();
        if db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .is_ok()
        {
            seen.store(1, Ordering::SeqCst);
        }
        reply("200 OK", &claude_body(1))
    });
    ask_once(&mut host.poller(&claude.url, ""), Duration::ZERO);
    assert_eq!(wrote.load(Ordering::SeqCst), 1);
}

#[test]
fn an_account_gone_or_signed_out_during_the_call_leaves_no_row() {
    for (change, status) in [
        ("DELETE FROM model_accounts", "200 OK"),
        ("DELETE FROM model_accounts", "500 Oops"),
        ("UPDATE model_accounts SET signed_in=0", "200 OK"),
    ] {
        let host = Host::new();
        host.claude(FAR_MS);
        let path = host.root.path().to_path_buf();
        let claude = server(move |_| {
            store::open(&path).unwrap().execute(change, []).unwrap();
            reply(status, &claude_body(1))
        });
        ask_once(&mut host.poller(&claude.url, ""), Duration::ZERO);
        assert_eq!(host.polls(), 0, "{change} {status}");
    }
}

#[test]
fn signing_out_and_removing_drop_the_stored_reading() {
    let host = Host::new();
    let first = host.claude(FAR_MS);
    let second = host.claude(FAR_MS);
    let claude = server(|_| reply("200 OK", &claude_body(1)));
    let mut poller = host.poller(&claude.url, "");
    ask_once(&mut poller, Duration::ZERO);
    ask_once(&mut poller, Duration::ZERO);
    assert_eq!(host.polls(), 2);
    let db = host.db();
    record_sign_in(&db, first as u64, false).unwrap();
    assert_eq!(host.polls(), 1);
    use sdk::generated::model_store::Provide as _;
    ModelRows::new(&db, 0)
        .discard(crate::model_rows::PLUGIN, second as u64)
        .unwrap();
    assert_eq!(host.polls(), 0);
}

#[test]
fn a_silent_provider_holds_up_no_other_account() {
    let host = Host::new();
    host.claude(FAR_MS);
    let (codex_account, _) = host.codex();
    let (release, held) = channel::<()>();
    let held = Mutex::new(held);
    let claude = server(move |_| {
        let _ = held.lock().unwrap().recv();
        Vec::new()
    });
    let codex = server(|_| reply("200 OK", &codex_body()));
    let mut poller = host.poller(&claude.url, &codex.url);
    let slow = poller.step(Duration::ZERO).unwrap();
    claude.asked.recv().unwrap();
    ask_once(&mut poller, STEP);
    assert_eq!(host.code(codex_account), None);
    assert!(!slow.is_finished());
    assert!(poller.step(STEP * 2).is_none());
    pass(&host, GAP);
    assert!(
        poller
            .step(EVERY * 2)
            .is_some_and(|again| again.join().is_ok())
    );
    assert_eq!(claude.count.load(Ordering::SeqCst), 1);
    drop(release);
    slow.join().unwrap();
}

#[test]
fn one_look_asks_for_one_account_and_a_rate_limit_doubles_the_wait() {
    let mut schedule = Schedule::default();
    let at = Duration::from_secs;
    assert_eq!(schedule.next(&[1, 2], at(0)), Some(1));
    assert_eq!(schedule.next(&[1, 2], at(5)), Some(2));
    assert_eq!(schedule.next(&[1, 2], at(10)), None);
    schedule.done(1, false, at(10));
    schedule.done(2, true, at(10));
    assert_eq!(schedule.next(&[1, 2], at(10) + EVERY - at(1)), None);
    assert_eq!(schedule.next(&[1, 2], at(10) + EVERY), Some(1));
    assert_eq!(schedule.next(&[1, 2], at(10) + EVERY), None);
    let second = at(10) + EVERY * 2;
    assert_eq!(schedule.next(&[1, 2], second), Some(2));
    for (waits, limited) in [(4, true), (6, true), (6, true), (1, false)] {
        schedule.done(2, limited, second);
        let due = second + EVERY * waits;
        assert_eq!(schedule.next(&[2], due - at(1)), None, "{waits}");
        assert_eq!(schedule.next(&[2], due), Some(2), "{waits}");
    }
}

#[test]
fn an_account_that_comes_back_is_due_at_once_and_asks_are_bounded() {
    let mut schedule = Schedule::default();
    let at = Duration::from_secs;
    assert_eq!(schedule.next(&[1], at(0)), Some(1));
    schedule.done(1, true, at(0));
    assert_eq!(schedule.next(&[], at(1)), None);
    assert_eq!(schedule.next(&[1], at(2)), Some(1));
    let many: Vec<i64> = (1..=9).collect();
    let started = (0..9).filter_map(|_| schedule.next(&many, at(3))).count();
    assert_eq!(started, ASKING_MAX - 1);
}

#[test]
fn the_polls_wait_before_the_first_ask_and_end_with_the_host() {
    let host = Host::new();
    host.claude(FAR_MS);
    let claude = server(|_| reply("200 OK", &claude_body(1)));
    let poller = host.poller(&claude.url, "");
    let running = std::thread::spawn(move || run(poller, START, STEP));
    let stopping = Instant::now();
    host.serving.stop();
    running.join().unwrap();
    assert!(stopping.elapsed() < Duration::from_secs(2));
    assert_eq!(claude.count.load(Ordering::SeqCst), 0);
}

#[test]
fn a_stop_ends_the_polls_while_a_provider_is_silent() {
    let host = Host::new();
    host.claude(FAR_MS);
    let (release, held) = channel::<()>();
    let held = Mutex::new(held);
    let claude = server(move |_| {
        let _ = held.lock().unwrap().recv();
        Vec::new()
    });
    let poller = host.poller(&claude.url, "");
    let running = std::thread::spawn(move || run(poller, Duration::ZERO, STEP));
    claude.asked.recv().unwrap();
    let stopping = Instant::now();
    host.serving.stop();
    running.join().unwrap();
    assert!(stopping.elapsed() < Duration::from_secs(2));
    drop(release);
}

#[test]
fn an_answer_that_comes_after_the_stop_is_not_stored() {
    let host = Host::new();
    host.claude(FAR_MS);
    let serving = Arc::clone(&host.serving);
    let claude = server(move |_| {
        serving.stop();
        reply("200 OK", &claude_body(1))
    });
    ask_once(&mut host.poller(&claude.url, ""), Duration::ZERO);
    assert_eq!(claude.count.load(Ordering::SeqCst), 1);
    assert_eq!(host.polls(), 0);
}

fn model_reads(host: &Host) -> Vec<LimitReadRow> {
    let db = host.db();
    ModelRows::new(&db, now_ms())
        .limit_reads(crate::model_rows::PLUGIN)
        .unwrap()
        .items
}

fn press(host: &Host) {
    let db = host.db();
    ModelRows::new(&db, now_ms())
        .ask_limits(crate::model_rows::PLUGIN)
        .unwrap();
}

/// Moves every account's gap into the past, as a wait of that length does.
fn pass(host: &Host, wait: Duration) {
    host.db()
        .execute(
            "UPDATE model_limit_reads SET next_ms=next_ms-?1",
            [wait.as_millis() as i64],
        )
        .unwrap();
}

fn look(poller: &mut Poller, at: Duration) -> bool {
    let started = poller.step(at);
    let sent = started.is_some();
    if let Some(ask) = started {
        ask.join().unwrap();
    }
    sent
}

#[test]
fn a_press_reads_once_and_presses_inside_the_gap_send_nothing() {
    let host = Host::new();
    let account = host.claude(FAR_MS);
    let server = server(|_| reply("200 OK", &claude_body(30)));
    let mut poller = host.poller(&server.url, &server.url);
    press(&host);
    assert!(model_reads(&host)[0].asked);
    assert!(look(&mut poller, Duration::ZERO));
    let read = model_reads(&host).remove(0);
    assert_eq!(read.account, account as u64);
    assert!(read.read_ms.is_some() && read.read_ms == read.tried_ms);
    assert!(!read.asked && read.failed.is_none());
    assert!(read.next_ms >= read.tried_ms.unwrap() + 59_000);
    for second in 1..10 {
        press(&host);
        assert!(!look(&mut poller, Duration::from_secs(second * 5)));
    }
    assert!(!model_reads(&host)[0].asked);
    pass(&host, GAP);
    assert!(!look(&mut poller, Duration::from_secs(60)));
    press(&host);
    assert!(look(&mut poller, Duration::from_secs(65)));
    assert_eq!(server.count.load(Ordering::SeqCst), 2);
    assert!(!host.everything().contains(TOKEN));
}

#[test]
fn the_gap_holds_after_a_restart_and_counts_the_round_that_runs_by_itself() {
    let host = Host::new();
    host.claude(FAR_MS);
    let server = server(|_| reply("200 OK", &claude_body(30)));
    let mut first = host.poller(&server.url, &server.url);
    assert!(look(&mut first, Duration::ZERO));
    press(&host);
    assert!(!model_reads(&host)[0].asked);
    drop(first);
    let mut second = host.poller(&server.url, &server.url);
    assert!(!look(&mut second, Duration::ZERO));
    pass(&host, GAP);
    assert!(look(&mut second, Duration::from_secs(5)));
    assert_eq!(server.count.load(Ordering::SeqCst), 2);
}

#[test]
fn a_press_never_shortens_the_wait_after_too_many_requests() {
    let host = Host::new();
    host.claude(FAR_MS);
    let server = server(|_| reply("429 Too Many Requests", "{}"));
    let mut poller = host.poller(&server.url, &server.url);
    assert!(look(&mut poller, Duration::ZERO));
    assert!(!look(&mut poller, STEP));
    let read = model_reads(&host).remove(0);
    assert_eq!(read.failed.as_deref(), Some(RATE_LIMITED));
    assert!(read.read_ms.is_none() && read.tried_ms.is_some());
    assert!(read.next_ms >= read.tried_ms.unwrap() + 19 * 60 * 1000);
    pass(&host, GAP);
    press(&host);
    assert!(!model_reads(&host)[0].asked);
    assert!(!look(&mut poller, STEP * 2));
    drop(poller);
    let mut again = host.poller(&server.url, &server.url);
    press(&host);
    assert!(!look(&mut again, Duration::ZERO));
    assert_eq!(server.count.load(Ordering::SeqCst), 1);
}

#[test]
fn a_press_sends_nothing_for_an_account_signed_out() {
    let host = Host::new();
    let account = host.claude(FAR_MS);
    crate::model_rows::record_sign_in(&host.db(), account as u64, false).unwrap();
    let server = server(|_| reply("200 OK", &claude_body(30)));
    let mut poller = host.poller(&server.url, &server.url);
    press(&host);
    assert!(model_reads(&host).is_empty());
    assert!(!look(&mut poller, Duration::ZERO));
    assert_eq!(server.count.load(Ordering::SeqCst), 0);
}

#[test]
fn a_failed_and_an_unchanged_read_both_tell_the_pages() {
    let host = Host::new();
    host.claude(FAR_MS);
    let answers = Arc::new(AtomicUsize::new(0));
    let asked = Arc::clone(&answers);
    let server = server(move |_| match asked.fetch_add(1, Ordering::SeqCst) {
        0 | 1 => reply("200 OK", &claude_body(30)),
        _ => reply("401 Unauthorized", "{}"),
    });
    let mut poller = host.poller(&server.url, &server.url);
    let mut at = Duration::ZERO;
    let mut read_at = None;
    for told in 1..=3 {
        assert!(look(&mut poller, at));
        assert!(!look(&mut poller, at + STEP));
        assert_eq!(host.told(), told);
        if told == 2 {
            read_at = model_reads(&host)[0].read_ms;
        }
        at += EVERY + STEP;
        pass(&host, GAP);
    }
    let read = model_reads(&host).remove(0);
    assert_eq!(read.failed.as_deref(), Some(LAPSED));
    assert_eq!(read.read_ms, read_at);
    assert!(read.tried_ms > read.read_ms);
}

#[test]
fn signing_out_keeps_the_gap_and_forgets_the_read() {
    let host = Host::new();
    let account = host.claude(FAR_MS);
    let server = server(|_| reply("200 OK", &claude_body(30)));
    let mut poller = host.poller(&server.url, &server.url);
    assert!(look(&mut poller, Duration::ZERO));
    let next = model_reads(&host)[0].next_ms;
    crate::model_rows::record_sign_in(&host.db(), account as u64, false).unwrap();
    crate::model_rows::record_sign_in(&host.db(), account as u64, true).unwrap();
    let read = model_reads(&host).remove(0);
    assert!(read.read_ms.is_none() && read.tried_ms.is_none());
    assert_eq!(read.next_ms, next);
    ModelRows::new(&host.db(), 0)
        .discard(crate::model_rows::PLUGIN, account as u64)
        .unwrap();
    let kept: i64 = host
        .db()
        .query_row("SELECT COUNT(*) FROM model_limit_reads", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(kept, 0);
}

#[test]
fn a_clock_set_back_a_little_keeps_the_slowest_wait() {
    let now = 1_000_000_000;
    let until = now + SLOWEST.as_millis() as u64;
    assert!(ahead(until, now - 1000));
    assert!(!ahead(until, now - 2 * SLOWEST.as_millis() as u64));
    assert!(!ahead(now, now));
}

#[test]
fn a_claude_window_is_read_only_from_its_own_shape() {
    let read = |value: Value| {
        claude_window(&value).map(|window| window.map(|one| (one.used_percent, one.resets_at_ms)))
    };
    assert_eq!(read(json!(null)), Ok(None));
    assert_eq!(read(json!({"utilization": 9})), Ok(Some((9.0, None))));
    assert_eq!(
        read(json!({"utilization": 9, "resets_at": null})),
        Ok(Some((9.0, None)))
    );
    assert_eq!(
        read(json!({"utilization": 9, "resets_at": "1970-01-01T00:00:01Z"})),
        Ok(Some((9.0, Some(1000))))
    );
    assert_eq!(
        read(json!({"utilization": 9, "resets_at": 2})),
        Ok(Some((9.0, Some(2000))))
    );
    for bad in [
        json!(5),
        json!({}),
        json!({"resets_at": null}),
        json!({"utilization": "9"}),
        json!({"utilization": 9, "resets_at": 0}),
        json!({"utilization": 9, "resets_at": -1}),
        json!({"utilization": 9, "resets_at": 1.5}),
        json!({"utilization": 9, "resets_at": u64::MAX}),
        json!({"utilization": 9, "resets_at": true}),
        json!({"utilization": 9, "resets_at": "soon"}),
        json!({"utilization": 9, "resets_at": "1970-01-01T00:00:00Z"}),
    ] {
        assert_eq!(read(bad.clone()), Err(()), "{bad}");
    }
}
