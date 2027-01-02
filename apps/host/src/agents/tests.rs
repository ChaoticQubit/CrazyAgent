use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine;
use bus_gateway::Grants;
use crazyagent_plugin_harnesses::launch::Account;
use crazyagent_plugin_model_access::catalog::NATIVE_MODEL;
use kernel_common::names::ENGINE_DATABASE;
use kernel_processes::finding::Places;
use kernel_sandbox::lines::refusal_code;
use kernel_sandbox::net::SandboxNetwork;
use kernel_sandbox::profile::consts::{AGENTS_SUPERVISOR_OFF, LINUX_LIMITED_NETWORK_OFF};
use kernel_sandbox::settings::{LinuxSockets, LinuxSupervisor};
use kernel_storage::fs_home::home;
use rusqlite::{Connection, TransactionBehavior};
use sdk::generated::agents::{Agent, CleanupMode, CleanupSettings, Provide};
use sdk::generated::model_store;
use sdk::generated::sandbox;
use sdk::generated::storage::Provide as _;
use sdk::{Refusal, Tier};

use super::host::{HostAccounts, HostProjects};
use super::terminal::Action;
use super::{Accounts, AgentCaps, Picked, Projects};
use crate::daemon::dispatch::{Dispatch, Phase};
use crate::layout::{HostLayout, LayoutScope, agent_sandbox, host_finding_seed};
use crate::model_rows::ModelRows;
use crate::poll_support::poll_until;
use crate::project_policy::LaunchPaths;
use crate::projects_served_tests::owner_confirmed;
use crate::sdk_settings::SettingsCaps;
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::serving::{self, Serving};
use crate::store;
use crate::switches::HostSwitches;

mod account_home;
#[cfg(target_os = "macos")]
mod caching;
mod codex;
mod config_hooks;
#[cfg(target_os = "macos")]
pub(crate) mod detached;
#[cfg(target_os = "macos")]
mod editor_shell;
mod git_link;
mod harness_file;
mod holding;
#[cfg(target_os = "macos")]
mod home_caches;
#[cfg(target_os = "macos")]
mod installed;
mod keyed;
mod message;
#[cfg(target_os = "macos")]
mod owners_own;
mod places;
pub(in crate::agents) mod policy;
mod question_tasks;
#[cfg(target_os = "macos")]
pub(in crate::agents) mod raise;
mod repository;
mod restore;
mod sign_in;
#[cfg(target_os = "macos")]
mod start_apart;
mod terminal;
#[cfg(target_os = "macos")]
mod terminal_git;
mod trashing;
mod unconfirmed;
mod usage;

const WAIT: Duration = Duration::from_secs(60);
pub(crate) const PLUGIN: &str = "agents-ui";
/// The last line of a fake Claude Code on a raw terminal, before the name of the file that
/// keeps all it is typed: it draws Claude Code's input box, with a word in it from the first
/// key until Enter.
pub(crate) const KEEPS_IN_BOX: &str = r#"exec /usr/bin/perl -e '$| = 1;
sub box { print "\x1b[2J\x1b[H\xe2\x94\x80\xe2\x94\x80\r\n\xe2\x9d\xaf $_[0]\r\n\xe2\x94\x80\xe2\x94\x80\r\nbypass permissions on\r\n" }
open(my $out, ">", shift); box("");
while (sysread(STDIN, my $got, 65536)) { syswrite($out, $got); box($got =~ /\r\z/ ? "" : "typed") }' "#;

/// A harness that keeps its task, writes a file and tries to write outside its worktree.
const HARNESS: &str = "#!/bin/sh\n\
    read -r task\n\
    printf '%s\\n' \"$task\" > task.json\n\
    printf 'changed\\n' > kept.txt\n\
    printf 'new\\n' > added.txt\n\
    printf 'x' > ../../../escaped.txt 2>/dev/null\n\
    mkdir ../../landing-made 2>/dev/null\n\
    printf 'x' > ../../landing-ag/kept.txt 2>/dev/null\n\
    ln -s /tmp ../../landing-ag/link 2>/dev/null\n\
    echo ready\n\
    while read -r line; do printf 'got %s\\n' \"$line\"; done\n";

/// A key store that holds nothing.
pub(crate) struct NoKeys;

impl crate::agents::Keys for NoKeys {
    fn key(&self, _: u64, _: &str) -> Result<kernel_security::secret::SecretString, &'static str> {
        Err("agents_account_key_missing")
    }
}

struct OneProject(PathBuf);

impl Projects for OneProject {
    fn root(&self, project: &str) -> Option<PathBuf> {
        (project == "p1").then(|| self.0.clone())
    }

    fn launch_paths(&self, _: &str) -> Result<LaunchPaths, Refusal> {
        Ok(LaunchPaths::default())
    }

    fn all(&self) -> Option<Vec<String>> {
        Some(vec!["p1".to_owned()])
    }
}

#[derive(Clone, Default)]
pub(super) struct Counted(pub(super) Arc<Mutex<Vec<String>>>);

impl Accounts for Counted {
    fn pick(&self, harness: &str, _: &str, _: &str) -> Result<Picked, &'static str> {
        self.0.lock().expect("log").push(format!("pick {harness}"));
        Ok(Picked {
            key: None,
            id: 7,
            account: Account::Subscription,
            model: None,
        })
    }

    fn release(&self, account: u64) {
        self.0
            .lock()
            .expect("log")
            .push(format!("release {account}"));
    }

    fn subscription(&self, _: &str, account: u64) -> Result<(), &'static str> {
        (account != 99).then_some(()).ok_or("agents_no_account")
    }

    fn record_sign_in(&self, account: u64, signed_in: bool) {
        self.0
            .lock()
            .expect("log")
            .push(format!("sign-in {account} {signed_in}"));
    }
}

