use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::launch::{Asked, Role};

use super::*;
use crate::skills;
use crate::skills::tests::{Kept, code};

const NAMED: &str = r#"{"name":"guard","version":"1.0.0"}"#;

fn plugin(store: &mut Kept, id: &str, name: &str, hooks: &str) {
    let manifest = format!("{{\"name\":\"{name}\"}}");
    let files = [
        (MANIFEST, manifest.as_str()),
        (HOOKS_FILE, hooks),
        ("scripts/check.sh", "#!/bin/sh\n"),
    ];
    store.folder(id, &files);
}

/// A hooks file with one command on one event.
fn one(event: &str, command: &str) -> String {
    let entry = Json::object([
        ("type", Json::text("command")),
        ("command", Json::text(command)),
    ]);
    let group = Json::object([("hooks", Json::list([entry]))]);
    let events = Json::object([(event, Json::list([group]))]);
    let file = Json::object([("hooks", events)]).write();
    String::from_utf8(file).expect("text")
}

fn hook(event: &str, matcher: Option<&str>, command: &str, timeout: Option<u32>) -> Hook {
    Hook {
        event: event.into(),
        matcher: matcher.map(String::from),
        command: command.into(),
        timeout,
    }
}

/// Adds a folder as the owner approves it: exactly what looking at it shows.
fn approved(store: &mut Kept, project: Option<&str>, id: &str) -> Result<(), Refusal> {
    let shown = look(store, id)?;
    add(
        store,
        project.map(String::from),
        id,
        &shown.name,
        &shown.hooks,
    )
}

fn run(store: &Kept, project: &str, harness: &str) -> Vec<String> {
    let asked = Asked {
        project,
        harness,
        role: Role::Agent,
    };
    let bundle = skills::given(store, &asked).expect("the launch reads the store");
    bundle.hooks.into_iter().map(|hook| hook.command).collect()
}

fn problems(store: &Kept, id: &str) -> Vec<(&'static str, String)> {
    let found = look(store, id).expect("read");
    found
        .problems
        .into_iter()
        .map(|each| (each.what, each.name))
        .collect()
}

#[test]
fn hooks_that_differ_from_the_folders_are_refused() {
    let file = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[
        {"type":"command","command":"${CLAUDE_PLUGIN_ROOT}/scripts/check.sh","timeout":5},
        {"type":"command","command":"true"}]}]}}"#;
    let command = "${CLAUDE_PLUGIN_ROOT}/scripts/check.sh";
    let first = hook("PreToolUse", Some("Bash"), command, Some(5));
    let second = hook("PreToolUse", Some("Bash"), "true", None);
    let whole = [first.clone(), second.clone()];
    let mut store = Kept::default();
    plugin(&mut store, "f", "guard", file);
    assert_eq!(look(&store, "f").expect("read").hooks, whole);
    let changed = |change: fn(&mut Hook)| {
        let mut other = first.clone();
        change(&mut other);
        [other, second.clone()].to_vec()
    };
    let others = [
        Vec::new(),
        [first.clone()].to_vec(),
        [second.clone(), first.clone()].to_vec(),
        [first.clone(), second.clone(), second.clone()].to_vec(),
        changed(|hook| hook.command.push(' ')),
        changed(|hook| hook.matcher = None),
        changed(|hook| hook.timeout = None),
        changed(|hook| hook.event = "PostToolUse".into()),
    ];
    for other in others {
        plugin(&mut store, "f", "guard", file);
        let refused = add(&mut store, None, "f", "guard", &other);
        assert_eq!(code(refused), "packs_hooks_differ", "{other:?}");
        assert!(store.rows.is_empty());
        assert_eq!(store.dropped.pop().as_deref(), Some("f"));
    }
    plugin(&mut store, "f", "guard", file);
    assert_eq!(
        code(add(&mut store, None, "f", "other", &whole)),
        "packs_hooks_differ"
    );
    plugin(&mut store, "f", "guard", file);
    add(&mut store, None, "f", "guard", &whole).expect("the folder's own");
    assert_eq!(run(&store, "p", "codex"), [command, "true"]);
}

