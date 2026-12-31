use sdk::generated::agents::Provide;
use serde_json::{Value, json};

use super::*;
use crate::agents::tests::{Case, Counted, PLUGIN};
use crate::agents::{Accounts, Picked, terminal};

/// A harness that waits to be typed to.
const WAITS: &str = "#!/bin/sh\necho ready\nwhile read -r line; do echo got; done\n";

/// The longest a row waits for what must not wait for a start.
const PROMPT: Duration = Duration::from_secs(20);

/// Accounts whose pick waits until it is let go, and fails when it is told to.
#[derive(Default)]
struct Slow {
    picks: Counted,
    held: Mutex<bool>,
    breaks: bool,
    let_go: Condvar,
}

impl Slow {
    fn hold(&self, held: bool) {
        *lock(&self.held) = held;
        self.let_go.notify_all();
    }
}

struct Shared(Arc<Slow>);

impl Accounts for Shared {
    fn pick(&self, harness: &str, project: &str, task: &str) -> Result<Picked, &'static str> {
        assert!(!self.0.breaks, "a pick that breaks");
        let held = lock(&self.0.held);
        drop(self.0.let_go.wait_while(held, |held| *held));
        self.0.picks.pick(harness, project, task)
    }

    fn release(&self, account: u64) {
        self.0.picks.release(account);
    }

    fn subscription(&self, harness: &str, account: u64) -> Result<(), &'static str> {
        self.0.picks.subscription(harness, account)
    }

    fn record_sign_in(&self, account: u64, signed_in: bool) {
        self.0.picks.record_sign_in(account, signed_in);
    }
}

fn provided(case: &Case, breaks: bool) -> (Arc<AgentCaps>, Arc<Slow>) {
    case.fake("codex", WAITS);
    let slow = Arc::new(Slow {
        breaks,
        ..Slow::default()
    });
    let mut caps = case.restarted();
    caps.accounts = Arc::new(Shared(Arc::clone(&slow)));
    caps.answer_within = Duration::from_millis(20);
    (Arc::new(caps), slow)
}

fn asked(caps: &Arc<AgentCaps>, action: Value) -> Value {
    serde_json::from_slice(&terminal::serve(Some(caps), action)).expect("a reply")
}

fn project() -> Value {
    json!({ "do": "project", "project": "p1", "harness": "codex", "rows": 24, "cols": 80 })
}

fn session() -> Value {
    json!({ "do": "session", "project": "p1", "harness": "codex", "rows": 24, "cols": 80 })
}

/// Asks again until the opening ends. Input: the reply that named it. Output: its answer.
fn ended(caps: &Arc<AgentCaps>, reply: &Value) -> Value {
    let id = reply["opening"].as_str().expect("an opening that goes on");
    let until = Instant::now() + PROMPT;
    loop {
        let reply = asked(caps, json!({ "do": "opening", "id": id }));
        if reply["opening"].is_null() {
            return reply;
        }
        assert_eq!(reply["opening"], id);
        assert!(Instant::now() < until, "the opening never ended");
    }
}

#[test]
fn an_opening_that_takes_long_is_told_and_shared_and_starts_one_agent() {
    let case = Case::new();
    let (caps, slow) = provided(&case, false);
    slow.hold(true);
    let first = asked(&caps, project());
    assert_eq!(first, asked(&caps, project()), "a second asker shares it");
    assert!(caps.counts(PLUGIN).expect("counted").items.is_empty());
    slow.hold(false);
    let opened = ended(&caps, &first);
    assert!(
        opened["running"].is_null(),
        "the first asker opened it: {opened}"
    );
    let again = asked(&caps, json!({ "do": "opening", "id": first["opening"] }));
    assert_eq!(again["terminal"], opened["terminal"]);
    assert_eq!(again["running"], true);
    let now = asked(&caps, project());
    assert_eq!(now, again, "the session runs, so nothing is started");
    assert_eq!(lock(&slow.picks.0).len(), 1);
}

