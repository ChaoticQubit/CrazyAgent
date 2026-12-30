use serde_json::{Value, json};

use super::Phase;
use crate::block_on;
use crate::session::owner::tests::{asked, naming};
use crate::session::tests::{Reply, Stub};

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
                    "There was no time left to look at its files"
                ],
                ["Description", "Is late."],
                ["Skill", "gone"],
                ["From", "Claude Code, folder gone"],
                ["Will not be imported", "Its files could not be read"],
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
        }
        let input = json!({ "project": null, "skills": skills });
        let import = session.call("packs-ui", Phase::Act, "packs.import_skills", &input);
        let ask = import.await["ask"].clone();
        skills[0]["digest"] = json!("a".repeat(64));
        skills[1]["digest"] = Value::Null;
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
        let row = json!(["Will not be imported", "Its files could not be read"]);
        assert!(ask["rows"].as_array().expect("rows").contains(&row));
        let sent: Value = serde_json::from_str(ask["detail"].as_str().unwrap()).unwrap();
        assert_eq!(sent["skills"][0]["digest"], Value::Null);
    });
}
