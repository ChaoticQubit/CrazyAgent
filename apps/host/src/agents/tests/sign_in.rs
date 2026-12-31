use std::time::{Duration, Instant};

use bus_gateway::{Confirms, Grants};
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use sdk::generated::agents::{Provide, SignIn, SignInState};
use sdk::{Refusal, Tier};
use serde_json::Value;
use std::sync::{Arc, Mutex};

use super::{Case, PLUGIN, signed_in};
use crate::agents::Accounts;
use crate::agents::host::HostAccounts;
use crate::agents::land::steps::while_others_wait;
use crate::daemon::dispatch::{Dispatch, Phase};
use crate::poll_support::poll_until;
use crate::serving::Serving;
use crate::switches::HostSwitches;

const CODEX: &str = r#"#!/bin/sh
case "$*" in
*logout) rm -f "$CODEX_HOME/auth.json"; exit 0;;
esac
read -r initialize
echo '{"id":1,"result":{}}'
read -r initialized
read -r request
case "$request" in
*account/read*)
  printf '%s' '{"tokens":{"access_token":"a.eyJleHAiOjk5OTk5OTk5OTl9.s","id_token":"h.p.s","account_id":"acct","refresh_token":"r"}}' > "$CODEX_HOME/auth.json"
  echo '{"id":2,"result":{}}';;
*chatgptDeviceCode*)
  echo '{"id":2,"result":{"type":"chatgptDeviceCode","loginId":"l1","verificationUrl":"https://auth.openai.com/device","userCode":"AB12-CD34"}}';;
*)
  echo '{"id":2,"result":{"type":"chatgpt","loginId":"l1","authUrl":"https://auth.openai.com.evil.example/x"}}';;
esac
read -r rest
"#;

const CLAUDE: &str = r#"#!/bin/sh
case "$1 $2" in
"auth login")
  printf 'If the browser didn'"'"'t open, visit: https://claude.com/cai/oauth/authorize?code=true\nPaste code here if prompted > '
  read -r code
  [ "$code" = good-code ] || exit 1
  echo '{"claudeAiOauth":{"accessToken":"a","expiresAt":9999999999000,"scopes":["user:inference"]}}' > "$CLAUDE_CONFIG_DIR/.credentials.json"
  exit 0;;
"auth status")
  printf '{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","configDirectory":"%s"}\n' "$CLAUDE_CONFIG_DIR";;
"auth logout") exit 0;;
esac
"#;

/// Keeps the addresses the host would open in the owner's browser.
fn browsed(case: &Case) -> Arc<Mutex<Vec<String>>> {
    let opened = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&opened);
    case.caps.held().sign_ins.browser = Arc::new(move |url: &str| {
        kept.lock().expect("opened").push(url.to_owned());
    });
    opened
}

fn waits(case: &Case, harness: &str, state: SignInState) -> SignIn {
    let mut last = None;
    let reached = poll_until(Instant::now() + Duration::from_secs(60), || {
        let read = case
            .caps
            .sign_in_status(PLUGIN, harness.into(), 3)
            .expect("status");
        let there = read.state == state;
        last = Some(read);
        there
    });
    assert!(reached, "stopped at {last:?}");
    last.expect("read")
}

#[test]
fn a_codex_device_sign_in_shows_the_code_and_can_be_cancelled() {
    let case = Case::new();
    case.fake("codex", CODEX);
    let opened = browsed(&case);
    case.caps
        .sign_in(PLUGIN, "codex".into(), 3, true)
        .expect("started");
    let shown = waits(&case, "codex", SignInState::Waiting);
    assert_eq!(shown.url, "https://auth.openai.com/device");
    assert_eq!(shown.code, "AB12-CD34");
    let opened = poll_until(Instant::now() + Duration::from_secs(60), || {
        !opened.lock().expect("opened").is_empty()
    })
    .then(|| opened.lock().expect("opened").clone());
    assert_eq!(
        opened,
        Some(vec!["https://auth.openai.com/device".to_owned()])
    );
    let cancel = || case.caps.sign_in_cancel(PLUGIN, "codex".into(), 3);
    let (cancelled, calls) = while_others_wait(cancel);
    cancelled.expect("cancelled");
    assert_eq!(calls.get("end"), None, "agents wait for its program");
    let after = waits(&case, "codex", SignInState::SignedOut);
    assert!(after.url.is_empty() && after.code.is_empty());
    assert!(flags(&case).is_empty());
}

#[test]
fn a_codex_address_off_openai_is_never_shown() {
    let case = Case::new();
    case.fake("codex", CODEX);
    let opened = browsed(&case);
    case.caps
        .sign_in(PLUGIN, "codex".into(), 3, false)
        .expect("started");
    let read = waits(&case, "codex", SignInState::Failed);
    assert!(read.url.is_empty());
    assert_eq!(read.error, "agents_sign_in_failed");
    assert!(flags(&case).is_empty());
    assert!(
        opened.lock().expect("opened").is_empty(),
        "a refused address"
    );
}

