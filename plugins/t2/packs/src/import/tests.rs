use alloc::format;
use alloc::string::ToString;
use alloc::vec;

use sdk::generated::folders::{FoundFolder, LookedFolder};

use super::*;
use crate::skills::tests::Kept;
use crate::skills::{self, add, list};

/// Tools whose skills are lists, and the copies asked of them.
#[derive(Default)]
struct Owned {
    claude: Vec<FoundFolder>,
    codex: Vec<FoundFolder>,
    refuses: Option<(&'static str, &'static str)>,
    asked: Vec<String>,
}

fn failed(code: &str) -> Refusal {
    Refusal::Failed { code: code.into() }
}

fn folder(folder: &str, same: &str, name: &str, description: &str) -> FoundFolder {
    FoundFolder {
        folder: folder.into(),
        same: same.into(),
        head: format!("---\nname: {name}\ndescription: {description}\n---\n"),
        problem: None,
    }
}

impl Tools for Owned {
    fn found(&self, tool: &str, from: u32) -> Result<FoundFolders, Refusal> {
        if let Some((refused, code)) = self.refuses
            && refused == tool
        {
            return Err(failed(code));
        }
        let all = match tool {
            "claude" => &self.claude,
            _ => &self.codex,
        };
        let from = from as usize;
        let end = all.len().min(from + 32);
        Ok(FoundFolders {
            folders: all[from..end].to_vec(),
            next: (end < all.len()).then_some(end as u32),
        })
    }

    fn look(&self, _: &str, folder: &str) -> Result<LookedFolder, Refusal> {
        match folder {
            "linked" => Err(failed("folders_link")),
            "barred" => Err(Refusal::PluginOff {
                capability: "folders.look_found",
            }),
            _ => Ok(LookedFolder {
                digest: folder.into(),
                place: (folder == "far").then(|| "~/dotfiles/far".into()),
            }),
        }
    }

    /// The copy of a folder has the folder's name as its id.
    fn keep(&mut self, tool: &str, folder: &str) -> Result<KeptFolder, Refusal> {
        self.asked.push(format!("{tool}/{folder}"));
        match folder {
            "linked" => Err(failed("folders_link")),
            "barred" => Err(Refusal::PluginOff {
                capability: "folders.keep_found",
            }),
            _ => Ok(KeptFolder {
                id: folder.into(),
                left_out: vec![".env".into()],
                left_out_count: 1,
            }),
        }
    }
}

fn offered(found: &FoundSkills) -> Vec<(String, String)> {
    let skills = found.skills.iter();
    skills
        .map(|skill| (skill.tools.join("+"), skill.name.clone()))
        .collect()
}

fn left(found: &FoundSkills) -> Vec<(String, String, String)> {
    let left = found.left.iter();
    left.map(|one| (one.tool.clone(), one.folder.clone(), one.why.clone()))
        .collect()
}

fn wanted(folder: &str, name: &str, description: &str) -> WantedSkill {
    WantedSkill {
        tool: "claude".into(),
        folder: folder.into(),
        name: name.into(),
        description: description.into(),
        digest: Some(folder.into()),
        problem: None,
    }
}

/// Copies the picked skills and adds them.
fn import(
    store: &mut Kept,
    tools: &mut dyn Tools,
    project: Option<&str>,
    picked: &[WantedSkill],
) -> Vec<ImportedSkill> {
    let copied = copy(store, tools, picked);
    super::add(store, project, copied).expect("added")
}

