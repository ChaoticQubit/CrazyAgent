use std::sync::{Arc, Mutex};

use super::*;
use crate::updates::{Order, PROGRESS, RESTART_ENGINE, Updates, tests::standing};

const CONNECTED: &str = "connected";

fn recording() -> (Updates, Arc<Mutex<Vec<Order>>>) {
    let orders = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&orders);
    let updates = Updates::new(Box::new(move |order, _| seen.lock().unwrap().push(order)));
    (updates, orders)
}

fn ok() -> Value {
    json!({ "reply": { "ok": null }, "uncertain": false })
}

fn of(state: &str) -> Value {
    json!({ "state": state, "connected": state == CONNECTED, "failure": null })
}

fn press(updates: &Updates) -> Value {
    updates.answered(RESTART_ENGINE, &json!({}), ok())["reply"].clone()
}

fn told(updates: &Updates, state: &str) -> Value {
    updates.link(of(state))["state"].clone()
}

fn failure(updates: &Updates) -> Value {
    updates.answered(PROGRESS, &json!({}), ok())["reply"]["ok"]["failure"].clone()
}

#[test]
fn a_restart_is_told_from_the_press_until_the_next_engine_serves() {
    let (updates, orders) = recording();
    assert_eq!(updates.link(of(CONNECTED)), of(CONNECTED));
    assert_eq!(press(&updates), json!({ "ok": null }));
    assert_eq!(told(&updates, CONNECTED), "host_restarting");
    assert_eq!(updates.link(of(CONNECTED))["connected"], false);
    let kept = Mutex::new(None);
    updates.tracker.carry(
        |slow| {
            slow();
            assert_eq!(told(&updates, "host_silent"), "host_leaving");
            Outcome::Serving(7)
        },
        |host| {
            assert_eq!(told(&updates, "host_silent"), "host_leaving");
            *kept.lock().unwrap() = host;
        },
    );
    assert_eq!(*kept.lock().unwrap(), Some(7));
    assert_eq!(updates.link(of(CONNECTED)), of(CONNECTED));
    assert_eq!(press(&updates), json!({ "ok": null }));
    assert_eq!(
        *orders.lock().unwrap(),
        [Order::RestartEngine, Order::RestartEngine]
    );
}

#[test]
fn a_press_while_the_engine_restarts_is_refused_and_starts_no_second_restart() {
    let (updates, orders) = recording();
    press(&updates);
    let busy = json!({ "refused": { "kind": "failed", "code": ENGINE_BUSY } });
    assert_eq!(press(&updates), busy);
    assert_eq!(updates.start_engine(), Err(ENGINE_BUSY));
    updates.tracker.move_engine(Engine::Leaving);
    assert_eq!(press(&updates), busy);
    let install = updates.answered("update.install", &json!({ "version": "9.0.0" }), ok());
    assert_eq!(install["reply"], busy, "an update waits for the engine");
    assert_eq!(orders.lock().unwrap().len(), 1);
}

#[test]
fn an_engine_that_refused_to_stop_stays_in_use_and_the_page_says_why_until_the_next_press() {
    let (updates, orders) = recording();
    press(&updates);
    updates.tracker.carry(
        |_| Outcome::<()>::Kept("agents_stop_unconfirmed".to_owned()),
        |_| panic!("the engine in use is kept"),
    );
    assert_eq!(updates.link(of(CONNECTED)), of(CONNECTED));
    assert_eq!(failure(&updates), "agents_stop_unconfirmed");
    assert_eq!(press(&updates), json!({ "ok": null }));
    assert_eq!(failure(&updates), Value::Null);
    assert_eq!(orders.lock().unwrap().len(), 2);
}

#[test]
fn an_engine_that_did_not_start_is_told_with_its_reason_and_can_be_started() {
    let (updates, orders) = recording();
    press(&updates);
    updates.tracker.carry(
        |_| Outcome::<()>::Down("host_spawn_failed".to_owned()),
        |host| assert_eq!(host, None),
    );
    assert_eq!(
        updates.link(of("host_silent")),
        json!({ "state": "host_failed", "connected": false, "failure": "host_spawn_failed" })
    );
    assert_eq!(updates.start_engine(), Ok(()));
    assert_eq!(told(&updates, "host_silent"), "host_starting");
    updates.tracker.carry(|_| Outcome::Serving(()), |_| ());
    assert_eq!(updates.link(of(CONNECTED)), of(CONNECTED));
    assert_eq!(
        *orders.lock().unwrap(),
        [Order::RestartEngine, Order::StartEngine]
    );
}

#[test]
fn an_engine_that_came_back_by_itself_is_told_as_running() {
    let (updates, _) = recording();
    updates.tracker.move_engine(Engine::Down("why".to_owned()));
    assert_eq!(told(&updates, "host_silent"), "host_failed");
    assert_eq!(told(&updates, CONNECTED), CONNECTED);
    assert_eq!(told(&updates, "host_silent"), "host_silent");
}

#[test]
fn an_owner_who_keeps_the_engine_to_save_files_sees_it_run_and_can_press_again() {
    let (updates, orders) = recording();
    press(&updates);
    updates.tracker.stays();
    assert_eq!(updates.link(of(CONNECTED)), of(CONNECTED));
    assert_eq!(failure(&updates), Value::Null);
    assert_eq!(press(&updates), json!({ "ok": null }));
    assert_eq!(orders.lock().unwrap().len(), 2);
}

#[test]
fn the_engines_restart_asks_about_the_editors_before_it_stops_anything() {
    for may in [false, true] {
        let (updates, app) = standing();
        assert_eq!(press(&updates), json!({ "ok": null }));
        assert_eq!(app.done(), Vec::<&str>::new(), "nothing before the answer");
        assert_eq!(told(&updates, CONNECTED), "host_restarting");
        app.answer(may);
        assert_eq!(app.done(), if may { vec!["engine"] } else { Vec::new() });
        if !may {
            assert_eq!(updates.link(of(CONNECTED)), of(CONNECTED));
            assert_eq!(
                press(&updates),
                json!({ "ok": null }),
                "it can be pressed again"
            );
        }
    }
}
