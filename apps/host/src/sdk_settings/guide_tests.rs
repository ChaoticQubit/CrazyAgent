use super::demo::{self, Made};
use super::tests::{call, call_seeing, store};
use crate::serving::Serving;
use rusqlite::Connection;
use sdk::generated::settings::{self, Guide};
use std::sync::Arc;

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
    demo: None,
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

#[test]
fn the_demo_is_the_project_in_the_folder_the_app_made_and_never_one_of_its_name() {
    let (temp, mut db) = guided_store();
    let home = temp.path().canonicalize().unwrap().join("home");
    let folder = home.join("CrazyAgent demo");
    std::fs::create_dir_all(&folder).unwrap();
    kernel_storage::fs_home::home::initialize(&db).unwrap();
    let mut record = vec![1, 4];
    record.extend_from_slice(b"mine\x0f\x00CrazyAgent demo\x00\x00");
    db.execute(
        "INSERT INTO plugin_records(plugin,key,value,put_seq) VALUES('projects','p/mine',?1,1)",
        [record],
    )
    .unwrap();
    let tx = db.transaction().unwrap();
    kernel_storage::fs_home::home::set_home(&tx, &home).unwrap();
    tx.commit().unwrap();
    let mut named = |id: Option<String>| {
        let folder = folder.to_str().unwrap().to_owned();
        let made = Made {
            folder,
            id,
            whole: true,
        };
        demo::save(&mut db, &Arc::new(Serving::new()), &made, 1).unwrap();
        call(&mut db, |host| settings::guide(host)).unwrap().demo
    };
    assert_eq!(named(None), None);
    assert_eq!(named(Some("0:0".to_owned())), None);
    assert_eq!(named(demo::identity_at(&folder)), Some("mine".to_owned()));
}
