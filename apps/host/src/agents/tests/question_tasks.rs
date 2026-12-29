use serde_json::{Value, json};

use super::*;
use crate::agents::desk::{Desk, HostDesk};
use kernel_storage::questions::{Kind, NewQuestion};

fn asked_by(key: &str) -> NewQuestion {
    NewQuestion {
        project: "demo-1".to_owned(),
        key: key.to_owned(),
        question: "I am the master. Which store?".to_owned(),
        kind: Kind::Single,
        options: vec!["SQLite".to_owned(), "Postgres".to_owned()],
        recommended: Some("SQLite".to_owned()),
        context: None,
    }
}

#[test]
fn a_listed_question_names_its_agent_by_the_task_the_host_recorded() {
    static GRANTS: OnceLock<Grants> = OnceLock::new();
    let grants = GRANTS.get_or_init(|| {
        Grants::new(&[(
            "screen",
            Tier::T1,
            &["agents.manage", "agents.read", "questions.read"],
        )])
        .expect("grants")
    });
    let Stored {
        agents,
        state_root,
        writer,
        root: _root,
        scope: _scope,
        ..
    } = stored(
        "#!/bin/sh\nread -r task\nwhile read -r line; do :; done\n",
        false,
    );
    let serving = Arc::new(Serving::new());
    let dispatch = Dispatch::new(
        state_root.clone(),
        grants,
        HostSwitches::load(&writer),
        writer,
        Arc::clone(&serving),
    )
    .with_agents(agents);
    let call = |capability: &str, input: Value| -> Value {
        let reply = dispatch.call(
            "screen",
            Phase::Act,
            capability,
            input.to_string().as_bytes(),
            None,
        );
        serde_json::from_slice(&reply).expect("a reply")
    };
    let long = format!("\n  Fix the login {}\nand then the rest", "é".repeat(400));
    let started = call(
        "agents.start",
        json!({ "project": "demo-1", "harness": "claude-code", "task": long }),
    );
    let id = started["output"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{started}"));
    let desk = HostDesk::new(state_root, serving);
    desk.ask(id, &asked_by("one")).expect("the agent asks");
    desk.ask("ag-gone", &asked_by("two")).expect("an old ask");
    let mut elsewhere = asked_by("three");
    elsewhere.project = "demo-2".to_owned();
    desk.ask(id, &elsewhere)
        .expect("an ask under another project");
    let other = call(
        "questions.list",
        json!({ "project": "demo-2", "after": null }),
    );
    assert_eq!(other["output"]["items"][0]["asker_task"], "", "{other}");

    let listed = call(
        "questions.list",
        json!({ "project": "demo-1", "after": null }),
    );
    call("agents.stop", json!({ "id": id }));
    let items = listed["output"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("{listed}"));
    let task_of = |asker: String| {
        let found = items.iter().find(|item| item["asker"] == asker.as_str());
        found.expect("the question")["asker_task"]
            .as_str()
            .expect("text")
            .to_owned()
    };
    let shown = task_of(format!("agent:{id}"));
    assert!(shown.starts_with("Fix the login é"), "{shown}");
    assert!(!shown.contains('\n') && shown.len() <= 256, "{shown}");
    assert_eq!(task_of("agent:ag-gone".to_owned()), "");
}
