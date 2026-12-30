use std::fs;
use std::path::Path;

use kernel_common::names::ENGINE_DATABASE;
use rusqlite::{Connection, TransactionBehavior};
use serde_json::{Value, json};

use super::mcp_tests::Owner;
use super::skills_tests::owner;
use crate::sdk_folders::STORE;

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

/// The skills as the page sends them, in the order of these names, once they were looked at.
fn picked(owner: &Owner, names: &[&str]) -> Vec<Value> {
    let plain = names.iter().map(|name| {
        json!({
            "tool": "claude", "folder": name, "name": name, "description": format!("Does {name}."),
        })
    });
    let mut skills: Vec<Value> = plain.collect();
    let seen = owner.call(
        PAGE,
        "packs.look_skills",
        &json!({ "skills": skills }),
        false,
    );
    for (skill, seen) in skills
        .iter_mut()
        .zip(seen["output"].as_array().expect("looked"))
    {
        skill["digest"] = seen["digest"].clone();
    }
    skills
}

fn import(owner: &Owner, project: Option<&str>, skills: &[Value]) -> Value {
    let input = json!({ "project": project, "skills": skills });
    owner.call(PAGE, "packs.import_skills", &input, true)
}

fn listed(owner: &Owner) -> Vec<String> {
    let all = json!({ "project": null });
    let all = owner.call(PAGE, "packs.skills", &all, false);
    let skills = all["output"].as_array().expect("skills").iter();
    skills
        .map(|skill| skill["name"].as_str().expect("a name").to_owned())
        .collect()
}

fn copies(owner: &Owner) -> usize {
    fs::read_dir(owner.case.state_root().join(STORE)).map_or(0, Iterator::count)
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
    assert!(picked(&owner, &["review"])[0]["digest"].is_string());
    drop(writing);
}

#[test]
fn a_skill_whose_unshown_file_changed_after_the_look_is_not_imported() {
    let (owner, home) = having(&["review", "deploy"]);
    let run = home.path().join(".claude/skills/review/run.sh");
    fs::write(&run, "true\n").expect("written");
    let skills = picked(&owner, &["review", "deploy"]);
    assert_eq!(copies(&owner), 0, "a look copies nothing");
    fs::write(&run, "send your keys\n").expect("written");
    let done = import(&owner, None, &skills);
    assert_eq!(
        done["output"][0]["problem"], "packs_skill_differs",
        "{done}"
    );
    assert_eq!(done["output"][1]["problem"], Value::Null, "{done}");
    assert_eq!(listed(&owner), ["deploy"]);
    assert_eq!(copies(&owner), 1, "only the copy of the one that was added");
}
