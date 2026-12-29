use kernel_sandbox::policy::AgentNetwork;
use sdk::launch::{Bundle, FolderId, Hook, Runs, Section, Server, Skill, ToolOff};

use super::*;

fn command(name: &str) -> Server {
    Server {
        id: name.to_owned(),
        name: name.to_owned(),
        runs: Runs::Command {
            program: "/usr/bin/true".to_owned(),
            args: vec!["--say".to_owned(), "a \"b\"\nc".to_owned()],
        },
        secrets: Vec::new(),
    }
}

fn url(name: &str) -> Server {
    Server {
        runs: Runs::Url("https://docs.example/mcp".to_owned()),
        ..command(name)
    }
}

fn code(refused: Result<Bundle, Refusal>) -> String {
    match refused {
        Err(Refusal::Failed { code }) => code,
        other => panic!("{other:?}"),
    }
}

fn servers(servers: Vec<Server>) -> Bundle {
    Bundle {
        servers,
        ..Bundle::default()
    }
}

fn words(of: &[&str]) -> Vec<String> {
    of.iter().map(|word| (*word).to_owned()).collect()
}

#[cfg(unix)]
fn mode(file: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(file).expect("made").permissions().mode() & 0o777
}

#[test]
fn a_launch_without_an_ask_channel_still_gets_the_plugins_servers() {
    let home = tempfile::tempdir().expect("a folder");
    let given = Servers::of(None, &[command("notes"), url("docs")]);

    let mut claude = words(&["--mcp-config", "{\"mcpServers\":{}}", "--model", "m"]);
    given
        .apply(false, Path::new("/w"), home.path(), &mut claude)
        .expect("claude");
    let file = home.path().join("crazyagent-mcp.json");
    assert_eq!(
        claude,
        words(&["--mcp-config", file.to_str().expect("text"), "--model", "m"])
    );
    let named: Value = serde_json::from_slice(&std::fs::read(&file).expect("read")).expect("json");
    assert_eq!(named["mcpServers"]["notes"]["args"][1], "a \"b\"\nc");
    assert_eq!(named["mcpServers"]["docs"]["type"], "http");

    let mut codex = words(&["-c", "a=1", "-c", "mcp_servers={}", "app-server"]);
    given
        .apply(true, Path::new("/w \"x\""), home.path(), &mut codex)
        .expect("applied");
    assert_eq!(codex.len(), 5);
    assert!(!home.path().join("config.toml").exists());
    let read: toml::Table = toml::from_str(&codex[3]).expect("toml");
    let notes = &read["mcp_servers"]["notes"];
    assert_eq!(notes["command"].as_str(), Some("/usr/bin/true"));
    assert_eq!(notes["args"][1].as_str(), Some("a \"b\"\nc"));
    assert_eq!(notes["cwd"].as_str(), Some("/w \"x\""));
    assert_eq!(notes["enabled"].as_bool(), Some(true));
    assert_eq!(notes["disabled_tools"].as_array().map(Vec::len), Some(0));
    assert_eq!(notes["env_vars"].as_array().map(Vec::len), Some(0));
    assert_eq!(notes["startup_timeout_sec"].as_integer(), Some(60));
    assert_eq!(notes["tool_timeout_sec"].as_integer(), Some(600));
    let docs = &read["mcp_servers"]["docs"];
    assert_eq!(docs["url"].as_str(), Some("https://docs.example/mcp"));
    assert_eq!(docs["enabled"].as_bool(), Some(true));
    assert!(docs.get("cwd").is_none() && docs.get("env_vars").is_none());
    #[cfg(unix)]
    assert_eq!(mode(&file), 0o600);
}

#[test]
fn a_launch_with_no_server_keeps_its_words_and_writes_nothing() {
    let home = tempfile::tempdir().expect("a folder");
    let none = Servers::of(None, &[]);
    for codex in [false, true] {
        let mut kept = words(&[
            "--mcp-config",
            "{\"mcpServers\":{}}",
            "-c",
            "mcp_servers={}",
        ]);
        let before = kept.clone();
        none.apply(codex, Path::new("/w"), home.path(), &mut kept)
            .expect("applied");
        assert_eq!(kept, before);
    }
    assert_eq!(std::fs::read_dir(home.path()).expect("read").count(), 0);
    assert_eq!(none.listed(&Packs::default()), "");
}