fn pairs<const N: usize>(all: [(&str, &str); N]) -> Vec<(String, String)> {
    let all = all.into_iter();
    all.map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

fn threes<const N: usize>(all: [(&str, &str, &str); N]) -> Vec<(String, String, String)> {
    let all = all.into_iter();
    all.map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
        .collect()
}

#[test]
fn a_skill_both_tools_have_at_one_place_is_offered_once() {
    let tools = Owned {
        claude: vec![folder("review", "1", "review", "Reviews.")],
        codex: vec![
            folder("deploy", "2", "deploy", "Deploys."),
            folder("review", "1", "review", "Reviews."),
        ],
        ..Owned::default()
    };
    let found = find(&Kept::default(), &tools).expect("found");
    assert_eq!(
        offered(&found),
        pairs([("claude+codex", "review"), ("codex", "deploy")])
    );
    assert_eq!(found.skills[0].description, "Reviews.");
    assert!(found.left.is_empty() && found.more == 0 && found.left_more == 0);
    assert!(tools.asked.is_empty(), "nothing is copied");
}

#[test]
fn what_cannot_be_imported_is_named_with_why_and_hides_no_other() {
    let mut store = Kept::default();
    store.skill("here", "here", "Is here.");
    add(&mut store, Some("p1".into()), "here").expect("added");
    let unread = FoundFolder {
        head: String::new(),
        problem: Some("folders_link".into()),
        ..folder("inside", "3", "x", "x")
    };
    let tools = Owned {
        claude: vec![
            folder("here", "1", "here", "Is here."),
            folder("Loud", "2", "Loud", "Is loud."),
            unread,
            folder("review", "4", "review", "Reviews."),
        ],
        codex: vec![
            folder("here", "1", "here", "Is here."),
            folder("mine", "5", "review", "Reviews otherwise."),
            folder("last", "6", "last", "Is last."),
        ],
        ..Owned::default()
    };
    let found = find(&store, &tools).expect("found");
    assert_eq!(
        offered(&found),
        pairs([("claude", "review"), ("codex", "last")])
    );
    assert_eq!(
        left(&found),
        threes([
            ("claude", "here", "packs_skill_taken"),
            ("claude", "Loud", "packs_skill_name"),
            ("claude", "inside", "folders_link"),
            ("codex", "mine", "packs_skill_twice"),
        ])
    );
}

#[test]
fn a_tool_whose_folder_cannot_be_read_does_not_hide_the_other() {
    for code in ["folders_failed", "folders_too_many", "folders_unsafe"] {
        let tools = Owned {
            codex: vec![folder("review", "1", "review", "Reviews.")],
            refuses: Some(("claude", code)),
            ..Owned::default()
        };
        let found = find(&Kept::default(), &tools).expect("found");
        assert_eq!(offered(&found), pairs([("codex", "review")]));
        assert_eq!(left(&found), threes([("claude", "", code)]));
    }
    let tools = Owned {
        refuses: Some(("claude", "folders_unsupported")),
        ..Owned::default()
    };
    let refused = find(&Kept::default(), &tools).expect_err("refused");
    assert_eq!(refused, failed("folders_unsupported"));
}

#[test]
fn past_what_one_list_holds_the_rest_is_counted() {
    let many = |kind: &str, name: fn(usize) -> String| -> Vec<FoundFolder> {
        let all = 0..70;
        all.map(|at| {
            folder(
                &format!("{kind}{at}"),
                &format!("{kind}{at}"),
                &name(at),
                "Is.",
            )
        })
        .collect()
    };
    let tools = Owned {
        claude: many("good", |at| format!("s{at}")),
        codex: many("bad", |at| format!("S{at}")),
        ..Owned::default()
    };
    let found = find(&Kept::default(), &tools).expect("found");
    assert_eq!((found.skills.len(), found.more), (64, 6));
    assert_eq!((found.left.len(), found.left_more), (64, 6));
}

#[test]
fn each_picked_skill_is_copied_and_added_and_one_refused_stops_no_other() {
    let mut store = Kept::default();
    store.skill("review", "review", "Reviews.");
    store.skill("deploy", "deploy", "Deploys.");
    let mut tools = Owned::default();
    let picked = [
        wanted("linked", "linked", "Links."),
        wanted("review", "review", "Reviews."),
        wanted("deploy", "deploy", "Deploys."),
    ];
    let done = import(&mut store, &mut tools, Some("p1"), &picked);
    let said: Vec<(&str, Option<&str>)> = done
        .iter()
        .map(|one| (one.name.as_str(), one.problem.as_deref()))
        .collect();
    assert_eq!(
        said,
        [
            ("linked", Some("folders_link")),
            ("review", None),
            ("deploy", None)
        ]
    );
    assert_eq!(done[1].left_out, [".env"]);
    assert_eq!((done[0].left_out_count, done[1].left_out_count), (0, 1));
    assert_eq!(
        tools.asked,
        ["claude/linked", "claude/review", "claude/deploy"]
    );
    let listed = list(&store, None).expect("listed");
    assert_eq!(listed.len(), 2);
    assert!(
        listed
            .iter()
            .all(|one| one.project.as_deref() == Some("p1"))
    );
}

#[test]
fn a_skill_that_is_not_the_one_shown_is_not_added_and_its_copy_goes() {
    for (name, description) in [("review", "Reviews."), ("other", "Reviews now.")] {
        let mut store = Kept::default();
        store.skill("review", name, "Reviews now.");
        let picked = [wanted("review", "review", description)];
        let done = import(&mut store, &mut Owned::default(), None, &picked);
        assert_eq!(done[0].problem.as_deref(), Some("packs_skill_differs"));
        assert!(done[0].left_out.is_empty());
        assert_eq!(store.dropped, ["review"]);
        assert!(list(&store, None).expect("listed").is_empty());
    }
}

#[test]
fn a_found_skill_shows_the_code_of_a_blank_that_is_no_space_and_is_added_as_shown() {
    let tools = Owned {
        claude: vec![folder("review", "1", "review", "Reviews\u{202f}all.")],
        ..Owned::default()
    };
    let mut store = Kept::default();
    store.skill("review", "review", "Reviews\u{202f}all.");
    let found = find(&store, &tools).expect("found");
    let shown = found.skills[0].description.as_str();
    assert_eq!(shown, "Reviews\\u{202f}all.");
    let picked = [wanted("review", "review", shown)];
    let done = import(&mut store, &mut Owned::default(), None, &picked);
    assert_eq!(done[0].problem, None);
}

#[test]
fn a_skill_already_there_is_refused_and_its_shared_copy_stays() {
    let mut store = Kept::default();
    store.skill("review", "review", "Reviews.");
    let picked = [
        wanted("review", "review", "Reviews."),
        wanted("review", "review", "Reviews."),
    ];
    let done = import(&mut store, &mut Owned::default(), None, &picked);
    assert_eq!(done[0].problem, None);
    assert_eq!(done[1].problem.as_deref(), Some("packs_skill_taken"));
    assert!(store.dropped.is_empty());
}

fn quoted(text: &str) -> String {
    let text = text.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{text}\"")
}

