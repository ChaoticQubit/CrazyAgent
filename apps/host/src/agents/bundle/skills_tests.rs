use std::fs;
use std::time::{Duration, Instant};

use crate::daemon::dispatch::Picking;
use sdk::generated::agents::Provide;
use serde_json::{Value, json};

use super::mcp_tests::{HARNESSES, Owner};
use crate::agents::AgentCaps;
use crate::agents::tests::PLUGIN;
use crate::poll_support::poll_until;
use crate::sdk_folders::STORE;

/// Keeps every skill Claude Code's plugin folders hold as `seen`, after trying to write to
/// the app's kept copy.
const CLAUDE: &str = "#!/bin/sh\n\
    prev=\n\
    : > seen.part\n\
    for word in \"$@\"; do\n\
      [ \"$prev\" = --plugin-dir ] && for file in \"$word\"/skills/*/SKILL.md; do\n\
        [ -f \"$file\" ] && /bin/cat \"$file\" >> seen.part\n\
      done\n\
      prev=$word\n\
    done\n\
    for file in \"STORE\"/*/SKILL.md; do\n\
      (/bin/chmod u+w \"$file\" && echo changed >> \"$file\") 2>/dev/null && echo wrote >> seen.part\n\
    done\n\
    /bin/mv seen.part seen\n\
    while read -r line; do :; done\n";

/// The same for Codex, whose skills are in its own home.
const CODEX: &str = "#!/bin/sh\n\
    : > seen.part\n\
    for file in \"$CODEX_HOME\"/skills/*/SKILL.md; do\n\
      [ -f \"$file\" ] && /bin/cat \"$file\" >> seen.part\n\
    done\n\
    for file in \"STORE\"/*/SKILL.md; do\n\
      (/bin/chmod u+w \"$file\" && echo changed >> \"$file\") 2>/dev/null && echo wrote >> seen.part\n\
    done\n\
    /bin/mv seen.part seen\n\
    while read -r line; do :; done\n";

/// A host whose stand-in harnesses keep the skills they are given.
pub(super) fn owner() -> Owner {
    let owner = Owner::with([CLAUDE, CODEX], |desk, _| desk);
    let store = owner.case.state_root().join(STORE);
    let store = store.to_str().expect("text");
    for (name, script) in [("claude", CLAUDE), ("codex", CODEX)] {
        owner.case.fake(name, &script.replace("STORE", store));
    }
    owner
}

/// What one agent started in the project was given. Inputs: the host and the harness.
pub(super) fn given(owner: &Owner, harness: &str) -> String {
    let caps = &owner.case.caps;
    let agent = caps
        .start(PLUGIN, "p1".into(), harness.into(), "do".into())
        .expect("started");
    let record = AgentCaps::record(&caps.held(), &agent.id).expect("a record");
    let seen = AgentCaps::worktree(&record).join("seen");
    let until = Instant::now() + Duration::from_secs(60);
    assert!(poll_until(until, || seen.exists()), "nothing given");
    let text = fs::read_to_string(&seen).expect("seen");
    fs::remove_file(seen).expect("taken");
    caps.stop(PLUGIN, agent.id).expect("stopped");
    text
}

fn page(owner: &Owner, capability: &str, input: Value) -> Value {
    let reply = owner.call("packs-ui", capability, &input, false);
    assert!(reply.get("output").is_some(), "{capability}: {reply}");
    reply["output"].clone()
}

#[test]
fn a_skill_the_owner_adds_reaches_both_harnesses_until_it_is_off_or_removed() {
    let owner = owner();
    let store = owner.case.state_root().join(STORE);
    let picked = tempfile::tempdir().expect("a folder");
    let source = picked.path().canonicalize().expect("real").join("SKILL.md");
    let text = |body: &str| format!("---\nname: tidy\ndescription: Tidies.\n---\n{body}\n");
    fs::write(&source, text("As added.")).expect("written");
    let folder = source.parent().expect("a folder").to_str().expect("text");
    let kept = owner
        .dispatch
        .pick(Picking::KeepFolder, &json!(["skill", folder]).to_string());
    let kept: Value = serde_json::from_slice(&kept).expect("a reply");
    let added = json!({ "project": null, "folder": kept["folder"] });
    assert_eq!(page(&owner, "packs.add_skill", added), json!("tidy"));
    fs::write(&source, text("Changed after it was added.")).expect("written");

    let expected = "---\nname: \"tidy\"\ndescription: \"Tidies.\"\n---\nAs added.\n";
    for harness in HARNESSES {
        assert_eq!(given(&owner, harness), expected, "{harness}");
    }

    let detail = page(
        &owner,
        "packs.skill",
        json!({ "name": "tidy", "from": "0" }),
    );
    assert_eq!(detail["text"], "As added.\n", "{detail}");

    let switch = |project: Value, on: bool| {
        let input = json!({ "name": "tidy", "project": project, "on": on });
        page(&owner, "packs.switch_skill", input);
    };
    switch(json!("p1"), false);
    for harness in HARNESSES {
        assert_eq!(given(&owner, harness), "", "{harness} off in the project");
    }
    switch(json!("p1"), true);
    switch(json!("other"), false);
    assert_eq!(given(&owner, "codex"), expected, "off in another project");
    switch(Value::Null, false);
    assert_eq!(given(&owner, "codex"), "", "off everywhere");
    switch(Value::Null, true);

    let app = |on: bool| {
        let input = json!({ "id": "packs", "on": on, "stop_runs": false });
        let reply = owner.call("settings-ui", "app_settings.switch_plugin", &input, true);
        assert!(reply.get("output").is_some(), "{reply}");
    };
    app(false);
    assert_eq!(given(&owner, "codex"), "", "skills switched off in the app");
    app(true);
    assert_eq!(given(&owner, "codex"), expected, "and on again");

    page(&owner, "packs.remove_skill", json!({ "name": "tidy" }));
    for harness in HARNESSES {
        assert_eq!(given(&owner, harness), "", "{harness} removed");
    }
    assert_eq!(fs::read_dir(&store).expect("the store").count(), 0);
}

/// One skill the launch refuses would stop every agent, so no character it refuses is saved.
#[test]
fn a_description_that_can_be_added_never_stops_a_launch() {
    let refused: Vec<char> = ('\0'..=char::MAX)
        .filter(|&mark| {
            let line = format!("a{mark}b");
            crazyagent_plugin_packs::line_kept(&line) && ui::hidden_text(&line)
        })
        .collect();
    assert_eq!(refused, Vec::<char>::new());
}
