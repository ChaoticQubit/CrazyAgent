use std::fs;
#[cfg(target_os = "macos")]
use std::io::{BufRead, BufReader, Write as _};
#[cfg(target_os = "macos")]
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use sdk::generated::agents::Provide;
#[cfg(target_os = "macos")]
use sdk::launch::{Asked, Role};
use serde_json::{Value, json};

use super::mcp_tests::{HARNESSES, Owner};
use crate::agents::AgentCaps;
#[cfg(target_os = "macos")]
use crate::agents::channel::Channel;
#[cfg(target_os = "macos")]
use crate::agents::desk::Desk;
use crate::agents::desk::HostDesk;
use crate::agents::tests::PLUGIN;
use crate::daemon::dispatch::Dispatch;
use crate::gateway::bundled_grants;
use crate::poll_support::poll_until;
use crate::serving::Serving;
use crate::store;
use crate::switches::HostSwitches;

/// The instructions Claude Code was handed, kept as `seen`.
const CLAUDE: &str = "#!/bin/sh\n\
    prev=\n\
    : > seen.part\n\
    for word in \"$@\"; do\n\
      [ \"$prev\" = --append-system-prompt-file ] && /bin/cat \"$word\" > seen.part\n\
      prev=$word\n\
    done\n\
    /bin/mv seen.part seen\n\
    while read -r line; do :; done\n";

/// The same for Codex, whose instructions are one launch word.
const CODEX: &str = "#!/bin/sh\n\
    : > seen.part\n\
    for word in \"$@\"; do\n\
      case $word in developer_instructions=*) printf '%s' \"$word\" > seen.part;; esac\n\
    done\n\
    /bin/mv seen.part seen\n\
    while read -r line; do :; done\n";

const TITLE: &str = "Notes from the owner";

fn write(owner: &Owner, capability: &str, input: &Value) {
    let reply = owner.call("memory-ui", capability, input, false);
    assert!(reply.get("output").is_some(), "{capability}: {reply}");
}

/// What one new agent was handed, its line breaks as the harness reads them.
fn handed(owner: &Owner, harness: &str) -> String {
    let agent = owner
        .case
        .caps
        .start(PLUGIN, "p1".into(), harness.into(), "do".into())
        .expect("started");
    let record = AgentCaps::record(&owner.case.caps.held(), &agent.id).expect("a record");
    let seen = AgentCaps::worktree(&record).join("seen");
    let until = Instant::now() + Duration::from_secs(60);
    assert!(poll_until(until, || seen.exists()), "nothing handed over");
    let text = fs::read_to_string(&seen).expect("seen");
    owner.case.caps.stop(PLUGIN, agent.id).expect("stopped");
    text.replace("\\n", "\n")
}

fn restart(owner: &mut Owner) {
    let state_root = owner.case.state_root();
    let serving = Arc::new(Serving::new());
    let desk = HostDesk::new(state_root.clone(), Arc::clone(&serving));
    owner.case.caps = owner.case.restarted().with_desk(Arc::new(desk));
    let writer = store::open(&state_root).expect("the store");
    let switches = HostSwitches::load(&writer);
    owner.dispatch = Dispatch::new(state_root, bundled_grants(), switches, writer, serving);
}

/// Every file below a folder that holds the words.
fn holding(folder: &Path, words: &str, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            holding(&path, words, found);
        } else if fs::read(&path).is_ok_and(|bytes| {
            bytes
                .windows(words.len())
                .any(|part| part == words.as_bytes())
        }) {
            found.push(path);
        }
    }
}

#[test]
fn both_harnesses_are_handed_the_approved_notes_and_nothing_without_one() {
    let mut owner = Owner::with([CLAUDE, CODEX], |desk, _| desk);
    for &harness in HARNESSES {
        let text = handed(&owner, harness);
        assert!(!text.is_empty() && !text.contains(TITLE), "{harness}");
    }

    write(
        &owner,
        "memory.add",
        &json!({ "project": null, "text": "Reply briefly." }),
    );
    write(
        &owner,
        "memory.add",
        &json!({ "project": "p1", "text": "Use pnpm,\nnever npm." }),
    );
    write(
        &owner,
        "memory.add",
        &json!({ "project": "p2", "text": "Another project." }),
    );
    restart(&mut owner);
    let section = format!("## {TITLE}\n\n- Use pnpm,\n  never npm.\n- Reply briefly.\n");
    for &harness in HARNESSES {
        let text = handed(&owner, harness);
        assert!(text.contains(&section), "{harness}: {text}");
        assert!(!text.contains("Another project."), "{harness}");
    }

    let mut found = Vec::new();
    holding(&owner.case.state_root(), "never npm", &mut found);
    assert!(!found.is_empty());
    for path in &found {
        let name = path.strip_prefix(owner.case.state_root()).expect("inside");
        let kept = name.starts_with("agent-given")
            || name.to_string_lossy().contains(".sqlite")
            || name.to_string_lossy().contains(".db");
        assert!(kept, "the note is also in {}", name.display());
    }
}

