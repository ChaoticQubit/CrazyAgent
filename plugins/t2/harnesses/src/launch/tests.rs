use super::*;
use crate::spec::harness;
use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// The owner's home the rows use.
const OWNER: &str = "/u/o";
/// The 2.4.4 data root the rows use.
const ROOT_244: &str = "/u/o/Library/Application Support/CrazyAgent/engine";
/// The 2.5 data root the rows use.
const ROOT_25: &str = "/u/o/Library/Application Support/CrazyAgent 2.5";
/// The agent home the rows use, under the 2.5 root.
const HOME: &str = "/u/o/Library/Application Support/CrazyAgent 2.5/agents/a1";
/// The key file the rows use.
const KEY: &str = "/u/o/Library/Application Support/CrazyAgent 2.5/keys/k1";
/// The model the rows use.
const MODEL: &str = "claude-opus-5-5";
/// The fixed Claude settings with no key helper.
const SETTINGS: &str = "{\"attribution\":{\"commit\":\"\",\"pr\":\"\"},\"autoMemoryEnabled\":false,\"disableAllHooks\":true,\"includeCoAuthoredBy\":false}";
/// The system prompt of a tools-off Claude launch.
const NO_TOOLS_PROMPT: &str = "You are Claude, answering inside CrazyAgent with no tools. You cannot run commands, read or write files, browse or call any tool, and no tool results will ever come back. Never write tool calls, function call markup or commands for yourself to run. Answer directly in plain text from the conversation and the text you are given.";
/// The option-shaped values the rows pass through every caller field.
const OPTION_SHAPED_VALUES: [&str; 3] = ["-c x=y", "--upload-pack=touch /tmp/x", "-"];

/// A launch with valid values: Claude Code, tools on, a subscription.
fn claude() -> Launch<'static> {
    Launch {
        harness: harness("claude-code").unwrap(),
        start: vec!["/opt/claude/bin/claude".to_owned()],
        working_dir: "/w/repo".to_owned(),
        trust: Trust::Untrusted(vec!["/w/repo".to_owned()]),
        agent_home: HOME.to_owned(),
        owner_home: OWNER.to_owned(),
        data_root_244: ROOT_244.to_owned(),
        data_root_25: ROOT_25.to_owned(),
        model: Some(MODEL.to_owned()),
        tools: true,
        account: Account::Subscription,
        git_identity: GitIdentity {
            name: "Repo Owner".to_owned(),
            email: "owner@example.invalid".to_owned(),
        },
    }
}

/// A launch with valid values: Codex, tools on, a subscription.
fn codex() -> Launch<'static> {
    Launch {
        harness: harness("codex").unwrap(),
        start: vec!["/opt/codex/bin/codex".to_owned()],
        model: Some("gpt-5.6".to_owned()),
        ..claude()
    }
}

/// Owned copies of words. Input: the words. Output: the copies.
fn owned(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

/// Every variant the rows cover: each harness, tools on and off, and each account kind.
fn variants() -> Vec<Launch<'static>> {
    let accounts = [
        Account::Subscription,
        Account::Keyed {
            key_file: KEY.to_owned(),
            base_url: None,
        },
        Account::Keyed {
            key_file: KEY.to_owned(),
            base_url: Some("https://relay.example/v1".to_owned()),
        },
        Account::Endpoint {
            base_url: "http://127.0.0.1:8787/v1".to_owned(),
            key_file: None,
        },
        Account::Endpoint {
            base_url: "https://relay.example/v1".to_owned(),
            key_file: Some(KEY.to_owned()),
        },
    ];
    let mut all = Vec::new();
    for base in [claude(), codex()] {
        for tools in [true, false] {
            for account in accounts.clone() {
                all.push(Launch {
                    tools,
                    account,
                    ..base.clone()
                });
            }
        }
    }
    assert_eq!(all.len(), 20);
    all
}