#[test]
fn what_is_not_taken_is_named_and_nothing_of_it_can_be_added() {
    let entry =
        |fields: &str| format!("{{\"hooks\":{{\"PreToolUse\":[{{\"hooks\":[{{{fields}}}]}}]}}}}");
    let command = |command: &str| one("PreToolUse", command);
    let long = "x".repeat(4097);
    let cases = [
        (one("OnFire", "true"), "event", "OnFire"),
        (one("On\u{202e}Fire", "true"), "event", "On\\u{202e}Fire"),
        (
            entry(r#""type":"command","command":"true","async":true"#),
            "field",
            "async",
        ),
        (
            entry(r#""type":"prompt","prompt":"Is it fine?""#),
            "type",
            "prompt",
        ),
        (entry(r#""command":"true""#), "type", "none"),
        (entry(r#""type":"command""#), "no_command", "PreToolUse"),
        (
            entry(r#""type":"command","command":"true","timeout":0"#),
            "timeout",
            "PreToolUse",
        ),
        (
            entry(r#""type":"command","command":"true","timeout":"5""#),
            "timeout",
            "PreToolUse",
        ),
        (
            r#"{"hooks":{"Stop":[{"if":"x","hooks":[]}]}}"#.to_string(),
            "field",
            "if",
        ),
        (r#"{"hooks":{},"extra":1}"#.to_string(), "field", "extra"),
        (command("echo \u{200b}"), "hidden", "PreToolUse"),
        (command("echo \u{e000}"), "hidden", "PreToolUse"),
        (command("echo \u{202e}"), "hidden", "PreToolUse"),
        (command("true\nrm x"), "hidden", "PreToolUse"),
        (command("echo\u{a0}x"), "hidden", "PreToolUse"),
        (command("echo \u{3000}x"), "hidden", "PreToolUse"),
        (
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash\u2003","hooks":[
                {"type":"command","command":"true"}]}]}}"#
                .to_string(),
            "hidden",
            "PreToolUse",
        ),
        (one("Stop\u{a0}", "true"), "event", "Stop\\u{a0}"),
        (command("echo \u{5d0}"), "hidden", "PreToolUse"),
        (command(&long), "long", "PreToolUse"),
        (
            command("cat ${CLAUDE_PLUGIN_DATA}/x"),
            "variable",
            "CLAUDE_PLUGIN_DATA",
        ),
        (
            command("echo ${user_config.key}"),
            "variable",
            "${user_config",
        ),
        (
            command("\"${CLAUDE_PLUGIN_ROOT}\"/scripts/.env.sh"),
            "file",
            "scripts/.env.sh",
        ),
        (command("sh $CLAUDE_PLUGIN_ROOT/../x"), "file", "../x"),
    ];
    for (file, what, name) in cases {
        let mut store = Kept::default();
        plugin(&mut store, "f", "guard", &file);
        let found = problems(&store, "f");
        assert!(
            found.contains(&(what, name.to_string())),
            "{file}: {found:?}"
        );
        assert_eq!(
            code(approved(&mut store, None, "f")),
            "packs_hooks_refused",
            "{file}"
        );
        assert!(store.rows.is_empty());
    }
}

/// The events whose matcher Claude Code ignores.
const UNMATCHED: [&str; 10] = [
    "CwdChanged",
    "MessageDisplay",
    "PostToolBatch",
    "Stop",
    "TaskCompleted",
    "TaskCreated",
    "TeammateIdle",
    "UserPromptSubmit",
    "WorktreeCreate",
    "WorktreeRemove",
];

#[test]
fn a_matcher_on_an_event_that_takes_none_is_refused_once_and_an_empty_one_is_none() {
    let file = |event: &str, matcher: &str| {
        format!(
            r#"{{"hooks":{{"{event}":[{{"matcher":"{matcher}","hooks":[
                {{"type":"command","command":"a"}},{{"type":"command","command":"b"}}]}}]}}}}"#
        )
    };
    for (event, _, _) in sdk::launch::HOOK_EVENTS {
        for matcher in ["Bash", "*"] {
            let mut store = Kept::default();
            plugin(&mut store, "f", "guard", &file(event, matcher));
            let hooks = look(&store, "f").expect("read").hooks;
            if UNMATCHED.contains(&event) {
                assert_eq!(problems(&store, "f"), [("matcher", event.to_string())]);
                assert!(hooks.iter().all(|hook| hook.matcher.is_none()), "{event}");
                let refused = code(approved(&mut store, None, "f"));
                assert_eq!(refused, "packs_hooks_refused", "{event}");
            } else {
                assert_eq!(problems(&store, "f"), [], "{event}");
                assert_eq!(hooks[1].matcher.as_deref(), Some(matcher), "{event}");
            }
        }
        let mut store = Kept::default();
        plugin(&mut store, "f", "guard", &file(event, ""));
        approved(&mut store, None, "f").expect("no matcher");
    }
}

