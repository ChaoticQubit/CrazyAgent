use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kernel_security::secret::SecretString;
use kernel_security::secrets::OwnerEntry;
use sdk::generated::agents::Provide;
use serde_json::{Value, json};

use super::mcp_tests::Owner;
use crate::agents::AgentCaps;
use crate::agents::records::State;
use crate::agents::tests::{PLUGIN, layout_of};
use crate::daemon::dispatch::SavedKeys;
use crate::daemon::dispatch::tests::MemoryStore;
use crate::poll_support::poll_until;

/// A value with the two characters both file formats escape.
const KEY: &str = r#"pk"a\b-canary-4711"#;
const MARK: &str = "canary-4711";

/// Claude Code's stand-in: keeps its words, checks the value its server would be given
/// against the expected one without writing it down, and waits.
const CLAUDE: &str = r#"#!/bin/sh
printf '%s\n' "$@" > words
prev=
for word in "$@"; do
  [ "$prev" = --mcp-config ] && file=$word
  prev=$word
done
rights() { /usr/bin/stat -c %a "$1" 2>/dev/null || /usr/bin/stat -f %Lp "$1"; }
/usr/bin/grep -qF '"env":{"API_KEY":"pk\"a\\b-canary-4711"}' "$file" && rights "$file" > seen.part
/bin/mv seen.part seen
n=0; while [ ! -f finish ] && [ $n -lt 600 ]; do /bin/sleep 0.2; n=$((n+1)); done
"#;

/// The same for Codex, whose value is in its home's `config.toml`.
const CODEX: &str = r#"#!/bin/sh
printf '%s\n' "$@" > words
file="$CODEX_HOME/config.toml"
rights() { /usr/bin/stat -c %a "$1" 2>/dev/null || /usr/bin/stat -f %Lp "$1"; }
/usr/bin/grep -qxF 'API_KEY = "pk\"a\\b-canary-4711"' "$file" && rights "$file" > seen.part
/bin/mv seen.part seen
n=0; while [ ! -f finish ] && [ $n -lt 600 ]; do /bin/sleep 0.2; n=$((n+1)); done
"#;

/// The files under a folder that hold the value in any spelling.
fn holding(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            holding(&entry.path(), found);
        } else if kind.is_file() {
            let bytes = fs::read(entry.path()).unwrap_or_default();
            if bytes
                .windows(MARK.len())
                .any(|part| part == MARK.as_bytes())
            {
                found.push(entry.path());
            }
        }
    }
}

struct Keyed {
    owner: Owner,
}

impl Keyed {
    /// A host whose `docs` server is approved with one key, saved when `saved` says so.
    fn new(saved: bool) -> Self {
        let store = Arc::new(MemoryStore::default());
        let read = Arc::clone(&store);
        let owner = Owner::with([CLAUDE, CODEX], |desk, state| {
            desk.with_keys(SavedKeys::holding(state, read))
        });
        owner.dispatch.use_store(store);
        let runs = json!(["/bin/echo", "served"]);
        let draft = json!({ "runs": runs, "url": null, "keys": ["API_KEY"] });
        owner.page(
            "mcp.add",
            &json!({ "id": "docs", "project": null, "draft": draft }),
        );
        let input = json!({ "id": "docs", "runs": runs, "url": null, "keys": ["API_KEY"], "project": null, "version": "1" });
        owner.page("mcp.approve", &input);
        if saved {
            let input = json!({ "id": "docs", "name": "API_KEY", "reaches": "/bin/echo served" });
            let input = input.to_string();
            let entry = OwnerEntry {
                plugin: "mcp",
                hosts: vec!["mcp-server:docs".to_owned()],
                value: SecretString::new(KEY.as_bytes().to_vec()).expect("a value"),
            };
            let reply = owner
                .dispatch
                .paste("mcp-ui", "mcp.save_secret", input.as_bytes(), entry);
            let reply: Value = serde_json::from_slice(&reply).expect("a reply");
            assert!(reply.get("output").is_some(), "{reply}");
        }
        Self { owner }
    }

    /// Starts an agent and waits for its harness. Output: the agent and its folder.
    fn start(&self, harness: &str) -> (String, PathBuf) {
        let case = &self.owner.case;
        let agent = case
            .caps
            .start(PLUGIN, "p1".into(), harness.into(), "do".into())
            .expect("started");
        let record = AgentCaps::record(&case.caps.held(), &agent.id).expect("a record");
        let folder = AgentCaps::worktree(&record);
        let until = Instant::now() + Duration::from_secs(60);
        assert!(
            poll_until(until, || folder.join("seen").exists()),
            "no harness"
        );
        (agent.id, folder)
    }

    fn files(&self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        holding(&self.owner.case.state_root(), &mut found);
        holding(&self.owner.case.project, &mut found);
        found
    }
}

