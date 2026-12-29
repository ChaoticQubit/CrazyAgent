use super::*;
use crate::gateway::HostRefusals;
use crate::projects_served_tests::owner_confirmed;
use crate::sdk_emit::tests::{body, logged, passing};
use crate::security_caps::Absent;
use bus_gateway::{AllOn, Gateway, Grants};
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use rusqlite::Connection;
use sdk::Host;
use sdk::Tier;
use sdk_host::{Bound, Providers};

/// The plugin that shows the owner their questions.
const UI: &str = "questions-ui";
/// A plugin that holds `questions.ask` and is not the workflow runtime.
const OTHER: &str = "other";

/// A store with the log, namespace and questions tables. Output: its folder and connection.
fn store() -> (tempfile::TempDir, Connection) {
    crate::sdk_questions::run_tests::store()
}

/// Runs one call as a plugin, as one request that commits only when the call succeeded.
/// Inputs: the store, the plugin, the events body builder and the call. Output: its result.
fn request_over<T>(
    db: &mut Connection,
    plugin: &'static str,
    events: fn(u64) -> Result<String, StorageError>,
    confirm: Option<&str>,
    act: impl FnOnce(&dyn Host) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    let grants = Grants::new_serving(
        &[
            (WORKFLOW, Tier::T1, &["questions.ask", "storage.read"]),
            (OTHER, Tier::T1, &["questions.ask"]),
            (UI, Tier::T3, &["questions.read", "questions.answer"]),
        ],
        &[("workflow", WORKFLOW)],
        &PERMISSIONS,
    )
    .expect("the grants build");
    let tx = db.transaction().expect("the request opens");
    let result = {
        let log = HostLog::writing(&tx, passing(), events);
        let runs = Runs {
            grants: &grants,
            switches: &AllOn,
            graphs: &Absent,
        };
        let caps = QuestionsCaps::new(&log, 5_000, runs);
        let providers = Providers {
            questions: &caps,
            ..Providers::NONE
        };
        let refusals = HostRefusals::new();
        let mut gateway = Gateway::new(&grants, &refusals, &AllOn);
        if let Some(capability) = confirm {
            gateway = gateway.confirming(owner_confirmed(capability));
        }
        let result = act(&Bound::new(gateway.bind(plugin), &providers));
        log.healthy().expect("the request's log stays healthy");
        result
    };
    match result.is_ok() {
        true => tx.commit().expect("the request commits"),
        false => drop(tx),
    }
    result
}

/// [`request_over`] for a call the owner did not confirm.
fn request_with<T>(
    db: &mut Connection,
    plugin: &'static str,
    events: fn(u64) -> Result<String, StorageError>,
    act: impl FnOnce(&dyn Host) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    request_over(db, plugin, events, None, act)
}

/// [`request`] for a call the owner confirmed. Inputs: also the confirmed capability.
fn confirmed_request<T>(
    db: &mut Connection,
    plugin: &'static str,
    capability: &str,
    act: impl FnOnce(&dyn Host) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    request_over(db, plugin, body, Some(capability), act)
}

/// [`request_with`] on the usual events body.
fn request<T>(
    db: &mut Connection,
    plugin: &'static str,
    act: impl FnOnce(&dyn Host) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    request_with(db, plugin, body, act)
}

/// The workflow's question under a key. Input: the key. Output: it.
fn landing(key: &str) -> questions::NewQuestion {
    questions::NewQuestion {
        project: "proj".into(),
        key: key.into(),
        run: 7,
        workflow: "fix".into(),
        question: "Land these changes?".into(),
        kind: questions::QuestionKind::Single,
        options: vec!["Land".into(), "Hold".into()],
        recommended: None,
        context: None,
    }
}

fn ask(db: &mut Connection, key: &str) -> u64 {
    request(db, WORKFLOW, |host| questions::ask(host, landing(key))).expect("the ask is taken")
}

fn listed(db: &mut Connection) -> Vec<questions::Question> {
    request(db, UI, |host| questions::list(host, "proj".into(), None))
        .expect("the page reads")
        .items
}

fn kinds(db: &Connection) -> Vec<String> {
    logged(db).into_iter().map(|(_, kind, ..)| kind).collect()
}

fn code(refusal: Refusal) -> String {
    match refusal {
        Refusal::Rejected { code } | Refusal::Failed { code } => code,
        other => panic!("{other:?}"),
    }
}

#[test]
fn only_the_workflow_plugin_may_ask() {
    let (_temp, mut db) = store();
    let refused = request(&mut db, OTHER, |host| questions::ask(host, landing("7.1")));
    assert_eq!(code(refused.unwrap_err()), "questions_ask_caller");
    assert!(listed(&mut db).is_empty());
}

#[test]
fn the_stored_asker_is_stamped_by_the_host() {
    let (_temp, mut db) = store();
    ask(&mut db, "7.1");
    let listed = listed(&mut db);
    assert_eq!(listed[0].asker, "workflow:7.fix");
    assert_eq!(listed[0].status, questions::QuestionStatus::Pending);
}

#[test]
fn an_ask_emits_its_ids_once_for_a_pending_key() {
    let (_temp, mut db) = store();
    let first = ask(&mut db, "7.1");
    assert_eq!(ask(&mut db, "7.1"), first);
    let events = logged(&db);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].1, "plugin.questions.QuestionAsked");
    let sent: serde_json::Value = serde_json::from_slice(&events[0].3).unwrap();
    assert_eq!(sent, serde_json::json!({ "id": first, "project": "proj" }));
}