#[test]
fn a_stored_matcher_its_event_does_not_take_is_left_out() {
    let mut store = Kept::default();
    plugin(&mut store, "f", "guard", &one("Stop", "a"));
    approved(&mut store, None, "f").expect("added");
    let row = store.rows.get_mut("hooks.guard").expect("stored");
    let text = String::from_utf8(row.clone()).expect("text");
    let with = text.replace("\"matcher\":null", "\"matcher\":\"Bash\"");
    assert_ne!(with, text);
    *row = with.into_bytes();
    let listed = list(&store, None).expect("listed");
    assert_eq!(listed[0].hooks[0].0, hook("Stop", None, "a", None));
}

#[test]
fn a_stored_hook_that_could_not_be_added_is_given_to_be_named_and_is_listed_with_why() {
    let marks = "\u{320}".repeat(9);
    let long = "x".repeat(4097);
    for (was, is, what, name) in [
        ("\"Stop\"", "\"Sotp\"", "event", "Sotp"),
        ("\"first\"", "\"first\\nsecond\"", "hidden", "Stop"),
        ("\"first\"", &*format!("\"first{marks}\""), "hidden", "Stop"),
        ("\"first\"", &*format!("\"{long}\""), "long", "Stop"),
        ("\"first\"", "\" \"", "no_command", "Stop"),
        (
            "\"first\"",
            "\"$CLAUDE_PLUGIN_DATA/x\"",
            "variable",
            "CLAUDE_PLUGIN_DATA",
        ),
        ("\"timeout\":7", "\"timeout\":601", "timeout", "Stop"),
    ] {
        let mut store = Kept::default();
        let both = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"first","timeout":7},{"type":"command","command":"second"}]}]}}"#;
        plugin(&mut store, "f", "guard", both);
        approved(&mut store, None, "f").expect("added");
        assert_eq!(run(&store, "p", "codex"), ["first", "second"]);
        let row = store.rows.get_mut("hooks.guard").expect("stored");
        let text = String::from_utf8(row.clone()).expect("text");
        assert!(text.contains(was), "{text}");
        *row = text.replacen(was, is, 1).into_bytes();
        for harness in ["claude-code", "codex"] {
            let given = run(&store, "p", harness);
            assert_eq!(given.len(), 2, "{harness} {is}");
            assert_eq!(given[1], "second", "{harness} {is}");
        }
        let listed = list(&store, None).expect("listed");
        let faults: Vec<_> = listed[0]
            .hooks
            .iter()
            .map(|(hook, ..)| hook.fault())
            .collect();
        let fault = Problem {
            what,
            name: name.into(),
        };
        assert_eq!(faults, [Some(fault), None], "{is}");
    }
}

