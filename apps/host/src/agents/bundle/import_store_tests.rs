use std::fs;
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime};

use kernel_common::names::ENGINE_DATABASE;
use kernel_storage::fs_home::home;
use rusqlite::{Connection, TransactionBehavior};
use sdk::generated::storage::Provide as _;
use serde_json::{Value, json};

use super::mcp_tests::Owner;
use super::skills_tests::owner;
use crate::daemon::dispatch::{Dispatch, Phase, Picking};
use crate::poll_support::poll_until;
use crate::projects_served_tests::owner_confirmed;
use crate::sdk_folders::{STORE, claims};
use crate::sdk_storage::StorageCaps;
use crate::serving::{self, Serving};
use crate::store;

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
        skill["problem"] = seen["problem"].clone();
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

/// Long enough for any call of these rows that waits for nothing.
const SOON: Duration = Duration::from_secs(20);

fn call(dispatch: &Dispatch, capability: &str, input: &Value, confirmed: bool) -> Value {
    let confirmed = confirmed.then(|| owner_confirmed(capability));
    let input = input.to_string();
    let reply = dispatch.call(PAGE, Phase::Act, capability, input.as_bytes(), confirmed);
    serde_json::from_slice(&reply).expect("a reply")
}

/// Adds files to a skill, so that writing its copy takes a while.
fn grow(home: &Path, name: &str) {
    for at in 0..60 {
        let file = format!(".claude/skills/{name}/part{at}.txt");
        fs::write(home.join(file), "x".repeat(at)).expect("written");
    }
}

/// Imports skills and, while their copy is on its way to the disk and cannot end, runs
/// `meanwhile`. Output: the reply of the import and what the other work gave.
fn while_copying<T: Send>(
    owner: &Owner,
    project: Option<&str>,
    skills: &[Value],
    meanwhile: impl FnOnce(&Dispatch) -> T + Send,
) -> (Value, T) {
    let store = owner.case.state_root().join(STORE);
    let writing = || {
        let names = fs::read_dir(&store).into_iter().flatten().flatten();
        names
            .into_iter()
            .any(|entry| entry.file_name().to_string_lossy().starts_with(".partial-"))
    };
    let input = json!({ "project": project, "skills": skills });
    let dispatch = &owner.dispatch;
    std::thread::scope(|scope| {
        let import = scope.spawn(|| call(dispatch, "packs.import_skills", &input, true));
        let mut halted = None;
        let began = poll_until(Instant::now() + SOON, || {
            let held = writing().then(claims::halted);
            halted = held.filter(|_| writing());
            halted.is_some()
        });
        assert!(began && !import.is_finished(), "the copy is on its way");
        let (told, answer) = mpsc::channel();
        scope.spawn(move || told.send(meanwhile(dispatch)));
        let answer = answer.recv_timeout(SOON);
        drop(halted);
        let done = import.join().expect("ended");
        (done, answer.expect("the other work waits for no copy"))
    })
}

fn problems(done: &Value) -> Vec<&Value> {
    let skills = done["output"].as_array().expect("an output").iter();
    skills.map(|skill| &skill["problem"]).collect()
}

#[test]
fn another_write_gets_through_while_a_skill_is_copied() {
    let (owner, home) = having(&["review", "deploy"]);
    grow(home.path(), "deploy");
    import(&owner, None, &picked(&owner, &["review"]));
    let skills = picked(&owner, &["deploy"]);
    let (done, switched) = while_copying(&owner, None, &skills, |dispatch| {
        let off = json!({ "name": "review", "project": null, "on": false });
        call(dispatch, "packs.switch_skill", &off, false)
    });
    assert_eq!(switched["output"], Value::Null, "{switched}");
    assert!(switched.get("output").is_some(), "{switched}");
    assert_eq!(problems(&done), [&Value::Null], "{done}");
    assert_eq!(listed(&owner), ["deploy", "review"]);
}

/// A project of the owner's in a projects folder of its own. Output: its id and the folder.
fn project(owner: &Owner) -> (String, tempfile::TempDir) {
    let folder = tempfile::tempdir().expect("a folder");
    fs::create_dir(folder.path().join("shop")).expect("made");
    let mut db = store::open(&owner.case.state_root()).expect("the store");
    let tx = db.transaction().expect("a write");
    home::set_home(&tx, &folder.path().canonicalize().expect("real")).expect("saved");
    tx.commit().expect("stored");
    let shop = json!({ "folder": "shop" });
    let added = owner.call("projects-ui", "projects.adopt", &shop, false);
    let id = added["output"]["id"].as_str().or(added["output"].as_str());
    (id.expect("a project").to_owned(), folder)
}

