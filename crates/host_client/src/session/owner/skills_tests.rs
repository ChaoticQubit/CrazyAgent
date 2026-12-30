use serde_json::{Value, json};

use super::Phase;
use crate::block_on;
use crate::session::owner::tests::{asked, naming};
use crate::session::tests::{Reply, Stub};

/// The code of a look and what the sheet says for it.
const REASONS: [(&str, &str); 14] = [
    ("folders_changed", "A file changed while it was read."),
    ("folders_empty", "That folder has no files to keep."),
    ("folders_failed", "Its files could not be read."),
    ("folders_gone", "It is no longer there."),
    (
        "folders_later",
        "There was no time left to look at its files.",
    ),
    (
        "folders_left_out",
        "Every file there is hidden, or it or its folder has a name that looks like a key.",
    ),
    (
        "folders_link",
        "That folder holds a link or a second name of a file.",
    ),
    (
        "folders_name",
        "A file name in that folder hides characters.",
    ),
    (
        "folders_special",
        "That folder holds something that is not a plain file.",
    ),
    (
        "folders_too_large",
        "A folder can be up to 200 files, 8 MB and 8 folders deep.",
    ),
    (
        "folders_unsafe",
        "It leads to your home folder, the app's data or a place with your keys or sign-ins.",
    ),
    (
        "folders_unsupported",
        "Skills and hooks can't be added on Windows yet.",
    ),
    ("folders_unknown", "The app can't use it."),
    ("packs_skill_failed", "The app can't use it."),
];

