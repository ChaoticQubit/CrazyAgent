use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use sdk::generated::agents::Provide;
use serde_json::{Value, json};

use crate::agents::AgentCaps;
use crate::agents::desk::HostDesk;
use crate::agents::tests::{Case, PLUGIN};
use crate::daemon::dispatch::{Dispatch, Phase};
use crate::gateway::bundled_grants;
use crate::poll_support::poll_until;
use crate::projects_served_tests::owner_confirmed;
use crate::serving::Serving;
use crate::store;
use crate::switches::HostSwitches;

/// The harnesses tried: Claude Code's stand-in reads its servers with a tool only macOS has.
pub(super) const HARNESSES: &[&str] = match cfg!(target_os = "macos") {
    true => &["claude-code", "codex"],
    false => &["codex"],
};

/// The stand-in server: a program of the system, which every agent's sandbox can read.
const SERVER: &str = "/bin/echo";

/// The servers Claude Code was given, kept as `seen`; the one named `docs` is run once, as
/// the harness would start it, inside the agent's sandbox.
const CLAUDE: &str = "#!/bin/sh\n\
    prev=\n\
    for word in \"$@\"; do\n\
      [ \"$prev\" = --mcp-config ] && { [ -f \"$word\" ] && /bin/cat \"$word\" || printf '%s' \"$word\"; } > seen.part\n\
      prev=$word\n\
    done\n\
    run=$(/usr/bin/plutil -extract mcpServers.docs.command raw -o - seen.part) &&\n\
      said=$(/usr/bin/plutil -extract mcpServers.docs.args.0 raw -o - seen.part) &&\n\
      arg=$(/usr/bin/plutil -extract mcpServers.docs.args.1 raw -o - seen.part) &&\n\
      \"$run\" \"$said\" \"$arg\" > answered 2>&1\n\
    /bin/mv seen.part seen\n\
    while read -r line; do :; done\n";

/// The same for Codex, whose servers are named in one launch word.
const CODEX: &str = "#!/bin/sh\n\
    prev=\n\
    for word in \"$@\"; do\n\
      [ \"$prev\" = -c ] && case $word in mcp_servers=*) printf '%s\\n' \"$word\";; esac\n\
      prev=$word\n\
    done > seen.part\n\
    run=$(/usr/bin/sed -n 's/.*docs = { command = \"\\([^\"]*\\)\", args = \\[\"\\([^\"]*\\)\", \"\\([^\"]*\\)\"\\].*/\\1 \\2 \\3/p' seen.part)\n\
    [ -n \"$run\" ] && $run > answered 2>&1\n\
    /bin/mv seen.part seen\n\
    while read -r line; do :; done\n";

pub(super) struct Owner {
    pub(super) case: Case,
    pub(super) dispatch: Dispatch,
}

impl Owner {
    fn new() -> Self {
        Self::with([CLAUDE, CODEX], |desk, _| desk)
    }

    /// A host over stand-in harnesses. Inputs: Claude Code's and Codex's scripts, and what
    /// is added to the desk, given the state folder.
    pub(super) fn with(
        [claude, codex]: [&str; 2],
        desk_of: impl FnOnce(HostDesk, &Path) -> HostDesk,
    ) -> Self {
        let mut case = Case::new();
        case.fake("claude", claude);
        case.fake("codex", codex);
        let serving = Arc::new(Serving::new());
        let desk = HostDesk::new(case.state_root(), Arc::clone(&serving));
        let desk = desk_of(desk, &case.state_root());
        case.caps = case.restarted().with_desk(Arc::new(desk));
        let writer = store::open(&case.state_root()).expect("the store");
        let switches = HostSwitches::load(&writer);
        let dispatch = Dispatch::new(
            case.state_root(),
            bundled_grants(),
            switches,
            writer,
            serving,
        );
        Self { case, dispatch }
    }

    pub(super) fn call(
        &self,
        plugin: &'static str,
        capability: &str,
        input: &Value,
        confirmed: bool,
    ) -> Value {
        let confirmed = confirmed.then(|| owner_confirmed(capability));
        let input = input.to_string();
        let reply = self
            .dispatch
            .call(plugin, Phase::Act, capability, input.as_bytes(), confirmed);
        serde_json::from_slice(&reply).expect("a reply")
    }

    pub(super) fn page(&self, capability: &str, input: &Value) {
        let confirmed = capability == "mcp.approve";
        let reply = self.call("mcp-ui", capability, input, confirmed);
        assert!(reply.get("output").is_some(), "{capability}: {reply}");
    }

