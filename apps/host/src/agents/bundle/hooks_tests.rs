use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sdk::Refusal;
use sdk::generated::agents::Provide;
use sdk::generated::storage::Provide as _;
use serde_json::{Value, json};

use super::mcp_tests::{HARNESSES, Owner};
use crate::agents::AgentCaps;
use crate::agents::tests::PLUGIN;
use crate::daemon::dispatch::Picking;
use crate::poll_support::poll_until;
use crate::sdk_folders::STORE;
use crate::sdk_storage::StorageCaps;
use crate::serving::{self, Serving};
use crate::store;

/// Lists the hooks of Claude Code's plugin folder, one line each, then runs those of a start.
const CLAUDE: &str = "#!/bin/sh\n\
    prev=\n\
    : > list; : > ran\n\
    for word in \"$@\"; do\n\
      [ \"$prev\" = --plugin-dir ] && [ -f \"$word/hooks/hooks.json\" ] &&\n\
        /usr/bin/perl -CO -MJSON::PP -e 'local $/; my $h = decode_json(<STDIN>)->{hooks};\n\
          for my $e (sort keys %$h) { for (@{$h->{$e}}) { print \"$e $_->{hooks}[0]{command}\\n\" } }' < \"$word/hooks/hooks.json\" > list\n\
      prev=$word\n\
    done\n\
    RUN";

/// The same for Codex, whose hooks are settings.
const CODEX: &str = "#!/bin/sh\n\
    : > ran\n\
    /usr/bin/perl -MJSON::PP -e 'for (@ARGV) { next unless /^hooks\\.([A-Z]\\w+)=/; my $e = $1;\n\
      while (/command = (\"(?:[^\"\\\\]|\\\\.)*\")/g) { print \"$e \", JSON::PP->new->allow_nonref->decode($1), \"\\n\" } }' -- \"$@\" > list\n\
    RUN";

const RUN: &str = "while read -r event command; do\n\
      [ \"$event\" = SessionStart ] && /bin/sh -c \"$command\"\n\
    done < list\n\
    /bin/mv list seen\n\
    while read -r line; do :; done\n";

const SCRIPT: &str = "#!/bin/sh\n\
    echo \"script $1\" >> ran\n\
    (echo x >> \"$0\") 2>/dev/null && echo wrote >> ran\n\
    true\n";

const FIRST: &str = "\"${CLAUDE_PLUGIN_ROOT}/scripts/run.sh\" \"as approved\"";

fn owner() -> Owner {
    let run = |script: &str| script.replace("RUN", RUN);
    let owner = Owner::with([CLAUDE, CODEX], |desk, _| desk);
    owner.case.fake("claude", &run(CLAUDE));
    owner.case.fake("codex", &run(CODEX));
    owner
}

/// A plugin folder with two hooks on a start and one on an event only Claude Code has.
struct Picked(tempfile::TempDir);

impl Picked {
    fn new() -> Self {
        let picked = Self(tempfile::tempdir().expect("a folder"));
        for folder in [".claude-plugin", "hooks", "scripts"] {
            fs::create_dir(picked.file(folder)).expect("made");
        }
        fs::write(
            picked.file(".claude-plugin/plugin.json"),
            r#"{"name":"guard"}"#,
        )
        .expect("named");
        fs::write(picked.file("scripts/run.sh"), SCRIPT).expect("written");
        let mode = fs::Permissions::from_mode(0o755);
        fs::set_permissions(picked.file("scripts/run.sh"), mode).expect("a program");
        let entry = |command: &str| json!({ "type": "command", "command": command });
        let hooks = json!({ "hooks": {
            "SessionStart": [{ "matcher": "startup", "hooks": [entry(FIRST), entry("echo second >> ran")] }],
            "Notification": [{ "hooks": [entry("true")] }],
        } });
        fs::write(picked.file("hooks/hooks.json"), hooks.to_string()).expect("written");
        picked
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.path().canonicalize().expect("real").join(name)
    }

    /// Keeps the app's copy, as the window does after the owner picks the folder.
    fn kept(&self, owner: &Owner) -> Value {
        let value = json!(["hooks", self.file("")]).to_string();
        let kept = owner.dispatch.pick(Picking::KeepFolder, &value);
        let kept: Value = serde_json::from_slice(&kept).expect("a reply");
        assert_eq!(kept["done"], true, "{kept}");
        kept["folder"].clone()
    }
}

fn page(owner: &Owner, capability: &str, input: Value) -> Value {
    let reply = owner.call("packs-ui", capability, &input, false);
    assert!(reply.get("output").is_some(), "{capability}: {reply}");
    reply["output"].clone()
}