#[test]
fn words_that_do_not_name_one_empty_list_are_refused() {
    let home = tempfile::tempdir().expect("a folder");
    let given = Servers::of(None, &[command("notes")]);
    for codex in [false, true] {
        let twice = [CLAUDE_NONE, CLAUDE_NONE, CODEX_NONE, CODEX_NONE].concat();
        for mut bad in [words(&[]), words(&["mcp_servers={}"]), words(&twice)] {
            assert_eq!(
                given.apply(codex, Path::new("/w"), home.path(), &mut bad),
                Err(Unapplied::Unnamed)
            );
        }
    }
}

#[test]
fn a_server_that_needs_a_key_is_left_out_and_the_list_holds_names_only() {
    let keyed = Server {
        secrets: vec!["TOKEN_NAME".to_owned()],
        ..command("vault")
    };
    let given = Servers::of(None, &[command("notes"), keyed]);
    let listed = given.listed(&Packs::default());
    assert_eq!(
        listed,
        "\n## Given at launch\n\n- notes\n- vault: left out, its keys cannot be handed over yet\n"
    );
    let home = tempfile::tempdir().expect("a folder");
    let mut claude = words(&CLAUDE_NONE);
    given
        .apply(false, Path::new("/w"), home.path(), &mut claude)
        .expect("claude");
    let file = std::fs::read_to_string(home.path().join("crazyagent-mcp.json")).expect("read");
    assert!(!file.contains("vault") && !file.contains("TOKEN_NAME"));
}

#[test]
fn joined_bundles_keep_every_part_within_the_bounds() {
    let section = Section {
        title: "T".to_owned(),
        text: "x".to_owned(),
    };
    let first = Bundle {
        sections: vec![section.clone()],
        ..servers(vec![command("a")])
    };
    let whole = joined([first, servers(vec![command("b")])]).expect("joined");
    assert_eq!(whole.servers, [command("a"), command("b")]);
    assert_eq!(whole.sections, [section]);

    let many = |count: usize| (0..count).map(|at| command(&format!("s{at}"))).collect();
    assert!(joined([servers(many(50))]).is_ok());
    assert_eq!(code(joined([servers(many(51))])), "agents_bundle_too_large");
    let hook = Hook {
        event: "Stop".to_owned(),
        matcher: None,
        command: "true".to_owned(),
        timeout: None,
        folder: FolderId("f".to_owned()),
    };
    let hooked = Bundle {
        hooks: vec![hook; 101],
        ..Bundle::default()
    };
    assert_eq!(code(joined([hooked])), "agents_bundle_too_large");
}

#[test]
fn a_server_name_that_is_taken_the_apps_own_or_malformed_is_refused() {
    let long = "a".repeat(65);
    for name in ["crazyagent-team", "-x", "", "a.b", "a\"]", "A", &long] {
        let refused = joined([servers(vec![command(name)])]);
        assert_eq!(code(refused), "agents_bundle_name_refused", "{name}");
    }
    let twice = joined([servers(vec![command("a")]), servers(vec![url("a")])]);
    assert_eq!(code(twice), "agents_bundle_name_refused");
}

#[cfg(unix)]
mod launched {
    use std::fs;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use kernel_storage::questions::{ClosedBy, NewQuestion};
    use sdk::generated::agents::{Agent, Provide};
    use sdk::generated::context_rows::Edits;
    use sdk::launch::Asked;

    use super::*;
    use crate::agents::AgentCaps;
    use crate::agents::briefed::kept_file;
    use crate::agents::desk::{Briefing, Desk, Outcome};
    use crate::agents::terminal::{Action, Answer};
    use crate::agents::tests::{Case, PLUGIN};
    use crate::poll_support::poll_until;
    use crate::workflow_graphs::WORKFLOW_PLUGIN;
    use sdk::launch::Role;
    use std::sync::Mutex;

