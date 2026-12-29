use super::tests::{call, call_seeing, store};
use rusqlite::Connection;
use sdk::generated::settings::{self, Guide};

fn guided_store() -> (tempfile::TempDir, Connection) {
    let (temp, db) = store();
    kernel_storage::questions::initialize(&db).unwrap();
    (temp, db)
}

fn asked(db: &Connection, status: &str) {
    db.execute(
        "INSERT INTO questions (project, key, asker, question, kind, options_json, status, version, created_ms)
         VALUES ('app', ?1, 'agent:1', 'Which?', 'text', '[]', ?1, 1, 1)",
        [status],
    )
    .unwrap();
}

const NOTHING: Guide = Guide {
    hidden: false,
    project: false,
    agent: false,
    question: false,
    accepted: false,
};

#[test]
fn a_fresh_store_ticks_nothing_and_hiding_is_kept() {
    let (_temp, mut db) = guided_store();
    assert_eq!(
        call(&mut db, |host| settings::guide(host)).unwrap(),
        NOTHING
    );
    call(&mut db, |host| settings::hide_guide(host, true)).unwrap();
    assert!(call(&mut db, |host| settings::guide(host)).unwrap().hidden);
    call(&mut db, |host| settings::hide_guide(host, false)).unwrap();
    assert!(!call(&mut db, |host| settings::guide(host)).unwrap().hidden);
}

#[test]
fn only_an_answered_question_ticks_the_question_step() {
    let (_temp, mut db) = guided_store();
    asked(&db, "pending");
    asked(&db, "dismissed");
    assert!(
        !call(&mut db, |host| settings::guide(host))
            .unwrap()
            .question
    );
    asked(&db, "answered");
    assert!(
        call(&mut db, |host| settings::guide(host))
            .unwrap()
            .question
    );
}

#[test]
fn accepted_is_false_until_an_agent_was_accepted() {
    let (_temp, mut db) = guided_store();
    let started = call_seeing(&mut db, (true, false), |host| settings::guide(host)).unwrap();
    assert!(started.agent && !started.accepted);
    let landed = call_seeing(&mut db, (true, true), |host| settings::guide(host)).unwrap();
    assert!(landed.agent && landed.accepted);
}