/// The launch with one caller field set to the value, for every field. Input: the value.
/// Output: the launches.
fn with_each_field(value: &str) -> Vec<Launch<'static>> {
    let text = value.to_owned();
    vec![
        Launch {
            start: vec![text.clone()],
            ..claude()
        },
        Launch {
            start: vec!["/usr/bin/node".to_owned(), text.clone()],
            ..claude()
        },
        Launch {
            working_dir: text.clone(),
            ..claude()
        },
        Launch {
            trust: Trust::Untrusted(vec![text.clone()]),
            ..codex()
        },
        Launch {
            agent_home: text.clone(),
            ..claude()
        },
        Launch {
            owner_home: text.clone(),
            ..claude()
        },
        Launch {
            data_root_244: text.clone(),
            ..claude()
        },
        Launch {
            data_root_25: text.clone(),
            ..claude()
        },
        Launch {
            model: Some(text.clone()),
            ..claude()
        },
        Launch {
            account: Account::Keyed {
                key_file: text.clone(),
                base_url: None,
            },
            ..claude()
        },
        Launch {
            account: Account::Keyed {
                key_file: KEY.to_owned(),
                base_url: Some(text.clone()),
            },
            ..codex()
        },
        Launch {
            account: Account::Endpoint {
                base_url: text.clone(),
                key_file: None,
            },
            ..claude()
        },
        Launch {
            account: Account::Endpoint {
                base_url: "https://relay.example/v1".to_owned(),
                key_file: Some(text.clone()),
            },
            ..codex()
        },
        Launch {
            git_identity: GitIdentity {
                name: text.clone(),
                email: "owner@example.invalid".to_owned(),
            },
            ..claude()
        },
        Launch {
            git_identity: GitIdentity {
                name: "Repo Owner".to_owned(),
                email: text,
            },
            ..codex()
        },
    ]
}

/// The variable table of a build as names and plain values: a path or text as itself, a
/// fixed value as itself, a toolchain or shell value as a marker. Input: the build. Output:
/// the pairs.
fn env_text(built: &Built) -> Vec<(&'static str, String)> {
    built
        .vars
        .iter()
        .map(|(name, value)| {
            let value = match value {
                EnvValue::Path(text) | EnvValue::Text(text) => text.clone(),
                EnvValue::Fixed(text) => (*text).to_owned(),
                EnvValue::Toolchain => "<toolchain>".to_owned(),
                EnvValue::Shell => "<shell>".to_owned(),
            };
            (name.name(), value)
        })
        .collect()
}

