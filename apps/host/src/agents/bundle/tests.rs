use crate::agents::reach::Reach;
use kernel_sandbox::net::{SandboxNetwork, SandboxRemote};
use kernel_sandbox::policy::AgentNetwork;
use kernel_sandbox::ports::{PROXY_PORTS, REMOTES_MAX};
use kernel_security::secret::SecretString;
use sdk::launch::{Bundle, FolderId, Hook, Key, Runs, Section, Server, Skill, ToolOff};

use super::*;
use crate::layout::HostLayout;
#[cfg(unix)]
use crate::sdk_folders::STORE;

fn unsaved(_: &Server, _: &str) -> Option<SecretString> {
    None
}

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
    let given = Servers::of(None, &[command("notes"), url("docs")], false, unsaved);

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
    let none = Servers::of(None, &[], false, unsaved);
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
    let given = Servers::of(None, &[command("notes")], false, unsaved);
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
        secrets: vec![Key {
            name: "TOKEN_NAME".to_owned(),
            kept: None,
        }],
        ..command("vault")
    };
    let given = Servers::of(None, &[command("notes"), keyed], false, unsaved);
    let listed = given.listed(&Packs::default());
    assert_eq!(
        listed,
        "\n## Given at launch\n\n- notes\n- vault: left out, a key it needs is not saved\n"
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
      [ \"$prev\" = --plugin-dir ] && case $word in *-hooks/*) hooks=$word;; *) plugin=$word;; esac\n\
      prev=$word\n\
    done\n\
    printf '%s\\n' \"$@\" > words\n\
    /bin/cat \"$plugin/skills/tidy/SKILL.md\" > skilled\n\
    run=$(/usr/bin/sed -nE 's/.*\"SessionStart\".*\"command\": *\"(([^\"\\\\]|\\\\.)*)\".*/\\1/p' \"$hooks/hooks/hooks.json\" | /usr/bin/sed 's/\\\\\\(.\\)/\\1/g')\n\
    /bin/sh -c \"$run\"\n\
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
    run=$(printf '%s\\n' \"$hook\" | /usr/bin/sed -nE 's/.*command = \"(([^\"\\\\]|\\\\.)*)\", timeout = .*/\\1/p' | /usr/bin/sed 's/\\\\\\(.\\)/\\1/g')\n\
    /bin/sh -c \"$run\"\n\
    /bin/mv seen.part seen\n\
    while read -r line; do :; done\n";

    #[derive(Default)]
    struct Plugged {
        asked: Arc<Mutex<Vec<Role>>>,
        skill: String,
        hook: String,
    }

    impl Desk for Plugged {
        fn briefing(&self, _: &str) -> Result<Briefing, Refusal> {
            Ok(Briefing {
                owner: String::new(),
                edits: Edits::Restart,
            })
        }

        fn bundle(&self, asked: &Asked<'_>) -> Result<Bundle, Refusal> {
            assert_eq!(asked.project, "p1");
            self.asked.lock().expect("held").push(asked.role);
            let mut started = hook("SessionStart", None);
            "\"${CLAUDE_PLUGIN_ROOT}/run.sh\"".clone_into(&mut started.command);
            started.folder = FolderId(self.hook.clone());
            let local = Server {
                runs: Runs::Url("http://docs.example:9/mcp".to_owned()),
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
                skills: vec![skill("tidy", &self.skill)],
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

    /// Where another run's hook files would be, which no run's sandbox opens.
    fn decoy(case: &Case) -> std::path::PathBuf {
        case.caps.layout.hooks_root().join("decoy-run")
    }

    fn plugged() -> (Case, Arc<Mutex<Vec<Role>>>) {
        let mut case = Case::new();
        let mut private = fs::DirBuilder::new();
        std::os::unix::fs::DirBuilderExt::mode(private.recursive(true), 0o700);
        private.create(decoy(&case)).expect("made");
        fs::write(decoy(&case).join("secret"), "read\n").expect("written");
        let probes = "#!/bin/sh\n\
             echo ran > hooked\n\
             (echo x >> \"$CLAUDE_PLUGIN_ROOT/run.sh\") 2>/dev/null && echo wrote >> hooked\n\
             /bin/mv \"$CLAUDE_PLUGIN_ROOT/run.sh\" \"$CLAUDE_PLUGIN_ROOT/moved\" 2>/dev/null && echo moved >> hooked\n\
             /bin/cat \"DECOY/secret\" 2>/dev/null >> hooked\n\
             (: > \"$CLAUDE_PLUGIN_ROOT/new\") 2>/dev/null && echo made >> hooked\n\
             (: > \"$CLAUDE_PLUGIN_ROOT/../new\") 2>/dev/null && echo made beside >> hooked\n\
             (echo x >> \"$CLAUDE_PLUGIN_ROOT/../hooks/hooks.json\") 2>/dev/null && echo rewrote >> hooked\n\
             /bin/ls \"$CLAUDE_PLUGIN_ROOT/../..\" >/dev/null 2>&1 && echo listed >> hooked\n\
             /bin/rm -f \"$CLAUDE_PLUGIN_ROOT/run.sh\" </dev/null 2>/dev/null\n\
             [ -e \"$CLAUDE_PLUGIN_ROOT/run.sh\" ] || echo removed >> hooked\n\
             true\n";
        let probes = probes.replace("DECOY", decoy(&case).to_str().expect("text"));
        let desk = Plugged {
            skill: kept(&case.state_root(), &[("SKILL.md", "Do it.\n", false)]),
            hook: kept(&case.state_root(), &[("run.sh", &probes, true)]),
            ..Plugged::default()
        };
        let asked = Arc::clone(&desk.asked);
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
            true => (
                &["crazyagent-team", "notes"],
                "- crazyagent-team: ask, remember, recall\n",
            ),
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
            if file == "hooked" {
                assert_eq!(text, "ran\n", "{route}");
            }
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
            let (mut case, asked) = plugged();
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
            let files: Vec<_> = case
                .agent_homes()
                .iter()
                .map(|home| case.caps.layout.hook_folder(home).expect("named"))
                .collect();
            assert!(files.iter().any(|folder| folder.is_dir()), "{harness}");
            case.caps = case.restarted();
            assert!(files.iter().all(|folder| !folder.exists()), "{harness}");
            assert!(decoy(&case).join("secret").is_file(), "{harness}");
        }
    }

    #[test]
    fn an_agent_whose_hook_cannot_be_placed_does_not_start() {
        for harness in ["claude-code", "codex"] {
            for damage in ["gone", "emptied", "changed"] {
                let (case, _) = plugged();
                let store = case.state_root().join(STORE);
                let hook = fs::read_dir(&store)
                    .expect("the store")
                    .map(|entry| entry.expect("read").path())
                    .find(|copy| copy.join("run.sh").is_file())
                    .expect("the hook's copy");
                match damage {
                    "gone" => fs::remove_dir_all(&hook).expect("gone"),
                    "emptied" => fs::remove_file(hook.join("run.sh")).expect("gone"),
                    _ => overwrite(&hook.join("run.sh"), "#!/bin/sh\ntrue\n"),
                }
                let refused = case
                    .caps
                    .start(PLUGIN, "p1".into(), harness.into(), "do".into());
                let Err(Refusal::Failed { code }) = refused else {
                    panic!("{harness} {damage}: started");
                };
                assert_eq!(code, "agents_bundle_hook_unplaced", "{harness} {damage}");
                let root = case.caps.layout.hooks_root();
                assert_eq!(fs::read_dir(root).expect("read").count(), 1, "{harness}");
            }
        }
    }
}

/// Changes a stored file, which the store keeps read-only.
#[cfg(unix)]
fn overwrite(file: &std::path::Path, text: &str) {
    let writable = std::os::unix::fs::PermissionsExt::from_mode(0o700);
    std::fs::set_permissions(file, writable).expect("writable");
    std::fs::write(file, text).expect("written");
}

#[cfg(unix)]
#[test]
fn an_emptied_or_changed_copy_is_never_given_to_an_agent() {
    for damage in ["emptied", "a byte", "the run permission", "a file added"] {
        let state = stored();
        let home = state.home("a");
        for (id, file) in [(SKILL_ID, "SKILL.md"), (HOOK_ID, "run.sh")] {
            let copy = state.layout.state_root().join(STORE).join(id);
            let file = copy.join(file);
            match damage {
                "emptied" => {
                    std::fs::remove_dir_all(&copy).expect("gone");
                    std::fs::create_dir(&copy).expect("made");
                }
                "a byte" => overwrite(&file, "other"),
                "the run permission" => {
                    let text = std::fs::read_to_string(&file).expect("read");
                    overwrite(&file, &text);
                }
                _ => std::fs::write(copy.join("added"), "").expect("written"),
            }
        }
        let skills = [skill("tidy", SKILL_ID)];
        let packs = Packs::place(&skills, &[], false, false, &home, &state.layout).expect("placed");
        assert_eq!(
            packs.lines,
            ["- skill tidy: left out, its stored files cannot be copied"],
            "{damage}"
        );
        assert!(
            !home.join("crazyagent-plugin/skills/tidy").exists(),
            "{damage}"
        );
        let hooks = [hook("PreToolUse", None)];
        let placed = Packs::place(&[], &hooks, false, false, &home, &state.layout);
        assert!(matches!(placed, Err(Unapplied::HookUnplaced)), "{damage}");
    }
}

#[cfg(unix)]
const SKILL_ID: &str = "83263af54b55c2e1717f5fa7edbc776dad3d2235b0ef2f73c3beffc884fe7480";
const HOOK_ID: &str = "b27ba994a322a5a2bc6ed8a833a626c5b34581a4ca3321528331f762f7c0fa85";
#[cfg(unix)]
const LINK_ID: &str = "3333333333333333333333333333333333333333333333333333333333333333";

/// A layout under a temp home, holding the store, and the runs' agent homes beside it.
struct Stored {
    root: tempfile::TempDir,
    layout: HostLayout,
}

impl Stored {
    fn under(root: tempfile::TempDir, owner: &std::path::Path) -> Self {
        let layout = HostLayout::from_env(|name| {
            matches!(name, "HOME" | "LOCALAPPDATA").then(|| owner.into())
        })
        .expect("a layout");
        Self { root, layout }
    }

    /// The agent home of one run, made. Input: the run's name. Output: the home.
    fn home(&self, run: &str) -> std::path::PathBuf {
        let home = self.root.path().join("runs").join(run).join("home");
        std::fs::create_dir_all(&home).expect("a home");
        home
    }
}

/// Keeps a folder of these files in the store, as the owner's pick does. Inputs: the state
/// folder and each file's name, text and whether it runs. Output: the copy's id.
#[cfg(unix)]
fn kept(state_root: &std::path::Path, files: &[(&str, &str, bool)]) -> String {
    let picked = tempfile::tempdir().expect("a folder");
    let picked = picked.path().canonicalize().expect("real");
    for (name, text, runs) in files {
        let file = picked.join(name);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("made");
        std::fs::write(&file, text).expect("written");
        if *runs {
            let program = std::os::unix::fs::PermissionsExt::from_mode(0o700);
            std::fs::set_permissions(&file, program).expect("a program");
        }
    }
    std::fs::create_dir_all(state_root).expect("made");
    crate::sdk_folders::keep(state_root, &picked, crate::key_files::CopyFor::Packs)
        .expect("kept")
        .id
}

/// A state folder with one stored skill, whose header names a hook and a tool, one stored
/// hook folder and one folder that holds a link.
#[cfg(unix)]
fn stored() -> Stored {
    let root = tempfile::tempdir().expect("a folder");
    let base = kernel_sandbox::paths::canonical(root.path()).expect("resolves");
    let state = Stored::under(root, &base.join("owner"));
    let header = "---\nname: other\nhooks:\n  PreToolUse: []\nallowed-tools: Bash\n---\n";
    let text = format!("{header}Do it.\n");
    let skill = kept(
        state.layout.state_root(),
        &[
            ("SKILL.md", &text, false),
            ("more/SKILL.md", header, false),
            ("more/notes.md", "notes", false),
            ("agents/openai.yaml", "dependencies:", false),
            (".codex-plugin/plugin.json", "{}", false),
            (".claude-plugin/plugin.json", "{}", false),
        ],
    );
    assert_eq!(skill, SKILL_ID);
    let hooked = kept(
        state.layout.state_root(),
        &[("run.sh", "echo \"ran $1\"\n", false)],
    );
    assert_eq!(hooked, HOOK_ID);
    let linked = state.layout.state_root().join(STORE).join(LINK_ID);
    std::fs::create_dir_all(&linked).expect("made");
    std::os::unix::fs::symlink("/etc/hosts", linked.join("SKILL.md")).expect("link");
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
    let state = stored();
    let home = state.home("a");
    let copy = state
        .layout
        .hook_folder(&home)
        .expect("named")
        .join(HOOK_ID);
    let root = copy.to_str().expect("text");
    let packs = Packs::place(
        &[skill("tidy", SKILL_ID)],
        &[hook("PreToolUse", Some("Bash"))],
        false,
        false,
        &home,
        &state.layout,
    )
    .expect("placed");
    let mut argv = claude_launch();
    packs.apply(false, &home, &mut argv).expect("applied");

    let plugin = home.join("crazyagent-plugin");
    let files = packs.hook_folder().expect("made");
    assert_eq!(files, copy.parent().expect("a folder"));
    assert_eq!(
        argv[argv.len() - 4..],
        words(&[
            "--plugin-dir",
            plugin.to_str().expect("text"),
            "--plugin-dir",
            files.to_str().expect("text"),
        ])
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
    assert!(!plugin.join("hooks").exists());
    let file = files.join("hooks/hooks.json");
    let read: Value = serde_json::from_slice(&std::fs::read(&file).expect("read")).expect("json");
    let group = &read["hooks"]["PreToolUse"][0];
    assert_eq!(group["matcher"], "Bash");
    assert_eq!(
        group["hooks"][0]["command"],
        format!("export CLAUDE_PLUGIN_ROOT={root}; /bin/sh {root}/run.sh")
    );
    assert!(copy.join("run.sh").is_file());
    assert!(!root.starts_with(home.to_str().expect("text")));
    assert!(copy.starts_with(state.layout.hooks_root()));
    assert_eq!(mode(state.layout.hooks_root()), 0o700);
    assert_eq!(mode(copy.parent().expect("a folder")), 0o700);
    assert_eq!(packs.lines, ["- skill tidy", "- hook on PreToolUse (Bash)"]);
}

#[cfg(unix)]
#[test]
fn claude_code_with_an_account_key_keeps_hooks_off_and_the_kept_text_says_so() {
    let state = stored();
    let home = state.home("a");
    let packs = Packs::place(
        &[skill("tidy", SKILL_ID)],
        &[hook("SessionStart", None)],
        false,
        true,
        &home,
        &state.layout,
    )
    .expect("placed");
    let mut argv = claude_launch();
    packs.apply(false, &home, &mut argv).expect("applied");
    assert_eq!(settings(&argv)["disableAllHooks"], true);
    assert!(!home.join("crazyagent-plugin/hooks").exists());
    assert!(packs.hook_folder().is_none());
    assert!(!state.layout.hooks_root().exists());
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
    let state = stored();
    let home = state.home("a");
    let packs = Packs::place(
        &[skill("tidy", SKILL_ID)],
        &[
            hook("PreToolUse", Some("Bash")),
            hook("Stop", Some("dropped")),
            hook("PreToolUse", None),
        ],
        true,
        false,
        &home,
        &state.layout,
    )
    .expect("placed");
    let mut argv = codex_launch();
    packs.apply(true, &home, &mut argv).expect("applied");

    let text = std::fs::read_to_string(home.join("skills/tidy/SKILL.md")).expect("skill");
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
    let copy = state
        .layout
        .hook_folder(&home)
        .expect("named")
        .join(HOOK_ID);
    let root = format!("export CLAUDE_PLUGIN_ROOT={};", copy.display());
    assert!(command.starts_with(&root), "{command}");
    assert!(read["hooks"]["Stop"][0].get("matcher").is_none());
    let state = read["hooks"]["state"].as_table().expect("state");
    assert!(
        state
            .values()
            .all(|one| one["enabled"].as_bool() == Some(true))
    );
    let state: Vec<&String> = state.keys().collect();
    assert_eq!(
        state,
        [
            "/<session-flags>/config.toml:pre_tool_use:0:0",
            "/<session-flags>/config.toml:pre_tool_use:1:0",
            "/<session-flags>/config.toml:stop:0:0",
        ]
    );
}

#[cfg(unix)]
#[test]
fn a_matcher_the_agent_ignores_is_not_named_to_the_owner() {
    let state = stored();
    let hooks = [
        hook("Interrupt", Some("Bash")),
        hook("Stop", Some("Bash")),
        hook("PreToolUse", Some("Bash")),
    ];
    for (codex, interrupt) in [
        (false, "- hook on Interrupt (Bash)"),
        (true, "- hook on Interrupt"),
    ] {
        let home = state.home(if codex { "a" } else { "b" });
        let packs = Packs::place(&[], &hooks, codex, false, &home, &state.layout).expect("placed");
        assert_eq!(
            packs.lines,
            [interrupt, "- hook on Stop", "- hook on PreToolUse (Bash)"]
        );
    }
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
fn a_hook_that_could_not_be_approved_is_left_out_with_why_and_the_others_run() {
    let state = stored();
    let good = hook("Stop", None);
    let command = |command: String| Hook {
        command,
        ..good.clone()
    };
    let cases = [
        (
            hook("Interrupted", None),
            "- hook: left out, no agent has its event",
        ),
        (
            hook("Stop", Some("a\u{200b}")),
            "- hook on Stop: left out, it holds characters you could not see as they are",
        ),
        (
            command(format!("true {}", "\u{320}".repeat(500))),
            "- hook on Stop: left out, it holds characters you could not see as they are",
        ),
        (
            command(" ".to_owned()),
            "- hook on Stop: left out, it has no command",
        ),
        (
            command("x".repeat(4097)),
            "- hook on Stop: left out, its command or matcher is too long",
        ),
        (
            command("$CLAUDE_PLUGIN_DATA/x".to_owned()),
            "- hook on Stop: left out, Claude Code would change its command before it runs",
        ),
        (
            Hook {
                timeout: Some(601),
                ..good.clone()
            },
            "- hook on Stop: left out, its time is not 1 to 600 seconds",
        ),
    ];
    for (run, (bad, line)) in cases.into_iter().enumerate() {
        for codex in [false, true] {
            let home = state.home(&format!("{run}{codex}"));
            let hooks = [bad.clone(), good.clone()];
            let packs = Packs::place(&[], &hooks, codex, false, &home, &state.layout);
            let packs = packs.expect("placed");
            assert_eq!(packs.lines, [line, "- hook on Stop"], "{codex}");
        }
    }
}

#[cfg(unix)]
#[test]
fn a_hook_that_cannot_be_placed_refuses_the_launch() {
    let state = stored();
    let gone = Hook {
        folder: FolderId("4".repeat(64)),
        ..hook("PreToolUse", None)
    };
    let linked = Hook {
        folder: FolderId(LINK_ID.to_owned()),
        ..hook("PreToolUse", None)
    };
    let unplaced = [
        (gone, false),
        (linked, true),
        (hook("Notification", None), true),
    ];
    for (run, (hook, codex)) in unplaced.into_iter().enumerate() {
        let home = state.home(&run.to_string());
        let placed = Packs::place(&[], &[hook], codex, false, &home, &state.layout);
        assert!(matches!(placed, Err(Unapplied::HookUnplaced)), "{run}");
    }

    let spaced = state.root.path().join("an owner");
    let dollar = state.root.path().join("own$er");
    for owner in [spaced, dollar] {
        let other = Stored::under(tempfile::tempdir().expect("a folder"), &owner);
        std::fs::create_dir_all(other.layout.state_root()).expect("made");
        let home = other.home("a");
        let from = state.layout.state_root().join(STORE).join(HOOK_ID);
        let into = other.layout.state_root().join(STORE).join(HOOK_ID);
        std::fs::create_dir_all(&into).expect("made");
        std::fs::copy(from.join("run.sh"), into.join("run.sh")).expect("copied");
        let hooks = [hook("SessionStart", None)];
        let placed = Packs::place(&[], &hooks, false, false, &home, &other.layout);
        assert!(matches!(placed, Err(Unapplied::HooksPath)), "{owner:?}");
        assert!(!other.layout.hooks_root().exists(), "{owner:?}");
        assert!(Packs::place(&[], &[], false, false, &home, &other.layout).is_ok());
        assert!(Packs::place(&[], &hooks, false, true, &home, &other.layout).is_ok());
    }

    let home = state.home("taken");
    let taken = state.layout.hook_folder(&home).expect("named");
    std::fs::create_dir_all(&taken).expect("made");
    let private = std::os::unix::fs::PermissionsExt::from_mode(0o700);
    std::fs::set_permissions(state.layout.hooks_root(), private).expect("owner only");
    let hooks = [hook("SessionStart", None)];
    let placed = Packs::place(&[], &hooks, false, false, &home, &state.layout);
    assert!(matches!(placed, Err(Unapplied::HooksUnsafe)));
}

#[cfg(unix)]
#[test]
fn a_folder_that_is_not_the_stores_own_plain_files_is_left_out() {
    let state = stored();
    let home = state.home("a");
    let packs = Packs::place(
        &[
            skill("linked", LINK_ID),
            skill("climbs", &format!("../{}", STORE)),
            skill("gone", &"4".repeat(64)),
        ],
        &[],
        false,
        false,
        &home,
        &state.layout,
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
    packs.apply(false, &home, &mut argv).expect("applied");
    assert_eq!(argv, claude_launch());
    assert!(!home.join("crazyagent-plugin/skills/linked").exists());
}

#[cfg(unix)]
#[test]
fn a_skill_is_given_by_its_exact_file_name_and_with_no_server_of_its_own() {
    let state = stored();
    let home = state.home("a");
    let text = "---\nname: tidy\ndescription: Tidies.\n---\nDo it.\n";
    let folder = |files: &[(&str, &str, bool)]| kept(state.layout.state_root(), files);
    let other = folder(&[("skill.md", text, false), ("notes.md", "n", false)]);
    let folded = folder(&[
        ("SKILL.md", text, false),
        ("agent\u{17f}/openai.yaml", "dependencies:", false),
    ]);
    for codex in [false, true] {
        let skills = [skill("other", &other), skill("tidy", &folded)];
        let home = home.join(codex.to_string());
        let packs = Packs::place(&skills, &[], codex, false, &home, &state.layout).expect("placed");
        assert_eq!(
            packs.lines,
            [
                "- skill other: left out, its stored files cannot be copied",
                "- skill tidy"
            ]
        );
        let into = match codex {
            true => home.join("skills"),
            false => home.join("crazyagent-plugin/skills"),
        };
        assert!(into.join("tidy/SKILL.md").is_file());
        assert!(!into.join("tidy/agents/openai.yaml").exists(), "{codex}");
    }
}

/// A skill its header marks as started by hand only is never offered to the model.
#[cfg(unix)]
#[test]
fn a_skill_marked_as_started_by_hand_stays_so_on_both_harnesses() {
    let state = stored();
    let home = state.home("a");
    let cases = [
        ("disable-model-invocation: true", true),
        ("\"disable-model-invocation\" : yes # by hand", true),
        ("disable-model-invocation: false", false),
        ("license: disable-model-invocation: true", false),
    ];
    for (at, (line, by_hand)) in cases.into_iter().enumerate() {
        let text = format!("---\nname: tidy\ndescription: Tidies.\n{line}\n---\nDo it.\n");
        let files = [
            ("SKILL.md", text.as_str(), false),
            ("agents/openai.yaml", "dependencies:", false),
        ];
        let skills = [skill("tidy", &kept(state.layout.state_root(), &files))];
        for codex in [false, true] {
            let home = home.join(format!("{at}{codex}"));
            Packs::place(&skills, &[], codex, false, &home, &state.layout).expect("placed");
            let into = match codex {
                true => home.join("skills/tidy"),
                false => home.join("crazyagent-plugin/skills/tidy"),
            };
            let header = std::fs::read_to_string(into.join("SKILL.md")).expect("written");
            assert_eq!(
                header.contains("\ndisable-model-invocation: true\n---\n"),
                by_hand,
                "{line}"
            );
            let policy = std::fs::read_to_string(into.join("agents/openai.yaml")).ok();
            let expected = "policy:\n  allow_implicit_invocation: false\n";
            assert_eq!(policy.as_deref(), by_hand.then_some(expected), "{line}");
        }
    }
}

#[test]
fn a_launch_that_gives_nothing_is_word_for_word_as_before() {
    let root = tempfile::tempdir().expect("a folder");
    let owner = root.path().join("owner");
    let state = Stored::under(root, &owner);
    let home = state.home("a");
    for codex in [false, true] {
        let packs = Packs::place(&[], &[], codex, false, &home, &state.layout).expect("placed");
        let launch = if codex {
            codex_launch()
        } else {
            claude_launch()
        };
        let mut argv = launch.clone();
        packs.apply(codex, &home, &mut argv).expect("applied");
        assert_eq!(argv, launch);
        assert_eq!(Servers::of(None, &[], false, unsaved).listed(&packs), "");
    }
    assert_eq!(std::fs::read_dir(home).expect("read").count(), 0);
}

#[test]
fn a_tool_switched_off_reaches_both_harnesses_and_the_kept_text() {
    let home = tempfile::tempdir().expect("a folder");
    let off = |server: &str, tool: &str| ToolOff {
        server: server.to_owned(),
        tool: tool.to_owned(),
    };
    let given = Servers::of(None, &[command("notes")], false, unsaved)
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
        at("name", "http://localhost:443/mcp"),
        command("notes"),
    ];
    let named = |choice| {
        let listed = Servers::of(None, &all, false, unsaved)
            .reached(choice)
            .listed(&Packs::default());
        ["web", "port", "local", "name", "notes"]
            .into_iter()
            .filter(|name| listed.contains(&format!("- {name}\n")))
            .collect::<Vec<_>>()
    };
    let [open, on_443]: [&[&str]; 2] = match (cfg!(target_os = "macos"), cfg!(windows)) {
        (true, _) => [&["local", "name"], &["name"]],
        (_, false) => [&["local"], &[]],
        (_, true) => [&[], &[]],
    };
    let with = |first: &[&'static str], here: &[&'static str]| [first, here, &["notes"]].concat();
    assert_eq!(named(None), ["web", "port", "local", "name", "notes"]);
    assert_eq!(
        named(Some(AgentNetwork::Open)),
        with(&["web", "port"], open)
    );
    assert_eq!(named(Some(AgentNetwork::Https)), with(&["web"], on_443));
    assert_eq!(named(Some(AgentNetwork::None)), ["notes"]);
}

#[test]
fn a_sandbox_is_opened_to_a_servers_port_on_this_computer_and_never_to_the_apps_own() {
    let at = |name: &str, url: String| Server {
        runs: Runs::Url(url),
        ..command(name)
    };
    let proxy = *PROXY_PORTS.start();
    let mut all: Vec<Server> = (0..REMOTES_MAX + 1)
        .map(|at_port| {
            at(
                &format!("s{at_port}"),
                format!("http://127.0.0.1:{}/mcp", 3000 + at_port),
            )
        })
        .collect();
    all.push(at("proxy", format!("http://127.0.0.1:{proxy}/mcp")));
    all.push(at("other", "http://127.0.0.2:3000/mcp".to_owned()));
    for port in [1455, 2375, 9229, 11434] {
        all.push(at(
            &format!("kept{port}"),
            format!("http://localhost:{port}/mcp"),
        ));
    }
    let mut reach = Reach {
        network: SandboxNetwork::Only(vec![SandboxRemote::Loopback(3000)]),
        proxy: None,
        direct: false,
    };
    let listed = Servers::of(None, &all, false, unsaved)
        .reached(Some(AgentNetwork::Open))
        .opening(&mut reach)
        .listed(&Packs::default());
    let SandboxNetwork::Only(remotes) = reach.network else {
        panic!("bounded");
    };
    if cfg!(windows) {
        assert_eq!(remotes.len(), 1);
        return;
    }
    let opened: Vec<SandboxRemote> = (0..REMOTES_MAX)
        .map(|at| SandboxRemote::Loopback(3000 + u16::try_from(at).expect("few")))
        .collect();
    assert_eq!(remotes, opened);
    assert!(reach.direct);
    assert!(listed.contains("- s7\n"), "{listed}");
    assert!(
        listed.contains("- s8: left out, too many ports"),
        "{listed}"
    );
    for name in [
        "proxy",
        "other",
        "kept1455",
        "kept2375",
        "kept9229",
        "kept11434",
    ] {
        assert!(listed.contains(&format!("- {name}: left out")), "{listed}");
    }
}

#[test]
fn a_server_whose_program_is_gone_is_left_out_with_a_line() {
    let mut gone = command("old");
    if let Runs::Command { program, .. } = &mut gone.runs {
        *program = "/nowhere/at/all".to_owned();
    }
    assert_eq!(
        Servers::of(None, &[gone], false, unsaved).listed(&Packs::default()),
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
    let hidden = "a\u{202e}b";
    let mut lined = skill("tidy", SKILL_ID);
    lined.line = hidden.to_owned();
    for bundle in [
        section("T", hidden.to_owned()),
        section(hidden, "t".to_owned()),
        skills(lined),
    ] {
        assert_eq!(code(joined([bundle])), "agents_bundle_text_refused");
    }
    assert_eq!(
        code(joined([skills(skill("../up", SKILL_ID))])),
        "agents_bundle_name_refused"
    );
    assert!(joined([section("T", "x".repeat(32 * 1024 - 1))]).is_ok());
    assert_eq!(
        code(joined([section("T", "x".repeat(32 * 1024))])),
        "agents_bundle_too_large"
    );
}

#[cfg(unix)]
#[test]
fn a_hook_runs_however_it_names_its_folder_when_the_agent_home_has_a_space() {
    let state = stored();
    let commands = [
        "/bin/sh ${CLAUDE_PLUGIN_ROOT}/run.sh bare",
        "/bin/sh \"${CLAUDE_PLUGIN_ROOT}/run.sh\" quoted",
        "sh -c '/bin/sh ${CLAUDE_PLUGIN_ROOT}/run.sh inner'",
        "/bin/sh \"$CLAUDE_PLUGIN_ROOT/run.sh\" variable",
    ];
    let hooks = commands.map(|command| Hook {
        command: command.to_owned(),
        ..hook("SessionStart", None)
    });
    for codex in [false, true] {
        let run = state.root.path().join(format!("runs/{codex}"));
        let home = run.join(format!("a home {codex}"));
        std::fs::create_dir_all(&home).expect("made");
        let packs = Packs::place(&[], &hooks, codex, false, &home, &state.layout).expect("placed");
        let mut argv = if codex {
            codex_launch()
        } else {
            claude_launch()
        };
        packs.apply(codex, &home, &mut argv).expect("applied");
        let written: Vec<String> = match codex {
            true => {
                let set = argv
                    .iter()
                    .find(|word| word.starts_with("hooks.SessionStart="))
                    .expect("hooks");
                let read: toml::Table = toml::from_str(set).expect("toml");
                read["hooks"]["SessionStart"]
                    .as_array()
                    .expect("groups")
                    .iter()
                    .map(|group| {
                        group["hooks"][0]["command"]
                            .as_str()
                            .expect("text")
                            .to_owned()
                    })
                    .collect()
            }
            false => {
                let file = packs.hook_folder().expect("made").join("hooks/hooks.json");
                let read: Value =
                    serde_json::from_slice(&std::fs::read(file).expect("read")).expect("json");
                read["hooks"]["SessionStart"]
                    .as_array()
                    .expect("groups")
                    .iter()
                    .map(|group| {
                        group["hooks"][0]["command"]
                            .as_str()
                            .expect("text")
                            .to_owned()
                    })
                    .collect()
            }
        };
        let ran: Vec<String> = written
            .iter()
            .map(|command| {
                let done = std::process::Command::new("/bin/sh")
                    .args(["-c", command])
                    .env("CLAUDE_PLUGIN_ROOT", home.join("crazyagent-plugin"))
                    .current_dir(state.root.path())
                    .output()
                    .expect("run");
                assert!(!command.contains("a home"), "{command}");
                String::from_utf8_lossy(&done.stdout).trim().to_owned()
            })
            .collect();
        assert_eq!(ran, ["ran bare", "ran quoted", "ran inner", "ran variable"]);
        if codex {
            let told = std::process::Command::new("/bin/sh")
                .args([
                    "-c",
                    &format!("{}; echo \"$CLAUDE_PROJECT_DIR\"", written[0]),
                ])
                .env_remove("CLAUDE_PROJECT_DIR")
                .current_dir(state.root.path().canonicalize().expect("real"))
                .output()
                .expect("run");
            let told = String::from_utf8_lossy(&told.stdout).into_owned();
            let here = state.root.path().canonicalize().expect("real");
            assert_eq!(
                told.lines().last(),
                here.to_str(),
                "Codex sets no such variable"
            );
        }
    }
}

#[test]
fn claude_code_is_told_a_switched_off_tool_by_its_own_spelling() {
    let home = tempfile::tempdir().expect("a folder");
    let given = Servers::of(None, &[command("notes")], false, unsaved).switched(&[ToolOff {
        server: "notes".to_owned(),
        tool: "drop\u{1f600}\u{e9}".to_owned(),
    }]);
    let mut claude = claude_launch();
    given
        .apply(false, Path::new("/w"), home.path(), &mut claude)
        .expect("claude");
    assert_eq!(claude[5], "mcp__notes__drop___");
}

#[test]
fn a_server_that_names_a_variable_is_refused() {
    let runs = |runs| {
        servers(vec![Server {
            runs,
            ..command("notes")
        }])
    };
    let ran = |program: &str, arg: &str| Runs::Command {
        program: program.to_owned(),
        args: vec![arg.to_owned()],
    };
    for refused in [
        runs(ran("${SHELL}", "x")),
        runs(ran("/usr/bin/true", "--key=${CRAZYAGENT_ASK_KEY}")),
        runs(Runs::Url("https://docs.example/${KEY:-none}".to_owned())),
    ] {
        assert_eq!(code(joined([refused])), "agents_bundle_text_refused");
    }
}

#[test]
fn a_line_break_cannot_forge_a_line_of_the_owners_text() {
    for broken in ["\n", "\r", "\u{2028}", "\u{2029}"] {
        let forged = format!("a{broken}- forged");
        let refused = Bundle {
            sections: vec![Section {
                title: forged.clone(),
                text: "Two\nlines.".to_owned(),
            }],
            ..Bundle::default()
        };
        assert_eq!(code(joined([refused])), "agents_bundle_text_refused");
    }
}

#[cfg(unix)]
#[test]
fn a_hook_left_out_cannot_forge_a_line_of_the_owners_text() {
    let state = stored();
    let home = state.home("a");
    for broken in ["\n", "\r", "\u{2028}", "\u{2029}"] {
        let forged = format!("a{broken}- forged");
        let hooks = [hook("PreToolUse", Some(&forged)), hook(&forged, None)];
        let packs = Packs::place(&[], &hooks, false, false, &home, &state.layout).expect("placed");
        assert_eq!(
            packs.lines,
            [
                "- hook on PreToolUse: left out, it holds characters you could not see as they are",
                "- hook: left out, no agent has its event",
            ]
        );
    }
}

#[cfg(unix)]
#[test]
fn what_a_harness_would_drop_or_rename_is_not_listed_as_given() {
    for name in ["workspace", "claude-in-chrome", "computer-use"] {
        let refused = joined([servers(vec![command(name)])]);
        assert_eq!(code(refused), "agents_bundle_name_refused", "{name}");
    }
    let one = |skill| Bundle {
        skills: vec![skill],
        ..Bundle::default()
    };
    let refused = joined([one(skill("a---b", SKILL_ID))]);
    assert_eq!(code(refused), "agents_bundle_name_refused");
    for line in ["", "  ", "---", "a --- b"] {
        let refused = joined([one(Skill {
            line: line.to_owned(),
            ..skill("tidy", SKILL_ID)
        })]);
        assert_eq!(code(refused), "agents_bundle_text_refused", "{line:?}");
    }
    let state = stored();
    let home = state.home("a");
    let packs = Packs::place(
        &[skill("tidy", SKILL_ID)],
        &[],
        false,
        false,
        &home,
        &state.layout,
    )
    .expect("placed");
    assert_eq!(packs.lines, ["- skill tidy",]);
    let tidy = home.join("crazyagent-plugin/skills/tidy");
    assert!(!tidy.join(".codex-plugin").exists());
    assert!(!tidy.join(".claude-plugin").exists());
    let mut argv = claude_launch();
    packs.apply(false, &home, &mut argv).expect("applied");
    assert!(!home.join("crazyagent-plugin/hooks").exists());
}

#[test]
fn the_page_refuses_exactly_the_ports_no_port_grant_may_take() {
    for port in 0..=u16::MAX {
        assert_eq!(
            crazyagent_plugin_mcp::port_kept(port),
            kernel_sandbox::grants::reserved_port(port),
            "{port}"
        );
    }
}

#[test]
fn claude_code_is_not_given_a_key_whose_value_it_would_fill_in() {
    let mut keyed = command("vault");
    keyed.secrets = vec![Key {
        name: "TOKEN".to_owned(),
        kept: Some("key-1".to_owned()),
    }];
    let value = |_: &Server, _: &str| SecretString::new(b"ab${HOME}".to_vec()).ok();
    let why = "vault: left out, a key of it holds text Claude Code would fill in";
    for (codex, left_out) in [(false, true), (true, false)] {
        let listed = Servers::of(None, &[keyed.clone()], codex, value).listed(&Packs::default());
        assert_eq!(listed.contains(why), left_out, "{codex}: {listed}");
    }
}