#[test]
fn a_start_that_takes_long_keeps_no_other_call_waiting() {
    let case = Case::new();
    let (caps, slow) = provided(&case, false);
    let running = asked(&caps, project());
    let running = match running["terminal"].as_str() {
        Some(id) => id.to_owned(),
        None => ended(&caps, &running)["terminal"]
            .as_str()
            .expect("a terminal")
            .to_owned(),
    };
    slow.hold(true);
    let starting = asked(&caps, session());
    let (tell, told) = std::sync::mpsc::channel();
    let looking = {
        let (caps, id) = (Arc::clone(&caps), running.clone());
        std::thread::spawn(move || {
            let _scope = caps.scoped();
            let replies = [
                asked(
                    &caps,
                    json!({ "do": "input", "id": id, "data_hex": "68690d" }),
                ),
                asked(&caps, json!({ "do": "read", "id": id, "from": 0 })),
                asked(
                    &caps,
                    json!({ "do": "attach", "id": id, "project": "p1", "rows": 30, "cols": 90 }),
                ),
                asked(&caps, project()),
            ];
            let listed = caps.list(PLUGIN, "p1".into(), 0).expect("listed").items;
            let counted = caps.counts(PLUGIN).expect("counted").places.len();
            let _ = tell.send((replies, listed.len(), counted));
        })
    };
    let ([typed, read, attached, shown], listed, counted) = told
        .recv_timeout(PROMPT)
        .expect("answered while the start goes on");
    looking.join().expect("looked");
    assert_eq!(typed, json!({ "done": true }));
    assert_eq!(read["output"]["ended"], false);
    assert_eq!(attached["terminal"], running.as_str());
    assert_eq!(shown["terminal"], running.as_str());
    assert_eq!((listed, counted), (1, 1), "only what runs is listed");
    slow.hold(false);
    let started = ended(&caps, &starting);
    assert_ne!(started["terminal"], running.as_str());
    assert_eq!(
        caps.list(PLUGIN, "p1".into(), 0)
            .expect("listed")
            .items
            .len(),
        2
    );
}

#[test]
fn an_agent_whose_copy_is_being_made_is_in_no_list() {
    let case = Case::new();
    let id = case.start().expect("started").id;
    let listed = || {
        let all = case.caps.list(PLUGIN, "p1".into(), 0).expect("listed");
        all.items.len()
    };
    assert_eq!(listed(), 1);
    case.caps.held().making.insert(id.clone());
    assert_eq!(listed(), 0);
    case.caps.held().making.remove(&id);
    assert_eq!(listed(), 1);
}

#[test]
fn openings_are_bounded_and_each_new_session_is_its_own() {
    let case = Case::new();
    let (caps, slow) = provided(&case, false);
    slow.hold(true);
    let going: Vec<Value> = (0..OPENINGS_MAX).map(|_| asked(&caps, session())).collect();
    let numbers: std::collections::BTreeSet<_> = going
        .iter()
        .map(|reply| reply["opening"].as_str().expect("goes on"))
        .collect();
    assert_eq!(numbers.len(), OPENINGS_MAX);
    assert_eq!(
        asked(&caps, session()),
        json!({ "refused": "terminal_limit" })
    );
    caps.held.look().closing = true;
    slow.hold(false);
    for reply in &going {
        assert_eq!(
            ended(&caps, reply),
            json!({ "refused": "agents_host_stopping" })
        );
    }
}

#[test]
fn an_opening_that_breaks_is_refused_and_the_next_one_works() {
    let case = Case::new();
    let (broken, _) = provided(&case, true);
    let reply = asked(&broken, project());
    let reply = match reply["opening"].is_null() {
        true => reply,
        false => ended(&broken, &reply),
    };
    assert_eq!(reply, json!({ "refused": LOST }));
    drop(broken);
    let (caps, _) = provided(&case, false);
    let reply = asked(&caps, project());
    let reply = match reply["opening"].is_null() {
        true => reply,
        false => ended(&caps, &reply),
    };
    assert!(reply["terminal"].is_string(), "{reply}");
}

fn finished(caps: &Arc<AgentCaps>, action: Value) -> Value {
    let reply = asked(caps, action);
    match reply["opening"].is_null() {
        true => reply,
        false => ended(caps, &reply),
    }
}

#[test]
fn an_answer_is_told_again_after_another_opening_began() {
    let case = Case::new();
    let (caps, slow) = provided(&case, false);
    slow.hold(true);
    let first = asked(&caps, session());
    slow.hold(false);
    let opened = ended(&caps, &first);
    let other = finished(&caps, session());
    assert_ne!(other["terminal"], opened["terminal"]);
    let again = asked(&caps, json!({ "do": "opening", "id": first["opening"] }));
    assert_eq!(again["terminal"], opened["terminal"]);
    let unknown = asked(&caps, json!({ "do": "opening", "id": "999" }));
    assert_eq!(unknown, json!({ "refused": "terminal_opening_unknown" }));
}

#[test]
fn answers_already_told_make_room_for_new_openings() {
    let case = Case::new();
    let (caps, _) = provided(&case, false);
    caps.held.look().closing = true;
    for _ in 0..=OPENINGS_MAX {
        assert_eq!(
            finished(&caps, session()),
            json!({ "refused": "agents_host_stopping" })
        );
    }
}
