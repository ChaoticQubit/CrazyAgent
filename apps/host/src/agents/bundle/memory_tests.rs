use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use sdk::generated::agents::Provide;
use serde_json::{Value, json};

use super::mcp_tests::{HARNESSES, Owner};
use crate::agents::AgentCaps;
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
