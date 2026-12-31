use super::*;

#[cfg(not(windows))]
#[test]
fn a_sandbox_is_opened_only_to_a_port_of_this_computer_nothing_else_keeps() {
    let proxies = *kernel_sandbox::ports::PROXY_PORTS.start();
    let proxy = format!("http://127.0.0.1:{proxies}");
    for (url, port) in [
        ("http://localhost:8123/mcp", Some(8123)),
        ("http://LOCALHOST:8123", Some(8123)),
        ("http://127.0.0.1:65535", Some(65535)),
        ("https://[::1]:9000", Some(9000)),
        ("http://127.0.0.2:8123", None),
        ("http://[::2]:8123", None),
        ("http://localhost.example:8123", None),
        ("http://example.com:8123", None),
        ("http://127.0.0.1:0", None),
        ("http://127.0.0.1:1455", None),
        ("http://127.0.0.1:11434", None),
        ("http://127.0.0.1:9222", None),
        (proxy.as_str(), None),
        ("data:text/plain,x", None),
        ("not an address", None),
        ("mailto:a@localhost", None),
    ] {
        assert_eq!(local_port(url), port, "{url}");
    }
    let https = (!cfg!(target_os = "linux")).then_some(443);
    assert_eq!(local_port("https://localhost/x"), https);
}

#[cfg(unix)]
#[test]
fn a_launch_file_is_new_private_and_never_written_through_a_link() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().expect("tempdir");
    let other = dir.path().join("other");
    std::fs::write(&other, b"theirs").expect("another file");
    let file = dir.path().join("file");
    symlink(&other, &file).expect("a link");
    in_home(dir.path(), &file, b"mine").expect("written");
    let made = std::fs::symlink_metadata(&file).expect("made");
    assert!(made.is_file());
    assert_eq!(made.permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::read(&other).expect("kept"), b"theirs");
    for text in ["again", "and again"] {
        private(&file, text).expect("over itself");
        assert_eq!(std::fs::read_to_string(&file).expect("read"), text);
    }
    let folder = dir.path().join("folder");
    std::fs::create_dir(&folder).expect("a folder");
    let nowhere = dir.path().join("no/file");
    let refusals = [&folder, &nowhere].map(|file| {
        let refused = private(file, b"x").expect_err("refused").kind();
        let in_home = in_home(dir.path(), file, b"x").expect_err("refused").kind();
        assert_eq!(refused, in_home);
        refused
    });
    assert_eq!(refusals[1], io::ErrorKind::NotFound);
}

#[test]
fn both_harnesses_place_every_hook_event_they_are_said_to_have() {
    for (event, in_codex, _) in sdk::launch::HOOK_EVENTS {
        let placed = codex_hooks::hook(event, None, "true".to_owned(), None);
        assert_eq!(placed.is_some(), in_codex, "{event}");
        assert_eq!(sdk::launch::runs_hook("codex", event), in_codex, "{event}");
        assert!(sdk::launch::runs_hook("claude-code", event), "{event}");
        assert!(!sdk::launch::runs_hook("other", event), "{event}");
    }
    assert!(!sdk::launch::hook_event("OnFire"));
}

#[test]
fn a_codex_hook_keeps_only_what_its_event_takes() {
    let told = |event: &str, timeout| {
        let hook = codex_hooks::hook(event, Some("Bash"), "true".to_owned(), timeout)?;
        let settings = codex_hooks::settings(&[hook]);
        Some(settings[1].clone())
    };
    for (event, matched, unset, most) in [
        ("PreToolUse", true, 600, 9000),
        ("PermissionRequest", true, 600, 9000),
        ("PostToolUse", true, 600, 9000),
        ("PreCompact", true, 600, 9000),
        ("PostCompact", true, 600, 9000),
        ("SessionStart", true, 600, 9000),
        ("SessionEnd", true, 1, 3),
        ("UserPromptSubmit", false, 600, 9000),
        ("SubagentStart", true, 600, 9000),
        ("SubagentStop", true, 600, 9000),
        ("Stop", false, 600, 9000),
        ("Interrupt", false, 1, 3),
    ] {
        for (given, kept) in [
            (None, unset),
            (Some(0), 1),
            (Some(2), 2),
            (Some(9000), most),
        ] {
            let matcher = if matched { "matcher = \"Bash\", " } else { "" };
            let line = format!(
                "hooks.{event}=[{{ {matcher}hooks = [{{ type = \"command\", command = \"true\", timeout = {kept} }}] }}]"
            );
            assert_eq!(told(event, given), Some(line), "{event} {given:?}");
        }
    }
    assert_eq!(told("Notification", None), None);
    assert_eq!(told("pretooluse", None), None);
}