    fn approve(&self, arg: &str, version: &str) {
        let runs = json!([SERVER, "served", arg]);
        let input = json!({ "id": "docs", "runs": runs, "url": null, "keys": [], "project": null, "version": version });
        self.page("mcp.approve", &input);
    }

    /// Starts an agent and reads what it was given. Input: the harness. Output: the text of
    /// its servers, and what the server answered when it was run.
    fn started(&self, harness: &str) -> (String, Option<String>) {
        let agent = self
            .case
            .caps
            .start(PLUGIN, "p1".into(), harness.into(), "do".into())
            .expect("started");
        let record = AgentCaps::record(&self.case.caps.held(), &agent.id).expect("a record");
        let folder = AgentCaps::worktree(&record);
        let seen = folder.join("seen");
        let until = Instant::now() + Duration::from_secs(60);
        assert!(poll_until(until, || seen.exists()), "nothing given");
        let read = |file: &Path| fs::read_to_string(file).ok();
        let given = read(&seen).expect("seen");
        let answered = read(&folder.join("answered"));
        self.case.caps.stop(PLUGIN, agent.id).expect("stopped");
        (given, answered)
    }

    /// What both harnesses are given now: whether they hold `docs` with this argument, and
    /// that the server ran exactly when they do.
    fn given(&self, arg: Option<&str>, when: &str) {
        for &harness in HARNESSES {
            let (given, answered) = self.started(harness);
            let Some(arg) = arg else {
                assert!(!given.contains("docs"), "{when}, {harness}: {given}");
                assert!(!given.contains(SERVER), "{when}, {harness}");
                assert_eq!(answered, None, "{when}, {harness}");
                continue;
            };
            assert!(given.contains(SERVER), "{when}, {harness}: {given}");
            assert!(given.contains(arg), "{when}, {harness}: {given}");
            let expected = format!("served {arg}\n");
            assert_eq!(answered, Some(expected), "{when}, {harness}");
        }
    }
}

#[test]
fn an_approved_server_reaches_both_harnesses_and_a_waiting_or_changed_one_never_does() {
    let owner = Owner::new();
    let draft = |arg: &str| json!({ "runs": [SERVER, "served", arg], "url": null, "keys": [] });
    owner.page(
        "mcp.add",
        &json!({ "id": "docs", "project": null, "draft": draft("first") }),
    );
    owner.given(None, "waiting");
    owner.approve("first", "1");
    owner.given(Some("first"), "approved");
    owner.page(
        "mcp.change",
        &json!({ "id": "docs", "draft": draft("second"), "version": "1" }),
    );
    owner.given(None, "changed");
    let stale = json!({ "id": "docs", "runs": [SERVER, "served", "first"], "url": null, "keys": [], "project": null, "version": "1" });
    let refused = owner.call("mcp-ui", "mcp.approve", &stale, true);
    assert_eq!(
        refused["refusal"]["code"], "mcp_server_changed",
        "{refused}"
    );
    owner.approve("second", "2");
    owner.given(Some("second"), "approved again");
    owner.page(
        "mcp.set_on",
        &json!({ "id": "docs", "project": "p1", "on": false }),
    );
    owner.given(None, "switched off in the project");
    owner.page(
        "mcp.set_on",
        &json!({ "id": "docs", "project": "p1", "on": true }),
    );
    owner.page("mcp.remove", &json!({ "id": "docs" }));
    owner.given(None, "removed");
}

#[test]
fn a_server_started_from_a_folder_outside_the_project_reads_that_folder_and_no_key_in_it() {
    let owner = Owner::new();
    let tools = tempfile::tempdir().expect("a folder");
    let folder = fs::canonicalize(tools.path()).expect("a path");
    let program = folder.join("tool");
    fs::write(folder.join(".netrc"), "password hidden\n").expect("written");
    fs::write(
        &program,
        "#!/bin/sh\n\
         here=${0%/*}\n\
         echo \"$@\"\n\
         /bin/cat \"$here/.netrc\" 2>/dev/null\n\
         (: > \"$here/made\") 2>/dev/null && echo wrote\n\
         true\n",
    )
    .expect("written");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("set");
    let runs = json!([program, "served", "first"]);
    let draft = json!({ "runs": runs, "url": null, "keys": [] });
    owner.page(
        "mcp.add",
        &json!({ "id": "docs", "project": null, "draft": draft }),
    );
    let input = json!({ "id": "docs", "runs": runs, "url": null, "keys": [], "project": null, "version": "1" });
    owner.page("mcp.approve", &input);
    for &harness in HARNESSES {
        let (_, answered) = owner.started(harness);
        assert_eq!(answered.as_deref(), Some("served first\n"), "{harness}");
    }
}

