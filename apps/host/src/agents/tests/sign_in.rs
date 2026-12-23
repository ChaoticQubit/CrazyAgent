use std::fs;
use std::time::{Duration, Instant};

use sdk::Refusal;
use sdk::generated::agents::{Provide, SignIn, SignInState};

use super::{Case, PLUGIN, signed_in};
use crate::poll_support::poll_until;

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
  exit 0;;
"auth status")
  printf '{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","configDirectory":"%s"}\n' "$CLAUDE_CONFIG_DIR";;
"auth logout") exit 0;;
esac
"#;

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
    case.caps
        .sign_in(PLUGIN, "codex".into(), 3, true)
        .expect("started");
    let shown = waits(&case, "codex", SignInState::Waiting);
    assert_eq!(shown.url, "https://auth.openai.com/device");
    assert_eq!(shown.code, "AB12-CD34");
    case.caps
        .sign_in_cancel(PLUGIN, "codex".into(), 3)
        .expect("cancelled");
    let after = waits(&case, "codex", SignInState::SignedOut);
    assert!(after.url.is_empty() && after.code.is_empty());
}

#[test]
fn a_codex_address_off_openai_is_never_shown() {
    let case = Case::new();
    case.fake("codex", CODEX);
    case.caps
        .sign_in(PLUGIN, "codex".into(), 3, false)
        .expect("started");
    let read = waits(&case, "codex", SignInState::Failed);
    assert!(read.url.is_empty());
    assert_eq!(read.error, "agents_sign_in_failed");
}

#[test]
fn a_claude_sign_in_takes_the_code_and_sign_out_removes_the_record() {
    let case = Case::new();
    case.fake("claude", CLAUDE);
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
    fs::write(home.join(".credentials.json"), "{}").expect("a record");
    case.caps
        .sign_out(PLUGIN, "claude-code".into(), 3)
        .expect("signed out");
    assert!(!home.join(".credentials.json").exists());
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
        "[ -e .git ] && cp \"$CODEX_HOME/auth.json\" seen.json && echo ready\nread -r initialize\n",
    );
    case.fake("codex", &script);
    let agent = case
        .caps
        .start(PLUGIN, "p1".into(), "codex".into(), "t".into())
        .expect("started");
    case.printed(&agent, "ready");
    let seen = fs::read_to_string(case.worktree(&agent).join("seen.json")).expect("seen");
    assert!(seen.contains("a.eyJleHAiOjk5OTk5OTk5OTl9.s"), "{seen}");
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