/// The bytes of the call that imports all that was found, as a text in a message to the host.
fn message_bytes(found: &FoundSkills) -> usize {
    let skills: Vec<String> = found
        .skills
        .iter()
        .map(|one| {
            format!(
                "{{\"tool\":{},\"folder\":{},\"name\":{},\"description\":{},\"digest\":{},\"problem\":null}}",
                quoted("claude"),
                quoted(&one.folder),
                quoted(&one.name),
                quoted(&one.description),
                quoted(&"d".repeat(64)),
            )
        })
        .collect();
    let project = quoted(&"p".repeat(256));
    let input = format!(
        "{{\"project\":{project},\"skills\":[{}]}}",
        skills.join(",")
    );
    quoted(&input).len()
}

#[test]
fn all_that_is_offered_can_be_sent_back_in_one_message() {
    let escaped = format!("{}{}", "\\".repeat(512), "x".repeat(500));
    let blanks = format!("x{}{}", "\u{a0}".repeat(400), "x".repeat(200));
    for long in [escaped, "x".repeat(612), blanks] {
        let tools = Owned {
            claude: (0..64)
                .map(|at| folder(&"f".repeat(255), &format!("{at}"), &format!("s{at}"), &long))
                .collect(),
            ..Owned::default()
        };
        let found = find(&Kept::default(), &tools).expect("found");
        let sent = message_bytes(&found);
        assert!(sent <= 61_000 && sent > 55_000, "{sent}");
        assert_eq!(found.skills.len() + found.more as usize, 64);
    }
}

#[test]
fn two_links_of_one_tool_and_a_folder_with_a_bad_name_hide_nothing() {
    let named = FoundFolder {
        problem: Some("folders_name".into()),
        ..folder("odd", "2", "deploy", "Deploys.")
    };
    let tools = Owned {
        claude: vec![
            folder("a", "1", "review", "Reviews."),
            folder("b", "1", "review", "Reviews."),
            named,
        ],
        codex: vec![folder("deploy", "2", "deploy", "Deploys.")],
        ..Owned::default()
    };
    let found = find(&Kept::default(), &tools).expect("found");
    assert_eq!(
        offered(&found),
        pairs([("claude", "review"), ("codex", "deploy")])
    );
    assert_eq!(left(&found), threes([("claude", "odd", "folders_name")]));
}

#[test]
fn a_refusal_of_any_kind_after_a_skill_was_added_still_tells_of_that_one() {
    let mut store = Kept::default();
    store.skill("review", "review", "Reviews.");
    let picked = [
        wanted("review", "review", "Reviews."),
        wanted("barred", "barred", "Is barred."),
    ];
    let done = import(&mut store, &mut Owned::default(), None, &picked);
    assert_eq!(done[0].problem, None);
    assert_eq!(done[1].problem.as_deref(), Some("packs_skill_failed"));
}

#[test]
fn a_look_says_what_a_copy_would_hold_and_where_a_link_leads() {
    let picked = ["review", "far", "linked", "barred"].map(|folder| wanted(folder, "x", "Is."));
    let seen = look(&Owned::default(), &picked);
    let said: Vec<_> = seen
        .iter()
        .map(|one| {
            let texts = [&one.digest, &one.place, &one.problem];
            texts.map(|text| text.as_deref())
        })
        .collect();
    assert_eq!(
        said,
        [
            [Some("review"), None, None],
            [Some("far"), Some("~/dotfiles/far"), None],
            [None, None, Some("folders_link")],
            [None, None, Some("packs_skill_failed")],
        ]
    );
}