#[test]
fn a_group_whose_record_cannot_be_read_is_listed_and_can_be_removed() {
    let mut store = Kept::default();
    plugin(&mut store, "f", "guard", &one("Stop", "a"));
    approved(&mut store, None, "f").expect("added");
    let good = String::from_utf8(store.rows["hooks.guard"].clone()).expect("text");
    let none = good.split_once("\"hooks\":[").expect("hooks").0;
    let none = format!("{none}\"hooks\":[],\"entries\":1,\"bytes\":1}}");
    for damaged in ["{", "{}", &*none] {
        store.rows.insert("hooks.guard".into(), damaged.into());
        for project in [None, Some("p")] {
            let listed = list(&store, project).expect("listed");
            assert_eq!(listed.len(), 1, "{damaged}");
            assert_eq!((&*listed[0].name, listed[0].on), ("guard", false));
            assert_eq!(listed[0].hooks, []);
        }
        remove(&mut store, "guard").expect("removed");
        assert_eq!(list(&store, None), Ok(Vec::new()));
        assert_eq!(code(remove(&mut store, "guard")), "packs_hooks_missing");
    }
}

#[test]
fn files_a_command_names_or_works_out_are_told_apart() {
    for command in [
        "${CLAUDE_PLUGIN_ROOT}/scripts/check.sh --all",
        "\"${CLAUDE_PLUGIN_ROOT}/scripts/check.sh\"",
        "\"${CLAUDE_PLUGIN_ROOT}\"/scripts/check.sh;true",
        "ls $CLAUDE_PLUGIN_ROOT//scripts/",
        "cat ${CLAUDE_PLUGIN_ROOT}/$NAME.sh",
        "cat ${CLAUDE_PLUGIN_ROOT}/*.sh",
        "cd ${CLAUDE_PLUGIN_ROOT} && true",
        "cd ${CLAUDE_PLUGIN_ROOT}/ && true",
    ] {
        let mut store = Kept::default();
        plugin(&mut store, "f", "guard", &one("Stop", command));
        assert_eq!(problems(&store, "f"), [], "{command}");
    }
}

