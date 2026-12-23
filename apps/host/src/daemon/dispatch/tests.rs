use super::{CALL_IN_RENDER, Dispatch, Phase, WRITE_UNSERVED};
use crate::gateway::{bundled_grants, host_refusals};
use crate::store;
use crate::switches::HostSwitches;
use crate::workflow_host::write;
use bus_gateway::{AllOn, Grants};
use crazyagent_plugin_workflow::recovery::recovery_dismiss;
use crazyagent_plugin_workflow::{Caller, Delta, encode_delta, serve};
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use sdk::Tier;
use sdk::generated::workflow::{self, Outcome};
use serde_json::{Value, json};

/// A dispatcher over a fresh host store, its switches loaded after the seed ran. Input: the
/// seed, run on the store's writer first. Output: the folder that holds the store, the writer
/// and the dispatcher.
fn seeded(
    seed: impl FnOnce(&rusqlite::Connection),
) -> (tempfile::TempDir, rusqlite::Connection, Dispatch) {
    let root = tempfile::tempdir().unwrap();
    let writer = store::open(root.path()).unwrap();
    seed(&writer);
    let dispatch = Dispatch::new(
        root.path().to_path_buf(),
        bundled_grants(),
        HostSwitches::load(&writer),
    );
    (root, writer, dispatch)
}

/// A dispatcher over a fresh host store. Output: as [`seeded`].
fn rig() -> (tempfile::TempDir, rusqlite::Connection, Dispatch) {
    seeded(|_| {})
}

const WATCH: &str = r#"{"after":null,"limit":10}"#;

/// One call parsed. Inputs: the dispatcher, the plugin, the phase, the capability and the
/// input. Output: the reply JSON.
fn call(dispatch: &Dispatch, plugin: &'static str, phase: Phase, cap: &str, input: &str) -> Value {
    serde_json::from_slice(&dispatch.call(plugin, phase, cap, input.as_bytes())).unwrap()
}