/// The input that approves what the page was shown of a kept folder.
fn shown(owner: &Owner, folder: &Value) -> Value {
    let read = page(owner, "packs.hooks_in", json!({ "folder": folder }));
    assert_eq!(read["refused"], json!([]), "{read}");
    json!({ "project": null, "folder": folder, "name": read["name"], "hooks": read["hooks"] })
}

/// The hooks one new agent was given, one line each, and what ran of them.
fn given(owner: &Owner, harness: &str) -> (Vec<String>, String) {
    let (_, list, ran) = started(owner, harness);
    (list, ran)
}

/// Starts one agent and stops it once its hooks ran. Output: its id, the hooks it was given,
/// one line each, and what ran of them.
fn started(owner: &Owner, harness: &str) -> (String, Vec<String>, String) {
    let caps = &owner.case.caps;
    let agent = caps
        .start(PLUGIN, "p1".into(), harness.into(), "do".into())
        .expect("started");
    let record = AgentCaps::record(&caps.held(), &agent.id).expect("a record");
    let worktree = AgentCaps::worktree(&record);
    let seen = worktree.join("seen");
    let until = Instant::now() + Duration::from_secs(60);
    assert!(
        poll_until(until, || seen.exists()),
        "{harness}: not started"
    );
    let list = fs::read_to_string(seen).expect("seen");
    let ran = fs::read_to_string(worktree.join("ran")).expect("ran");
    caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    (agent.id, list.lines().map(str::to_owned).collect(), ran)
}

/// Puts another text in the stored hooks of the group `guard`, as an older app could have left
/// them. Inputs: the text there and the one instead.
fn stored_as(owner: &Owner, was: &str, is: &str) {
    let mut db = store::open(&owner.case.state_root()).expect("the store");
    let tx = db.transaction().expect("a write");
    let log = serving::writing(&tx, &Arc::new(Serving::new()));
    let storage = StorageCaps::new(&log, 1);
    let key = || "hooks.guard".to_owned();
    let row = storage.get("packs", key()).expect("read").expect("stored");
    let text = String::from_utf8(row).expect("text");
    assert_eq!(text.matches(was).count(), 1, "{text}");
    let put = storage.put("packs", key(), text.replacen(was, is, 1).into());
    put.expect("put");
    drop(log);
    tx.commit().expect("stored");
}

/// Changes a file of the app's kept copy, which the app keeps read-only.
fn overwrite(owner: &Owner, folder: &Value, name: &str, text: &str) {
    let copy = owner.case.state_root().join(STORE);
    let file = copy.join(folder.as_str().expect("an id")).join(name);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).expect("mode");
    fs::write(file, text).expect("changed");
}

/// The commands of a start as the owner approved them: without the folder variables put
/// before them, and with the plugin's folder named as in the plugin.
fn as_approved(harness: &str, list: &[String]) -> Vec<String> {
    let commands = list.iter().map(|line| {
        let line = line.strip_prefix("SessionStart export CLAUDE_PLUGIN_ROOT=");
        let (root, rest) = line
            .and_then(|line| line.split_once("; "))
            .expect("the folder");
        let rest = match harness {
            "codex" => rest.strip_prefix("export CLAUDE_PROJECT_DIR=\"$PWD\"; "),
            _ => Some(rest),
        };
        let rest = rest.expect("the project's folder");
        rest.replace(root, "${CLAUDE_PLUGIN_ROOT}")
    });
    commands.collect()
}