#[test]
fn an_ask_whose_emit_is_refused_keeps_neither_row_nor_event() {
    let (_temp, mut db) = store();
    let refused = request_with(
        &mut db,
        WORKFLOW,
        |_| Err(StorageError("row_body".into())),
        |host| questions::ask(host, landing("7.1")),
    );
    assert_eq!(code(refused.unwrap_err()), "questions_store");
    assert!(listed(&mut db).is_empty());
    assert!(kinds(&db).is_empty());
}

#[test]
fn a_long_workflow_name_is_refused() {
    let (_temp, mut db) = store();
    let new = questions::NewQuestion {
        workflow: "w".repeat(WORKFLOW_NAME_BYTES_MAX + 1),
        ..landing("7.1")
    };
    let refused = request(&mut db, WORKFLOW, |host| questions::ask(host, new));
    assert_eq!(code(refused.unwrap_err()), "questions_ask_name");
}

#[test]
fn an_answer_needs_one_known_pick_and_stores_it_with_the_comment() {
    let (_temp, mut db) = store();
    let id = ask(&mut db, "7.1");
    for (picks, comment, expected) in [
        (vec![], Some("only words"), "questions_pick_required"),
        (vec![2], None, "questions_option_invalid"),
        (vec![0, 1], None, "questions_option_invalid"),
        (vec![0], Some("  "), "questions_answer_invalid"),
    ] {
        let refused = confirmed_request(&mut db, UI, "questions.answer", |host| {
            questions::answer(host, id, 1, picks, comment.map(String::from))
        });
        assert_eq!(code(refused.unwrap_err()), expected);
    }
    assert_eq!(
        listed(&mut db)[0].status,
        questions::QuestionStatus::Pending
    );
    let told = confirmed_request(&mut db, UI, "questions.answer", |host| {
        questions::answer(host, id, 1, vec![0], Some("after lunch".into()))
    });
    assert_eq!(told, Ok(questions::Settlement::Settled));
    let listed = listed(&mut db);
    assert_eq!(
        listed[0].answer.as_deref(),
        Some("Land\nComment: after lunch")
    );
    assert_eq!(kinds(&db)[1], "plugin.questions.QuestionSettled");
}

#[test]
fn a_second_answer_is_stale_and_emits_nothing() {
    let (_temp, mut db) = store();
    let id = ask(&mut db, "7.1");
    let answer = |db: &mut Connection| {
        confirmed_request(db, UI, "questions.answer", |host| {
            questions::answer(host, id, 1, vec![1], None)
        })
    };
    assert_eq!(answer(&mut db), Ok(questions::Settlement::Settled));
    assert_eq!(answer(&mut db), Ok(questions::Settlement::Stale));
    assert_eq!(kinds(&db).len(), 2);
}

#[test]
fn an_ungranted_plugin_cannot_answer_or_read() {
    let (_temp, mut db) = store();
    let id = ask(&mut db, "7.1");
    let answered = request(&mut db, WORKFLOW, |host| {
        questions::answer(host, id, 1, vec![0], None)
    });
    assert!(matches!(answered, Err(Refusal::NotGranted { .. })));
    let read = request(&mut db, WORKFLOW, |host| questions::counts(host, None));
    assert!(matches!(read, Err(Refusal::NotGranted { .. })));
}

#[test]
fn dismiss_many_tells_each_id_once() {
    let (_temp, mut db) = store();
    let first = ask(&mut db, "7.1");
    let second = ask(&mut db, "7.2");
    let items = [(first, 1), (second, 9), (99, 1)]
        .map(|(id, version)| questions::Read { id, version })
        .to_vec();
    let told = confirmed_request(&mut db, UI, "questions.dismiss_many", |host| {
        questions::dismiss_many(host, items)
    })
    .unwrap();
    assert_eq!(told.settled, [first]);
    assert_eq!(told.stale, [second]);
    assert_eq!(told.refused[0].code, "questions_not_found");
    let counts = request(&mut db, UI, |host| questions::counts(host, None)).unwrap();
    assert_eq!(counts.counts[0].pending, 1);
}

#[test]
fn the_asker_withdraws_its_question() {
    let (_temp, mut db) = store();
    let id = ask(&mut db, "7.1");
    let told = request(&mut db, WORKFLOW, |host| questions::withdraw(host, id, 1));
    assert_eq!(told, Ok(questions::Settlement::Settled));
    assert_eq!(
        listed(&mut db)[0].closed_by,
        Some(questions::ClosedBy::Asker)
    );
}

#[test]
fn only_an_agents_question_is_named_from_the_agent_records() {
    let (_temp, mut db) = store();
    ask(&mut db, "7.1");
    let tx = db.transaction().expect("the request opens");
    let log = HostLog::reading(&tx);
    let grants = Grants::new(&[]).expect("no grants");
    let runs = Runs {
        grants: &grants,
        switches: &AllOn,
        graphs: &Absent,
    };
    let tasks = |_: &str, _: &str| Some("A task".to_owned());
    let caps = QuestionsCaps::new(&log, 5_000, runs).naming(&tasks);
    let page = questions::Provide::list(&caps, UI, "proj".into(), None).expect("the list");
    assert_eq!(page.items[0].asker_task, "");
}