/// Runs git in a folder as a fixture does, with none of its own upkeep behind it, which would change
/// the folder after the answer. Inputs: the folder and the words. Output: what it printed.
pub(super) fn git(folder: &Path, args: &[&str]) -> String {
    let out = Command::new("/usr/bin/git")
        .args(["-c", "gc.auto=0", "-c", "maintenance.auto=false"])
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .expect("utf-8")
        .trim()
        .to_owned()
}

/// Makes a repository that names who commits in it, which git makes up on some systems only.
/// Input: its folder.
pub(super) fn repository_of_someone(folder: &Path) {
    git(folder, &["init", "-q"]);
    git(folder, &["config", "user.name", "Someone"]);
    git(folder, &["config", "user.email", "someone@example.invalid"]);
}

/// A provider over a temp home, a temp repository and the fake harness.
pub(crate) struct Case {
    pub(super) caps: AgentCaps,
    pub(crate) project: PathBuf,
    pub(super) accounts: Counted,
    bin: PathBuf,
    pub(super) env: Vec<(&'static str, OsString)>,
    _scope: LayoutScope,
    _root: tempfile::TempDir,
}

impl Case {
    pub(crate) fn new() -> Self {
        Self::within(None)
    }

    /// A case whose project is in a folder of another disk, or beside its home for none.
    pub(super) fn within(disk: Option<&Path>) -> Self {
        let root = tempfile::tempdir().expect("a temp folder");
        let base = kernel_sandbox::paths::canonical(root.path()).expect("resolves");
        let home = base.join("home");
        let data = base.join("data");
        let bin = home.join(".local/bin");
        let project = disk.unwrap_or(&base).join("project");
        for folder in [&home, &data, &bin, &project] {
            fs::create_dir_all(folder).expect("a fixture folder");
        }
        fs::write(bin.join("claude"), HARNESS).expect("the fake harness");
        fs::set_permissions(bin.join("claude"), fs::Permissions::from_mode(0o755))
            .expect("executable");
        git(&project, &["init", "-q", "-b", "main"]);
        git(&project, &["config", "user.name", "Owner"]);
        git(&project, &["config", "user.email", "owner@example.invalid"]);
        fs::write(project.join("kept.txt"), "first\n").expect("a file");
        if disk.is_some() {
            let exclude = project.join(".git/info/exclude");
            fs::write(exclude, "._*\n").expect("without what macOS puts beside a file there");
        }
        git(&project, &["add", "-A"]);
        git(&project, &["commit", "-qm", "first"]);
        let env = vec![
            ("HOME", home.into_os_string()),
            ("LOCALAPPDATA", data.into_os_string()),
        ];
        let layout = layout_of(&env);
        layout.prepare().expect("prepared");
        state(layout.state_root());
        signed_in(layout.state_root(), "claude-code", u64::MAX / 2);
        signed_in(layout.state_root(), "codex", u64::MAX / 2);
        let scope = LayoutScope::enter(&layout);
        let accounts = Counted::default();
        let caps = provider(&env, &bin, &project, &accounts);
        Self {
            caps,
            project,
            accounts,
            bin,
            env,
            _scope: scope,
            _root: root,
        }
    }

    pub(super) fn state_root(&self) -> PathBuf {
        layout_of(&self.env).state_root().to_path_buf()
    }

    /// The private home of every run that has files.
    pub(super) fn agent_homes(&self) -> Vec<PathBuf> {
        fs::read_dir(layout_of(&self.env).agents())
            .expect("the agents folder")
            .map(|entry| entry.expect("an entry").path().join("home"))
            .collect()
    }

    /// Puts a fake program of a name where the harness is found.
    pub(crate) fn fake(&self, name: &str, script: &str) {
        fs::write(self.bin.join(name), script).expect("the fake harness");
        fs::set_permissions(self.bin.join(name), fs::Permissions::from_mode(0o755))
            .expect("executable");
    }

    /// The folder the agent records and the saved landing choices are in.
    pub(super) fn records_folder(&self) -> PathBuf {
        layout_of(&self.env)
            .state_root()
            .join(super::RECORDS_FOLDER)
    }

    /// The provider a restarted host would build.
    /// Makes every end of a run unconfirmed. Output: the provider.
    pub(crate) fn never_confirming(&mut self) -> &AgentCaps {
        self.spawning(unconfirmed::unconfirming);
        &self.caps
    }

    /// Has every agent and every shell started from here spawned so.
    pub(crate) fn spawning(&mut self, spawn: kernel_processes::exec::Spawn) {
        let table = || Arc::new(kernel_processes::exec::Runs::contained(spawn));
        (self.caps.runs, self.caps.shell_table) = (table(), table());
    }

    pub(crate) fn restarted(&self) -> AgentCaps {
        provider(&self.env, &self.bin, &self.project, &self.accounts)
    }

    pub(crate) fn start(&self) -> Result<Agent, Refusal> {
        self.caps.start(
            PLUGIN,
            "p1".into(),
            "claude-code".into(),
            "fix the thing".into(),
        )
    }

    pub(crate) fn worktree(&self, agent: &Agent) -> PathBuf {
        self.project.join(".crazyagent/worktrees").join(&agent.id)
    }

    /// Waits until the agent has moved a finished file into its worktree. Inputs: the agent and
    /// the file name. Output: the file's text. A Codex run ends at a line outside its protocol,
    /// so a fake Codex says it is ready with a file.
    pub(super) fn made(&self, agent: &Agent, name: &str) -> String {
        let file = self.worktree(agent).join(name);
        assert!(
            poll_until(Instant::now() + WAIT, || file.exists()),
            "{name}"
        );
        fs::read_to_string(file).expect(name)
    }