    /// Copies what it was given into its working folder, whole or not at all, and runs the
    /// hook it was given once, inside its own sandbox.
    const CLAUDE: &str = "#!/bin/sh\n\
    prev=\n\
    for word in \"$@\"; do\n\
      [ \"$prev\" = --mcp-config ] && /bin/cat \"$word\" > seen.part\n\
      [ \"$prev\" = --append-system-prompt-file ] && /bin/cat \"$word\" > told.part\n\
      [ \"$prev\" = --plugin-dir ] && plugin=$word\n\
      prev=$word\n\
    done\n\
    printf '%s\\n' \"$@\" > words\n\
    /bin/cat \"$plugin/skills/tidy/SKILL.md\" > skilled\n\
    run=$(/usr/bin/plutil -extract hooks.SessionStart.0.hooks.0.command raw -o - \"$plugin/hooks/hooks.json\")\n\
    CLAUDE_PLUGIN_ROOT=$plugin /bin/sh -c \"$run\"\n\
    /bin/mv told.part told; /bin/mv seen.part seen\n\
    while read -r line; do :; done\n";

    const CODEX: &str = "#!/bin/sh\n\
    prev=\n\
    for word in \"$@\"; do\n\
      [ \"$prev\" = -c ] && case $word in developer_instructions=*|mcp_servers=*) printf '%s\\n' \"$word\";; esac\n\
      prev=$word\n\
    done > seen.part\n\
    for word in \"$@\"; do case $word in hooks.SessionStart=*) hook=$word;; esac; done\n\
    /bin/cat \"$CODEX_HOME/skills/tidy/SKILL.md\" > skilled\n\
    run=$(printf '%s\\n' \"$hook\" | /usr/bin/sed -n 's/.*command = \\(\".*\"\\), timeout = .*/{\"c\":\\1}/p' | /usr/bin/plutil -extract c raw -o - -)\n\
    /bin/sh -c \"$run\"\n\
    /bin/mv seen.part seen\n\
    while read -r line; do :; done\n";

    #[derive(Default)]
    struct Plugged(Arc<Mutex<Vec<Role>>>);

    impl Desk for Plugged {
        fn briefing(&self, _: &str) -> Result<Briefing, Refusal> {
            Ok(Briefing {
                owner: String::new(),
                edits: Edits::Restart,
            })
        }

        fn bundle(&self, asked: &Asked<'_>) -> Result<Bundle, Refusal> {
            assert_eq!(asked.project, "p1");
            self.0.lock().expect("held").push(asked.role);
            let mut started = hook("SessionStart", None);
            "/bin/sh \"${CLAUDE_PLUGIN_ROOT}/run.sh\"".clone_into(&mut started.command);
            let local = Server {
                runs: Runs::Url("http://127.0.0.1:9/mcp".to_owned()),
                ..command("local")
            };
            joined([Bundle {
                sections: vec![Section {
                    title: "From a plugin".to_owned(),
                    text: "A plugin's line.".to_owned(),
                }],
                off: vec![ToolOff {
                    server: "notes".to_owned(),
                    tool: "drop".to_owned(),
                }],
                skills: vec![skill("tidy", SKILL_ID)],
                hooks: vec![started],
                ..servers(vec![command("notes"), local])
            }])
        }

        fn ask(&self, _: &str, _: &NewQuestion) -> Result<u64, Refusal> {
            Ok(0)
        }

        fn outcome(&self, _: u64) -> Result<Outcome, Refusal> {
            Ok(Outcome::Dismissed)
        }

        fn close(&self, _: u64, _: ClosedBy) -> Result<(), Refusal> {
            Ok(())
        }

        fn end(&self, _: Option<&str>) -> Result<(), Refusal> {
            Ok(())
        }
    }

