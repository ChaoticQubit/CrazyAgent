use std::fs;
use std::os::unix::fs::PermissionsExt;

use sdk::Refusal;
use sdk::generated::agents::Provide;

use super::{Case, PLUGIN, signed_in};

/// A fake harness that keeps a copy of what it was signed in with, tries to read the
/// account's own sign-in, and ends on the word `end`.
fn harness(record: &str, account_record: &std::path::Path) -> String {
    format!(
        "#!/bin/sh\n\
         read -r task\n\
         cp \"$CLAUDE_CONFIG_DIR/{record}\" seen.json\n\
         if cat '{}' 2>/dev/null; then echo LEAKED; fi\n\
         printf '%s\\n' \"$CLAUDE_CONFIG_DIR\" > home.txt\n\
         echo ready\n\
         while read -r line; do case \"$line\" in *end*) exit 0;; esac; done\n",
        account_record.display()
    )
}

#[test]
fn a_run_gets_a_copy_that_cannot_refresh_and_it_goes_when_the_run_ends() {
    let case = Case::new();
    let source = signed_in(&case.state_root(), "claude-code", u64::MAX / 2000);
    let account = source.join(".credentials.json");
    case.fake("claude", &harness(".credentials.json", &account));
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    let folder = case.worktree(&agent);
    let read = |name: &str| fs::read_to_string(folder.join(name)).expect(name);
    let seen = read("seen.json");
    assert!(seen.contains("access-value"), "{seen}");
    assert!(!seen.contains("never-copied"), "{seen}");
    let copy = std::path::PathBuf::from(read("home.txt").trim()).join(".credentials.json");
    let mode = fs::metadata(&copy).expect("the copy").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let printed = case
        .caps
        .output(PLUGIN, agent.id.clone(), 0)
        .expect("output");
    assert!(!String::from_utf8_lossy(&printed.data).contains("LEAKED"));
    case.caps
        .send(PLUGIN, agent.id.clone(), "end".into())
        .expect("sent");
    let gone = crate::poll_support::poll_until(
        std::time::Instant::now() + std::time::Duration::from_secs(60),
        || {
            case.caps.list(PLUGIN, "p1".into(), 0).expect("list");
            !copy.exists()
        },
    );
    assert!(gone, "the copy outlived the run");
    assert!(copy.parent().expect("a home").is_dir(), "output stays");
    assert!(account.is_file());
}

#[test]
fn a_stopped_run_leaves_no_copy() {
    let case = Case::new();
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    let homes = case.agent_homes();
    assert!(
        homes
            .iter()
            .any(|home| home.join(".credentials.json").is_file())
    );
    case.caps.stop(PLUGIN, agent.id).expect("stopped");
    assert!(
        !homes
            .iter()
            .any(|home| home.join(".credentials.json").exists())
    );
}

#[test]
fn an_account_with_no_usable_sign_in_starts_nothing() {
    let case = Case::new();
    let source = signed_in(&case.state_root(), "claude-code", 1);
    let refused = |code: &str| {
        assert_eq!(
            case.start().expect_err("refused"),
            Refusal::Failed { code: code.into() }
        );
    };
    refused("agents_sign_in_expired");
    fs::remove_file(source.join(".credentials.json")).expect("signed out");
    refused("agents_sign_in_missing");
    std::os::unix::fs::symlink("/etc/hosts", source.join(".credentials.json")).expect("a link");
    refused("agents_sign_in_missing");
    assert_eq!(
        case.accounts
            .0
            .lock()
            .expect("log")
            .last()
            .map(String::as_str),
        Some("release 7")
    );
}

#[test]
fn codex_gets_no_api_key_refresh_token_or_exchangeable_id_token() {
    let case = Case::new();
    case.fake(
        "codex",
        "#!/bin/sh\ncp \"$CODEX_HOME/auth.json\" seen.json\necho ready\nwhile read -r l; do :; done\n",
    );
    let agent = case
        .caps
        .start(PLUGIN, "p1".into(), "codex".into(), "t".into())
        .expect("started");
    case.printed(&agent, "ready");
    let seen = fs::read_to_string(case.worktree(&agent).join("seen.json")).expect("seen");
    assert!(seen.contains("head.claims.unexchangeable"), "{seen}");
    assert!(!seen.contains("never-copied"), "{seen}");
}
