use std::sync::{Arc, Mutex};

use serde_json::json;

use super::release::tests::{contents, fixture};
use super::*;

fn recording() -> (Updates, Arc<Mutex<Vec<Order>>>) {
    let orders = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&orders);
    let updates = Updates::new(Box::new(move |order, _| seen.lock().unwrap().push(order)));
    (updates, orders)
}

fn ok() -> Value {
    json!({ "reply": { "ok": null }, "uncertain": false })
}

fn refused(code: &str) -> Value {
    json!({ "reply": { "refused": { "kind": "failed", "code": code } }, "uncertain": false })
}

fn asked(ticket: u64) -> Value {
    let mut answer = refused("capability_needs_owner");
    answer["ask"] = json!({ "ticket": ticket });
    answer
}

fn version(version: &str) -> Value {
    json!({ "version": version })
}

#[test]
fn an_install_the_host_accepted_runs_once_and_a_second_is_busy() {
    let (updates, orders) = recording();
    assert_eq!(updates.answered(INSTALL, &version("9.0.0"), ok()), ok());
    assert_eq!(
        updates.answered(INSTALL, &version("9.0.0"), ok())["reply"],
        refused("busy")["reply"]
    );
    assert_eq!(
        *orders.lock().unwrap(),
        [Order::Install("9.0.0".to_owned())]
    );
}

#[test]
fn nothing_runs_for_a_refused_call_or_another_capability() {
    let (updates, orders) = recording();
    let held = refused("capability_needs_owner");
    assert_eq!(
        updates.answered(INSTALL, &version("9.0.0"), held.clone()),
        held
    );
    assert_eq!(updates.answered(RESTART, &json!({}), held.clone()), held);
    assert_eq!(
        updates.answered("plugin.install", &version("9.0.0"), ok()),
        ok()
    );
    assert!(orders.lock().unwrap().is_empty());
}

#[test]
fn a_held_install_runs_only_when_the_owner_approves_and_the_host_accepts() {
    let (updates, orders) = recording();
    for ticket in [1, 2, 3] {
        updates.answered(INSTALL, &version("9.0.0"), asked(ticket));
    }
    updates.settled(1, false, refused("owner_declined"));
    updates.settled(2, true, refused("update_not_newer"));
    updates.settled(9, true, ok());
    assert!(orders.lock().unwrap().is_empty());
    updates.settled(3, true, ok());
    updates.settled(3, true, ok());
    assert_eq!(
        *orders.lock().unwrap(),
        [Order::Install("9.0.0".to_owned())]
    );
}

#[test]
fn a_restart_waits_for_an_installed_update() {
    let (updates, orders) = recording();
    assert_eq!(
        updates.answered(RESTART, &json!({}), ok())["reply"],
        refused("update_not_installed")["reply"]
    );
    updates.answered(INSTALL, &version("9.0.0"), ok());
    updates.tracker.finished(Ok(()));
    assert_eq!(
        updates.answered(INSTALL, &version("9.0.0"), ok())["reply"],
        refused("update_restart_pending")["reply"]
    );
    assert_eq!(updates.answered(RESTART, &json!({}), ok()), ok());
    assert_eq!(orders.lock().unwrap().last(), Some(&Order::Restart));
}

#[test]
fn an_engine_restart_is_refused_while_an_update_installs_or_waits() {
    let (updates, orders) = recording();
    assert_eq!(updates.answered(RESTART_ENGINE, &json!({}), ok()), ok());
    assert_eq!(*orders.lock().unwrap(), [Order::RestartEngine]);
    let (updates, orders) = recording();
    updates.answered(INSTALL, &version("9.0.0"), ok());
    assert_eq!(
        updates.answered(RESTART_ENGINE, &json!({}), ok())["reply"],
        refused("busy")["reply"]
    );
    updates.tracker.finished(Ok(()));
    assert_eq!(
        updates.answered(RESTART_ENGINE, &json!({}), ok())["reply"],
        refused("update_restart_pending")["reply"]
    );
    assert_eq!(orders.lock().unwrap().len(), 1);
}