/// A phase reads from its snake word, and no other word.
#[test]
fn a_phase_is_render_or_act() {
    assert_eq!(
        serde_json::from_str::<Phase>(r#""render""#).unwrap(),
        Phase::Render
    );
    assert_eq!(
        serde_json::from_str::<Phase>(r#""act""#).unwrap(),
        Phase::Act
    );
    assert!(serde_json::from_str::<Phase>(r#""Render""#).is_err());
}

/// The render rule keys on a capability's access: every write capability the SDK names is
/// refused in render and unserved in act, and no read capability is.
#[test]
fn the_render_rule_follows_each_capabilitys_access() {
    let (_root, _writer, dispatch) = rig();
    for known in sdk::CAPABILITIES.iter() {
        let render = call(&dispatch, "workflow", Phase::Render, known.name, "{}");
        let act = call(&dispatch, "workflow", Phase::Act, known.name, "{}");
        match known.access {
            sdk::Access::Write => {
                assert_eq!(render["refused"], CALL_IN_RENDER, "{}", known.name);
                assert_eq!(act["refused"], WRITE_UNSERVED, "{}", known.name);
            }
            sdk::Access::Read => {
                assert!(render["refused"].is_null(), "{}", known.name);
                assert!(act["refused"].is_null(), "{}", known.name);
            }
        }
    }
}

/// A plugin the owner switched off before the host started reads off through a call, with the
/// gateway's refusal, while a plugin beside it still answers.
#[test]
fn a_switched_off_plugin_is_refused_by_the_call() {
    let (_root, _writer, dispatch) = seeded(|db| {
        db.execute(
            "INSERT INTO app_plugin_state (name, enabled) VALUES ('code:workflow', 0)",
            [],
        )
        .unwrap();
    });
    let keys = |plugin: &'static str| {
        call(
            &dispatch,
            plugin,
            Phase::Render,
            "storage.keys",
            r#"{"after":null}"#,
        )
    };
    assert_eq!(keys("workflow")["refusal"]["kind"], "plugin_off");
    assert_eq!(keys("projects")["refusal"]["kind"], "not_granted");
}

/// A refused call counts in the host's refusal sink, which a later leaf drains.
#[test]
fn a_gateway_refusal_reaches_the_host_sink() {
    let (_root, _writer, dispatch) = rig();
    let before = host_refusals().count("keys-help");
    let reply = call(
        &dispatch,
        "keys-help",
        Phase::Render,
        "storage.keys",
        r#"{"after":null}"#,
    );
    assert_eq!(reply["refusal"]["kind"], "not_granted");
    assert!(host_refusals().count("keys-help") > before);
}

/// The fs provider is wired: on a fresh host store a plugin with `fs.watch` reaches the
/// provider, which answers `fs_home_unset` for a home never saved.
#[test]
fn the_fs_provider_answers_a_watch_on_a_fresh_store_with_no_home() {
    let (_root, _writer, dispatch) = rig();
    let reply = call(&dispatch, "projects", Phase::Render, "fs.watch_home", WATCH);
    assert_eq!(
        reply,
        json!({"refusal":{"kind":"failed","code":"fs_home_unset"}})
    );
}

/// A store that cannot be opened answers a fixed code, never a panic.
#[test]
fn a_missing_store_is_a_fixed_refusal() {
    let dispatch = Dispatch::new(
        "/nonexistent/host/state".into(),
        bundled_grants(),
        HostSwitches::load(&rusqlite::Connection::open_in_memory().unwrap()),
    );
    let reply = call(
        &dispatch,
        "workflow",
        Phase::Render,
        "storage.keys",
        r#"{"after":null}"#,
    );
    assert_eq!(reply, json!({"refused":"session_store_failed"}));
}

/// A test grant table with a viewer that may read workflows, and the dispatcher over a fresh
/// host store under it. Output: the folder that holds the store, the writer and the
/// dispatcher.
fn viewer_rig() -> (tempfile::TempDir, rusqlite::Connection, Dispatch) {
    let grants: &'static Grants = Box::leak(Box::new(
        Grants::new_serving(
            &[
                (
                    "workflow",
                    Tier::T1,
                    &["storage.read", "storage.write", "workflow_graphs.read"],
                ),
                ("viewer", Tier::T3, &["workflow.read"]),
            ],
            &[("workflow", "workflow")],
            &PERMISSIONS,
        )
        .unwrap(),
    ));
    let root = tempfile::tempdir().unwrap();
    let writer = store::open(root.path()).unwrap();
    let switches = HostSwitches::load(&writer);
    let dispatch = Dispatch::new(root.path().to_path_buf(), grants, switches);
    (root, writer, dispatch)
}

/// A served capability runs its served code through the gateway for a caller with the
/// permission, under a test grant table, and answers its output.
#[test]
fn a_served_read_call_answers_its_output_under_a_test_grant() {
    let (_root, _writer, dispatch) = viewer_rig();
    let reply = call(
        &dispatch,
        "viewer",
        Phase::Render,
        "workflow.runs",
        r#"{"after":null,"limit":10}"#,
    );
    assert!(reply["output"].is_object(), "{reply}");
}

/// A run of a bundled workflow reads through a call, its graph loaded by the host.
#[test]
fn a_started_run_reads_its_status_through_a_call() {
    let (_root, mut writer, dispatch) = viewer_rig();
    let serving = std::sync::Arc::new(crate::serving::Serving::new());
    let input = encode_delta(&Delta { sets: Vec::new() });
    let run = write(&mut writer, &AllOn, &serving, &workflow::START, |host| {
        serve::start(host, "p1".to_owned(), "planning".to_owned(), input)
    })
    .expect("the run starts");
    let status = call(
        &dispatch,
        "viewer",
        Phase::Render,
        "workflow.status",
        &format!(r#"{{"run":"{run}"}}"#),
    );
    assert_eq!(status["output"]["workflow"], "planning", "{status}");
    assert_eq!(status["output"]["block"], "planner", "{status}");
}

/// A failed run reads on the banner through a render call, and is gone after its dismiss,
/// on the same host and on one that opened the store again.
#[test]
fn the_recovery_banner_follows_a_dismiss_through_a_call() {
    let (root, mut writer, dispatch) = viewer_rig();
    let serving = std::sync::Arc::new(crate::serving::Serving::new());
    let banner = |dispatch: &Dispatch| {
        call(
            dispatch,
            "viewer",
            Phase::Render,
            "workflow.recovery",
            r#"{"project":"p1"}"#,
        )["output"]["runs"]
            .as_array()
            .expect("a list of runs")
            .len()
    };
    let input = encode_delta(&Delta { sets: Vec::new() });
    let run = write(&mut writer, &AllOn, &serving, &workflow::START, |host| {
        serve::start(host, "p1".to_owned(), "planning".to_owned(), input)
    })
    .expect("the run starts");
    let step = write(&mut writer, &AllOn, &serving, &workflow::STATUS, |host| {
        serve::status(host, run)
    })
    .expect("the status reads")
    .step;
    write(
        &mut writer,
        &AllOn,
        &serving,
        &workflow::BLOCK_DONE,
        |host| {
            serve::block_done(
                host,
                run,
                step,
                "planner".to_owned(),
                None,
                Outcome::Failed,
                Vec::new(),
                Caller::Plugin,
            )
        },
    )
    .expect("the block fails");
    assert_eq!(banner(&dispatch), 1);
    write(&mut writer, &AllOn, &serving, &workflow::DISMISS, |host| {
        recovery_dismiss(host, run)
    })
    .expect("the run is dismissed");
    assert_eq!(banner(&dispatch), 0);
    drop(writer);
    let reopened = store::open(root.path()).unwrap();
    let again = Dispatch::new(
        root.path().to_path_buf(),
        dispatch.grants,
        HostSwitches::load(&reopened),
    );
    assert_eq!(banner(&again), 0);
}