/// Owned variable pairs. Input: the pairs. Output: the copies.
fn pairs(list: &[(&'static str, &str)]) -> Vec<(&'static str, String)> {
    list.iter()
        .map(|(name, value)| (*name, (*value).to_owned()))
        .collect()
}

#[test]
fn an_option_shaped_caller_value_is_refused() {
    let mut checked = 0;
    for value in OPTION_SHAPED_VALUES {
        for launch in with_each_field(value) {
            assert_eq!(build(&launch).err(), Some(OPTION_SHAPED), "{launch:?}");
            checked += 1;
        }
    }
    assert_eq!(checked, 3 * 15);
    for launch in variants() {
        assert!(build(&launch).is_ok(), "{launch:?}");
    }
}

#[test]
fn each_harness_builds_its_exact_words_with_tools_on_and_off() {
    let built = build(&claude()).unwrap();
    let mut want = owned(&[
        "/opt/claude/bin/claude",
        "--print",
        "--verbose",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--strict-mcp-config",
        "--setting-sources",
        "",
        "--settings",
        SETTINGS,
        "--no-session-persistence",
        "--mcp-config",
        "{\"mcpServers\":{}}",
        "--model",
        MODEL,
        "--tools",
        "default",
        "--permission-mode",
        "bypassPermissions",
        "--disallowedTools",
        "Agent",
        "Workflow",
        "TeamCreate",
    ]);
    assert_eq!(built.argv, want);

    let keyed_off = Launch {
        tools: false,
        model: None,
        start: vec!["/usr/bin/node".to_owned(), "/opt/claude/cli.js".to_owned()],
        account: Account::Keyed {
            key_file: KEY.to_owned(),
            base_url: None,
        },
        ..claude()
    };
    let helper = format!(
        "{{\"apiKeyHelper\":\"/bin/cat '{KEY}'\",\"attribution\":{{\"commit\":\"\",\"pr\":\"\"}},\"autoMemoryEnabled\":false,\"disableAllHooks\":true,\"includeCoAuthoredBy\":false}}"
    );
    want = owned(&[
        "/usr/bin/node",
        "/opt/claude/cli.js",
        "--print",
        "--verbose",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--strict-mcp-config",
        "--setting-sources",
        "",
        "--settings",
        &helper,
        "--no-session-persistence",
        "--mcp-config",
        "{\"mcpServers\":{}}",
        "--tools",
        "",
        "--disable-slash-commands",
        "--system-prompt",
        NO_TOOLS_PROMPT,
        "--bare",
    ]);
    assert_eq!(build(&keyed_off).unwrap().argv, want);

    let endpoint_on = Launch {
        trust: Trust::Untrusted(vec!["/w/repo/a \"b\"".to_owned(), "/w/repo".to_owned()]),
        account: Account::Endpoint {
            base_url: "https://relay.example/v1".to_owned(),
            key_file: Some(KEY.to_owned()),
        },
        ..codex()
    };
    let provider = format!(
        "model_providers.crazyagent={{name=\"CrazyAgent\",base_url=\"https://relay.example/v1\",wire_api=\"responses\",auth={{command=\"/bin/cat\",args=[\"{KEY}\"]}}}}"
    );
    let mut settings = vec![
        "cli_auth_credentials_store=\"file\"".to_owned(),
        provider,
        "model_provider=\"crazyagent\"".to_owned(),
        "model=\"gpt-5.6\"".to_owned(),
    ];
    settings.extend(owned(&[
        "sandbox_mode=\"danger-full-access\"",
        "approval_policy=\"never\"",
        "features.apps=false",
        "features.plugins=false",
        "features.goals=false",
        "features.multi_agent=false",
        "features.multi_agent_v2=false",
        "mcp_servers={}",
        "skills.bundled.enabled=false",
    ]));
    settings.push(
        "projects={\"/w/repo/a \\\"b\\\"\"={trust_level=\"untrusted\"},\"/w/repo\"={trust_level=\"untrusted\"}}"
            .to_owned(),
    );
    let mut want = vec!["/opt/codex/bin/codex".to_owned()];
    for setting in settings {
        want.extend(["-c".to_owned(), setting]);
    }
    want.extend(owned(&["app-server", "--listen", "stdio://"]));
    assert_eq!(build(&endpoint_on).unwrap().argv, want);

    let windows = Launch {
        trust: Trust::Untrusted(vec!["C:\\w\\repo".to_owned()]),
        tools: false,
        model: None,
        ..codex()
    };
    let mut settings = owned(&[
        "cli_auth_credentials_store=\"file\"",
        "model_provider=\"openai\"",
        "sandbox_mode=\"read-only\"",
        "approval_policy=\"never\"",
        "features.shell_tool=false",
        "features.apply_patch_freeform=false",
        "features.unified_exec=false",
        "features.view_image=false",
        "features.multi_agent=false",
        "features.multi_agent_v2=false",
        "features.code_mode=false",
        "features.apps=false",
        "features.plugins=false",
        "features.goals=false",
        "web_search=\"disabled\"",
        "mcp_servers={}",
        "skills.bundled.enabled=false",
    ]);
    settings.push("projects={\"C:\\\\w\\\\repo\"={trust_level=\"untrusted\"}}".to_owned());
    let mut want = vec!["/opt/codex/bin/codex".to_owned()];
    for setting in settings {
        want.extend(["-c".to_owned(), setting]);
    }
    want.extend(owned(&["app-server", "--listen", "stdio://"]));
    assert_eq!(build(&windows).unwrap().argv, want);

    let keyed_default = Launch {
        account: Account::Keyed {
            key_file: KEY.to_owned(),
            base_url: None,
        },
        ..codex()
    };
    let words = build(&keyed_default).unwrap().argv;
    assert!(words.iter().any(|word| word.contains(
        "base_url=\"https://api.openai.com/v1\",wire_api=\"responses\",auth={command=\"/bin/cat\""
    )));

    for launch in variants() {
        let words = build(&launch).unwrap().argv;
        assert_eq!(words[0], launch.start[0]);
        let bare = words.iter().any(|word| word == "--bare");
        let claude_harness = launch.harness.id == "claude-code";
        assert_eq!(
            bare,
            claude_harness && !matches!(launch.account, Account::Subscription)
        );
    }
}

#[test]
fn the_env_table_holds_only_fixed_names_and_checked_values() {
    let names: Vec<&str> = EnvName::ALL.iter().map(|name| name.name()).collect();
    assert_eq!(
        names,
        [
            "HOME",
            "TMPDIR",
            "PATH",
            "LANG",
            "LC_ALL",
            "CARGO_HOME",
            "RUSTUP_HOME",
            "RUSTUP_AUTO_INSTALL",
            "UV_PYTHON_DOWNLOADS",
            "COREPACK_ENABLE_NETWORK",
            "HOMEBREW_NO_AUTO_UPDATE",
            "SDKROOT",
            "GIT_AUTHOR_NAME",
            "GIT_AUTHOR_EMAIL",
            "GIT_COMMITTER_NAME",
            "GIT_COMMITTER_EMAIL",
            "CLAUDE_CONFIG_DIR",
            "CLAUDE_SECURESTORAGE_CONFIG_DIR",
            "CLAUDE_CODE_TMPDIR",
            "TERM",
            "DISABLE_TELEMETRY",
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
            "CLAUDE_CODE_DISABLE_AUTO_MEMORY",
            "SHELL",
            "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS",
            "MCP_TIMEOUT",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_SMALL_FAST_MODEL",
            "CODEX_HOME",
        ]
    );

    let endpoint = Launch {
        account: Account::Endpoint {
            base_url: "http://localhost:8787/v1".to_owned(),
            key_file: None,
        },
        ..claude()
    };
    let identity = [
        ("GIT_AUTHOR_NAME", "Repo Owner"),
        ("GIT_AUTHOR_EMAIL", "owner@example.invalid"),
        ("GIT_COMMITTER_NAME", "Repo Owner"),
        ("GIT_COMMITTER_EMAIL", "owner@example.invalid"),
    ];
    let mut want = pairs(&[
        ("HOME", HOME),
        ("TMPDIR", HOME),
        ("PATH", "<toolchain>"),
        ("LANG", "C"),
        ("LC_ALL", "C"),
        ("CARGO_HOME", "<toolchain>"),
        ("RUSTUP_HOME", "<toolchain>"),
        ("RUSTUP_AUTO_INSTALL", "0"),
        ("UV_PYTHON_DOWNLOADS", "never"),
        ("COREPACK_ENABLE_NETWORK", "0"),
        ("HOMEBREW_NO_AUTO_UPDATE", "1"),
        ("SDKROOT", "<toolchain>"),
    ]);
    want.extend(pairs(&identity));
    want.extend(pairs(&[
        ("CLAUDE_CONFIG_DIR", HOME),
        ("CLAUDE_SECURESTORAGE_CONFIG_DIR", HOME),
        ("CLAUDE_CODE_TMPDIR", HOME),
        ("TERM", "dumb"),
        ("DISABLE_TELEMETRY", "1"),
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
        ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
        ("SHELL", "<shell>"),
        ("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1"),
        ("MCP_TIMEOUT", "60000"),
        ("ANTHROPIC_API_KEY", "crazyagent-local"),
        ("ANTHROPIC_BASE_URL", "http://localhost:8787/v1"),
        ("ANTHROPIC_SMALL_FAST_MODEL", MODEL),
    ]));
    assert_eq!(env_text(&build(&endpoint).unwrap()), want);

    let codex_off = Launch {
        tools: false,
        ..codex()
    };
    let mut want = pairs(&[
        ("HOME", HOME),
        ("TMPDIR", HOME),
        ("PATH", "/usr/bin:/bin"),
        ("LANG", "C"),
        ("LC_ALL", "C"),
    ]);
    want.extend(pairs(&identity));
    want.push(("CODEX_HOME", HOME.to_owned()));
    assert_eq!(env_text(&build(&codex_off).unwrap()), want);

    for launch in variants() {
        let built = build(&launch).unwrap();
        let listed = env_text(&built);
        for (name, value) in &listed {
            assert!(names.contains(name), "{name}");
            assert!(!value.contains(KEY), "{name}");
            if *name == "ANTHROPIC_API_KEY" {
                assert_eq!(value, "crazyagent-local");
            }
        }
        let mut seen: Vec<&str> = listed.iter().map(|(name, _)| *name).collect();
        let count = seen.len();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), count, "{launch:?}");
        let keyed = matches!(
            launch.account,
            Account::Keyed { .. }
                | Account::Endpoint {
                    key_file: Some(_),
                    ..
                }
        );
        let in_argv = built.argv.iter().filter(|word| word.contains(KEY)).count();
        assert_eq!(in_argv, usize::from(keyed), "{launch:?}");
        let debug = format!("{:?}", built.vars);
        assert!(!debug.contains(KEY));
        let shell = built
            .vars
            .iter()
            .any(|(name, value)| *name == EnvName::Shell && *value == EnvValue::Shell);
        assert_eq!(shell, launch.tools && launch.harness.id == "claude-code");
    }
}

