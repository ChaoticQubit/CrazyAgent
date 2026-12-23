use super::{Dispatch, Phase};
use crate::serving::Serving;
use crate::store;
use crate::switches::HostSwitches;
use bus_gateway::{Confirms, Grants};
use crazyagent_plugin_workflow::{Delta, encode_delta};
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use sdk::Tier;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

/// A test grant table: the runtime, a screen that may start and recover runs and a block
/// plugin that reports its steps. Output: the table.
fn grants() -> &'static Grants {
    Box::leak(Box::new(
        Grants::new_serving(
            &[
                (
                    "workflow",
                    Tier::T1,
                    &[
                        "questions.ask",
                        "storage.read",
                        "storage.write",
                        "workflow_graphs.read",
                    ],
                ),
                (
                    "screen",
                    Tier::T3,
                    &["workflow.read", "workflow.recover", "workflow.start"],
                ),
                ("blocks", Tier::T2, &["workflow.block"]),
            ],
            &[("workflow", "workflow")],
            &PERMISSIONS,
        )
        .unwrap(),
    ))
}

/// A dispatcher over the host store of a state root. Input: the root. Output: the
/// dispatcher.
fn over(root: &Path) -> Dispatch {
    let writer = store::open(root).unwrap();
    let switches = HostSwitches::load(&writer);
    let serving = Arc::new(Serving::new());
    Dispatch::new(root.to_path_buf(), grants(), switches, writer, serving)
}

/// One act or render call without an owner token. Inputs: the dispatcher, the plugin, the
/// phase, the capability and the input. Output: the reply.
fn call(dispatch: &Dispatch, plugin: &'static str, phase: Phase, cap: &str, input: &str) -> Value {
    serde_json::from_slice(&dispatch.call(plugin, phase, cap, input.as_bytes(), None)).unwrap()
}

/// One act call of the screen with the owner's token for exactly this call. Inputs: the
/// dispatcher, the capability and the input. Output: the reply.
fn confirmed(dispatch: &Dispatch, cap: &str, input: &str) -> Value {
    let mut table = Confirms::new();
    table.mint(b"t", b"s", cap, input.as_bytes(), 1).unwrap();
    let token = table.spend(b"t", b"s", cap, input.as_bytes(), 1).unwrap();
    let reply = dispatch.call("screen", Phase::Act, cap, input.as_bytes(), Some(token));
    serde_json::from_slice(&reply).unwrap()
}

/// How many runs the banner of project p1 lists. Input: the dispatcher. Output: the count.
fn banner(dispatch: &Dispatch) -> usize {
    let input = r#"{"project":"p1"}"#;
    let reply = call(
        dispatch,
        "screen",
        Phase::Render,
        "workflow.recovery",
        input,
    );
    reply["output"]["runs"]
        .as_array()
        .unwrap_or_else(|| panic!("{reply}"))
        .len()
}

/// Fails the planner of a run at the step it stands at. Inputs: the dispatcher and the run.
fn fail_planner(dispatch: &Dispatch, run: &str) {
    let status = call(
        dispatch,
        "screen",
        Phase::Render,
        "workflow.status",
        &format!(r#"{{"run":"{run}"}}"#),
    );
    let step = &status["output"]["step"];
    let input = format!(
        r#"{{"run":"{run}","step":{step},"block":"planner","item":null,"outcome":"failed","output":""}}"#
    );
    let reply = call(
        dispatch,
        "blocks",
        Phase::Act,
        "workflow.block_done",
        &input,
    );
    assert_eq!(reply["output"], "accepted", "{reply}");
}

/// The owner starts a bundled workflow, sees its failure on the banner, retries it with a
/// second confirmation and, on another run, dismisses it for good.
#[test]
fn a_failed_run_is_started_retried_and_dismissed_through_calls() {
    let root = tempfile::tempdir().unwrap();
    let dispatch = over(root.path());
    let start = json!({
        "project": "p1",
        "workflow": "planning",
        "input": sdk::wire::encode_bytes(&encode_delta(&Delta { sets: Vec::new() })),
    })
    .to_string();
    let refused = call(&dispatch, "screen", Phase::Act, "workflow.start", &start);
    assert_eq!(
        refused["refusal"]["code"], "capability_needs_owner",
        "{refused}"
    );
    let started = confirmed(&dispatch, "workflow.start", &start);
    let run = started["output"]
        .as_str()
        .unwrap_or_else(|| panic!("{started}"))
        .to_owned();
    fail_planner(&dispatch, &run);
    assert_eq!(banner(&dispatch), 1);
    let input = format!(r#"{{"run":"{run}"}}"#);
    let refused = call(&dispatch, "screen", Phase::Act, "workflow.retry", &input);
    assert_eq!(
        refused["refusal"]["code"], "capability_needs_owner",
        "{refused}"
    );
    let retried = confirmed(&dispatch, "workflow.retry", &input);
    assert!(retried.get("output").is_some(), "{retried}");
    assert_eq!(banner(&dispatch), 0);

    let second = confirmed(&dispatch, "workflow.start", &start);
    let run = second["output"].as_str().expect("a run").to_owned();
    fail_planner(&dispatch, &run);
    assert_eq!(banner(&dispatch), 1);
    let input = format!(r#"{{"run":"{run}"}}"#);
    let gone = call(&dispatch, "screen", Phase::Act, "workflow.dismiss", &input);
    assert!(gone.get("output").is_some(), "{gone}");
    assert_eq!(banner(&dispatch), 0);
    drop(dispatch);
    assert_eq!(banner(&over(root.path())), 0);
}