#[test]
fn an_expired_sign_in_fails_and_marks_nothing() {
    let case = Case::new();
    case.fake("claude", CLAUDE);
    case.caps.held().sign_ins.time = Duration::from_secs(1);
    case.caps
        .sign_in(PLUGIN, "claude-code".into(), 3, false)
        .expect("started");
    let read = waits(&case, "claude-code", SignInState::Failed);
    assert_eq!(read.error, "agents_sign_in_failed");
    assert!(flags(&case).is_empty());
}

#[test]
fn an_account_of_another_kind_starts_no_sign_in_and_makes_no_folder() {
    let case = Case::new();
    case.fake("claude", CLAUDE);
    assert_eq!(
        case.caps
            .sign_in(PLUGIN, "claude-code".into(), 99, false)
            .expect_err("refused"),
        Refusal::Rejected {
            code: "agents_no_account".into()
        }
    );
    let home = super::super::account_home::sign_in_home(&case.state_root(), "claude-code", 99);
    assert!(!home.exists());
}

#[test]
fn an_account_its_vendor_signed_out_is_marked_and_shows_signed_out() {
    let case = Case::new();
    let home = signed_in(&case.state_root(), "codex", 1);
    let script = CODEX.replace(
        r#"  echo '{"id":2,"result":{}}';;"#,
        r#"  echo '{"id":2,"result":{"account":null,"requiresOpenaiAuth":true}}';;"#,
    );
    case.fake("codex", &script);
    case.caps
        .start(PLUGIN, "p1".into(), "codex".into(), "t".into())
        .expect_err("refused");
    assert!(recorded(&case, "sign-in 7 false"));
    assert!(!home.join("auth.json").exists());
    let read = case
        .caps
        .sign_in_status(PLUGIN, "codex".into(), 7)
        .expect("status");
    assert_eq!(read.state, SignInState::SignedOut);
}

#[test]
fn a_claude_sign_in_takes_the_code_and_sign_out_removes_the_record() {
    let case = Case::new();
    case.fake("claude", CLAUDE);
    let opened = browsed(&case);
    case.caps
        .sign_in(PLUGIN, "claude-code".into(), 3, false)
        .expect("started");
    let mut shown = waits(&case, "claude-code", SignInState::Waiting);
    let asked = poll_until(Instant::now() + Duration::from_secs(60), || {
        shown = waits(&case, "claude-code", SignInState::Waiting);
        shown.wants_code
    });
    assert!(asked, "the code was never asked for");
    assert!(
        shown
            .url
            .starts_with("https://claude.com/cai/oauth/authorize?")
    );
    for bad in ["", "two words", "new\nline"] {
        assert_eq!(
            case.caps
                .sign_in_code(PLUGIN, "claude-code".into(), 3, bad.into())
                .expect_err("refused"),
            Refusal::Rejected {
                code: "agents_sign_in_code_invalid".into()
            }
        );
    }
    case.caps
        .sign_in_code(PLUGIN, "claude-code".into(), 3, "good-code".into())
        .expect("sent");
    waits(&case, "claude-code", SignInState::SignedIn);
    let home = super::super::account_home::sign_in_home(&case.state_root(), "claude-code", 3);
    assert!(recorded(&case, "sign-in 3 true"));
    case.caps
        .sign_out(PLUGIN, "claude-code".into(), 3)
        .expect("signed out");
    assert!(!home.join(".credentials.json").exists());
    assert!(recorded(&case, "sign-in 3 false"));
    assert!(
        opened.lock().expect("opened").is_empty(),
        "Claude Code opens its own page, so the host opens none"
    );
}

fn recorded(case: &Case, line: &str) -> bool {
    case.accounts
        .0
        .lock()
        .expect("log")
        .iter()
        .any(|at| at == line)
}

fn flags(case: &Case) -> Vec<String> {
    let log = case.accounts.0.lock().expect("log");
    log.iter()
        .filter(|line| line.starts_with("sign-in "))
        .cloned()
        .collect()
}

#[test]
fn a_sign_in_of_an_unknown_harness_makes_no_folder() {
    let case = Case::new();
    assert_eq!(
        case.caps
            .sign_in(PLUGIN, "../../x".into(), 3, false)
            .expect_err("refused"),
        Refusal::Rejected {
            code: "harness_unknown".into()
        }
    );
}

#[test]
fn a_lapsed_codex_sign_in_is_renewed_before_the_agent_gets_it() {
    let case = Case::new();
    signed_in(&case.state_root(), "codex", 1);
    let script = CODEX.replace(
        "read -r initialize\n",
        "[ -e .git ] && cp \"$CODEX_HOME/auth.json\" copied && mv copied seen.json\nread -r initialize\n",
    );
    case.fake("codex", &script);
    let agent = case
        .caps
        .start(PLUGIN, "p1".into(), "codex".into(), "t".into())
        .expect("started");
    let seen = case.made(&agent, "seen.json");
    assert!(seen.contains("a.eyJleHAiOjk5OTk5OTk5OTl9.s"), "{seen}");
}