#[test]
fn an_agent_home_in_the_owners_or_2_4_4_harness_home_is_refused() {
    let refused = [
        OWNER.to_owned(),
        "/u/o/.claude".to_owned(),
        "/u/o/.claude/agents/a1".to_owned(),
        "/u/o/.claude.json".to_owned(),
        "/u/o/.codex".to_owned(),
        "/u/o/.codex/x".to_owned(),
        format!("{ROOT_244}/team/agents/a1"),
        format!("{ROOT_244}/research/agents/r1/home"),
        ROOT_244.to_owned(),
        "/tmp/x".to_owned(),
        "/u/o/elsewhere".to_owned(),
        ROOT_25.to_owned(),
        "/u".to_owned(),
    ];
    for home in refused {
        let launch = Launch {
            agent_home: home.clone(),
            ..claude()
        };
        assert_eq!(build(&launch).err(), Some(HOME_FORBIDDEN), "{home}");
    }
    let wide_root = Launch {
        data_root_25: "/u".to_owned(),
        agent_home: "/u/o/.codex/a".to_owned(),
        ..codex()
    };
    assert_eq!(build(&wide_root).err(), Some(HOME_FORBIDDEN));
    let parent_of_harness = Launch {
        data_root_25: "/".to_owned(),
        agent_home: "/u".to_owned(),
        ..codex()
    };
    assert_eq!(build(&parent_of_harness).err(), Some(HOME_FORBIDDEN));
    for home in [
        format!("{ROOT_25}/agents/a1"),
        format!("{ROOT_25}/agents/a1/codex/acct"),
    ] {
        let launch = Launch {
            agent_home: home.clone(),
            ..claude()
        };
        assert!(build(&launch).is_ok(), "{home}");
    }

    let windows = |home: &str| Launch {
        agent_home: home.to_owned(),
        owner_home: "C:\\Users\\o".to_owned(),
        data_root_244: "C:\\Users\\o\\AppData\\Local\\CrazyAgent\\engine".to_owned(),
        data_root_25: "C:\\Users\\o\\AppData\\Local\\CrazyAgent 2.5".to_owned(),
        ..claude()
    };
    for home in [
        "c:\\users\\o\\.CODEX\\x",
        "C:\\Users\\O\\.Claude",
        "c:\\users\\o\\appdata\\local\\crazyagent\\ENGINE\\team\\agents\\a",
    ] {
        assert_eq!(build(&windows(home)).err(), Some(HOME_FORBIDDEN), "{home}");
    }
    assert!(
        build(&windows(
            "c:\\users\\o\\appdata\\local\\crazyagent 2.5\\agents\\a1"
        ))
        .is_ok()
    );

    for key in [
        "/u/o/.claude/key".to_owned(),
        "/u/o/.codex/auth.json".to_owned(),
        format!("{ROOT_244}/keys/k1"),
    ] {
        let launch = Launch {
            account: Account::Keyed {
                key_file: key.clone(),
                base_url: None,
            },
            ..claude()
        };
        assert_eq!(build(&launch).err(), Some(KEY_FILE_INVALID), "{key}");
    }
}

