use std::fs;
use std::path::Path;

use kernel_common::names::ENGINE_DATABASE;
use rusqlite::{Connection, TransactionBehavior};
use serde_json::{Value, json};

use super::mcp_tests::Owner;
use super::skills_tests::owner;

const PAGE: &str = "packs-ui";

fn skill(home: &Path, name: &str) {
    let folder = home.join(".claude/skills").join(name);
    fs::create_dir_all(&folder).expect("made");
    let text = format!("---\nname: {name}\ndescription: Does {name}.\n---\nDo it.\n");
    fs::write(folder.join("SKILL.md"), text).expect("written");
}

/// A host whose owner has these skills in Claude Code. Output: the host and the owner's home.
fn having(names: &[&str]) -> (Owner, tempfile::TempDir) {
    let mut owner = owner();
    let home = tempfile::tempdir().expect("a home");
    for name in names {
        skill(home.path(), name);
    }
    owner.dispatch = owner.dispatch.with_owner_home(Some(home.path().into()));
    (owner, home)
}

fn found(owner: &Owner) -> Value {
    owner.call(PAGE, "packs.find_skills", &json!({}), false)
}

#[test]
fn looking_for_skills_waits_for_no_write() {
    let (owner, _home) = having(&["review"]);
    let database = owner.case.state_root().join(ENGINE_DATABASE);
    let mut other = Connection::open(database).expect("the store");
    let writing = other
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .expect("the write lock");
    let answer = found(&owner);
    assert_eq!(answer["output"]["skills"][0]["name"], "review", "{answer}");
    drop(writing);
}