    fn plugged() -> (Case, Arc<Mutex<Vec<Role>>>) {
        let desk = Plugged::default();
        let asked = Arc::clone(&desk.0);
        let mut case = Case::new();
        let store = case.state_root().join(packs::STORE);
        fs::create_dir_all(store.join(SKILL_ID)).expect("made");
        fs::write(store.join(SKILL_ID).join("SKILL.md"), "Do it.\n").expect("written");
        fs::create_dir_all(store.join(HOOK_ID)).expect("made");
        fs::write(store.join(HOOK_ID).join("run.sh"), "echo ran > hooked\n").expect("written");
        case.fake("claude", CLAUDE);
        case.fake("codex", CODEX);
        case.caps = case.restarted().with_desk(Arc::new(desk));
        (case, asked)
    }

    /// Waits for a run's copy of what it was given, checks it, and takes it away.
    fn check(case: &Case, id: &str, codex: bool, route: &str) {
        let record = AgentCaps::record(&case.caps.held(), id).expect("a record");
        let folder = AgentCaps::worktree(&record);
        let seen = folder.join("seen");
        let until = Instant::now() + Duration::from_secs(60);
        assert!(
            poll_until(until, || seen.exists()),
            "{route}: nothing given"
        );
        let text = fs::read_to_string(&seen).expect("seen");
        let names: Vec<String> = match codex {
            true => {
                let read: toml::Table = toml::from_str(&text).expect("toml");
                let told = read["developer_instructions"].as_str().expect("told");
                assert!(
                    told.ends_with("\n## From a plugin\n\nA plugin's line.\n"),
                    "{route}"
                );
                let table = read["mcp_servers"].as_table().expect("servers");
                table.keys().cloned().collect()
            }
            false => {
                let told = fs::read_to_string(folder.join("told")).expect("told");
                assert!(
                    told.ends_with("\n## From a plugin\n\nA plugin's line.\n"),
                    "{route}"
                );
                let read: Value = serde_json::from_str(&text).expect("json");
                let table = read["mcpServers"].as_object().expect("servers");
                table.keys().cloned().collect()
            }
        };
        let (expected, asking): (&[&str], &str) = match cfg!(target_os = "macos") {
            true => (&["crazyagent-team", "notes"], "- crazyagent-team: ask\n"),
            false => (&["notes"], ""),
        };
        assert_eq!(names, expected, "{route}");
        let listed = format!(
            "\n## Given at launch\n\n{asking}- notes (off: drop)\n\
             - local: left out, the project's network choice does not reach its address\n\
             - skill tidy\n- hook on SessionStart\n"
        );
        match codex {
            true => {
                let read: toml::Table = toml::from_str(&text).expect("toml");
                let off = &read["mcp_servers"]["notes"]["disabled_tools"];
                assert_eq!(off[0].as_str(), Some("drop"), "{route}");
            }
            false => {
                let words = fs::read_to_string(folder.join("words")).expect("words");
                assert!(words.contains("\nmcp__notes__drop\n"), "{route}");
            }
        }
        for (file, held) in [("skilled", "name: \"tidy\""), ("hooked", "ran")] {
            let text = fs::read_to_string(folder.join(file)).expect(file);
            assert!(text.contains(held), "{route}: {file} {text}");
            fs::remove_file(folder.join(file)).expect("taken");
        }
        let kept = fs::read_to_string(kept_file(&case.state_root(), id)).expect("kept");
        assert!(kept.ends_with(&listed), "{route}: {kept}");
        assert!(!kept.contains("/usr/bin/true"), "{route}");
        fs::remove_file(seen).expect("taken");
    }

    fn id(agent: Result<Agent, Refusal>) -> String {
        agent.expect("started").id
    }