#[test]
fn every_launch_denies_the_built_in_sub_agent_tools() {
    for launch in variants() {
        let words = build(&launch).unwrap().argv;
        let deny = words.iter().position(|word| word == "--disallowedTools");
        match (launch.harness.id, launch.tools) {
            ("claude-code", true) => {
                let at = deny.unwrap();
                assert_eq!(
                    &words[at + 1..at + 4],
                    &owned(&["Agent", "Workflow", "TeamCreate"])[..]
                );
            }
            ("claude-code", false) => assert_eq!(deny, None),
            ("codex", _) => {
                assert_eq!(deny, None);
                for flag in [
                    "features.multi_agent=false",
                    "features.multi_agent_v2=false",
                ] {
                    assert!(words.iter().any(|word| word == flag), "{flag}");
                }
            }
            (other, _) => panic!("{other}"),
        }
        assert!(
            !words
                .iter()
                .any(|word| word.contains("TeamCreate") && !launch.tools)
        );
    }
}

#[test]
fn no_launch_names_an_mcp_server_unless_given() {
    for launch in variants() {
        let words = build(&launch).unwrap().argv;
        if launch.harness.id == "claude-code" {
            assert!(words.iter().any(|word| word == "--strict-mcp-config"));
            let at = words
                .iter()
                .position(|word| word == "--mcp-config")
                .unwrap();
            assert_eq!(words[at + 1], "{\"mcpServers\":{}}");
            assert_eq!(
                words
                    .iter()
                    .filter(|word| word.as_str() == "--mcp-config")
                    .count(),
                1
            );
        } else {
            assert!(words.iter().any(|word| word == "mcp_servers={}"));
            assert!(
                !words.iter().any(
                    |word| word.starts_with("mcp_servers.") || word.contains("mcp_servers={\"")
                )
            );
        }
    }
}