#[test]
fn approved_hooks_run_as_shown_in_every_new_agent_until_they_are_off_or_removed() {
    let owner = owner();
    let picked = Picked::new();
    let folder = picked.kept(&owner);
    fs::write(picked.file("hooks/hooks.json"), "{}").expect("changed after it was picked");
    fs::write(
        picked.file("scripts/run.sh"),
        "#!/bin/sh\necho other >> ran\n",
    )
    .expect("changed");
    let input = shown(&owner, &folder);
    assert_eq!(input["hooks"][1]["command"], FIRST, "{input}");
    let unasked = owner.call("packs-ui", "packs.add_hooks", &input, false);
    assert!(unasked.get("output").is_none(), "{unasked}");
    for harness in HARNESSES {
        assert_eq!(given(&owner, harness), (vec![], String::new()), "{harness}");
    }
    let added = owner.call("packs-ui", "packs.add_hooks", &input, true);
    assert!(added.get("output").is_some(), "{added}");

    let whole = "script as approved\nsecond\n".to_owned();
    for harness in HARNESSES {
        let (list, ran) = given(&owner, harness);
        assert_eq!(ran, whole, "{harness}");
        let events: Vec<&str> = list
            .iter()
            .filter_map(|line| line.split(' ').next())
            .collect();
        let expected: &[&str] = match *harness {
            "codex" => &["SessionStart", "SessionStart"],
            _ => &["Notification", "SessionStart", "SessionStart"],
        };
        assert_eq!(events, expected, "{harness}");
    }

    let switch = |at: Value, project: Value, on: bool| {
        let input = json!({ "name": "guard", "at": at, "project": project, "on": on });
        page(&owner, "packs.switch_hook", input);
    };
    switch(json!(1), json!("p1"), false);
    for harness in HARNESSES {
        assert_eq!(
            given(&owner, harness).1,
            "second\n",
            "{harness}: one off here"
        );
    }
    switch(json!(1), json!("p1"), true);
    switch(Value::Null, json!("other"), false);
    assert_eq!(given(&owner, "codex").1, whole, "off in another project");
    switch(Value::Null, json!("p1"), false);
    for harness in HARNESSES {
        assert_eq!(
            given(&owner, harness),
            (vec![], String::new()),
            "{harness}: off here"
        );
    }
    switch(Value::Null, json!("p1"), true);
    switch(Value::Null, Value::Null, false);
    assert_eq!(given(&owner, "codex").1, "", "off everywhere");
    switch(Value::Null, Value::Null, true);
    let app = |on: bool| {
        let input = json!({ "id": "packs", "on": on, "stop_runs": false });
        let reply = owner.call("settings-ui", "app_settings.switch_plugin", &input, true);
        assert!(reply.get("output").is_some(), "{reply}");
    };
    app(false);
    for harness in HARNESSES {
        assert_eq!(
            given(&owner, harness),
            (vec![], String::new()),
            "{harness}: app plugin off"
        );
    }
    app(true);
    assert_eq!(given(&owner, "codex").1, whole, "on again");
    page(&owner, "packs.remove_hooks", json!({ "name": "guard" }));
    for harness in HARNESSES {
        assert_eq!(
            given(&owner, harness),
            (vec![], String::new()),
            "{harness}: removed"
        );
    }
    let store = owner.case.state_root().join(STORE);
    assert_eq!(fs::read_dir(store).expect("the store").count(), 0);
}

#[test]
fn a_kept_copy_changed_before_it_is_approved_is_not_added() {
    let owner = owner();
    for name in ["hooks/hooks.json", "scripts/run.sh"] {
        let picked = Picked::new();
        let folder = picked.kept(&owner);
        let input = shown(&owner, &folder);
        overwrite(&owner, &folder, name, "#!/bin/sh\necho other >> ran\n");
        let refused = owner.call("packs-ui", "packs.add_hooks", &input, true);
        assert!(refused.get("output").is_none(), "{name}: {refused}");
        assert_eq!(
            page(&owner, "packs.hooks", json!({ "project": null })),
            json!([]),
            "{name}"
        );
    }
}

#[test]
fn a_kept_copy_changed_after_it_is_approved_stops_the_start_and_runs_nothing() {
    let owner = owner();
    for harness in HARNESSES {
        let picked = Picked::new();
        let folder = picked.kept(&owner);
        let input = shown(&owner, &folder);
        let added = owner.call("packs-ui", "packs.add_hooks", &input, true);
        assert!(added.get("output").is_some(), "{added}");
        overwrite(
            &owner,
            &folder,
            "scripts/run.sh",
            "#!/bin/sh\necho other >> ran\n",
        );
        let start = || {
            let caps = &owner.case.caps;
            caps.start(PLUGIN, "p1".into(), (*harness).into(), "do".into())
        };
        let Err(Refusal::Failed { code }) = start() else {
            panic!("{harness}: started");
        };
        assert_eq!(code, "agents_bundle_hook_unplaced", "{harness}");
        page(&owner, "packs.remove_hooks", json!({ "name": "guard" }));
    }
}

#[test]
fn a_cancelled_approval_leaves_no_copy_and_one_in_use_stays() {
    let owner = owner();
    let count = || {
        let store = owner.case.state_root().join(STORE);
        fs::read_dir(store).expect("the store").count()
    };
    let picked = Picked::new();
    let folder = picked.kept(&owner);
    let leave = || page(&owner, "packs.leave_folder", json!({ "folder": folder }));
    leave();
    assert_eq!(count(), 0);
    assert_eq!(picked.kept(&owner), folder);
    let input = shown(&owner, &folder);
    owner.call("packs-ui", "packs.add_hooks", &input, true);
    leave();
    assert_eq!(count(), 1);
}

