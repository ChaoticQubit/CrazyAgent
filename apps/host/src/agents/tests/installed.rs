use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crazyagent_plugin_model_access::catalog::NATIVE_MODEL;
use kernel_sandbox::policy::{AgentAccess, AgentPolicy};
use sdk::Refusal;
use sdk::generated::agents::Provide;
use sdk::generated::model_store::{self, NewAccount, PoolRow};
use sdk::generated::storage::Provide as _;
use sha2::{Digest, Sha256};

use super::{PLUGIN, Stored, signed_in_as, stored};
use crate::agents::Accounts;
use crate::agents::account_home::sign_in_home;
use crate::agents::host::HostAccounts;
use crate::agents::terminal::{Action, Answer};
use crate::agents::tests::NoKeys;
use crate::model_rows::ModelRows;
use crate::poll_support::poll_until;
use crate::project_policy::new_project_policy;
use crate::sdk_storage::StorageCaps;
use crate::serving::{self, Serving};
use crate::store;

const PROJECT: &str = "demo-1";
const WAIT: Duration = Duration::from_secs(90);

/// One harness as this Mac has it installed, and what shows that it runs.
struct Installed {
    id: &'static str,
    program: &'static str,
    /// Printed once the headless harness has taken its launch words.
    headless: &'static str,
    /// Drawn once the harness has its own screen up.
    screen: &'static str,
}

const HARNESSES: [Installed; 2] = [
    Installed {
        id: "claude-code",
        program: "claude",
        headless: "\"subtype\":\"init\"",
        screen: "\u{1b}]0;Claude Code",
    },
    Installed {
        id: "codex",
        program: "codex",
        headless: "\"method\":\"turn/started\"",
        screen: "OpenAI Codex",
    },
];

fn found(name: &str) -> Option<PathBuf> {
    ["/opt/homebrew/bin", "/usr/local/bin"]
        .iter()
        .map(|folder| Path::new(folder).join(name))
        .find(|path| path.is_file())
}