#[test]
fn a_launch_input_over_its_bound_is_refused() {
    let long_model = "m".repeat(MODEL_BYTES_MAX + 1);
    for model in [long_model.as_str(), "_x", "a b", "a\"b", "a'b", "a=b", ""] {
        let launch = Launch {
            model: Some(model.to_owned()),
            ..codex()
        };
        assert_eq!(build(&launch).err(), Some(MODEL_INVALID), "{model:?}");
    }
    let at_bound = "m".repeat(MODEL_BYTES_MAX);
    assert!(
        build(&Launch {
            model: Some(at_bound),
            ..codex()
        })
        .is_ok()
    );

    let long_url = format!("https://relay.example/{}", "p".repeat(URL_BYTES_MAX));
    let bad_urls = [
        long_url.as_str(),
        "http://relay.example/v1",
        "http://10.0.0.1/v1",
        "http://localhost.example/v1",
        "ftp://relay.example/v1",
        "https://user:pass@relay.example/v1",
        "https://relay.example/v1?x=1",
        "https://relay.example/v1#x",
        "https://relay.example/v\"1",
        "https://relay.example/v'1",
        "https://relay.example/v 1",
        "https://relay.example/v\\1",
        "https://",
        "https:///v1",
        "relay.example",
    ];
    for url in bad_urls {
        let claude_launch = Launch {
            account: Account::Endpoint {
                base_url: url.to_owned(),
                key_file: None,
            },
            ..claude()
        };
        let codex_launch = Launch {
            account: Account::Keyed {
                key_file: KEY.to_owned(),
                base_url: Some(url.to_owned()),
            },
            ..codex()
        };
        assert_eq!(build(&claude_launch).err(), Some(URL_INVALID), "{url}");
        assert_eq!(build(&codex_launch).err(), Some(URL_INVALID), "{url}");
    }
    for url in [
        "https://relay.example/v1",
        "https://relay.example:8443",
        "http://127.0.0.1:8787/v1",
        "http://[::1]:8787/v1",
        "http://localhost/v1",
        "http://localhost",
    ] {
        let launch = Launch {
            account: Account::Endpoint {
                base_url: url.to_owned(),
                key_file: None,
            },
            ..claude()
        };
        assert!(build(&launch).is_ok(), "{url}");
    }

    let five = vec!["/opt/claude/bin/claude".to_owned(); START_WORDS_MAX + 1];
    for start in [Vec::new(), five] {
        let launch = Launch { start, ..claude() };
        assert_eq!(build(&launch).err(), Some(TOO_MANY));
    }
    let many = vec!["/w/repo".to_owned(); TRUST_FOLDERS_MAX + 1];
    for folders in [Vec::new(), many] {
        let launch = Launch {
            trust: Trust::Untrusted(folders),
            ..codex()
        };
        assert_eq!(build(&launch).err(), Some(TOO_MANY));
    }

    let long_path = format!("/w/{}", "p".repeat(crate::spec::PATH_BYTES_MAX));
    let bad_paths = [
        long_path.as_str(),
        "relative/claude",
        "/w/../claude",
        "/w/./claude",
        "",
        "/w/a\nb",
    ];
    for path in bad_paths {
        for launch in [
            Launch {
                start: vec![path.to_owned()],
                ..claude()
            },
            Launch {
                working_dir: path.to_owned(),
                ..claude()
            },
            Launch {
                trust: Trust::Untrusted(vec![path.to_owned()]),
                ..codex()
            },
        ] {
            assert_eq!(build(&launch).err(), Some(PATH_INVALID), "{path:?}");
        }
    }

    let over = "n".repeat(IDENTITY_BYTES_MAX + 1);
    let at = "n".repeat(IDENTITY_BYTES_MAX);
    for bad in ["", "   ", over.as_str(), "a\nb", "a\u{7f}", "a<b", "a>b"] {
        for (name, email) in [(bad, "o@example.invalid"), ("Repo Owner", bad)] {
            let launch = Launch {
                git_identity: GitIdentity {
                    name: name.to_owned(),
                    email: email.to_owned(),
                },
                ..claude()
            };
            assert_eq!(build(&launch).err(), Some(IDENTITY_INVALID), "{bad:?}");
        }
    }
    let fine = Launch {
        git_identity: GitIdentity {
            name: at,
            email: "o@example.invalid".to_owned(),
        },
        ..claude()
    };
    assert!(build(&fine).is_ok());

    let quoted = format!("{ROOT_25}/keys/k'1");
    let doubled = format!("{ROOT_25}/keys/k\"1");
    let slashed = format!("{ROOT_25}/keys\\k1");
    for key in [
        quoted.as_str(),
        doubled.as_str(),
        slashed.as_str(),
        "keys/k1",
        "/w/../k",
    ] {
        let launch = Launch {
            account: Account::Keyed {
                key_file: key.to_owned(),
                base_url: None,
            },
            ..codex()
        };
        assert_eq!(build(&launch).err(), Some(KEY_FILE_INVALID), "{key:?}");
    }

    let unknown = crate::spec::Harness {
        id: "other",
        name: "Other",
        programs: &["other"],
    };
    let launch = Launch {
        harness: &unknown,
        ..claude()
    };
    assert_eq!(build(&launch).err(), Some(crate::spec::UNKNOWN));
}