    /// Waits until the agent has printed `text`.
    pub(super) fn printed(&self, agent: &Agent, text: &str) {
        let deadline = Instant::now() + WAIT;
        let mut seen = String::new();
        let found = poll_until(deadline, || {
            let out = self
                .caps
                .output(PLUGIN, agent.id.clone(), 0)
                .expect("output");
            seen = String::from_utf8_lossy(&out.data).into_owned();
            seen.contains(text)
        });
        assert!(found, "the agent printed {seen:?}");
    }
}

/// Signs account 7 of a harness in with a made-up record whose access token lapses at
/// `expires`, in seconds since the epoch. Output: the sign-in home.
pub(super) fn signed_in(state_root: &Path, harness: &str, expires: u64) -> PathBuf {
    signed_in_as(state_root, harness, 7, expires)
}

/// Signs an account in as [`signed_in`] does account 7.
pub(crate) fn signed_in_as(
    state_root: &Path,
    harness: &str,
    account: u64,
    expires: u64,
) -> PathBuf {
    let home = super::account_home::sign_in_home(state_root, harness, account);
    fs::create_dir_all(&home).expect("a sign-in home");
    let (name, record) = if harness == "codex" {
        let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(format!(r#"{{"exp":{expires}}}"#));
        let record = serde_json::json!({
            "OPENAI_API_KEY": "key-never-copied",
            "tokens": {
                "access_token": format!("head.{claims}.sig"),
                "account_id": "acct",
                "id_token": "head.claims.signature-never-copied",
                "refresh_token": "refresh-never-copied",
            },
        });
        ("auth.json", record)
    } else {
        let record = serde_json::json!({
            "claudeAiOauth": {
                "accessToken": "access-value",
                "expiresAt": expires.saturating_mul(1000),
                "refreshToken": "refresh-never-copied",
                "scopes": ["user:inference"],
            },
            "mcpOAuth": { "other": "other-never-copied" },
        });
        (".credentials.json", record)
    };
    fs::write(home.join(name), record.to_string()).expect("a record");
    home
}

/// The host's state tables, so settings can be saved and read.
fn state(state_root: &Path) {
    let db = Connection::open(state_root.join(ENGINE_DATABASE)).expect("the database");
    db.execute_batch(
        "CREATE TABLE state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
         INSERT INTO state VALUES (1, 0);
         CREATE TABLE events (cursor INTEGER PRIMARY KEY, body TEXT NOT NULL);",
    )
    .expect("the tables");
    kernel_storage::namespace::initialize(&db).expect("the namespaces");
    kernel_storage::plugin_emits::initialize(&db).expect("the emits");
}

pub(super) fn save(state_root: &Path, settings: sandbox::SandboxSettings) {
    let mut db = Connection::open(state_root.join(ENGINE_DATABASE)).expect("the database");
    let version = {
        let tx = db.transaction().expect("a read");
        crate::sdk_settings::sandbox_settings(&tx)
            .expect("the settings")
            .version
    };
    let tx = db.transaction().expect("a write");
    let log = HostLog::writing(&tx, Box::new(|_| Ok(())), |revision| {
        Ok(format!(
            r#"{{"cursor":{revision},"request_id":"row-{revision}","client_id":"row"}}"#
        ))
    });
    sandbox::Provide::save_settings(&SettingsCaps::new(&log, 1), PLUGIN, settings, version)
        .expect("saved");
    log.healthy().expect("healthy");
    drop(log);
    tx.commit().expect("committed");
}

pub(super) fn layout_of(env: &[(&'static str, OsString)]) -> HostLayout {
    HostLayout::from_env(|name| {
        env.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.clone())
    })
    .expect("the fixture layout resolves")
}

fn provider(
    env: &[(&'static str, OsString)],
    bin: &Path,
    project: &Path,
    accounts: &(impl Accounts + Clone + 'static),
) -> AgentCaps {
    let layout = layout_of(env);
    let home = PathBuf::from(&env[0].1);
    let folders = vec![bin.to_path_buf(), "/usr/bin".into(), "/bin".into()];
    let places = Places::new(folders, Some(home), host_finding_seed(&layout));
    let mut caps = AgentCaps::new(
        layout,
        places,
        Box::new(OneProject(project.to_path_buf())),
        Box::new(accounts.clone()),
    )
    .expect("the provider");
    caps.answer_within = WAIT;
    caps
}

#[test]
fn start_runs_the_harness_in_its_own_worktree_and_sandbox() {
    let case = Case::new();
    let own = case.project.join(".crazyagent");
    fs::create_dir_all(own.join("landing-ag")).expect("a landing's folder");
    fs::write(own.join("landing-ag/kept.txt"), "the change\n").expect("its file");
    let agent = case.start().expect("started");
    assert_eq!(agent.state, "running");
    assert_eq!(agent.target, "main");
    case.printed(&agent, "ready");
    let worktree = case.worktree(&agent);
    let task = fs::read_to_string(worktree.join("task.json")).expect("the task");
    assert!(task.contains("fix the thing"), "{task}");
    assert_eq!(
        fs::read_to_string(case.project.join("kept.txt")).expect("the owner file"),
        "first\n"
    );
    assert!(!case.project.join("escaped.txt").exists());
    assert!(!own.join("landing-made").exists());
    assert!(!own.join("landing-ag/link").is_symlink());
    assert_eq!(
        fs::read_to_string(own.join("landing-ag/kept.txt")).expect("the change's file"),
        "the change\n"
    );
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
    assert_eq!(git(&worktree, &["branch", "--show-current"]), agent.branch);
    case.caps
        .send(PLUGIN, agent.id.clone(), "more".into())
        .expect("sent");
    case.printed(&agent, "got {");
    let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("list");
    assert_eq!(listed.items.len(), 1);
}

#[test]
fn start_refuses_what_it_must_not_run() {
    let case = Case::new();
    let start = |project: &str, harness: &str, task: &str| {
        case.caps
            .start(PLUGIN, project.into(), harness.into(), task.into())
            .expect_err("refused")
    };
    let rejected = |code: &str| Refusal::Rejected { code: code.into() };
    assert_eq!(
        start("p1", "claude-code", " "),
        rejected("agents_task_invalid")
    );
    assert_eq!(
        start("p2", "claude-code", "t"),
        rejected("agents_project_unknown")
    );
    assert_eq!(start("p1", "nope", "t"), rejected("harness_unknown"));
    assert!(case.accounts.0.lock().expect("log").is_empty());
}

#[test]
fn start_refuses_a_state_folder_that_is_a_link() {
    let case = Case::new();
    let outside = tempfile::tempdir().expect("a folder");
    std::os::unix::fs::symlink(outside.path(), case.project.join(".crazyagent")).expect("a link");
    assert_eq!(
        case.start().expect_err("refused"),
        Refusal::Failed {
            code: "agents_project_folder_unsafe".into()
        }
    );
    assert_eq!(fs::read_dir(outside.path()).expect("read").count(), 0);
}

#[test]
fn start_refuses_a_repository_that_runs_programs_over_files() {
    let case = Case::new();
    git(&case.project, &["config", "filter.x.smudge", "cat"]);
    assert_eq!(
        case.start().expect_err("refused"),
        Refusal::Failed {
            code: "agents_repo_runs_programs".into()
        }
    );
}

#[test]
fn closing_for_a_host_stop_takes_the_owners_word_to_end_a_running_agent() {
    let case = Case::new();
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    assert_eq!(case.caps.running().expect("counted"), 1);
    assert_eq!(
        case.caps.close(false),
        Err(Refusal::Failed {
            code: "agents_running".into()
        })
    );
    assert_eq!(case.caps.running().expect("still running"), 1);
    assert_eq!(
        case.caps.close_if(true, &|| false),
        Err(Refusal::Failed {
            code: "host_stop_lapsed".into()
        })
    );
    assert_eq!(case.caps.running().expect("a late stop ends nothing"), 1);
    case.caps.close(true).expect("closed");
    assert_eq!(case.caps.running().expect("none"), 0);
    assert_eq!(
        case.caps
            .restart(PLUGIN, agent.id.clone())
            .expect_err("closed"),
        Refusal::Failed {
            code: "agents_host_stopping".into()
        }
    );
}

/// What a start leaves a sign of: the account picks, the folder of the agents' copies, the
/// branches and the records.
fn made_by_starts(case: &Case) -> (Vec<String>, bool, String, usize) {
    let picks = case.accounts.0.lock().expect("log").clone();
    let copies = case.project.join(".crazyagent/worktrees").exists();
    let branches = Command::new("git")
        .arg("-C")
        .arg(&case.project)
        .args(["branch", "--format=%(refname:short)"])
        .output()
        .expect("git");
    let branches = String::from_utf8(branches.stdout).expect("text");
    (
        picks,
        copies,
        branches,
        case.caps.held().records.all().count(),
    )
}

#[test]
fn a_new_start_whose_turn_comes_after_the_host_began_to_stop_makes_nothing() {
    let case = Case::new();
    case.caps.close(true).expect("closed");
    let stopping = Err(Refusal::Failed {
        code: "agents_host_stopping".into(),
    });
    assert_eq!(case.start().map(drop), stopping);
    let session = Action::Session {
        project: "p1".into(),
        harness: "claude-code".into(),
        rows: 24,
        cols: 80,
    };
    let project = Action::Project {
        project: "p1".into(),
        harness: None,
        rows: 24,
        cols: 80,
    };
    for action in [session, project] {
        assert_eq!(case.caps.terminal(action).map(drop), stopping);
    }
    let nothing = (Vec::new(), false, "main\n".to_owned(), 0);
    assert_eq!(made_by_starts(&case), nothing);
}

#[test]
fn a_start_again_after_the_host_began_to_stop_picks_no_account() {
    let case = Case::new();
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    case.caps.close(true).expect("closed");
    let before = made_by_starts(&case);
    let stopping = Err(Refusal::Failed {
        code: "agents_host_stopping".into(),
    });
    let restarted = case.caps.restart(PLUGIN, agent.id.clone());
    assert_eq!(restarted, stopping);
    let on_terminal = Action::Agent {
        id: agent.id,
        rows: 24,
        cols: 80,
    };
    assert_eq!(case.caps.terminal(on_terminal).map(drop), stopping);
    assert_eq!(made_by_starts(&case), before);
}

#[test]
fn an_agent_says_when_it_started_and_is_counted_only_while_it_runs() {
    let case = Case::new();
    let counted = || {
        let counts = case.caps.counts(PLUGIN).expect("counted");
        assert!(!counts.more);
        counts
            .items
            .into_iter()
            .map(|count| (count.project, count.running))
            .collect::<Vec<_>>()
    };
    assert!(counted().is_empty());
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    assert!(!agent.terminal);
    assert!(
        agent.id.starts_with(&format!("ag-{}-", agent.started_ms)),
        "{} {}",
        agent.id,
        agent.started_ms
    );
    assert_eq!(counted(), [("p1".to_owned(), 1)]);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    assert!(counted().is_empty());
}

#[test]
fn stop_interrupt_and_restart_hold_one_account_at_a_time() {
    let case = Case::new();
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    case.caps
        .interrupt(PLUGIN, agent.id.clone())
        .expect("interrupted");
    case.printed(&agent, "interrupt");
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    case.caps
        .stop(PLUGIN, agent.id.clone())
        .expect("stopped again");
    let state = || {
        case.caps.list(PLUGIN, "p1".into(), 0).expect("list").items[0]
            .state
            .clone()
    };
    assert_eq!(state(), "stopped");
    assert_eq!(
        case.accounts.0.lock().expect("log").as_slice(),
        ["pick claude-code", "release 7"]
    );
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("restarted");
    case.printed(&agent, "ready");
    assert_eq!(state(), "running");
    let later = case.restarted();
    let listed = later.list(PLUGIN, "p1".into(), 0).expect("list");
    assert_eq!(listed.items[0].state, "stopped");
    assert_eq!(
        case.caps.stop(PLUGIN, "../x".into()).expect_err("unknown"),
        Refusal::Rejected {
            code: "agents_unknown".into()
        }
    );
}

#[test]
fn the_saved_sandbox_settings_apply_to_each_launch() {
    let case = Case::new();
    let agent = case.start().expect("started");
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    let layout = layout_of(&case.env);
    let worktree = case.worktree(&agent);
    let launch = |name: &str| {
        let home = layout.agents().join(name).join("home");
        let tmp = layout.agents().join(name).join("tmp");
        fs::create_dir_all(&home).expect("a home");
        fs::create_dir_all(&tmp).expect("a temp folder");
        agent_sandbox(
            &layout,
            &case.project,
            &worktree,
            &home,
            &tmp,
            SandboxNetwork::Only(Vec::new()),
            &layout.profiles().join(format!("{name}.sb")),
            &Default::default(),
        )
    };
    let installed = |name: &str| launch(name).expect("installed");
    let refused = |name: &str| refusal_code(&launch(name).expect_err("refused"));
    save(
        layout.state_root(),
        sandbox::SandboxSettings {
            linux_sockets: sandbox::LinuxSockets::TcpOnly,
            linux_supervisor: sandbox::LinuxSupervisor::Off,
            linux_strict: sandbox::LinuxStrict::Off,
        },
    );
    if cfg!(target_os = "linux") {
        assert_eq!(refused("loose"), Some(AGENTS_SUPERVISOR_OFF));
    } else {
        let loose = installed("loose");
        assert_eq!(loose.linux_supervisor(), LinuxSupervisor::Off);
        assert_eq!(loose.sandbox().linux_sockets(), LinuxSockets::TcpOnly);
    }
    save(
        layout.state_root(),
        sandbox::SandboxSettings {
            linux_sockets: sandbox::LinuxSockets::Refuse,
            linux_supervisor: sandbox::LinuxSupervisor::On,
            linux_strict: sandbox::LinuxStrict::Off,
        },
    );
    if cfg!(target_os = "linux") {
        assert_eq!(refused("strict"), Some(LINUX_LIMITED_NETWORK_OFF));
        return;
    }
    let strict = installed("strict");
    assert_eq!(strict.linux_supervisor(), LinuxSupervisor::On);
    assert_eq!(strict.sandbox().linux_sockets(), LinuxSockets::Refuse);
}

fn head(case: &Case) -> String {
    git(&case.project, &["rev-parse", "HEAD"])
}

pub(super) fn finished(case: &Case) -> Agent {
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    agent
}

/// The code of a refusal.
fn told<T: std::fmt::Debug>(result: Result<T, Refusal>) -> String {
    match result.expect_err("refused") {
        Refusal::Rejected { code } | Refusal::Failed { code } => code,
        other => panic!("{other:?}"),
    }
}

impl Case {
    /// Checks that accept and discard are refused while the agent goes on working. Inputs: the
    /// agent, the tree its diff was read at and the code each refusal gives.
    #[cfg(target_os = "linux")]
    pub(super) fn lands_nothing(&self, agent: &Agent, shown: &str, code: &str) {
        let (id, tree) = (|| agent.id.clone(), || shown.to_owned());
        let accepted = self.caps.accept(PLUGIN, id(), tree(), "agent: work".into());
        assert_eq!(told(accepted), code);
        assert_eq!(told(self.caps.discard(PLUGIN, id(), tree())), code);
        let listed = self.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
        assert_eq!(listed.items[0].state, "running");
    }

    /// Checks that the copy of a discarded agent stays when its removal is refused. Inputs: the
    /// agent, the tree its diff was read at, the code the refusal gives and what brings it on.
    pub(super) fn removes_nothing(
        &self,
        agent: &Agent,
        shown: String,
        code: &str,
        refusing: impl FnOnce(),
    ) {
        let id = || agent.id.clone();
        self.caps.discard(PLUGIN, id(), shown).expect("discarded");
        let left = self.project.join(".crazyagent/worktrees").join(id());
        fs::create_dir_all(&left).expect("a copy that was left");
        fs::write(left.join("work.txt"), "work\n").expect("work");
        refusing();
        assert_eq!(told(self.caps.remove(PLUGIN, id())), code);
        assert_eq!(read(left.join("work.txt")), "work\n");
    }

    /// Makes the project a repository with no commit and a file its first one leaves out.
    pub(super) fn without_a_commit(&self) {
        fs::remove_dir_all(self.project.join(".git")).expect("no repository");
        git(&self.project, &["init", "-q", "-b", "main"]);
        fs::write(self.project.join(".env"), "KEY=1\n").expect("a file left out");
    }

    /// Checks that a first commit is refused with the exclude file as it was. Input: the code.
    pub(super) fn commits_nothing(&self, code: &str) {
        let exclude = self.project.join(".git/info/exclude");
        let before = fs::read(&exclude).ok();
        let now = self.caps.repository(PLUGIN, "p1".into()).expect("seen");
        assert!(!now.left_out.is_empty());
        let made =
            self.caps
                .create_repository(PLUGIN, "p1".into(), now.commit, now.left_out, now.digest);
        assert_eq!(told(made), code);
        assert_eq!(fs::read(&exclude).ok(), before);
    }
}

/// The tree the agent's diff reads at now, as the owner's screen holds it.
pub(super) fn shown(case: &Case, agent: &Agent) -> String {
    case.caps
        .diff(PLUGIN, agent.id.clone(), 0)
        .expect("a diff")
        .tree
}

fn read(path: PathBuf) -> String {
    fs::read_to_string(path).expect("a file")
}

#[test]
fn accept_lands_the_changes_and_keeps_the_owners_own_and_undo_takes_them_off() {
    let case = Case::new();
    let agent = finished(&case);
    let changes = case
        .caps
        .changes(PLUGIN, agent.id.clone(), 0)
        .expect("changes");
    let mut listed: Vec<String> = changes
        .files
        .iter()
        .map(|file| format!("{} {}", file.status, file.path))
        .collect();
    listed.sort();
    assert_eq!(
        listed,
        ["added added.txt", "added task.json", "modified kept.txt"]
    );
    fs::write(case.project.join("mine.txt"), "mine\n").expect("an owner file");
    let before = head(&case);
    let accepted = case
        .caps
        .accept(
            PLUGIN,
            agent.id.clone(),
            shown(&case, &agent),
            "agent: work".into(),
        )
        .expect("accepted");
    assert_eq!(head(&case), accepted.commit);
    assert_eq!(read(case.project.join("kept.txt")), "changed\n");
    assert_eq!(read(case.project.join("added.txt")), "new\n");
    assert_eq!(
        git(&case.project, &["status", "--porcelain"]),
        "?? mine.txt"
    );
    case.caps.undo(PLUGIN, agent.id.clone()).expect("undone");
    assert_eq!(head(&case), before);
    assert_eq!(read(case.project.join("kept.txt")), "first\n");
    assert!(!case.project.join("added.txt").exists());
    assert_eq!(read(case.project.join("mine.txt")), "mine\n");
}

#[test]
fn accept_refuses_to_overwrite_an_owner_file() {
    let case = Case::new();
    let agent = finished(&case);
    fs::write(case.project.join("kept.txt"), "owner edit\n").expect("an owner edit");
    let before = head(&case);
    assert_eq!(
        case.caps
            .accept(
                PLUGIN,
                agent.id.clone(),
                shown(&case, &agent),
                "agent: work".into()
            )
            .expect_err("refused"),
        Refusal::Failed {
            code: "agents_your_files_in_the_way".into()
        }
    );
    assert_eq!(head(&case), before);
    assert_eq!(read(case.project.join("kept.txt")), "owner edit\n");
}

#[test]
fn owner_commit_update_and_accept_merge_both_sides() {
    let case = Case::new();
    let agent = finished(&case);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    fs::write(case.project.join("mine.txt"), "mine\n").expect("an owner file");
    let committed = case
        .caps
        .commit_owner_files(PLUGIN, "p1".into(), "-mine".into())
        .expect_err("option shaped");
    assert_eq!(
        committed,
        Refusal::Failed {
            code: "landing_value_option_shaped".into()
        }
    );
    case.caps
        .commit_owner_files(PLUGIN, "p1".into(), "mine".into())
        .expect("committed");
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
    case.caps.update(PLUGIN, agent.id.clone()).expect("updated");
    assert_eq!(read(case.worktree(&agent).join("mine.txt")), "mine\n");
    case.caps
        .accept(
            PLUGIN,
            agent.id.clone(),
            shown(&case, &agent),
            "agent: work".into(),
        )
        .expect("accepted");
    assert_eq!(read(case.project.join("kept.txt")), "changed\n");
    assert_eq!(read(case.project.join("mine.txt")), "mine\n");
    let branches = case
        .caps
        .branches(PLUGIN, "p1".into())
        .expect("branches")
        .items;
    assert!(branches.contains(&"main".to_owned()), "{branches:?}");
}

#[test]
fn a_file_written_after_the_diff_was_read_survives_a_discard() {
    let case = Case::new();
    let agent = finished(&case);
    let stale = shown(&case, &agent);
    let later = case.worktree(&agent).join("later.txt");
    fs::write(&later, "later\n").expect("a later file");
    let refused = case.caps.discard(PLUGIN, agent.id.clone(), stale);
    assert_eq!(read(later), "later\n");
    assert_eq!(
        refused.expect_err("refused"),
        Refusal::Failed {
            code: "agents_changes_moved".into()
        }
    );
    case.caps
        .discard(PLUGIN, agent.id.clone(), shown(&case, &agent))
        .expect("discarded");
    assert!(!case.worktree(&agent).exists());
}

#[test]
fn discard_removes_the_copy_and_restore_brings_the_changes_back() {
    let case = Case::new();
    let agent = finished(&case);
    case.caps
        .discard(PLUGIN, agent.id.clone(), shown(&case, &agent))
        .expect("discarded");
    assert!(!case.worktree(&agent).exists());
    assert_eq!(read(case.project.join("kept.txt")), "first\n");
    case.caps
        .restore(PLUGIN, agent.id.clone())
        .expect("restored");
    assert_eq!(read(case.worktree(&agent).join("kept.txt")), "changed\n");
    assert_eq!(read(case.worktree(&agent).join("added.txt")), "new\n");
}

#[test]
fn accept_waits_for_the_owners_own_git() {
    let case = Case::new();
    let agent = finished(&case);
    fs::write(case.project.join(".git/index.lock"), "").expect("the owner's lock");
    let before = head(&case);
    assert_eq!(
        case.caps
            .accept(
                PLUGIN,
                agent.id.clone(),
                shown(&case, &agent),
                "agent: work".into()
            )
            .expect_err("refused"),
        Refusal::Failed {
            code: "agents_index_locked".into()
        }
    );
    assert_eq!(head(&case), before);
    assert!(case.project.join(".git/index.lock").exists());
}

#[test]
fn a_finished_agents_copy_goes_when_the_cleanup_choice_says() {
    let case = Case::new();
    let kept = finished(&case);
    let defaults = case.caps.cleanup(PLUGIN).expect("cleanup");
    assert_eq!((defaults.mode, defaults.days), (CleanupMode::AfterDays, 1));
    assert!(
        case.caps
            .finished(PLUGIN, "p1".into(), 0)
            .expect("list")
            .items
            .is_empty()
    );
    assert_eq!(
        case.caps.remove(PLUGIN, kept.id.clone()).expect_err("open"),
        Refusal::Rejected {
            code: "agents_still_open".into()
        }
    );
    case.caps
        .save_cleanup(
            PLUGIN,
            CleanupSettings {
                mode: CleanupMode::OnceLanded,
                days: 1,
            },
        )
        .expect("saved");
    case.caps
        .accept(
            PLUGIN,
            kept.id.clone(),
            shown(&case, &kept),
            "agent: work".into(),
        )
        .expect("accepted");
    assert!(!case.worktree(&kept).exists());
    let done = case
        .caps
        .finished(PLUGIN, "p1".into(), 0)
        .expect("list")
        .items;
    assert_eq!(done[0].state, "accepted");
    case.caps.undo(PLUGIN, kept.id.clone()).expect("undone");
    case.caps
        .restore(PLUGIN, kept.id.clone())
        .expect("restored");
    assert_eq!(read(case.worktree(&kept).join("added.txt")), "new\n");
}

#[test]
fn only_an_agent_folder_without_a_record_is_a_leftover() {
    let case = Case::new();
    let agent = finished(&case);
    let folder = case.project.join(".crazyagent/worktrees");
    fs::create_dir(folder.join("ag-lost")).expect("a leftover");
    fs::create_dir(folder.join("other")).expect("another tool's folder");
    let found = case
        .caps
        .leftovers(PLUGIN, "p1".into(), 0)
        .expect("leftovers");
    assert_eq!(found.items, ["ag-lost"]);
    for name in [agent.id.clone(), "other".into(), "../..".into()] {
        assert!(
            case.caps
                .remove_leftover(PLUGIN, "p1".into(), name)
                .is_err()
        );
    }
    case.caps
        .remove_leftover(PLUGIN, "p1".into(), "ag-lost".into())
        .expect("removed");
    assert!(!folder.join("ag-lost").exists());
    assert!(case.worktree(&agent).exists());
}

/// An agent started through the dispatcher by the host's own projects and accounts runs
/// while another writer holds the store, and a hidden folder of its project is absent from
/// its sandbox. The same launch with nothing hidden reads the folder, so the row can fail.
#[test]
fn the_dispatcher_starts_an_agent_that_cannot_read_a_hidden_folder() {
    for (hide, seen) in [(false, "private words"), (true, "denied")] {
        assert_eq!(started_agent_reads(hide), seen, "hidden {hide}");
    }
}

/// The agents provider over a real host store, and what keeps it alive.
pub(super) struct Stored {
    pub(super) agents: AgentCaps,
    pub(super) state_root: PathBuf,
    #[cfg(target_os = "macos")]
    pub(super) bin: PathBuf,
    writer: Connection,
    project: PathBuf,
    root: tempfile::TempDir,
    scope: LayoutScope,
}

/// A dispatch over [`stored`]. Inputs: the harness script and whether the project hides its
/// `private` folder. Output: the dispatch, the project and what keeps them alive.
fn hosted(
    script: &str,
    hide: bool,
) -> (Dispatch, PathBuf, PathBuf, tempfile::TempDir, LayoutScope) {
    static GRANTS: OnceLock<Grants> = OnceLock::new();
    let grants = GRANTS.get_or_init(|| {
        Grants::new(&[(
            "screen",
            Tier::T1,
            &["agents.manage", "agents.read", "project_policy.write"],
        )])
        .expect("grants")
    });
    let Stored {
        agents,
        state_root,
        writer,
        project,
        root,
        scope,
        ..
    } = stored(script, hide);
    let dispatch = Dispatch::new(
        state_root.clone(),
        grants,
        HostSwitches::load(&writer),
        writer,
        Arc::new(Serving::new()),
    )
    .with_agents(agents);
    (dispatch, project, state_root, root, scope)
}

/// The agents provider over a real host store with one project `demo-1`, one signed-in
/// Claude account in its pool and a fake harness. Inputs: the harness script and whether
/// the project hides its `private` folder. Output: the provider and its folders.
pub(super) fn stored(script: &str, hide: bool) -> Stored {
    let root = tempfile::tempdir().expect("a temp folder");
    let base = kernel_sandbox::paths::canonical(root.path()).expect("resolves");
    let [home, data, projects] = ["home", "data", "projects"].map(|name| base.join(name));
    let bin = home.join(".local/bin");
    let project = projects.join("demo");
    let private = project.join("private");
    for folder in [&data, &bin, &private] {
        fs::create_dir_all(folder).expect("a fixture folder");
    }
    fs::write(bin.join("claude"), script).expect("the fake harness");
    fs::set_permissions(bin.join("claude"), fs::Permissions::from_mode(0o755)).expect("executable");
    git(&project, &["init", "-q", "-b", "main"]);
    git(&project, &["config", "user.name", "Owner"]);
    git(&project, &["config", "user.email", "owner@example.invalid"]);
    fs::write(project.join("kept.txt"), "first\n").expect("a file");
    git(&project, &["add", "-A"]);
    git(&project, &["commit", "-qm", "first"]);
    fs::write(private.join("s.txt"), "private words").expect("a private file");
    let env = vec![
        ("HOME", home.clone().into_os_string()),
        ("LOCALAPPDATA", data.into_os_string()),
    ];
    let layout = layout_of(&env);
    layout.prepare().expect("prepared");
    let state_root = layout.state_root().to_path_buf();
    let scope = LayoutScope::enter(&layout);
    let writer = store::open(&state_root).expect("the store");
    let account = seed(&state_root, &projects, hide.then_some(&private));
    signed_in_as(&state_root, "claude-code", account, u64::MAX / 2);
    let folders = vec![bin.clone(), "/usr/bin".into(), "/bin".into()];
    let places = Places::new(folders, Some(home), host_finding_seed(&layout));
    let agents = AgentCaps::new(
        layout,
        places,
        Box::new(HostProjects(state_root.clone())),
        Box::new(HostAccounts(state_root.clone(), Box::new(NoKeys))),
    )
    .expect("the provider");
    Stored {
        agents,
        state_root,
        #[cfg(target_os = "macos")]
        bin,
        writer,
        project,
        root,
        scope,
    }
}

fn started_agent_reads(hide: bool) -> String {
    let (dispatch, project, state_root, _root, _scope) = hosted(PROBE, hide);
    let mut other = Connection::open(state_root.join(ENGINE_DATABASE)).expect("the database");
    let held = other
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .expect("the write lock");
    let input = r#"{"project":"demo-1","harness":"claude-code","task":"look"}"#;
    let reply: serde_json::Value = serde_json::from_slice(&dispatch.call(
        "screen",
        Phase::Act,
        "agents.start",
        input.as_bytes(),
        None,
    ))
    .expect("a reply");
    drop(held);
    let id = reply["output"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{reply}"));
    let seen = project
        .join(".crazyagent/worktrees")
        .join(id)
        .join("seen.txt");
    let mut read = String::new();
    assert!(
        poll_until(Instant::now() + WAIT, || {
            read = fs::read_to_string(&seen).unwrap_or_default();
            read.ends_with('\n')
        }),
        "the harness wrote {read:?}"
    );
    let stop = format!(r#"{{"id":"{id}"}}"#);
    dispatch.call("screen", Phase::Act, "agents.stop", stop.as_bytes(), None);
    read.trim_end().to_owned()
}

const PROBE: &str = "#!/bin/sh\n\
    read -r task\n\
    { cat ../../../private/s.txt 2>/dev/null || printf denied; echo; } > seen.txt\n\
    while read -r line; do :; done\n";

#[test]
fn saving_a_narrower_network_stops_the_agent_that_has_more() {
    let (dispatch, _project, _state_root, _root, _scope) = hosted(
        "#!/bin/sh\nread -r task\nwhile read -r line; do :; done\n",
        false,
    );
    let call = |capability: &str, phase, input: &str, confirmed| {
        let reply = dispatch.call("screen", phase, capability, input.as_bytes(), confirmed);
        serde_json::from_slice::<serde_json::Value>(&reply).expect("a reply")
    };
    let start = r#"{"project":"demo-1","harness":"claude-code","task":"look"}"#;
    let started = call("agents.start", Phase::Act, start, None);
    let id = started["output"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{started}"));
    let state = || {
        let input = r#"{"project":"demo-1","after":0}"#;
        let listed = call("agents.list", Phase::Act, input, None);
        let items = listed["output"]["items"]
            .as_array()
            .unwrap_or_else(|| panic!("{listed}"));
        let found = items
            .iter()
            .find(|item| item["id"] == id)
            .expect("the agent");
        found["state"].as_str().expect("a state").to_owned()
    };
    let save = |network: &str, version: &str| {
        let policy = format!(r#"{{"access":"sandboxed","network":"{network}","toolchains":[]}}"#);
        let input = serde_json::json!({
            "project": "demo-1", "policy": policy,
            "read_paths": [], "hidden_paths": [], "version": version,
        });
        let confirmed = Some(owner_confirmed("project_policy.save"));
        let saved = call(
            "project_policy.save",
            Phase::Act,
            &input.to_string(),
            confirmed,
        );
        assert!(saved["output"].is_string(), "{saved}");
    };
    save("open", "1");
    assert_eq!(state(), "running", "nothing was narrowed");
    save("none", "2");
    assert_eq!(state(), "stopped");
}

/// Records the projects folder, one project and its hidden folder, and one signed-in
/// Claude account in a pool of that project, as the host's plugins store them.
fn seed(state_root: &Path, projects: &Path, hidden: Option<&PathBuf>) -> u64 {
    let mut db = store::open(state_root).expect("the store");
    let tx = db.transaction().expect("a write");
    home::set_home(&tx, projects).expect("the projects folder");
    let account = {
        let log = serving::writing(&tx, &Arc::new(Serving::new()));
        let storage = StorageCaps::new(&log, 1);
        let mut head = vec![1, 6];
        head.extend_from_slice(b"demo-1");
        head.extend_from_slice(&4u16.to_le_bytes());
        head.extend_from_slice(b"demo");
        head.extend_from_slice(&0u16.to_le_bytes());
        let key = crazyagent_plugin_projects::head_key("demo-1").expect("a project id");
        storage.put("projects", key, head).expect("the project");
        let policy = serde_json::json!({
            "policy": null,
            "read_paths": [],
            "hidden_paths": hidden.into_iter().collect::<Vec<_>>(),
            "version": 1,
        });
        storage
            .put(
                "host_policy",
                "demo-1".into(),
                policy.to_string().into_bytes(),
            )
            .expect("the policy");
        let rows = ModelRows::new(&tx, 1);
        let account = model_store::Provide::insert(
            &rows,
            "model-access",
            model_store::NewAccount {
                provider: "claude".into(),
                method: "subscription".into(),
                name: "Mine".into(),
                url: None,
                model: NATIVE_MODEL.into(),
                keyed: false,
                signed_in: true,
            },
        )
        .expect("the account");
        let pool = model_store::PoolRow {
            id: "main".into(),
            name: "Main".into(),
            members: vec![account],
            projects: vec!["demo-1".into()],
            strategy: None,
            fallback_allowed: false,
        };
        model_store::Provide::save_pool(&rows, "model-access", pool).expect("the pool");
        account
    };
    tx.commit().expect("committed");
    account
}

#[test]
fn leftovers_are_sorted_folders_of_the_hosts_prefix_and_never_through_a_link() {
    let case = Case::new();
    finished(&case);
    let folder = case.project.join(".crazyagent/worktrees");
    for name in ["ag-b", "ag-a", "ag-c", "xg-d"] {
        fs::create_dir(folder.join(name)).expect("a folder");
    }
    fs::write(folder.join("ag-file"), b"").expect("a file");
    std::os::unix::fs::symlink(folder.join("ag-a"), folder.join("ag-link")).expect("a link");
    let listed = |case: &Case| {
        let found = case.caps.leftovers(PLUGIN, "p1".into(), 0);
        found.expect("leftovers").items
    };
    assert_eq!(listed(&case), ["ag-a", "ag-b", "ag-c"]);
    for n in 0..300 {
        fs::create_dir(folder.join(format!("ag-n{n:03}"))).expect("a folder");
    }
    let mut all = 0;
    loop {
        let after = u32::try_from(all).expect("small");
        let page = case
            .caps
            .leftovers(PLUGIN, "p1".into(), after)
            .expect("a page");
        all += page.items.len();
        if !page.more {
            break;
        }
    }
    assert_eq!(all, 256);
    let moved = case.project.join("elsewhere");
    fs::rename(&folder, &moved).expect("moved");
    std::os::unix::fs::symlink(&moved, &folder).expect("a linked folder");
    assert!(listed(&case).is_empty());
}