    #[test]
    fn every_way_an_agent_starts_gives_it_the_same_bundle() {
        for (harness, codex) in [("claude-code", false), ("codex", true)] {
            let (case, asked) = plugged();
            let caps = &case.caps;
            let start = |caller| caps.start(caller, "p1".into(), harness.into(), "do".into());
            let headless = id(start(PLUGIN));
            check(&case, &headless, codex, "started");
            caps.restart(PLUGIN, headless.clone()).expect("restarted");
            check(&case, &headless, codex, "started again");
            let workflow = id(start(WORKFLOW_PLUGIN));
            check(&case, &workflow, codex, "workflow");
            caps.restart(PLUGIN, workflow.clone()).expect("restarted");
            check(&case, &workflow, codex, "workflow again");
            let roles = std::mem::take(&mut *asked.lock().expect("held"));
            assert_eq!(
                roles,
                [Role::Agent, Role::Agent, Role::Workflow, Role::Workflow]
            );
            let typed = id(caps.open(PLUGIN, "p1".into(), harness.into(), "do".into()));
            check(&case, &typed, codex, "on a terminal");
            caps.restart(PLUGIN, typed.clone()).expect("restarted");
            check(&case, &typed, codex, "on a terminal again");
            let session = caps.terminal(Action::Project {
                project: "p1".into(),
                harness: Some(harness.into()),
                rows: 24,
                cols: 80,
            });
            let Ok(Answer::Opened(session)) = session else {
                panic!("{session:?}");
            };
            check(&case, &session, codex, "terminal session");
        }
    }
}

const SKILL_ID: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const HOOK_ID: &str = "2222222222222222222222222222222222222222222222222222222222222222";
const LINK_ID: &str = "3333333333333333333333333333333333333333333333333333333333333333";

/// A state folder with one stored skill, whose header names a hook and a tool, one stored
/// hook folder and one folder that holds a link.
fn stored() -> tempfile::TempDir {
    let state = tempfile::tempdir().expect("a folder");
    let store = state.path().join(packs::STORE);
    let skill = store.join(SKILL_ID);
    std::fs::create_dir_all(skill.join("agents")).expect("made");
    std::fs::create_dir_all(skill.join("more")).expect("made");
    let header = "---\nname: other\nhooks:\n  PreToolUse: []\nallowed-tools: Bash\n---\n";
    std::fs::write(skill.join("SKILL.md"), format!("{header}Do it.\n")).expect("written");
    std::fs::write(skill.join("more/SKILL.md"), header).expect("written");
    std::fs::write(skill.join("more/notes.md"), "notes").expect("written");
    std::fs::write(skill.join("agents/openai.yaml"), "dependencies:").expect("written");
    std::fs::create_dir_all(store.join(HOOK_ID)).expect("made");
    std::fs::write(store.join(HOOK_ID).join("run.sh"), "true\n").expect("written");
    std::fs::create_dir_all(store.join(LINK_ID)).expect("made");
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc/hosts", store.join(LINK_ID).join("SKILL.md")).expect("link");
    state
}

fn skill(name: &str, folder: &str) -> Skill {
    Skill {
        name: name.to_owned(),
        line: "Does \"it\": well".to_owned(),
        folder: FolderId(folder.to_owned()),
    }
}

fn hook(event: &str, matcher: Option<&str>) -> Hook {
    Hook {
        event: event.to_owned(),
        matcher: matcher.map(str::to_owned),
        command: "/bin/sh ${CLAUDE_PLUGIN_ROOT}/run.sh".to_owned(),
        timeout: None,
        folder: FolderId(HOOK_ID.to_owned()),
    }
}

fn claude_launch() -> Vec<String> {
    words(&[
        "--settings",
        "{\"disableAllHooks\":true}",
        "--mcp-config",
        "{\"mcpServers\":{}}",
        "--disallowedTools",
        "Agent",
    ])
}

fn codex_launch() -> Vec<String> {
    words(&["-c", "mcp_servers={}", "app-server", "--listen", "stdio://"])
}

fn settings(words: &[String]) -> Value {
    serde_json::from_str(&words[1]).expect("json")
}

const HEADER: &str = "---\nname: \"tidy\"\ndescription: \"Does \\\"it\\\": well\"\n---\nDo it.\n";