/// The `projects` setting of a Codex launch built from the folders, tools off and no model.
/// Input: the trust folders. Output: the setting word.
fn projects(folders: &[&str]) -> String {
    let launch = Launch {
        trust: Trust::Untrusted(owned(folders)),
        tools: false,
        model: None,
        ..codex()
    };
    build(&launch)
        .unwrap()
        .argv
        .into_iter()
        .find(|word| word.starts_with("projects="))
        .unwrap_or_else(|| panic!("no projects setting for {folders:?}"))
}

#[test]
fn a_trusted_codex_launch_records_one_entry_for_its_working_folder() {
    let launch = codex();
    let working = format!("\"{}\"", launch.working_dir);
    let untrusted = build(&launch).unwrap();
    let trusted = build(&Launch {
        trust: Trust::Working,
        ..launch
    })
    .unwrap();
    assert_eq!(trusted.vars, untrusted.vars);
    let differing: Vec<(&String, &String)> = trusted
        .argv
        .iter()
        .zip(&untrusted.argv)
        .filter(|(one, other)| one != other)
        .collect();
    assert_eq!(trusted.argv.len(), untrusted.argv.len());
    assert_eq!(differing.len(), 1, "{differing:?}");
    assert_eq!(
        differing[0].0,
        &format!("projects={{{working}={{trust_level=\"trusted\"}}}}")
    );
}

