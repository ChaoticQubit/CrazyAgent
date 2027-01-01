use super::*;
use kernel_common::relay_names::{
    LOCAL_PLACEHOLDER, TOKEN_HEX, TOKEN_PREFIX, is_placeholder, is_relay_token,
};

/// A drawn lineage token and a relay token are each told by their shape, the local
/// placeholder is a placeholder but no relay token, and text of another shape is neither.
#[test]
fn a_lineage_token_and_a_relay_token_are_told_by_their_shape() {
    let token = LineageToken::new().unwrap();
    assert!(LineageToken::valid(token.as_str()));
    assert!(!LineageToken::valid("ABC"));
    let relay = format!("{TOKEN_PREFIX}{}", "a".repeat(TOKEN_HEX));
    assert!(is_relay_token(&relay));
    assert!(is_placeholder(&relay));
    assert!(is_placeholder(LOCAL_PLACEHOLDER));
    assert!(!is_relay_token(LOCAL_PLACEHOLDER));
    assert!(!is_placeholder(LINEAGE_VARIABLE));
}

/// An agent's environment holds the fixed agent homes the owner's terminal leaves out, a
/// secret name or a real key never reaches either, a launch hands only a relay token or the
/// placeholder, and a Full access command needs an absolute program.
#[test]
fn an_agent_environment_refuses_secrets_and_the_owner_terminal_keeps_its_home() {
    use crate::profile::consts::AGENT_HOME_ENV;
    use kernel_common::env_names::agent_env_refused;
    use std::ffi::OsStr;
    let base = [
        ("HOME", OsStr::new("/tmp/agent-home")),
        ("TMPDIR", OsStr::new("/tmp/agent-tmp")),
    ];
    let agent = agent_process_env(&base, []).unwrap();
    let owner = owner_terminal_env(&base, []).unwrap();
    for (name, value) in AGENT_HOME_ENV {
        assert!(
            agent
                .iter()
                .any(|(known, set)| known == name && set == value)
        );
    }
    assert_eq!(agent.len(), owner.len() + AGENT_HOME_ENV.len());
    let secret = [(OsStr::new("GITHUB_TOKEN"), Some(OsStr::new("held")))];
    assert!(agent_process_env(&base, secret).is_err());
    assert!(agent_env_refused(OsStr::new("GITHUB_TOKEN")));
    assert!(!agent_variable_allowed(
        OsStr::new("ANTHROPIC_API_KEY"),
        OsStr::new("sk-real")
    ));
    assert!(Handed::new(&["OPENAI_API_KEY"], "sk-real").is_err());
    #[cfg(unix)]
    assert!(unconfined_command(std::path::Path::new("bin/agent"), &base, []).is_err());
    let routed = Routed {
        any: vec![443],
        bridged: Vec::new(),
    };
    assert_eq!(routed.clone(), routed);
}

/// No agent is told where the desktop keeps its session bus and its accessibility bus, in any
/// letter case, and the folder of the tool cache keeps its name.
#[test]
fn an_agent_environment_names_neither_bus_of_the_desktop() {
    let base = [("XDG_RUNTIME_DIR", OsStr::new("/tmp/agent-cache"))];
    for name in [
        "DBUS_SESSION_BUS_ADDRESS",
        "AT_SPI_BUS_ADDRESS",
        "dbus_session_bus_address",
    ] {
        let address = Some(OsStr::new("unix:path=/run/user/1000/bus"));
        let refused = agent_process_env(&base, [(OsStr::new(name), address)]);
        assert!(refused.is_err(), "{name}");
    }
    assert!(agent_process_env(&base, []).is_ok());
}