#[test]
fn a_project_removed_while_its_skills_are_copied_gets_none_of_them() {
    let (owner, home) = having(&["deploy"]);
    grow(home.path(), "deploy");
    let skills = picked(&owner, &["deploy"]);
    let gone = json!({ "kind": "failed", "code": "packs_project_gone" });
    let never = import(&owner, Some("p9"), &skills);
    assert_eq!(never["refusal"], gone, "{never}");
    assert_eq!(
        copies(&owner),
        0,
        "nothing is copied for a project not there"
    );

    let (shop, _folder) = project(&owner);
    let (done, removed) = while_copying(&owner, Some(&shop), &skills, |dispatch| {
        let project = json!({ "project": shop });
        let confirmed = Some(owner_confirmed("projects.remove"));
        let project = project.to_string();
        let reply = dispatch.call(
            "project-ui",
            Phase::Act,
            "projects.remove",
            project.as_bytes(),
            confirmed,
        );
        serde_json::from_slice::<Value>(&reply).expect("a reply")
    });
    assert!(removed.get("output").is_some(), "{removed}");
    assert_eq!(done["refusal"], gone, "{done}");
    assert!(listed(&owner).is_empty());
    assert_eq!(copies(&owner), 0, "its copy goes");
    let (shop, _folder) = project(&owner);
    let done = import(&owner, Some(&shop), &skills);
    assert_eq!(problems(&done), [&Value::Null], "{done}");
}

fn switch_page(dispatch: &Dispatch, on: bool) {
    let input = json!({ "id": PAGE, "on": on, "stop_runs": false }).to_string();
    let capability = "app_settings.switch_plugin";
    let confirmed = Some(owner_confirmed(capability));
    let reply = dispatch.call(
        "settings-ui",
        Phase::Act,
        capability,
        input.as_bytes(),
        confirmed,
    );
    let reply: Value = serde_json::from_slice(&reply).expect("a reply");
    assert!(reply.get("output").is_some(), "{reply}");
}

#[test]
fn a_page_turned_off_while_its_skills_are_copied_adds_none() {
    let (owner, home) = having(&["deploy"]);
    grow(home.path(), "deploy");
    let skills = picked(&owner, &["deploy"]);
    let (done, ()) = while_copying(&owner, None, &skills, |dispatch| {
        switch_page(dispatch, false);
    });
    assert_eq!(done["refusal"]["code"], "plugin_off", "{done}");
    assert_eq!(copies(&owner), 0, "its copy goes");
    switch_page(&owner.dispatch, true);
    assert!(listed(&owner).is_empty());
}

#[test]
fn two_imports_of_one_skill_at_once_add_it_once_with_its_copy() {
    let (owner, home) = having(&["deploy"]);
    grow(home.path(), "deploy");
    let skills = picked(&owner, &["deploy"]);
    let input = json!({ "project": null, "skills": skills });
    let dispatch = &owner.dispatch;
    let both: [Value; 2] = std::thread::scope(|scope| {
        [(); 2]
            .map(|()| scope.spawn(|| call(dispatch, "packs.import_skills", &input, true)))
            .map(|import| import.join().expect("ended"))
    });
    let mut said: Vec<String> = both
        .iter()
        .map(|done| problems(done)[0].to_string())
        .collect();
    said.sort();
    assert_eq!(said, ["\"packs_skill_taken\"", "null"], "{both:?}");
    assert_eq!(copies(&owner), 1);
    let detail = json!({ "name": "deploy", "from": "0" });
    let detail = owner.call(PAGE, "packs.skill", &detail, false);
    assert_eq!(detail["output"]["text"], "Do it.\n", "{detail}");
}

/// Picks a folder that holds one skill, as the owner does in the app's dialog. Output: the id
/// of its copy.
fn pick(owner: &Owner, name: &str) -> String {
    let picked = tempfile::tempdir().expect("a folder");
    let text = format!("---\nname: {name}\ndescription: Does {name}.\n---\nDo it.\n");
    fs::write(picked.path().join("SKILL.md"), text).expect("written");
    let folder = picked.path().canonicalize().expect("real");
    let value = json!(["skill", folder.to_str().expect("text")]).to_string();
    let kept = owner.dispatch.pick(Picking::KeepFolder, &value);
    let kept: Value = serde_json::from_slice(&kept).expect("a reply");
    kept["folder"].as_str().expect("an id").to_owned()
}