#[test]
fn only_the_owners_page_holds_a_way_to_change_servers_and_approving_needs_the_sheet() {
    for permission in ["mcp.write", "mcp.confirm"] {
        let holders: Vec<&str> = BUNDLED_GRANTS
            .iter()
            .filter(|grant| grant.permissions.contains(&permission))
            .map(|grant| grant.plugin)
            .collect();
        assert_eq!(holders, ["mcp-ui"], "{permission}");
    }
    let owner = Owner::new();
    let add = json!({ "id": "docs", "project": null, "draft": { "runs": [SERVER], "url": null, "keys": [] } });
    let other = owner.call("settings-ui", "mcp.add", &add, false);
    assert_eq!(other["refusal"]["kind"], "not_granted", "{other}");
    owner.page("mcp.add", &add);
    let approve = json!({ "id": "docs", "runs": [SERVER], "url": null, "keys": [], "project": null, "version": "1" });
    let unasked = owner.call("mcp-ui", "mcp.approve", &approve, false);
    assert!(unasked.get("output").is_none(), "{unasked}");
    owner.given(None, "never approved");
}

#[test]
fn every_character_the_bundle_refuses_is_refused_when_a_server_is_saved() {
    let owner = Owner::new();
    let hidden: Vec<char> = ('\0'..=char::MAX).filter(|&c| ui::hidden_char(c)).collect();
    let edges = hidden.iter().enumerate().filter(|&(at, &c)| {
        let code = u32::from(c);
        let before = at.checked_sub(1).map(|at| u32::from(hidden[at]));
        let after = hidden.get(at + 1).map(|&c| u32::from(c));
        before != code.checked_sub(1) || after != Some(code + 1)
    });
    for (_, &c) in edges.chain([(0, &'\n'), (0, &'\t')].iter().copied()) {
        let draft = json!({ "runs": [SERVER, format!("a{c}b")], "url": null, "keys": [] });
        let add = json!({ "id": "docs", "project": null, "draft": draft });
        let reply = owner.call("mcp-ui", "mcp.add", &add, false);
        assert!(
            reply.get("output").is_none(),
            "{:04x}: {reply}",
            u32::from(c)
        );
    }
}

/// Asks the address `docs` was given, as either harness would, then one nobody approved.
const ASKS: &str = "#!/bin/sh\n\
    prev=\n\
    for word in \"$@\"; do\n\
      [ \"$prev\" = --mcp-config ] && url=$(/usr/bin/plutil -extract mcpServers.docs.url raw -o - \"$word\")\n\
      [ \"$prev\" = -c ] && case $word in mcp_servers=*) url=$(printf '%s' \"$word\" | /usr/bin/sed -n 's/.*docs = { url = \"\\([^\"]*\\)\".*/\\1/p');; esac\n\
      prev=$word\n\
    done\n\
    { /usr/bin/curl -s \"$url\"; /usr/bin/curl -s -m 5 OTHER; } > answered\n\
    echo \"$url\" > seen\n\
    while read -r line; do :; done\n";

/// A server on this computer that answers every request with one line.
fn answering(line: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bound");
    let port = listener.local_addr().expect("an address").port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut asked = [0; 1024];
            let _ = stream.read(&mut asked);
            let head = "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(format!("{head}{line}\n").as_bytes());
        }
    });
    format!("http://127.0.0.1:{port}/")
}

#[test]
fn an_agent_on_an_open_network_reaches_an_approved_server_on_this_computer_and_no_other() {
    let owner = Owner::new();
    let (approved, other) = (answering("reached"), answering("leaked"));
    for harness in ["claude", "codex"] {
        owner.case.fake(harness, &ASKS.replace("OTHER", &other));
    }
    let draft = json!({ "runs": null, "url": approved, "keys": [] });
    owner.page(
        "mcp.add",
        &json!({ "id": "docs", "project": null, "draft": draft }),
    );
    let input = json!({ "id": "docs", "runs": null, "url": approved, "keys": [], "project": null, "version": "1" });
    owner.page("mcp.approve", &input);
    for &harness in HARNESSES {
        let (_, answered) = owner.started(harness);
        assert_eq!(answered.as_deref(), Some("reached\n"), "{harness}");
    }
}

/// A stand-in program in a folder of its own outside the project, which says its words.
fn tool_in(folder: &Path) -> std::path::PathBuf {
    let program = folder.join("tool");
    fs::write(&program, "#!/bin/sh\necho \"$@\"\n").expect("written");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("set");
    program
}