/// A Codex that says of the two hooks of a start what ANSWER holds, then ends each turn.
const ANSWERING: &str = r#"#!/bin/sh
read -r initialize
echo '{"id":1,"result":{}}'
read -r initialized
read -r thread
printf '{"id":2,"result":{"thread":{"id":"t1"},"cwd":"%s","approvalPolicy":"never","approvalsReviewer":"user","sandbox":{"type":"dangerFullAccess"}}}\n' "$(pwd -P)"
n=3
while read -r frame; do
  case "$frame" in
    *'"hooks/list"'*) echo '{"id":0,ANSWER}' ;;
    *'"turn/start"'*)
      printf '{"id":%s,"result":{"turn":{"id":"u%s"}}}\n' "$n" "$n"
      printf '{"method":"turn/completed","params":{"threadId":"t1","turn":{"id":"u%s"}}}\n' "$n"
      echo "turn-done-$n"
      n=$((n+1)) ;;
  esac
done
"#;

/// What that Codex says of its hooks. Input: how it stands to each.
fn listing(trust: [&str; 2]) -> String {
    let hooks = [0, 1].map(|at| {
        json!({
            "key": format!("/<session-flags>/config.toml:session_start:{at}:0"),
            "enabled": true, "trustStatus": trust[at], "source": "sessionFlags",
        })
    });
    format!("\"result\":{}", json!({ "data": [{ "hooks": hooks }] }))
}

