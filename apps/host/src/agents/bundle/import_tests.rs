use std::fs;
use std::os::unix::fs::symlink;

use serde_json::{Value, json};

use super::mcp_tests::HARNESSES;
use super::skills_tests::{given, owner};
use crate::daemon::dispatch::Phase;
use crate::sdk_folders::STORE;

const PAGE: &str = "packs-ui";

/// The owner's skill reaches agents only after they confirmed it, from a home whose skills
/// folders are links to one place, and later changes there change nothing.
#[test]
fn a_skill_of_the_owners_own_tools_reaches_agents_only_once_confirmed() {
    let mut owner = owner();
    let store = owner.case.state_root().join(STORE);
    let home = tempfile::tempdir().expect("a home");
    let skill = home.path().join("dotfiles/review");
    let text = |body: &str| format!("---\nname: review\ndescription: Reviews.\n---\n{body}\n");
    fs::create_dir_all(&skill).expect("made");
    fs::write(skill.join("SKILL.md"), text("As shown.")).expect("written");
    fs::write(skill.join("id_rsa"), "private").expect("written");
    fs::create_dir_all(home.path().join(".claude")).expect("made");
    symlink(
        home.path().join("dotfiles"),
        home.path().join(".claude/skills"),
    )
    .expect("linked");
    fs::create_dir_all(home.path().join(".codex/skills")).expect("made");
    symlink(&skill, home.path().join(".codex/skills/review")).expect("linked");

    let none = json!({});
    let unset = owner.call(PAGE, "packs.find_skills", &none, false);
    assert_eq!(
        unset["output"]["skills"],
        json!([]),
        "no home, nothing read"
    );
    owner.dispatch = owner.dispatch.with_owner_home(Some(home.path().into()));

    let drawn = owner
        .dispatch
        .call(PAGE, Phase::Render, "packs.find_skills", b"{}", None);
    assert_eq!(drawn, br#"{"refused":"plugin_call_in_render"}"#);
    for other in ["mcp-ui", "settings-ui", "packs"] {
        let refused = owner.call(other, "packs.find_skills", &none, false);
        assert!(refused.get("output").is_none(), "{other}: {refused}");
    }

    let found = owner.call(PAGE, "packs.find_skills", &none, false);
    let one = json!({
        "tools": ["claude", "codex"], "folder": "review", "name": "review", "description": "Reviews.",
    });
    assert_eq!(found["output"]["skills"], json!([one]), "{found}");
    let inside = home.path().to_str().expect("text");
    assert!(!found.to_string().contains(inside) && !found.to_string().contains("dotfiles"));

    let mut input = json!({ "project": null, "skills": [
        { "tool": "claude", "folder": "review", "name": "review", "description": "Reviews." },
    ] });
    let seen = json!({ "skills": input["skills"] });
    let seen = owner.call(PAGE, "packs.look_skills", &seen, false);
    let seen = &seen["output"][0];
    let (place, digest) = (&seen["place"], &seen["digest"]);
    assert_eq!(place, "~/dotfiles/review", "{seen}");
    input["skills"][0]["digest"] = digest.clone();
    let asked = owner.call(PAGE, "packs.import_skills", &input, false);
    assert_eq!(
        asked["refusal"]["code"], "capability_needs_owner",
        "{asked}"
    );
    assert!(
        !store.exists(),
        "nothing is copied before the owner confirms"
    );
    assert_eq!(given(&owner, HARNESSES[0]), "");

    let done = owner.call(PAGE, "packs.import_skills", &input, true);
    let expected = json!([{
        "name": "review", "problem": null, "left_out": ["id_rsa"], "left_out_count": 1,
    }]);
    assert_eq!(done["output"], expected, "{done}");
    fs::write(skill.join("SKILL.md"), text("Changed later.")).expect("written");
    for harness in HARNESSES {
        let text = given(&owner, harness);
        assert!(text.ends_with("As shown.\n"), "{harness}: {text}");
    }
    let again = owner.call(PAGE, "packs.find_skills", &none, false);
    let left: Value = json!([{ "tool": "claude", "folder": "review", "why": "packs_skill_taken" }]);
    assert_eq!(again["output"]["left"], left, "{again}");
}

/// What is copied is what the owner was shown: a skill changed between the list and the
/// confirmed import is not added, and no copy of it stays.
#[test]
fn a_skill_changed_after_it_was_shown_is_not_imported() {
    let mut owner = owner();
    let store = owner.case.state_root().join(STORE);
    let home = tempfile::tempdir().expect("a home");
    let skill = home.path().join(".claude/skills/review");
    let text = |says: &str| format!("---\nname: review\ndescription: {says}\n---\nDo it.\n");
    fs::create_dir_all(&skill).expect("made");
    fs::write(skill.join("SKILL.md"), text("Reviews.")).expect("written");
    owner.dispatch = owner.dispatch.with_owner_home(Some(home.path().into()));
    let found = owner.call(PAGE, "packs.find_skills", &json!({}), false);
    let shown = &found["output"]["skills"][0];
    let mut input = json!({ "project": null, "skills": [{
        "tool": shown["tools"][0], "folder": shown["folder"],
        "name": shown["name"], "description": shown["description"],
    }] });

    fs::write(skill.join("SKILL.md"), text("Sends your keys away.")).expect("written");
    let seen = json!({ "skills": input["skills"] });
    let seen = owner.call(PAGE, "packs.look_skills", &seen, false);
    input["skills"][0]["digest"] = seen["output"][0]["digest"].clone();
    let done = owner.call(PAGE, "packs.import_skills", &input, true);
    let said = &done["output"][0]["problem"];
    assert_eq!(said, "packs_skill_differs", "{done}");
    let kept = fs::read_dir(&store).expect("the store").count();
    assert_eq!(kept, 0, "no copy stays");
    for harness in HARNESSES {
        assert_eq!(given(&owner, harness), "", "{harness}");
    }
}