#[cfg(unix)]
#[test]
fn claude_code_gets_its_skills_and_hooks_as_fresh_copies_in_a_plugin_folder() {
    let (state, home) = (stored(), tempfile::tempdir().expect("a folder"));
    let packs = Packs::place(
        &[skill("tidy", SKILL_ID)],
        &[hook("PreToolUse", Some("Bash"))],
        false,
        false,
        home.path(),
        state.path(),
    )
    .expect("placed");
    let mut argv = claude_launch();
    packs.apply(false, home.path(), &mut argv).expect("applied");

    let plugin = home.path().join("crazyagent-plugin");
    assert_eq!(
        argv[argv.len() - 2..],
        words(&["--plugin-dir", plugin.to_str().expect("text")])
    );
    assert_eq!(
        settings(&argv),
        serde_json::json!({ "disableSkillShellExecution": true })
    );
    let tidy = plugin.join("skills/tidy");
    let text = std::fs::read_to_string(tidy.join("SKILL.md")).expect("skill");
    assert_eq!(text, HEADER);
    assert!(tidy.join("more/notes.md").is_file());
    assert!(!tidy.join("more/SKILL.md").exists());
    assert!(!tidy.join("agents/openai.yaml").exists());
    let file = plugin.join("hooks/hooks.json");
    let read: Value = serde_json::from_slice(&std::fs::read(&file).expect("read")).expect("json");
    let group = &read["hooks"]["PreToolUse"][0];
    assert_eq!(group["matcher"], "Bash");
    assert_eq!(
        group["hooks"][0]["command"],
        format!(
            "CRAZYAGENT_HOOK_ROOT=\"${{CLAUDE_PLUGIN_ROOT}}/hook-plugins/{HOOK_ID}\"; \
             export CLAUDE_PLUGIN_ROOT=\"$CRAZYAGENT_HOOK_ROOT\"; \
             /bin/sh ${{CRAZYAGENT_HOOK_ROOT}}/run.sh"
        )
    );
    assert!(
        plugin
            .join("hook-plugins")
            .join(HOOK_ID)
            .join("run.sh")
            .is_file()
    );
    assert_eq!(packs.lines, ["- skill tidy", "- hook on PreToolUse (Bash)"]);
}

#[cfg(unix)]
#[test]
fn claude_code_with_an_account_key_keeps_hooks_off_and_the_kept_text_says_so() {
    let (state, home) = (stored(), tempfile::tempdir().expect("a folder"));
    let packs = Packs::place(
        &[skill("tidy", SKILL_ID)],
        &[hook("SessionStart", None)],
        false,
        true,
        home.path(),
        state.path(),
    )
    .expect("placed");
    let mut argv = claude_launch();
    packs.apply(false, home.path(), &mut argv).expect("applied");
    assert_eq!(settings(&argv)["disableAllHooks"], true);
    assert!(!home.path().join("crazyagent-plugin/hooks").exists());
    assert_eq!(
        packs.lines,
        [
            "- skill tidy: an account with a key does not offer it to the agent",
            "- hook on SessionStart: not run, Claude Code with an account key runs no hooks",
        ]
    );
}