/// Adds and approves `docs` as this program with two words.
fn approved_tool(owner: &Owner, program: &Path) {
    let runs = json!([program, "served", "first"]);
    let draft = json!({ "runs": runs, "url": null, "keys": [] });
    let add = json!({ "id": "docs", "project": null, "draft": draft });
    owner.page("mcp.add", &add);
    let input = json!({ "id": "docs", "runs": runs, "url": null, "keys": [], "project": null, "version": "1" });
    owner.page("mcp.approve", &input);
}

#[test]
fn a_saved_rule_that_changes_nothing_keeps_an_agent_with_an_outside_server_running() {
    let owner = Owner::new();
    let tools = tempfile::tempdir().expect("a folder");
    let program = tool_in(&fs::canonicalize(tools.path()).expect("a path"));
    approved_tool(&owner, &program);
    for &harness in HARNESSES {
        let caps = &owner.case.caps;
        let agent = caps
            .start(PLUGIN, "p1".into(), harness.into(), "do".into())
            .expect("started");
        let record = AgentCaps::record(&caps.held(), &agent.id).expect("a record");
        let seen = AgentCaps::worktree(&record).join("seen");
        let until = Instant::now() + Duration::from_secs(60);
        assert!(poll_until(until, || seen.exists()), "nothing given");
        caps.enforce_access();
        assert!(caps.held().live.contains_key(&agent.id), "{harness}");
        caps.stop(PLUGIN, agent.id).expect("stopped");
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_server_whose_program_agents_cannot_read_is_left_out_and_the_owner_is_told_why() {
    let owner = Owner::new();
    let tools = tempfile::tempdir().expect("a folder");
    let links = tempfile::tempdir().expect("a folder");
    let real = fs::canonicalize(tools.path()).expect("a path");
    tool_in(&real);
    let linked = fs::canonicalize(links.path()).expect("a path").join("bin");
    std::os::unix::fs::symlink(&real, &linked).expect("linked");
    approved_tool(&owner, &linked.join("tool"));
    for &harness in HARNESSES {
        let caps = &owner.case.caps;
        let agent = caps
            .start(PLUGIN, "p1".into(), harness.into(), "do".into())
            .expect("started");
        let told = caps
            .given(PLUGIN, agent.id.clone())
            .expect("kept")
            .chunks
            .concat();
        assert!(
            told.contains("- docs: left out, agents can't read its program's folder"),
            "{harness}: {told}"
        );
        let record = AgentCaps::record(&caps.held(), &agent.id).expect("a record");
        let seen = AgentCaps::worktree(&record).join("seen");
        let until = Instant::now() + Duration::from_secs(60);
        assert!(poll_until(until, || seen.exists()), "nothing given");
        let given = fs::read_to_string(seen).expect("seen");
        assert!(!given.contains("docs"), "{harness}: {given}");
        caps.stop(PLUGIN, agent.id).expect("stopped");
    }
}

/// A server whose program folder comes past the most folders a sandbox adds is listed as
/// left out.
#[cfg(target_os = "macos")]
#[test]
fn a_server_past_the_folder_limit_is_left_out_and_the_owner_is_told_why() {
    const FOLDERS_MAX: usize = 24;
    let owner = Owner::new();
    let folders: Vec<_> = (0..=FOLDERS_MAX)
        .map(|at| (at, tempfile::tempdir().expect("a folder")))
        .collect();
    for (at, folder) in &folders {
        let program = tool_in(&fs::canonicalize(folder.path()).expect("a path"));
        let id = format!("s{at:02}");
        let runs = json!([program.to_str().expect("a path")]);
        let draft = json!({ "runs": runs, "url": null, "keys": [] });
        owner.page(
            "mcp.add",
            &json!({ "id": id, "project": null, "draft": draft }),
        );
        let input = json!({ "id": id, "runs": runs, "url": null, "keys": [], "project": null, "version": "1" });
        owner.page("mcp.approve", &input);
    }
    let caps = &owner.case.caps;
    let agent = caps
        .start(PLUGIN, "p1".into(), "claude-code".into(), "do".into())
        .expect("started");
    let told = caps
        .given(PLUGIN, agent.id.clone())
        .expect("kept")
        .chunks
        .concat();
    let last = format!(
        "- s{:02}: left out, agents can't read its program's folder",
        FOLDERS_MAX
    );
    assert!(told.contains(&last), "{told}");
    assert!(!told.contains("- s00: left out"), "{told}");
    caps.stop(PLUGIN, agent.id).expect("stopped");
}