#[test]
fn progress_answers_with_the_apps_stage_and_redraws_a_watching_page_once() {
    let (updates, _) = recording();
    let host = json!({ "reply": { "ok": { "stage": "unavailable" } }, "uncertain": false });
    let read = |updates: &Updates| {
        updates.answered(PROGRESS, &json!({}), host.clone())["reply"]["ok"].clone()
    };
    assert_eq!(read(&updates)["stage"], "idle");
    updates.answered(INSTALL, &version("9.0.0"), ok());
    updates.tracker.downloading(600_000, Some(900_000));
    assert_eq!(
        read(&updates),
        json!({"stage":"downloading","version":"9.0.0","downloaded":"600000","total":"900000","failure":null})
    );
    let (watches, watching) =
        Updates::watched(json!([{ "plugin": "a", "kinds": ["update.progress", "x.y"] }]));
    assert_eq!(watches, json!([{ "plugin": "a", "kinds": ["x.y"] }]));
    assert!(watching);
    let mut found = json!({ "kinds": [] });
    updates.redraw(&mut found, false);
    assert_eq!(found["kinds"], json!([]));
    updates.redraw(&mut found, watching);
    assert_eq!(found["kinds"], json!(["update.progress"]));
    let mut again = json!({ "kinds": [] });
    updates.redraw(&mut again, watching);
    assert_eq!(again["kinds"], json!([]));
    updates.tracker.finished(Err("update_download_failed"));
    assert_eq!(read(&updates)["stage"], "failed");
    assert_eq!(read(&updates)["failure"], "update_download_failed");
}

#[test]
fn only_the_confirmed_version_is_installed() {
    let fixture = fixture();
    fixture.release("0.3.0");
    let before = contents(fixture.folder.path());
    let outcome = tauri::async_runtime::block_on(carry_out(
        fixture.app.handle(),
        &fixture.source(),
        "0.2.0",
        &Tracker::default(),
    ));
    assert_eq!(outcome, Err("update_version_changed"));
    assert_eq!(contents(fixture.folder.path()), before);
}

#[cfg(target_os = "macos")]
#[test]
fn the_confirmed_version_is_downloaded_and_installed() {
    let fixture = fixture();
    fixture.release("0.2.0");
    let tracker = Tracker::default();
    tauri::async_runtime::block_on(carry_out(
        fixture.app.handle(),
        &fixture.source(),
        "0.2.0",
        &tracker,
    ))
    .unwrap();
    assert_eq!(std::fs::read(fixture.program()).unwrap(), b"new app");
    assert_eq!(tracker.progress()["stage"], "installing");
}

#[cfg(target_os = "macos")]
#[test]
fn without_a_host_a_newer_release_installs_only_on_the_owners_yes() {
    let fixture = fixture();
    fixture.release("0.2.0");
    let before = contents(fixture.folder.path());
    let offered = |yes: bool| {
        tauri::async_runtime::block_on(rescue(fixture.app.handle(), &fixture.source(), |version| {
            assert_eq!(version, "0.2.0");
            yes
        }))
    };
    assert_eq!(offered(false), Ok(false));
    assert_eq!(contents(fixture.folder.path()), before);
    assert_eq!(offered(true), Ok(true));
    assert_eq!(std::fs::read(fixture.program()).unwrap(), b"new app");
}

/// An app that notes what a restart did and holds the question until a row answers it.
#[derive(Clone, Default)]
pub(super) struct StandIn {
    asked: Arc<Mutex<Vec<Answered>>>,
    done: Arc<Mutex<Vec<&'static str>>>,
}

impl StandIn {
    pub(super) fn answer(&self, may: bool) {
        let then = self
            .asked
            .lock()
            .unwrap()
            .pop()
            .expect("a question is open");
        then(may);
    }

    pub(super) fn done(&self) -> Vec<&'static str> {
        self.done.lock().unwrap().clone()
    }
}

impl Restarts for StandIn {
    fn may_end(&self, then: Answered) {
        self.asked.lock().unwrap().push(then);
    }

    fn app(&self) {
        self.done.lock().unwrap().push("app");
    }

    fn engine(&self, _: &Tracker) {
        self.done.lock().unwrap().push("engine");
    }
}

/// Updates whose restarts go to a stand-in app.
pub(super) fn standing() -> (Updates, StandIn) {
    let app = StandIn::default();
    let running = app.clone();
    let updates = Updates::new(Box::new(move |order, tracker| {
        restart(running.clone(), &order, tracker);
    }));
    (updates, app)
}

#[test]
fn the_apps_restart_asks_about_the_editors_before_it_ends() {
    for may in [false, true] {
        let (updates, app) = standing();
        updates.tracker.finished(Ok(()));
        let answer = updates.answered(RESTART, &json!({}), ok());
        assert_eq!(answer["reply"], json!({ "ok": null }));
        assert_eq!(app.done(), Vec::<&str>::new(), "nothing before the answer");
        app.answer(may);
        assert_eq!(app.done(), if may { vec!["app"] } else { Vec::new() });
    }
}