#[test]
fn a_codex_launch_records_one_untrusted_entry_per_distinct_trust_folder() {
    let one = "projects={\"/w/repo\"={trust_level=\"untrusted\"}}";
    assert_eq!(projects(&["/w/repo"]), one);
    assert_eq!(projects(&["/w/repo", "/w/repo"]), one);
    assert_eq!(projects(&["/w/repo", "/w//repo/"]), one);
    assert_eq!(projects(&["/w/repo"; TRUST_FOLDERS_MAX]), one);
    assert_eq!(
        projects(&["C:\\w\\repo", "c:/W/REPO", "C:\\w\\repo\\"]),
        "projects={\"C:\\\\w\\\\repo\"={trust_level=\"untrusted\"}}"
    );
    assert_eq!(
        projects(&["/w/repo", "/w/REPO"]),
        "projects={\"/w/repo\"={trust_level=\"untrusted\"},\"/w/REPO\"={trust_level=\"untrusted\"}}"
    );
    assert_eq!(
        projects(&["/w/repo", "/w/other", "/w/repo"]),
        "projects={\"/w/repo\"={trust_level=\"untrusted\"},\"/w/other\"={trust_level=\"untrusted\"}}"
    );
    for launch in variants() {
        let words = build(&launch).unwrap().argv;
        let entries = words
            .iter()
            .filter(|word| word.starts_with("projects="))
            .count();
        assert_eq!(entries, usize::from(launch.harness.id == "codex"));
    }
}

#[test]
fn a_path_reads_its_names_under_its_own_shape() {
    let home = format!("{ROOT_25}\\agents\\a1");
    let launch = Launch {
        agent_home: home.clone(),
        ..claude()
    };
    assert_eq!(build(&launch).err(), Some(HOME_FORBIDDEN), "{home}");

    let name = "/w/repo/a\\.\\b";
    let unix = Launch {
        working_dir: name.to_owned(),
        trust: Trust::Untrusted(vec![name.to_owned()]),
        ..codex()
    };
    assert!(build(&unix).is_ok());
    assert_eq!(
        projects(&[name]),
        "projects={\"/w/repo/a\\\\.\\\\b\"={trust_level=\"untrusted\"}}"
    );

    for path in ["C:\\w\\.\\repo", "C:/w/./repo", "C:\\w\\..\\repo"] {
        let launch = Launch {
            trust: Trust::Untrusted(vec![path.to_owned()]),
            ..codex()
        };
        assert_eq!(build(&launch).err(), Some(PATH_INVALID), "{path}");
    }
}