/// Changes the host's store as its own plugins do. Inputs: the state folder and the change.
fn changed(state_root: &Path, change: impl FnOnce(&rusqlite::Transaction<'_>)) {
    let mut db = store::open(state_root).expect("the store");
    let tx = db.transaction().expect("a write");
    change(&tx);
    tx.commit().expect("committed");
}

fn pooled(state_root: &Path, members: Vec<u64>, projects: Vec<String>) {
    changed(state_root, |tx| {
        let pool = PoolRow {
            id: "main".into(),
            name: "Main".into(),
            members,
            projects,
            strategy: None,
            fallback_allowed: false,
        };
        model_store::Provide::save_pool(&ModelRows::new(tx, 1), "model-access", pool)
            .expect("the pool");
    });
}

/// Files a Claude sign-in with made-up tokens in the sign-in home's own keychain, as Claude
/// Code does on macOS, in place of the record file. Inputs: the state folder and the account.
fn signed_in_by_keychain(state_root: &Path, account: u64) {
    let home = sign_in_home(state_root, "claude-code", account);
    let file = home.join(".credentials.json");
    let record = fs::read_to_string(&file).expect("the made-up record");
    fs::remove_file(&file).expect("moved");
    let keychain = kernel_security::keychain::prepare_profile_keychain(&home, true)
        .expect("the sign-in home's keychain");
    let digest = Sha256::digest(home.to_str().expect("text").as_bytes());
    let name: String = digest[..4]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let filed = Command::new("/usr/bin/security")
        .args(["add-generic-password", "-a", "row", "-s"])
        .arg(format!("Claude Code-credentials-{name}"))
        .args(["-w", &record])
        .arg(&keychain)
        .env_clear()
        .env("HOME", &home)
        .env("PATH", "/usr/bin:/bin")
        .status()
        .expect("security runs");
    assert!(filed.success());
}

/// The provider over a real store whose pool holds a Claude and a ChatGPT account signed in
/// with made-up tokens, a project at one access level, and the installed harness.
fn over(program: &Path, name: &str, access: AgentAccess) -> Stored {
    let case = stored("", false);
    let _ = fs::remove_file(case.bin.join(name));
    symlink(program, case.bin.join(name)).expect("the installed harness");
    let mut chatgpt = 0;
    changed(&case.state_root, |tx| {
        let account = NewAccount {
            provider: "chatgpt".into(),
            method: "subscription".into(),
            name: "ChatGPT 1".into(),
            url: None,
            model: NATIVE_MODEL.into(),
            keyed: false,
            signed_in: true,
        };
        let rows = ModelRows::new(tx, 1);
        chatgpt = model_store::Provide::insert(&rows, "model-access", account).expect("added");
        let policy = AgentPolicy {
            access,
            ..new_project_policy()
        };
        let policy = serde_json::json!({
            "policy": serde_json::to_string(&policy).expect("a policy"),
            "read_paths": [], "hidden_paths": [], "version": 2,
        });
        let log = serving::writing(tx, &Arc::new(Serving::new()));
        StorageCaps::new(&log, 1)
            .put(
                "host_policy",
                PROJECT.into(),
                policy.to_string().into_bytes(),
            )
            .expect("the policy");
    });
    pooled(&case.state_root, vec![1, chatgpt], vec![PROJECT.into()]);
    signed_in_by_keychain(&case.state_root, 1);
    signed_in_as(&case.state_root, "codex", chatgpt, u64::MAX / 2);
    case
}

fn each_installed(check: impl Fn(&Installed, &Stored, &str)) {
    for harness in &HARNESSES {
        let Some(program) = found(harness.program) else {
            eprintln!("skipped: {} is not installed", harness.program);
            continue;
        };
        for access in [
            AgentAccess::Sandboxed,
            AgentAccess::OwnBranch,
            AgentAccess::Full,
        ] {
            let case = over(&program, harness.program, access);
            check(harness, &case, &format!("{} {access:?}", harness.id));
        }
    }
}

#[test]
#[ignore = "starts the installed agents, which reach their providers"]
fn the_installed_harnesses_start_as_agents_at_every_access_level() {
    each_installed(|harness, case, what| {
        let agent = case
            .agents
            .start(PLUGIN, PROJECT.into(), harness.id.into(), "say hi".into())
            .unwrap_or_else(|refusal| panic!("{what}: {refusal:?}"));
        let mut seen = String::new();
        let ran = poll_until(Instant::now() + WAIT, || {
            let out = case
                .agents
                .output(PLUGIN, agent.id.clone(), 0)
                .expect("output");
            seen = String::from_utf8_lossy(&out.data).into_owned();
            seen.contains(harness.headless)
        });
        assert!(ran, "{what} printed {seen}");
        assert!(!seen.contains(NATIVE_MODEL), "{what} printed {seen}");
        case.agents.stop(PLUGIN, agent.id).expect("stopped");
    });
}

#[test]
#[ignore = "starts the installed agents, which reach their providers"]
fn the_installed_harnesses_open_their_own_screen_at_every_access_level() {
    each_installed(|harness, case, what| {
        let opened = case.agents.terminal(Action::Session {
            project: PROJECT.into(),
            harness: harness.id.into(),
            rows: 30,
            cols: 100,
        });
        let Ok(Answer::Opened(id)) = opened else {
            panic!("{what}: {opened:?}");
        };
        let mut seen = String::new();
        let mut over = false;
        let drawn = poll_until(Instant::now() + WAIT, || {
            let read = case.agents.terminal(Action::Read {
                id: id.clone(),
                from: 0,
            });
            let Ok(Answer::Output { data, ended, .. }) = read else {
                panic!("{what}: {read:?}");
            };
            seen = String::from_utf8_lossy(&data).into_owned();
            over = ended;
            ended || seen.contains(harness.screen)
        });
        assert!(drawn && !over, "{what} drew {seen:?}");
        let closed = case.agents.terminal(Action::Close { id });
        assert_eq!(closed.expect("closed"), Answer::Done);
    });
}

#[test]
fn a_project_in_no_pool_is_refused_by_name_and_starts_once_it_is_in_one() {
    let case = stored(
        "#!/bin/sh\necho \"words $*\"\nwhile read -r line; do :; done\n",
        false,
    );
    pooled(&case.state_root, vec![1], vec![]);
    let start = || {
        case.agents
            .start(PLUGIN, PROJECT.into(), "claude-code".into(), "go".into())
    };
    let refused = Refusal::Failed {
        code: "agents_project_no_pool".into(),
    };
    assert_eq!(start().expect_err("no pool"), refused);
    let session = case.agents.terminal(Action::Session {
        project: PROJECT.into(),
        harness: "claude-code".into(),
        rows: 24,
        cols: 80,
    });
    assert_eq!(session.expect_err("no pool"), refused);
    pooled(&case.state_root, vec![1], vec![PROJECT.into()]);
    let agent = start().expect("started");
    let mut seen = String::new();
    assert!(poll_until(Instant::now() + WAIT, || {
        let out = case.agents.output(PLUGIN, agent.id.clone(), 0);
        seen = String::from_utf8_lossy(&out.expect("output").data).into_owned();
        seen.contains("words ")
    }));
    assert!(!seen.contains("--model"), "{seen}");
}

#[test]
fn an_account_on_its_makers_own_model_names_none_and_a_chosen_model_is_kept() {
    let case = stored("", false);
    let accounts = HostAccounts(case.state_root.clone(), Box::new(NoKeys));
    let model = || {
        accounts
            .pick("claude-code", PROJECT, "go")
            .expect("picked")
            .model
    };
    assert_eq!(model(), None);
    changed(&case.state_root, |tx| {
        tx.execute("UPDATE model_accounts SET model='opus'", [])
            .expect("a chosen model");
    });
    assert_eq!(model(), Some("opus".into()));
}