/// Windows reads variable names in any case, so a harness `Path` replaces the base `PATH`
/// and a removed `Path` removes it, leaving one name each time, and a harness `tmpdir`
/// never replaces the pinned `TMPDIR`.
#[cfg(windows)]
#[test]
fn a_harness_variable_in_another_case_replaces_or_removes_the_base_one_on_windows() {
    let names = |env: &[(OsString, OsString)], name: &str| {
        env.iter()
            .filter(|(known, _)| known.eq_ignore_ascii_case(name))
            .cloned()
            .collect::<Vec<_>>()
    };
    let base = [
        ("PATH", OsStr::new(r"C:\Windows")),
        ("TMPDIR", OsStr::new(r"C:\agent\tmp")),
    ];
    let set = agent_process_env(
        &base,
        [
            (OsStr::new("Path"), Some(OsStr::new(r"C:\tools"))),
            (OsStr::new("tmpdir"), Some(OsStr::new(r"C:\elsewhere"))),
        ],
    )
    .unwrap();
    let path = names(&set, "PATH");
    assert_eq!(path.len(), 1, "{path:?}");
    assert_eq!(path[0].1, OsString::from(r"C:\tools"));
    let tmp = names(&set, "TMPDIR");
    assert_eq!(tmp.len(), 1, "{tmp:?}");
    assert_eq!(tmp[0].1, OsString::from(r"C:\agent\tmp"));
    let removed = agent_process_env(&base, [(OsStr::new("Path"), None)]).unwrap();
    assert!(names(&removed, "PATH").is_empty(), "{removed:?}");
}

#[test]
fn the_ask_variable_holds_only_a_run_token_of_its_own_shape() {
    use std::ffi::OsStr;

    let allowed = |value: &str| {
        super::agent_variable_allowed(OsStr::new(super::ASK_VARIABLE), OsStr::new(value))
    };
    assert!(allowed(&"0a".repeat(32)));
    let relay = format!(
        "{}{}",
        kernel_common::relay_names::TOKEN_PREFIX,
        "a".repeat(64)
    );
    for refused in ["", "0a", &"0A".repeat(32), &"g".repeat(64), &relay] {
        assert!(!allowed(refused), "{refused}");
    }
}

/// A tool cache variable the sandbox set stays the only one of its name in any letter case,
/// since pnpm and npm read them so.
#[test]
fn a_harness_tool_cache_variable_in_another_case_does_not_reach_the_agent() {
    use std::ffi::OsStr;
    let base = [
        ("pnpm_config_store_dir", OsStr::new("/cache/pnpm-store")),
        ("pnpm_config_cache_dir", OsStr::new("/cache/pnpm")),
        (
            "pnpm_config_package_import_method",
            OsStr::new("clone-or-copy"),
        ),
    ];
    let harness = [
        ("PNPM_CONFIG_STORE_DIR", "/elsewhere/store"),
        ("Pnpm_Config_Cache_Dir", "/elsewhere/cache"),
        ("PNPM_CONFIG_PACKAGE_IMPORT_METHOD", "hardlink"),
    ]
    .map(|(name, value)| (OsStr::new(name), Some(OsStr::new(value))));
    let env = agent_process_env(&base, harness).unwrap();
    for (name, value) in base {
        let held: Vec<_> = env
            .iter()
            .filter(|(known, _)| known.eq_ignore_ascii_case(name))
            .collect();
        assert_eq!(held, [&(name.into(), value.to_owned())]);
    }
}

/// A fixed agent home variable is the only one of its name in any letter case, since npm reads
/// its user config name so; the owner's terminal keeps what the owner's variables spell.
#[test]
fn a_harness_agent_home_variable_in_another_case_does_not_reach_the_agent() {
    use crate::profile::consts::AGENT_HOME_ENV;
    use std::ffi::OsStr;
    let harness = [
        ("npm_config_userconfig", "/elsewhere/npmrc"),
        ("pythonnousersite", "0"),
        ("Npm_Config_Registry", "https://registry.example"),
    ];
    let given = || harness.map(|(name, value)| (OsStr::new(name), Some(OsStr::new(value))));
    let agent = agent_process_env(&[], given()).unwrap();
    let held = |env: &[(std::ffi::OsString, std::ffi::OsString)], name: &str| {
        env.iter()
            .filter(|(known, _)| known.eq_ignore_ascii_case(name))
            .cloned()
            .collect::<Vec<_>>()
    };
    for (name, value) in AGENT_HOME_ENV {
        assert_eq!(held(&agent, name), [(name.into(), value.into())]);
    }
    let git = [(
        OsStr::new("Git_Config_Global"),
        Some(OsStr::new("/elsewhere")),
    )];
    assert!(agent_process_env(&[], git).is_err());
    let owner = owner_terminal_env(&[], given()).unwrap();
    for (name, value) in harness {
        assert_eq!(held(&owner, name), [(name.into(), value.into())]);
    }
    let control = harness[2];
    assert_eq!(
        held(&agent, control.0),
        [(control.0.into(), control.1.into())]
    );
}
