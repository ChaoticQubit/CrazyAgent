use sdk::launch::{Bundle, FolderId, Hook, Runs, Section, Server};

use super::*;

fn command(name: &str) -> Server {
    Server {
        id: name.to_owned(),
        name: name.to_owned(),
        runs: Runs::Command {
            program: "/usr/bin/notes".to_owned(),
            args: vec!["--say".to_owned(), "a \"b\"\nc\u{7f}".to_owned()],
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
    assert_eq!(named["mcpServers"]["notes"]["args"][1], "a \"b\"\nc\u{7f}");
    assert_eq!(named["mcpServers"]["docs"]["type"], "http");

    let mut codex = words(&["-c", "a=1", "-c", "mcp_servers={}", "app-server"]);
    given
        .apply(true, Path::new("/w \"x\""), home.path(), &mut codex)
        .expect("applied");
    assert_eq!(codex.len(), 5);
    assert!(!home.path().join("config.toml").exists());
    let read: toml::Table = toml::from_str(&codex[3]).expect("toml");
    let notes = &read["mcp_servers"]["notes"];
    assert_eq!(notes["command"].as_str(), Some("/usr/bin/notes"));
    assert_eq!(notes["args"][1].as_str(), Some("a \"b\"\nc\u{7f}"));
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
    assert_eq!(none.listed(), "");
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
    let listed = given.listed();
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

    /// Copies what it was given into its working folder, whole or not at all.
    const CLAUDE: &str = "#!/bin/sh\n\
    prev=\n\
    for word in \"$@\"; do\n\
      [ \"$prev\" = --mcp-config ] && /bin/cat \"$word\" > seen.part\n\
      [ \"$prev\" = --append-system-prompt-file ] && /bin/cat \"$word\" > told.part\n\
      prev=$word\n\
    done\n\
    /bin/mv told.part told; /bin/mv seen.part seen\n\
    while read -r line; do :; done\n";

    const CODEX: &str = "#!/bin/sh\n\
    prev=\n\
    for word in \"$@\"; do\n\
      [ \"$prev\" = -c ] && case $word in developer_instructions=*|mcp_servers=*) printf '%s\\n' \"$word\";; esac\n\
      prev=$word\n\
    done > seen.part\n\
    /bin/mv seen.part seen\n\
    while read -r line; do :; done\n";

    struct Plugged;

    impl Desk for Plugged {
        fn briefing(&self, _: &str) -> Result<Briefing, Refusal> {
            Ok(Briefing {
                owner: String::new(),
                edits: Edits::Restart,
            })
        }

        fn bundle(&self, asked: &Asked<'_>) -> Result<Bundle, Refusal> {
            assert_eq!(asked.project, "p1");
            joined([Bundle {
                sections: vec![Section {
                    title: "From a plugin".to_owned(),
                    text: "A plugin's line.".to_owned(),
                }],
                ..servers(vec![command("notes")])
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

    fn plugged() -> Case {
        let mut case = Case::new();
        case.fake("claude", CLAUDE);
        case.fake("codex", CODEX);
        case.caps = case.restarted().with_desk(Arc::new(Plugged));
        case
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
        let (expected, listed): (&[&str], &str) = match cfg!(target_os = "macos") {
            true => (
                &["crazyagent-team", "notes"],
                "\n## Given at launch\n\n- crazyagent-team: ask\n- notes\n",
            ),
            false => (&["notes"], "\n## Given at launch\n\n- notes\n"),
        };
        assert_eq!(names, expected, "{route}");
        let kept = fs::read_to_string(kept_file(&case.state_root(), id)).expect("kept");
        assert!(kept.ends_with(listed), "{route}: {kept}");
        assert!(!kept.contains("/usr/bin/notes"), "{route}");
        fs::remove_file(seen).expect("taken");
    }

    fn id(agent: Result<Agent, Refusal>) -> String {
        agent.expect("started").id
    }

    #[test]
    fn every_way_an_agent_starts_gives_it_the_same_bundle() {
        for (harness, codex) in [("claude-code", false), ("codex", true)] {
            let case = plugged();
            let caps = &case.caps;
            let start = |caller| caps.start(caller, "p1".into(), harness.into(), "do".into());
            let headless = id(start(PLUGIN));
            check(&case, &headless, codex, "started");
            caps.restart(PLUGIN, headless.clone()).expect("restarted");
            check(&case, &headless, codex, "started again");
            let workflow = id(start(WORKFLOW_PLUGIN));
            check(&case, &workflow, codex, "workflow");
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