#[test]
fn the_host_records_a_sign_in_on_a_subscription_account_of_the_harness_alone() {
    let root = tempfile::tempdir().expect("a temp folder");
    let db = crate::store::open(root.path()).expect("the store");
    db.execute_batch(
        "INSERT INTO model_accounts(provider,method,name,model,keyed,signed_in)
           VALUES ('claude','subscription','Work','native-default',0,0);
         INSERT INTO model_accounts(provider,method,name,url,model,keyed,signed_in)
           VALUES ('local','url','Here','http://127.0.0.1:1','m',0,1);",
    )
    .expect("two accounts");
    let accounts = HostAccounts(root.path().to_path_buf(), Box::new(super::NoKeys));
    let flags = || -> Vec<bool> {
        db.prepare("SELECT signed_in FROM model_accounts ORDER BY seq")
            .expect("a read")
            .query_map([], |row| row.get(0))
            .expect("rows")
            .collect::<Result<_, _>>()
            .expect("flags")
    };
    assert_eq!(accounts.subscription("claude-code", 1), Ok(()));
    for (harness, account, code) in [
        ("codex", 1, "agents_account_harness"),
        ("claude-code", 2, "agents_account_harness"),
        ("claude-code", 3, "agents_no_account"),
    ] {
        assert_eq!(accounts.subscription(harness, account), Err(code));
    }
    accounts.record_sign_in(1, true);
    accounts.record_sign_in(2, false);
    assert_eq!(flags(), [true, true]);
    accounts.record_sign_in(1, false);
    assert_eq!(flags(), [false, true]);
}

#[test]
fn a_screen_signs_in_through_the_harness_plugin_only_with_the_owner_confirming() {
    let case = Case::new();
    case.fake("codex", CODEX);
    let writer = crate::store::open(&case.state_root()).expect("the store");
    let grants: &'static Grants = Box::leak(Box::new(
        Grants::new_serving(
            &[
                (
                    "harnesses",
                    Tier::T2,
                    &[
                        "agents.manage",
                        "programs.find",
                        "storage.read",
                        "storage.write",
                    ],
                ),
                ("viewer", Tier::T3, &["harness.read", "harness.write"]),
            ],
            &[("harness", "harnesses")],
            &PERMISSIONS,
        )
        .expect("grants"),
    ));
    let dispatch = Dispatch::new(
        case.state_root(),
        grants,
        HostSwitches::load(&writer),
        writer,
        Arc::new(Serving::default()),
    )
    .with_agents(case.restarted());
    let call = |capability: &str, input: &str, confirmed| -> Value {
        let reply = dispatch.call(
            "viewer",
            Phase::Act,
            capability,
            input.as_bytes(),
            confirmed,
        );
        serde_json::from_slice(&reply).expect("a reply")
    };
    let start = r#"{"harness":"codex","account":"3","device_code":true}"#;
    let refused = call("harness.sign_in", start, None);
    assert_eq!(
        refused["refusal"]["code"], "capability_needs_owner",
        "{refused}"
    );
    let mut table = Confirms::new();
    table
        .mint(b"t", b"s", "harness.sign_in", start.as_bytes(), 1)
        .expect("minted");
    let proof = table
        .spend(b"t", b"s", "harness.sign_in", start.as_bytes(), 2)
        .expect("spent");
    let started = call("harness.sign_in", start, Some(proof));
    assert!(started["output"]["state"].is_string(), "{started}");
    let read = r#"{"harness":"codex","account":"3"}"#;
    let shown = poll_until(Instant::now() + Duration::from_secs(60), || {
        call("harness.sign_in_status", read, None)["output"]["code"] == "AB12-CD34"
    });
    assert!(shown, "no code reached the screen");
    let cancelled = call("harness.sign_in_cancel", read, None);
    assert!(cancelled.get("output").is_some(), "{cancelled}");
}

#[test]
fn an_open_sign_in_is_running_work_a_stop_needs_the_owners_word_for() {
    let case = Case::new();
    case.fake("codex", CODEX);
    case.caps
        .sign_in(PLUGIN, "codex".into(), 3, true)
        .expect("started");
    waits(&case, "codex", SignInState::Waiting);
    assert_eq!(case.caps.running().expect("counted"), 1);
    case.caps.close(false).expect_err("a sign-in waits");
    case.caps.close(true).expect("closed");
    assert_eq!(case.caps.running().expect("none"), 0);
    case.caps
        .sign_in(PLUGIN, "codex".into(), 3, true)
        .expect_err("closed");
}

#[test]
fn the_browser_opener_is_given_the_address_and_nothing_else() {
    let dir = tempfile::tempdir().expect("tempdir");
    let page = dir.path().join("page");
    let told = dir.path().join("told");
    let script = format!(
        "printf '%s|%s' \"$0\" \"$#\" > '{0}.new' && mv '{0}.new' '{0}'\n",
        told.display()
    );
    std::fs::write(&page, script).expect("a page");
    let address = page.to_str().expect("text").to_owned();
    crate::browser::opening("/bin/sh".into(), &[])(&address);
    let wait = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let ran = crate::poll_support::poll_until(wait, || told.exists());
    assert!(ran, "the opener ran");
    let said = std::fs::read_to_string(&told).expect("told");
    assert_eq!(said, format!("{address}|0"));
}