/// A host that could not read one skill for each code of [`REASONS`], named as its folder.
fn refusing(request: &Value) -> Reply {
    if request["capability"] != "packs.look_skills" || request["op"] != "call" {
        return naming(request);
    }
    let input: Value = serde_json::from_str(request["input"].as_str().unwrap()).unwrap();
    let seen: Vec<Value> = input["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|skill| json!({ "digest": null, "place": null, "problem": skill["folder"] }))
        .collect();
    Reply::Text(json!({ "output": seen }).to_string())
}

#[test]
fn the_sheet_says_why_each_skill_will_not_be_imported() {
    block_on(async {
        let stub = Stub::start(refusing).await;
        let skills: Vec<Value> = REASONS
            .iter()
            .map(|(code, _)| skill("claude", code, code, "Is."))
            .collect();
        let input = json!({ "project": null, "skills": skills });
        let import = stub.session();
        let import = import.call("packs-ui", Phase::Act, "packs.import_skills", &input);
        let ask = import.await["ask"].clone();
        let said: Vec<&str> = ask["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .filter(|row| row[0] == "Will not be imported")
            .map(|row| row[1].as_str().expect("words"))
            .collect();
        assert_eq!(said, REASONS.map(|(_, words)| words));
    });
}

/// A host that looked at the skills of an import: one a link leads to, one in its own place and
/// two it could not read.
fn looking(request: &Value) -> Reply {
    if request["capability"] != "packs.look_skills" || request["op"] != "call" {
        return naming(request);
    }
    assert_eq!(request["phase"], "act");
    let input: Value = serde_json::from_str(request["input"].as_str().unwrap()).unwrap();
    let skills = input["skills"].as_array().unwrap().iter();
    let seen: Vec<Value> = skills
        .map(|skill| match skill["folder"].as_str().unwrap() {
            "review" => {
                json!({ "digest": "a".repeat(64), "place": "~/dotfiles/review", "problem": null })
            }
            "late" => json!({ "digest": null, "place": null, "problem": "folders_later" }),
            "gone" => json!({ "digest": null, "place": null, "problem": "folders_gone" }),
            _ => json!({ "digest": "b".repeat(64), "place": null, "problem": null }),
        })
        .collect();
    Reply::Text(json!({ "output": seen }).to_string())
}

fn skill(tool: &str, folder: &str, name: &str, says: &str) -> Value {
    json!({ "tool": tool, "folder": folder, "name": name, "description": says })
}

#[test]
fn the_sheet_for_an_import_names_the_project_and_each_skill_with_where_it_really_lies() {
    block_on(async {
        let stub = Stub::start(looking).await;
        let session = stub.session();
        let asked = async |input: &Value| {
            let import = session.call("packs-ui", Phase::Act, "packs.import_skills", input);
            import.await["ask"].clone()
        };
        let long = format!("{} end", "x".repeat(1000));
        let mut input = json!({ "project": null, "skills": [
            skill("claude", "review", "review", &long),
            skill("codex", "old\u{202e}", "deploy", "Deploys."),
            skill("claude", "late", "late", "Is late."),
            skill("claude", "gone", "gone", "Is gone."),
        ] });
        let ask = asked(&input).await;
        assert_eq!(ask["action"], "Import skills");
        let words = ask["words"].as_str().expect("what it changes");
        let unread = "Only the name and description of each skill are shown here. The rest of its files come along unread.";
        assert!(words.contains(unread), "{words}");
        let hidden = "Files and folders with names that look like keys are left out, except Markdown files named for keys or tokens, such as api-keys.md. Hidden files are left out too, except the .claude-plugin and .codex-plugin folders at the top.";
        assert!(words.ends_with(hidden), "{words}");
        assert_eq!(
            ask["rows"],
            json!([
                ["Project", "Every project"],
                ["Skill", "review"],
                ["From", "Claude Code, folder review"],
                ["Reached by a link to", "~/dotfiles/review"],
                ["Description", long],
                ["Skill", "deploy"],
                ["From", "Codex, folder old\\u202e"],
                ["Description", "Deploys."],
                ["Skill", "late"],
                ["From", "Claude Code, folder late"],
                [
                    "Will not be imported",
                    "There was no time left to look at its files."
                ],
                ["Description", "Is late."],
                ["Skill", "gone"],
                ["From", "Claude Code, folder gone"],
                ["Will not be imported", "It is no longer there."],
                ["Description", "Is gone."],
            ])
        );
        assert_eq!(ask["open"], false);
        input["project"] = json!("p1");
        assert_eq!(asked(&input).await["rows"][0], json!(["Project", "Shop"]));
        let fields = input.as_object_mut().expect("fields");
        fields.remove("project");
        let every = json!(["Project", "Every project"]);
        assert_eq!(asked(&input).await["rows"][0], every);
        input["skills"][1]["path"] = json!("/etc");
        let odd = asked(&input).await;
        assert_eq!(odd["open"], true, "a field no row names opens what is sent");
    });
}

#[test]
fn an_approved_import_is_bound_to_the_files_the_host_looked_at_whatever_the_page_sent() {
    block_on(async {
        let stub = Stub::start(looking).await;
        let session = stub.session();
        let mut skills = [
            skill("claude", "review", "review", "Reviews."),
            skill("claude", "gone", "gone", "Is gone."),
        ];
        for skill in &mut skills {
            skill["digest"] = json!("c".repeat(64));
            skill["problem"] = json!("folders_link");
        }
        let input = json!({ "project": null, "skills": skills });
        let import = session.call("packs-ui", Phase::Act, "packs.import_skills", &input);
        let ask = import.await["ask"].clone();
        skills[0]["digest"] = json!("a".repeat(64));
        skills[1]["digest"] = Value::Null;
        skills[0]["problem"] = Value::Null;
        skills[1]["problem"] = json!("folders_gone");
        let bound = json!({ "project": null, "skills": skills });
        let detail = ask["detail"].as_str().expect("what is sent");
        assert_eq!(serde_json::from_str::<Value>(detail).unwrap(), bound);
        let ticket = ask["ticket"].as_u64().expect("a ticket");
        session.settle(ticket, true, None).await;
        let seen = stub.seen.lock().unwrap().clone();
        let sent: Vec<Value> = seen
            .iter()
            .filter(|request| request["op"] == "confirm" || request.get("confirm").is_some())
            .map(|request| serde_json::from_str(request["input"].as_str().unwrap()).unwrap())
            .collect();
        assert_eq!(sent, [bound.clone(), bound]);
    });
}

#[test]
fn an_import_the_host_could_not_look_at_binds_to_nothing_and_says_so() {
    block_on(async {
        let input =
            json!({ "project": null, "skills": [skill("claude", "a", "review", "Reviews.")] });
        let ask = asked("packs.import_skills", input).await;
        let row = json!(["Will not be imported", "Its files could not be read."]);
        assert!(ask["rows"].as_array().expect("rows").contains(&row));
        let sent: Value = serde_json::from_str(ask["detail"].as_str().unwrap()).unwrap();
        assert_eq!(sent["skills"][0]["digest"], Value::Null);
        assert_eq!(sent["skills"][0]["problem"], Value::Null);
    });
}