#[test]
fn a_skill_whose_files_are_not_the_ones_looked_at_is_not_added_and_its_copy_goes() {
    let mut store = Kept::default();
    store.skill("review", "review", "Reviews.");
    let picked = [WantedSkill {
        digest: Some("another".into()),
        ..wanted("review", "review", "Reviews.")
    }];
    let done = import(&mut store, &mut Owned::default(), None, &picked);
    assert_eq!(done[0].problem.as_deref(), Some("packs_skill_differs"));
    assert!(done[0].left_out.is_empty());
    assert_eq!(store.dropped, ["review"]);
    assert!(list(&store, None).expect("listed").is_empty());
}

#[test]
fn a_skill_nobody_looked_at_is_neither_copied_nor_added() {
    let mut store = Kept::default();
    store.skill("review", "review", "Reviews.");
    let mut tools = Owned::default();
    let picked = [WantedSkill {
        digest: None,
        ..wanted("review", "review", "Reviews.")
    }];
    let done = import(&mut store, &mut tools, None, &picked);
    assert_eq!(done[0].problem.as_deref(), Some("packs_skill_unlooked"));
    assert!(tools.asked.is_empty(), "nothing is copied");
    assert!(list(&store, None).expect("listed").is_empty());
}

#[test]
fn a_skill_the_look_refused_is_not_copied_and_keeps_the_looks_reason() {
    let mut store = Kept::default();
    let mut tools = Owned::default();
    let refused = WantedSkill {
        digest: None,
        problem: Some("folders_too_large".into()),
        ..wanted("review", "review", "Reviews.")
    };
    let done = import(&mut store, &mut tools, None, &[refused]);
    assert_eq!(done[0].problem.as_deref(), Some("folders_too_large"));
    assert!(tools.asked.is_empty(), "nothing is copied");
    assert!(list(&store, None).expect("listed").is_empty());
}

#[test]
fn copying_reads_nothing_of_what_is_added_and_adds_nothing() {
    let mut store = Kept::default();
    store.skill("review", "review", "Reviews.");
    store
        .rows
        .insert("skill.review".into(), b"damaged".to_vec());
    let before = store.rows.clone();
    let picked = [wanted("review", "review", "Reviews.")];
    let copied = copy(&store, &mut Owned::default(), &picked);
    assert!(copied[0].record.is_ok(), "the store is asked only later");
    assert_eq!(store.rows, before);
}

#[test]
fn every_folder_a_skill_or_a_hook_names_is_held_and_one_unread_record_stops_the_answer() {
    let mut store = Kept::default();
    for (key, value) in [
        ("skill.review", r#"{"folder":"a","more":1}"#),
        ("hooks.guard", r#"{"folder":"b"}"#),
        ("hooks_off.guard.p1", "[]"),
    ] {
        store.rows.insert(key.into(), value.into());
    }
    let held = skills::held(&store).expect("held");
    assert_eq!(held.into_iter().collect::<Vec<_>>(), ["a", "b"]);
    for (key, value) in [
        ("skill.damaged", "{"),
        ("hooks.damaged", r#"{"name":"guard"}"#),
        ("later.kind", r#"{"folder":"c"}"#),
    ] {
        let mut other = Kept::default();
        other.rows.clone_from(&store.rows);
        other.rows.insert(key.into(), value.into());
        let refused = skills::held(&other).expect_err(key);
        assert_eq!(refused, failed("packs_records_unread"), "{key}");
    }
}

#[test]
fn the_records_the_plugin_itself_writes_all_say_what_they_hold() {
    let mut store = Kept::default();
    store.skill("one", "review", "Reviews.");
    skills::add(&mut store, None, "one").expect("added");
    let hooks = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"true"}]}]}}"#;
    let manifest = r#"{"name":"guard"}"#;
    let files = [
        (".claude-plugin/plugin.json", manifest),
        ("hooks/hooks.json", hooks),
    ];
    store.folder("two", &files);
    let shown = crate::hooks::look(&store, "two").expect("looked");
    crate::hooks::add(&mut store, None, "two", &shown.name, &shown.hooks).expect("added");
    crate::hooks::switch(&mut store, "guard", Some(0), Some("p1"), false).expect("off");
    let held = skills::held(&store).expect("held");
    assert_eq!(held.into_iter().collect::<Vec<_>>(), ["one", "two"]);
}