#[test]
fn a_note_is_refused_exactly_when_the_bundle_would_refuse_its_text() {
    let owner = Owner::with([CLAUDE, CODEX], |desk, _| desk);
    let hidden: Vec<char> = ('\0'..=char::MAX)
        .filter(|&c| c != '\n' && c != '\t' && ui::hidden_char(c))
        .collect();
    let edges = hidden.iter().enumerate().filter(|&(at, &c)| {
        let code = u32::from(c);
        let before = at.checked_sub(1).map(|at| u32::from(hidden[at]));
        let after = hidden.get(at + 1).map(|&c| u32::from(c));
        before != code.checked_sub(1) || after != Some(code + 1)
    });
    let edged = edges.map(|(_, &c)| format!("a{c}b"));
    let emoji = [
        "Mind the \u{26a0}\u{fe0f} sign",
        "\u{1f468}\u{200d}\u{1f4bb} works here",
        "\u{1f3f3}\u{fe0f}\u{200d}\u{1f308}",
        "\u{26a0}\u{fe0f}\u{fe0f}",
        "a\u{fe0f}",
        "\u{1f468}\u{200d}b",
        "a\u{200d}\u{1f4bb}",
    ];
    for text in edged.chain(emoji.map(str::to_owned)) {
        let add = json!({ "project": null, "text": text });
        let reply = owner.call("memory-ui", "memory.add", &add, false);
        assert_eq!(
            reply.get("output").is_none(),
            ui::hidden_text(&text),
            "{}: {reply}",
            text.escape_unicode()
        );
    }
}

/// One agent's end of its tool channel.
#[cfg(target_os = "macos")]
struct Peer(BufReader<UnixStream>, u64);

#[cfg(target_os = "macos")]
impl Peer {
    fn open(channel: &Channel) -> Self {
        let stream = UnixStream::connect(channel.socket()).expect("connects");
        let wait = Some(Duration::from_secs(30));
        stream.set_read_timeout(wait).expect("a timeout");
        let mut peer = Self(BufReader::new(stream), 0);
        peer.write(channel.token());
        peer
    }

    fn write(&mut self, line: &str) {
        let written = self.0.get_mut().write_all(format!("{line}\n").as_bytes());
        written.expect("written");
    }

    /// Calls one tool. Output: its text and whether it is an error.
    fn call(&mut self, name: &str, arguments: Value) -> (String, bool) {
        self.1 += 1;
        let params = json!({ "name": name, "arguments": arguments });
        let call = json!({"jsonrpc":"2.0","id":self.1,"method":"tools/call","params":params});
        self.write(&call.to_string());
        let mut line = String::new();
        self.0.read_line(&mut line).expect("a reply");
        let reply: Value = serde_json::from_str(&line).expect("json");
        let result = &reply["result"];
        let text = result["content"][0]["text"].as_str();
        (
            text.unwrap_or_else(|| panic!("{reply}")).to_owned(),
            result["isError"].as_bool().expect("a flag"),
        )
    }

    fn data(&mut self, name: &str, arguments: Value) -> Value {
        let (text, refused) = self.call(name, arguments);
        assert!(!refused, "{text}");
        serde_json::from_str(&text).expect("data")
    }
}

#[cfg(target_os = "macos")]
fn sections(desk: &dyn Desk, project: &str) -> Vec<String> {
    let asked = Asked {
        project,
        harness: "codex",
        role: Role::Agent,
    };
    let bundle = desk.bundle(&asked).expect("a bundle");
    bundle.sections.into_iter().map(|part| part.text).collect()
}

#[cfg(target_os = "macos")]
fn titles(desk: &dyn Desk, project: &str) -> Vec<String> {
    let asked = Asked {
        project,
        harness: "codex",
        role: Role::Agent,
    };
    let bundle = desk.bundle(&asked).expect("a bundle");
    bundle.sections.into_iter().map(|part| part.title).collect()
}

/// A desk and the owner's pages over one host's state.
#[cfg(target_os = "macos")]
fn desk_and_owner() -> (Owner, Arc<dyn Desk>) {
    let mut owner = Owner::with([CLAUDE, CODEX], |desk, _| desk);
    let state_root = owner.case.state_root();
    let serving = Arc::new(Serving::new());
    let desk = HostDesk::new(state_root.clone(), Arc::clone(&serving));
    let mut writer = store::open(&state_root).expect("the store");
    stored(&mut writer, &["p1", "p2"]);
    let switches = HostSwitches::load(&writer);
    owner.dispatch = Dispatch::new(state_root, bundled_grants(), switches, writer, serving);
    (owner, Arc::new(desk))
}