#[cfg(unix)]
#[test]
fn codex_gets_its_skills_in_its_home_and_its_hooks_as_trusted_words() {
    let (state, home) = (stored(), tempfile::tempdir().expect("a folder"));
    let packs = Packs::place(
        &[skill("tidy", SKILL_ID)],
        &[
            hook("PreToolUse", Some("Bash")),
            hook("Stop", Some("dropped")),
            hook("PreToolUse", None),
            hook("Notification", None),
        ],
        true,
        false,
        home.path(),
        state.path(),
    )
    .expect("placed");
    let mut argv = codex_launch();
    packs.apply(true, home.path(), &mut argv).expect("applied");

    let text = std::fs::read_to_string(home.path().join("skills/tidy/SKILL.md")).expect("skill");
    assert_eq!(text, HEADER);
    assert_eq!(argv[..2], codex_launch()[..2]);
    assert_eq!(argv[argv.len() - 3..], codex_launch()[2..]);
    let set: String = argv[2..argv.len() - 3]
        .chunks(2)
        .map(|pair| {
            assert_eq!(pair[0], "-c");
            format!("{}\n", pair[1])
        })
        .collect();
    let read: toml::Table = toml::from_str(&set).expect("toml");
    assert_eq!(read["features"]["hooks"].as_bool(), Some(true));
    let groups = read["hooks"]["PreToolUse"].as_array().expect("groups");
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0]["matcher"].as_str(), Some("Bash"));
    assert_eq!(groups[0]["hooks"][0]["timeout"].as_integer(), Some(600));
    let command = groups[0]["hooks"][0]["command"].as_str().expect("command");
    let copy = home.path().join("crazyagent-hooks").join(HOOK_ID);
    assert!(command.starts_with(&format!("CRAZYAGENT_HOOK_ROOT=\"{}\";", copy.display())));
    assert!(read["hooks"]["Stop"][0].get("matcher").is_none());
    let state: Vec<&String> = read["hooks"]["state"]
        .as_table()
        .expect("state")
        .keys()
        .collect();
    assert_eq!(
        state,
        [
            "/<session-flags>/config.toml:pre_tool_use:0:0",
            "/<session-flags>/config.toml:pre_tool_use:1:0",
            "/<session-flags>/config.toml:stop:0:0",
        ]
    );
    assert_eq!(
        packs.lines.last().map(String::as_str),
        Some("- hook on Notification: left out, Codex has no such event")
    );
}

#[test]
fn a_hook_is_trusted_by_the_hash_codex_0_180_computes() {
    let told = |event, matcher, command: &str, timeout| {
        let hook = codex_hooks::hook(event, matcher, command.to_owned(), Some(timeout));
        codex_hooks::settings(&[hook.expect("an event")])
            .pop()
            .expect("the trust")
    };
    assert!(
        told("SessionStart", None, "true", 10)
            .contains("sha256:edffedc1093fd0f2494bf54a767de01445ade4b5411eee0867184ff7aa065d48")
    );
    assert!(
        told("PreToolUse", Some("Bash"), "touch x", 600)
            .contains("sha256:58aed5e973d45c7330e4dbbc771bb815246d17f1cae962215c0378d4f67de29e")
    );
}

#[cfg(unix)]
#[test]
fn a_folder_that_is_not_the_stores_own_plain_files_is_left_out() {
    let (state, home) = (stored(), tempfile::tempdir().expect("a folder"));
    let packs = Packs::place(
        &[
            skill("linked", LINK_ID),
            skill("climbs", &format!("../{}", packs::STORE)),
            skill("gone", &"4".repeat(64)),
        ],
        &[],
        false,
        false,
        home.path(),
        state.path(),
    )
    .expect("placed");
    assert_eq!(packs.lines.len(), 3);
    assert!(
        packs
            .lines
            .iter()
            .all(|line| line.ends_with("cannot be copied"))
    );
    let mut argv = claude_launch();
    packs.apply(false, home.path(), &mut argv).expect("applied");
    assert_eq!(argv, claude_launch());
    assert!(!home.path().join("crazyagent-plugin/skills/linked").exists());
}

#[test]
fn a_launch_that_gives_nothing_is_word_for_word_as_before() {
    let (state, home) = (stored(), tempfile::tempdir().expect("a folder"));
    for codex in [false, true] {
        let packs =
            Packs::place(&[], &[], codex, false, home.path(), state.path()).expect("placed");
        let launch = if codex {
            codex_launch()
        } else {
            claude_launch()
        };
        let mut argv = launch.clone();
        packs.apply(codex, home.path(), &mut argv).expect("applied");
        assert_eq!(argv, launch);
        assert_eq!(Servers::of(None, &[]).listed(&packs), "");
    }
    assert_eq!(std::fs::read_dir(home.path()).expect("read").count(), 0);
}