/// The server is given its key in a file only the owner reads, and the value is in no word
/// and, once the run has ended, in no file of the state folder or the project.
#[test]
fn a_saved_key_reaches_its_server_and_is_gone_when_the_run_ends() {
    let keyed = Keyed::new(true);
    for harness in ["claude-code", "codex"] {
        assert_eq!(keyed.files(), Vec::<PathBuf>::new(), "{harness} before");
        let (id, folder) = keyed.start(harness);
        let mode = fs::read_to_string(folder.join("seen")).expect("seen");
        assert_eq!(mode.trim(), "600", "{harness}: the server's value");
        let held = keyed.files();
        assert_eq!(held.len(), 1, "{harness}: {held:?}");
        let words = fs::read_to_string(folder.join("words")).expect("words");
        assert!(!words.contains(MARK), "{harness}: {words}");
        fs::write(folder.join("finish"), "").expect("told to end");
        let caps = &keyed.owner.case.caps;
        let until = Instant::now() + Duration::from_secs(60);
        let ended = poll_until(until, || {
            let mut held = caps.held();
            caps.reap(&mut held).expect("reaped");
            AgentCaps::record(&held, &id).expect("a record").state != State::Running
        });
        assert!(ended, "{harness}: still running");
        assert_eq!(keyed.files(), Vec::<PathBuf>::new(), "{harness} after");
        caps.stop(PLUGIN, id).expect("stopped");
    }
}

/// A host that died with a run alive leaves the file, which the next start removes.
#[test]
fn the_next_start_removes_the_key_a_dead_host_left() {
    let keyed = Keyed::new(true);
    for harness in ["claude-code", "codex"] {
        let (id, _) = keyed.start(harness);
        assert_eq!(keyed.files().len(), 1, "{harness}");
        crate::sdk_exec::sweep_leftovers(&layout_of(&keyed.owner.case.env));
        assert_eq!(keyed.files(), Vec::<PathBuf>::new(), "{harness}");
        keyed.owner.case.caps.stop(PLUGIN, id).ok();
    }
}

#[test]
fn a_server_whose_key_is_not_saved_is_left_out_and_the_owner_is_told_why() {
    let keyed = Keyed::new(false);
    let case = &keyed.owner.case;
    let agent = case
        .caps
        .start(PLUGIN, "p1".into(), "codex".into(), "do".into())
        .expect("started");
    let given = case
        .caps
        .given(PLUGIN, agent.id.clone())
        .expect("what it was given");
    let text = format!("{given:?}");
    assert!(
        text.contains("docs: left out, a key it needs is not saved"),
        "{text}"
    );
    case.caps.stop(PLUGIN, agent.id).expect("stopped");
}

/// Switching `ask` off drops its server and its instruction and changes no other word of the
/// instruction set.
#[cfg(target_os = "macos")]
#[test]
fn switching_ask_off_drops_its_instruction_and_nothing_else() {
    let keyed = Keyed::new(true);
    let case = &keyed.owner.case;
    let told = || {
        let (id, folder) = keyed.start("claude-code");
        let words = fs::read_to_string(folder.join("words")).expect("words");
        let at = |flag: &str| {
            let mut lines = words.lines().skip_while(|line| *line != flag);
            lines.nth(1).expect("the flag's value").to_owned()
        };
        let set = fs::read_to_string(at("--append-system-prompt-file")).expect("instructions");
        let servers = fs::read_to_string(at("--mcp-config")).expect("servers");
        case.caps.stop(PLUGIN, id).expect("stopped");
        (set, servers)
    };
    let (with, servers) = told();
    assert!(servers.contains("crazyagent-team"), "{servers}");
    keyed.owner.page(
        "mcp.switch_tool",
        &json!({ "server": "crazyagent-team", "project": null, "tool": "ask", "state": "off" }),
    );
    let (without, servers) = told();
    assert!(servers.contains("crazyagent-team"), "{servers}");
    let asking = crate::agents::channel::tool::ASK_RULE;
    assert!(with.contains(asking));
    assert_eq!(without, with.replace(asking, ""));
}

/// A switch stored from the page reaches both harnesses for an outside server's tool, and a
/// project's "on" wins over the app-wide "off".
#[cfg(target_os = "macos")]
#[test]
fn an_outside_tool_switched_off_is_withheld_from_both_harnesses() {
    let keyed = Keyed::new(true);
    let case = &keyed.owner.case;
    for (project, tool, state) in [
        (Value::Null, "fetch", "off"),
        (Value::Null, "search", "off"),
        (json!("p1"), "search", "on"),
    ] {
        keyed.owner.page(
            "mcp.switch_tool",
            &json!({ "server": "docs", "project": project, "tool": tool, "state": state }),
        );
    }
    let told = |harness: &str| {
        let (id, folder) = keyed.start(harness);
        let words = fs::read_to_string(folder.join("words")).expect("words");
        case.caps.stop(PLUGIN, id).expect("stopped");
        words
    };
    let words = told("claude-code");
    assert!(words.contains("\nmcp__docs__fetch\n"), "{words}");
    assert!(!words.contains("mcp__docs__search"), "{words}");
    let words = told("codex");
    assert!(words.contains(r#"disabled_tools = ["fetch"]"#), "{words}");
}