/// Gives the store a record of each project, as the projects plugin keeps one.
#[cfg(target_os = "macos")]
fn stored(db: &mut rusqlite::Connection, projects: &[&str]) {
    let tx = db.transaction().expect("a write");
    {
        let log = crate::serving::writing(&tx, &Arc::new(Serving::new()));
        let storage = crate::sdk_storage::StorageCaps::new(&log, 1);
        for id in projects {
            let key = crazyagent_plugin_projects::head_key(id).expect("a project id");
            let mut record = vec![1, u8::try_from(id.len()).expect("a short id")];
            record.extend_from_slice(id.as_bytes());
            record.extend_from_slice(&[4, 0]);
            record.extend_from_slice(b"demo");
            record.extend_from_slice(&[0, 0]);
            sdk::generated::storage::Provide::put(&storage, "projects", key, record)
                .expect("the project");
        }
    }
    tx.commit().expect("committed");
}

#[cfg(target_os = "macos")]
fn notes_of(owner: &Owner, project: &str) -> Vec<Value> {
    let read = json!({ "project": project, "search": null, "after": null });
    let reply = owner.call("memory-ui", "memory.notes", &read, false);
    reply["output"]["notes"].as_array().expect("notes").clone()
}

#[cfg(target_os = "macos")]
#[test]
fn a_suggested_note_waits_for_the_owner_and_only_then_reaches_agents() {
    let (owner, desk) = desk_and_owner();
    let from = "Codex: fix the build";
    let channel = Channel::open(Arc::clone(&desk), "ag-1", "p1", from, true).expect("a channel");
    let mut peer = Peer::open(&channel);

    for named in ["project", "agent", "state"] {
        let mut arguments = json!({ "text": "Use short names." });
        arguments[named] = json!("p2");
        let (words, refused) = peer.call("remember", arguments);
        assert!(
            refused && words.starts_with("Not saved"),
            "{named}: {words}"
        );
    }
    let kept = peer.data("remember", json!({ "text": "Use short names." }));
    assert_eq!(kept, json!({ "status": "waiting", "for": "this project" }));
    let none = json!({ "notes": [], "left_out": 0 });
    assert_eq!(peer.data("recall", json!({})), none);
    assert!(sections(desk.as_ref(), "p1").is_empty());

    let notes = notes_of(&owner, "p1");
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0]["state"], "waiting");
    assert_eq!(notes[0]["project"], "p1");
    assert_eq!(notes[0]["from"], from);

    let approve = json!({ "id": notes[0]["id"], "shown": "Use short names.", "text": null });
    write(&owner, "memory.approve", &approve);
    let found = json!({ "text": "Use short names.", "read_by_owner": true });
    let found = json!({ "notes": [found], "left_out": 0 });
    assert_eq!(peer.data("recall", json!({ "query": "short" })), found);
    assert_eq!(sections(desk.as_ref(), "p1"), ["- Use short names."]);

    let other = Channel::open(Arc::clone(&desk), "ag-2", "p2", "Codex", true).expect("a channel");
    assert_eq!(Peer::open(&other).data("recall", json!({})), none);
}

#[cfg(target_os = "macos")]
#[test]
fn an_agent_saves_directly_only_while_the_owner_chose_that() {
    let (owner, desk) = desk_and_owner();
    let channel = Channel::open(Arc::clone(&desk), "ag-1", "p1", "Codex", true).expect("a channel");
    let mut peer = Peer::open(&channel);
    let chosen = json!({ "settings": { "ask_first": false, "this_project_only": false } });
    write(&owner, "memory.save_settings", &chosen);
    let kept = peer.data(
        "remember",
        json!({ "text": "Saved.", "for_every_project": true }),
    );
    assert_eq!(kept, json!({ "status": "saved", "for": "every project" }));
    assert_eq!(sections(desk.as_ref(), "p2"), ["- Saved."]);
    assert_eq!(
        titles(desk.as_ref(), "p2"),
        ["Notes saved by agents, not checked by the owner"]
    );

    let chosen = json!({ "settings": { "ask_first": true, "this_project_only": true } });
    write(&owner, "memory.save_settings", &chosen);
    let kept = peer.data(
        "remember",
        json!({ "text": "Waits.", "for_every_project": true }),
    );
    assert_eq!(kept, json!({ "status": "waiting", "for": "this project" }));
    assert_eq!(sections(desk.as_ref(), "p1"), ["- Saved."]);
}

#[cfg(target_os = "macos")]
#[test]
fn a_project_the_store_no_longer_lists_takes_no_note() {
    let (_owner, desk) = desk_and_owner();
    assert!(desk.remember("p1", "Codex", false, "Listed.").is_ok());
    let gone = desk.remember("p9", "Codex", false, "Late.");
    assert!(gone.is_err(), "a note was kept for a removed project");
    assert_eq!(desk.recall("p9", "").expect("searched").notes.len(), 0);
}