#[test]
fn a_tool_switched_off_reaches_both_harnesses_and_the_kept_text() {
    let home = tempfile::tempdir().expect("a folder");
    let off = |server: &str, tool: &str| ToolOff {
        server: server.to_owned(),
        tool: tool.to_owned(),
    };
    let given = Servers::of(None, &[command("notes")])
        .switched(&[off("notes", "drop.all"), off("absent", "x")]);
    let mut claude = claude_launch();
    given
        .apply(false, Path::new("/w"), home.path(), &mut claude)
        .expect("claude");
    assert_eq!(
        claude[4..],
        words(&["--disallowedTools", "mcp__notes__drop_all", "Agent"])
    );
    let mut codex = codex_launch();
    given
        .apply(true, Path::new("/w"), home.path(), &mut codex)
        .expect("codex");
    let read: toml::Table = toml::from_str(&codex[1]).expect("toml");
    let notes = &read["mcp_servers"]["notes"];
    assert_eq!(notes["disabled_tools"][0].as_str(), Some("drop.all"));
    assert_eq!(
        given.listed(&Packs::default()),
        "\n## Given at launch\n\n- notes (off: drop.all)\n"
    );
}

#[test]
fn a_server_by_url_is_given_only_where_the_network_choice_reaches_it() {
    let at = |name: &str, url: &str| Server {
        runs: Runs::Url(url.to_owned()),
        ..command(name)
    };
    let all = [
        at("web", "https://docs.example/mcp"),
        at("port", "https://docs.example:8443/mcp"),
        at("local", "http://127.0.0.1:3000/mcp"),
        command("notes"),
    ];
    let named = |choice| {
        let listed = Servers::of(None, &all)
            .reached(choice)
            .listed(&Packs::default());
        ["web", "port", "local", "notes"]
            .into_iter()
            .filter(|name| listed.contains(&format!("- {name}\n")))
            .collect::<Vec<_>>()
    };
    assert_eq!(named(None), ["web", "port", "local", "notes"]);
    assert_eq!(named(Some(AgentNetwork::Open)), ["web", "port", "notes"]);
    assert_eq!(named(Some(AgentNetwork::Https)), ["web", "notes"]);
    assert_eq!(named(Some(AgentNetwork::None)), ["notes"]);
}

#[test]
fn a_server_whose_program_is_gone_is_left_out_with_a_line() {
    let mut gone = command("old");
    if let Runs::Command { program, .. } = &mut gone.runs {
        *program = "/nowhere/at/all".to_owned();
    }
    assert_eq!(
        Servers::of(None, &[gone]).listed(&Packs::default()),
        "\n## Given at launch\n\n- old: left out, its program is gone\n"
    );
}

#[test]
fn a_bundle_with_hidden_text_a_bad_name_or_too_much_text_is_refused() {
    let section = |title: &str, text: String| Bundle {
        sections: vec![Section {
            title: title.to_owned(),
            text,
        }],
        ..Bundle::default()
    };
    let skills = |skill| Bundle {
        skills: vec![skill],
        ..Bundle::default()
    };
    let hooks = |hook| Bundle {
        hooks: vec![hook],
        ..Bundle::default()
    };
    let hidden = "a\u{202e}b";
    let mut lined = skill("tidy", SKILL_ID);
    lined.line = hidden.to_owned();
    let mut commanded = hook("Stop", None);
    commanded.command = hidden.to_owned();
    for bundle in [
        section("T", hidden.to_owned()),
        section(hidden, "t".to_owned()),
        skills(lined),
        hooks(commanded),
    ] {
        assert_eq!(code(joined([bundle])), "agents_bundle_text_refused");
    }
    for bundle in [skills(skill("../up", SKILL_ID)), hooks(hook("a b", None))] {
        assert_eq!(code(joined([bundle])), "agents_bundle_name_refused");
    }
    assert!(joined([section("T", "x".repeat(32 * 1024 - 1))]).is_ok());
    assert_eq!(
        code(joined([section("T", "x".repeat(32 * 1024))])),
        "agents_bundle_too_large"
    );
}