/// Makes a copy look as if it was made two days ago.
fn aged(owner: &Owner, id: &str) {
    let copy = owner.case.state_root().join(STORE).join(id);
    let then = SystemTime::now() - Duration::from_secs(2 * 24 * 3600);
    let copy = fs::File::open(copy).expect("a copy");
    copy.set_modified(then).expect("aged");
}

/// Puts a copy into the store that no pick and no import of this host made, as one that ended
/// between the copy and its record leaves it. Output: its id.
fn orphan(owner: &Owner, name: &str) -> String {
    let store = owner.case.state_root().join(STORE);
    fs::create_dir_all(&store).expect("the store");
    let id = format!("{name:0>64}");
    fs::create_dir(store.join(&id)).expect("a copy");
    fs::write(store.join(&id).join("SKILL.md"), "left").expect("written");
    id
}

fn stands(owner: &Owner, id: &str) -> bool {
    owner.case.state_root().join(STORE).join(id).is_dir()
}

#[test]
fn a_copy_left_without_a_record_goes_a_day_later_and_no_other_does() {
    let (owner, _home) = having(&["review", "deploy"]);
    import(&owner, None, &picked(&owner, &["review"]));
    let recorded = picked(&owner, &["review"])[0]["digest"].clone();
    let recorded = recorded.as_str().expect("an id").to_owned();
    let open_pick = pick(&owner, "tidy");
    let (left, young) = (orphan(&owner, "a"), orphan(&owner, "b"));
    for id in [&recorded, &open_pick, &left] {
        aged(&owner, id);
    }
    pick(&owner, "another");
    assert!(!stands(&owner, &left), "a pick clears it");
    for id in [&recorded, &open_pick, &young] {
        assert!(stands(&owner, id), "{id}");
    }

    let left = orphan(&owner, "c");
    aged(&owner, &left);
    import(&owner, None, &picked(&owner, &["deploy"]));
    assert!(!stands(&owner, &left), "an import clears it");
    let add = json!({ "project": null, "folder": open_pick });
    let added = owner.call(PAGE, "packs.add_skill", &add, false);
    assert_eq!(added["output"], "tidy", "{added}");
}

#[test]
fn a_refused_import_leaves_the_same_copy_the_owner_picked() {
    let (owner, home) = having(&["review"]);
    let older = "---\nname: review\ndescription: Does review.\n---\nDid it.\n";
    let file = home.path().join(".claude/skills/review/SKILL.md");
    fs::write(file, older).expect("written");
    import(&owner, None, &picked(&owner, &["review"]));
    skill(home.path(), "review");
    let open_pick = pick(&owner, "review");
    let skills = picked(&owner, &["review"]);
    assert_eq!(skills[0]["digest"], json!(open_pick), "one copy for both");
    let done = import(&owner, None, &skills);
    assert_eq!(problems(&done), [&json!("packs_skill_taken")], "{done}");
    assert!(stands(&owner, &open_pick), "its sheet is still open");
}

#[test]
fn an_import_reports_why_the_host_could_not_read_a_skill() {
    let (owner, home) = having(&["review"]);
    let folder = home.path().join(".claude/skills/review");
    std::os::unix::fs::symlink(folder.join("SKILL.md"), folder.join("again.md")).expect("linked");
    let done = import(&owner, None, &picked(&owner, &["review"]));
    assert_eq!(problems(&done), [&json!("folders_link")], "{done}");
}

#[test]
fn no_copy_goes_while_a_record_cannot_be_read() {
    let (owner, _home) = having(&[]);
    let left = orphan(&owner, "a");
    aged(&owner, &left);
    let mut db = store::open(&owner.case.state_root()).expect("the store");
    let mut put = |value: &str| {
        let tx = db.transaction().expect("a write");
        let log = serving::writing(&tx, &Arc::new(Serving::new()));
        let storage = StorageCaps::new(&log, 1);
        let put = storage.put("packs", "skill.x".to_owned(), value.into());
        put.expect("put");
        drop(log);
        tx.commit().expect("stored");
    };
    put("damaged");
    assert!(owner.dispatch.sweep_folders(), "the log is told");
    assert!(!owner.dispatch.sweep_folders(), "and only once");
    pick(&owner, "tidy");
    assert!(stands(&owner, &left), "it may be the one the record names");
    put(&json!({ "folder": left }).to_string());
    pick(&owner, "tidy");
    assert!(stands(&owner, &left), "a record names it");
    put(&json!({ "folder": "another" }).to_string());
    pick(&owner, "tidy");
    assert!(!stands(&owner, &left));
}