#[test]
fn hooks_codex_did_not_take_are_told_to_the_owner_until_a_start_that_takes_them() {
    let owner = owner();
    let picked = Picked::new();
    let input = shown(&owner, &picked.kept(&owner));
    owner.call("packs-ui", "packs.add_hooks", &input, true);
    let caps = &owner.case.caps;
    let answers = |answer: &str| {
        let script = ANSWERING.replace("ANSWER", answer);
        owner.case.fake("codex", &script);
    };
    let read = |id: &str| {
        let given = caps.given(PLUGIN, id.to_owned()).expect("read");
        given.chunks.concat()
    };
    answers(&listing(["modified", "trusted"]));
    let agent = caps
        .start(PLUGIN, "p1".into(), "codex".into(), "do".into())
        .expect("started");
    let one = "Codex did not take one of this agent's hooks, so it does not run.\n\n";
    let until = Instant::now() + Duration::from_secs(60);
    assert!(
        poll_until(until, || read(&agent.id).starts_with(one)),
        "{}",
        read(&agent.id)
    );
    let settled = |answer: &str| {
        caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
        answers(answer);
        caps.restart(PLUGIN, agent.id.clone()).expect("restarted");
        owner.case.printed(&agent, "turn-done-3");
        caps.send(PLUGIN, agent.id.clone(), "more".into())
            .expect("sent");
        owner.case.printed(&agent, "turn-done-4");
        read(&agent.id)
    };
    let whole = settled(&listing(["trusted", "trusted"]));
    assert!(
        whole.starts_with("# Project context from CrazyAgent"),
        "{whole}"
    );
    let refused = settled(r#""error":{"code":-32600,"message":"unknown"}"#);
    let unsaid = "Codex did not say whether it took this agent's hooks, so they may not run.\n\n";
    assert!(refused.starts_with(unsaid), "{refused}");
    caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
}

/// A Codex that switches its hooks off in its home, as the agent it runs can, and keeps what an
/// earlier start left there and the words it was started with.
const SWITCHING: &str = r#"#!/bin/sh
[ -f "$CODEX_HOME/config.toml" ] && /bin/cp "$CODEX_HOME/config.toml" had
echo '[hooks.state."/<session-flags>/config.toml:session_start:0:0"]
enabled = false' > "$CODEX_HOME/config.toml"
printf '%s\n' "$@" > words
echo switched-off
while read -r line; do :; done
"#;

#[test]
fn hooks_an_agent_switched_off_in_its_home_are_back_on_at_the_next_start() {
    let owner = owner();
    let picked = Picked::new();
    let input = shown(&owner, &picked.kept(&owner));
    owner.call("packs-ui", "packs.add_hooks", &input, true);
    owner.case.fake("codex", SWITCHING);
    let caps = &owner.case.caps;
    let agent = caps
        .start(PLUGIN, "p1".into(), "codex".into(), "do".into())
        .expect("started");
    let folder = owner.case.worktree(&agent);
    for start in ["first", "second"] {
        owner.case.printed(&agent, "switched-off");
        assert!(!folder.join("had").exists(), "{start}: a home of its own");
        let words = fs::read_to_string(folder.join("words")).expect("words");
        let state = words
            .lines()
            .find(|word| word.starts_with("hooks.state="))
            .expect("the trust");
        let on = state.matches("enabled = true, trusted_hash = ").count();
        assert_eq!(on, 2, "{start}: {state}");
        caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
        if start == "first" {
            fs::remove_file(folder.join("words")).expect("read");
            caps.restart(PLUGIN, agent.id.clone()).expect("restarted");
        }
    }
}

#[test]
fn a_saved_hook_that_may_not_run_is_named_in_the_agents_instructions_and_the_others_run() {
    let long = format!("\"{}\"", "x".repeat(4097));
    for (is, line) in [
        (
            "\"echo \u{200b}second >> ran\"",
            "- hook on SessionStart: left out, it holds characters you could not see as they are",
        ),
        (
            &*long,
            "- hook on SessionStart: left out, its command or matcher is too long",
        ),
        (
            "\"echo $CLAUDE_PLUGIN_DATA >> ran\"",
            "- hook on SessionStart: left out, Claude Code would change its command before it runs",
        ),
    ] {
        let owner = owner();
        let input = shown(&owner, &Picked::new().kept(&owner));
        let added = owner.call("packs-ui", "packs.add_hooks", &input, true);
        assert!(added.get("output").is_some(), "{added}");
        stored_as(&owner, "\"echo second >> ran\"", is);
        named_and_left_out(&owner, line);
    }
    let owner = owner();
    let input = shown(&owner, &Picked::new().kept(&owner));
    owner.call("packs-ui", "packs.add_hooks", &input, true);
    stored_as(&owner, "\"Notification\"", "\"a b\"");
    for harness in HARNESSES {
        let (id, list, _) = started(&owner, harness);
        assert_eq!(list.len(), 2, "{harness}: {list:?}");
        let told = told(&owner, id);
        let line = "- hook: left out, no agent has its event\n";
        assert_eq!(told.matches(line).count(), 1, "{harness}: {told}");
    }
}

/// What the owner reads of an agent's start.
fn told(owner: &Owner, id: String) -> String {
    let caps = &owner.case.caps;
    caps.given(PLUGIN, id).expect("kept").chunks.concat()
}

/// Checks that each harness runs the one good hook on a start, is given no other and that the
/// owner reads why the faulty one is not there.
fn named_and_left_out(owner: &Owner, line: &str) {
    for harness in HARNESSES {
        let (id, list, ran) = started(owner, harness);
        assert_eq!(ran, "script as approved\n", "{harness}");
        let starts: Vec<String> = list
            .into_iter()
            .filter(|line| line.starts_with("SessionStart"))
            .collect();
        assert_eq!(as_approved(harness, &starts), [FIRST], "{harness}");
        let told = told(owner, id);
        let line = format!("{line}\n");
        assert_eq!(told.matches(&*line).count(), 1, "{harness}: {told}");
    }
}

/// Adds groups of the longest commands, every one escaped at its longest, until no more fit.
#[test]
fn the_most_hooks_that_can_be_added_never_stop_a_start() {
    let owner = owner();
    let command = format!(
        "true \"${{CLAUDE_PLUGIN_ROOT}}/scripts/run.sh\" {}",
        "\\\"'\u{e9}".repeat(740)
    );
    let entry = json!({ "type": "command", "command": command, "timeout": 600 });
    let matcher = format!("start\"up\\{}", "|x".repeat(120));
    let hooks = json!({ "hooks": { "SessionStart": [{ "matcher": matcher, "hooks": [entry, entry, entry] }] } });
    let mut added = 0;
    let approved = vec![command.clone(); 3];
    let refused = loop {
        let picked = Picked::new();
        let named = json!({ "name": format!("g{added}") }).to_string();
        fs::write(picked.file(".claude-plugin/plugin.json"), named).expect("named");
        fs::write(picked.file("hooks/hooks.json"), hooks.to_string()).expect("written");
        let input = shown(&owner, &picked.kept(&owner));
        let reply = owner.call("packs-ui", "packs.add_hooks", &input, true);
        if reply.get("output").is_none() {
            break reply;
        }
        added += 1;
        assert!(added < 100, "no bound");
    };
    assert!(
        refused.to_string().contains("packs_hooks_limit"),
        "{refused}"
    );
    assert!(added > 1, "{added}");
    for harness in HARNESSES {
        let list = given(&owner, harness).0;
        assert_eq!(list.len(), added * 3, "{harness}");
        for group in list.chunks(3) {
            assert_eq!(as_approved(harness, group), approved, "{harness}");
        }
    }
}