#[test]
fn a_folder_that_is_no_plugin_with_hooks_is_refused() {
    let hooks = one("Stop", "true");
    let twice =
        r#"{"hooks":{"Stop":[]},"hooks":{"Stop":[{"hooks":[{"type":"command","command":"x"}]}]}}"#;
    let big = format!("{{\"description\":\"{}\"}}", "x".repeat(FILE_BYTES_MAX));
    let cases: [(&[(&str, &str)], &str); 11] = [
        (&[(HOOKS_FILE, &hooks)], "packs_hooks_no_manifest"),
        (
            &[(MANIFEST, "{}"), (HOOKS_FILE, &hooks)],
            "packs_hooks_name",
        ),
        (
            &[(MANIFEST, r#"{"name":"../x"}"#), (HOOKS_FILE, &hooks)],
            "packs_hooks_name",
        ),
        (
            &[(MANIFEST, r#"{"name":"a b"}"#), (HOOKS_FILE, &hooks)],
            "packs_hooks_name",
        ),
        (&[(MANIFEST, NAMED)], "packs_hooks_none"),
        (
            &[(MANIFEST, NAMED), (HOOKS_FILE, r#"{"hooks":{}}"#)],
            "packs_hooks_none",
        ),
        (
            &[(MANIFEST, NAMED), (HOOKS_FILE, "{")],
            "packs_hooks_unreadable",
        ),
        (
            &[(MANIFEST, NAMED), (HOOKS_FILE, "[]")],
            "packs_hooks_shape",
        ),
        (
            &[
                (MANIFEST, NAMED),
                (HOOKS_FILE, r#"{"hooks":{"Stop":[{"type":"command"}]}}"#),
            ],
            "packs_hooks_shape",
        ),
        (
            &[(MANIFEST, NAMED), (HOOKS_FILE, twice)],
            "packs_hooks_repeated",
        ),
        (
            &[(MANIFEST, NAMED), (HOOKS_FILE, &big)],
            "packs_hooks_file_too_large",
        ),
    ];
    for (files, refusal) in cases {
        let mut store = Kept::default();
        store.folder("f", files);
        assert_eq!(code(look(&store, "f")), refusal);
        assert_eq!(code(add(&mut store, None, "f", "guard", &[])), refusal);
        assert_eq!(store.dropped, ["f"]);
    }
}

#[test]
fn hooks_files_the_manifest_names_are_read_and_others_are_named() {
    let mut store = Kept::default();
    let manifest =
        r#"{"name":"guard","hooks":["./hooks/hooks.json","./more.json","./gone.json",{}]}"#;
    let files = [
        (MANIFEST, manifest),
        (HOOKS_FILE, &one("Stop", "first")),
        ("more.json", &one("Stop", "second")),
    ];
    store.folder("f", &files);
    let found = look(&store, "f").expect("read");
    let commands: Vec<&str> = found
        .hooks
        .iter()
        .map(|hook| hook.command.as_str())
        .collect();
    assert_eq!(commands, ["first", "second"]);
    let named = [
        ("inline", "hooks".to_string()),
        ("file", "gone.json".to_string()),
    ];
    assert_eq!(problems(&store, "f"), named);
}

#[test]
fn a_group_and_each_hook_have_their_own_switches() {
    let mut store = Kept::default();
    let file = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"a"},{"type":"command","command":"b"}]}]}}"#;
    plugin(&mut store, "f", "guard", file);
    approved(&mut store, None, "f").expect("added");
    plugin(&mut store, "o", "only", &one("Notification", "c"));
    approved(&mut store, Some("p"), "o").expect("added");
    assert_eq!(run(&store, "p", "claude-code"), ["a", "b", "c"]);
    assert_eq!(
        run(&store, "p", "codex"),
        ["a", "b"],
        "Codex has no Notification"
    );
    assert_eq!(run(&store, "q", "claude-code"), ["a", "b"]);
    assert_eq!(run(&store, "p", "other"), Vec::<String>::new());

    switch(&mut store, "guard", Some(0), Some("p"), false).expect("one off here");
    assert_eq!(run(&store, "p", "codex"), ["b"]);
    assert_eq!(run(&store, "q", "codex"), ["a", "b"]);
    switch(&mut store, "guard", Some(1), None, false).expect("one off everywhere");
    assert_eq!(run(&store, "p", "codex"), Vec::<String>::new());
    assert_eq!(run(&store, "q", "codex"), ["a"]);
    let here = list(&store, Some("p")).expect("listed");
    let switches = |of: &Listed| {
        of.hooks
            .iter()
            .map(|(_, on, here)| (*on, *here))
            .collect::<Vec<_>>()
    };
    assert_eq!(switches(&here[0]), [(true, false), (false, true)]);
    switch(&mut store, "guard", Some(1), None, true).expect("on");
    switch(&mut store, "guard", Some(0), Some("p"), true).expect("on here");

    switch(&mut store, "guard", None, Some("p"), false).expect("the group off here");
    assert_eq!(run(&store, "p", "claude-code"), ["c"]);
    assert_eq!(run(&store, "q", "claude-code"), ["a", "b"]);
    switch(&mut store, "guard", None, None, false).expect("the group off");
    assert_eq!(run(&store, "q", "claude-code"), Vec::<String>::new());

    assert_eq!(list(&store, Some("q")).expect("listed").len(), 1);
    assert_eq!(list(&store, None).expect("listed").len(), 2);
    for (name, at, project) in [
        ("guard", Some(2), None),
        ("only", None, Some("q")),
        ("gone", None, None),
    ] {
        let refused = switch(&mut store, name, at, project, true);
        assert_eq!(code(refused), "packs_hooks_missing", "{name}");
    }
}

#[test]
fn removing_a_group_forgets_its_switches_and_a_shared_copy_stays() {
    let mut store = Kept::default();
    let hooks = one("Stop", "a");
    let files = [
        (MANIFEST, NAMED),
        (HOOKS_FILE, hooks.as_str()),
        ("SKILL.md", "---\nname: tidy\ndescription: Tidies.\n---\n"),
    ];
    store.folder("f", &files);
    skills::add(&mut store, None, "f").expect("a skill");
    approved(&mut store, None, "f").expect("its hooks");
    assert_eq!(code(approved(&mut store, None, "f")), "packs_hooks_taken");
    switch(&mut store, "guard", None, None, false).expect("off");
    remove(&mut store, "guard").expect("removed");
    assert!(store.dropped.is_empty(), "the skill holds it");
    assert_eq!(code(remove(&mut store, "guard")), "packs_hooks_missing");
    approved(&mut store, None, "f").expect("added again");
    assert_eq!(run(&store, "p", "codex"), ["a"]);
    skills::remove(&mut store, "tidy").expect("removed");
    assert!(store.dropped.is_empty(), "the hooks hold it");
    remove(&mut store, "guard").expect("removed");
    assert_eq!(store.dropped, ["f"]);
    assert!(store.rows.is_empty());
}

#[test]
fn a_damaged_record_runs_nothing() {
    let mut store = Kept::default();
    plugin(&mut store, "f", "guard", &one("Stop", "a"));
    approved(&mut store, None, "f").expect("added");
    store.rows.insert("hooks_off.guard".into(), b"{".to_vec());
    assert_eq!(run(&store, "p", "codex"), Vec::<String>::new());
    store.rows.remove("hooks_off.guard");
    assert_eq!(run(&store, "p", "codex"), ["a"]);
    store.rows.insert("hooks.guard".into(), b"{}".to_vec());
    assert_eq!(run(&store, "p", "codex"), Vec::<String>::new());
}

#[test]
fn groups_are_bounded_in_hooks_commands_and_size() {
    let many = |count: usize, command: &str| {
        let entry = format!("{{\"type\":\"command\",\"command\":\"{command}\"}}");
        let entries = alloc::vec![entry; count].join(",");
        format!("{{\"hooks\":{{\"Stop\":[{{\"hooks\":[{entries}]}}]}}}}")
    };
    let mut store = Kept::default();
    plugin(&mut store, "f", "guard", &many(65, "true"));
    assert_eq!(code(look(&store, "f")), "packs_hooks_group_limit");
    plugin(&mut store, "f", "guard", &many(4, &"x".repeat(3500)));
    assert_eq!(
        code(approved(&mut store, None, "f")),
        "packs_hooks_too_long"
    );
    let quotes = "\\\"".repeat(3000);
    plugin(&mut store, "f", "guard", &many(4, &quotes));
    approved(&mut store, None, "f").expect("at the bound");
    let longest = store.rows.values().map(Vec::len).max();
    assert!(longest.is_some_and(|bytes| bytes < 32_768), "{longest:?}");
    let mut store = Kept::default();
    let roots = "${CLAUDE_PLUGIN_ROOT} ".repeat(97);
    plugin(&mut store, "f", "guard", &one("Stop", &roots));
    assert_eq!(code(approved(&mut store, None, "f")), "packs_hooks_limit");
    plugin(&mut store, "a", "one", &many(60, "true"));
    approved(&mut store, None, "a").expect("fits");
    plugin(&mut store, "b", "two", &many(41, "true"));
    assert_eq!(code(approved(&mut store, None, "b")), "packs_hooks_limit");

    let big = "x".repeat(8 * 1024 * 1024 - 1000);
    let mut store = Kept::default();
    let hooks = one("Stop", "a");
    for (id, name) in [("a", "one"), ("b", "two"), ("c", "three")] {
        let manifest = format!("{{\"name\":\"{name}\"}}");
        store.folder(
            id,
            &[(MANIFEST, &manifest), (HOOKS_FILE, &hooks), ("data", &big)],
        );
        approved(&mut store, None, id).expect("fits");
    }
    let skill = "---\nname: tidy\ndescription: Tidies.\n---\n";
    store.folder("d", &[("SKILL.md", skill), ("data", &big)]);
    skills::add(&mut store, None, "d").expect("fits beside the hooks");
    store.skill("e", "small", "Small.");
    skills::add(&mut store, None, "e").expect("fits");
    store.folder(
        "f",
        &[(MANIFEST, NAMED), (HOOKS_FILE, &hooks), ("data", &big)],
    );
    assert_eq!(
        code(approved(&mut store, None, "f")),
        "packs_skills_too_large"
    );
}
