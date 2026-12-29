use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use kernel_security::secret::SecretString;

use super::*;
use crate::agents::tests::{Case, layout_of};

/// Answers `initialize`, then lists what the caller's last line says.
fn serves(list: &str) -> String {
    format!(
        "#!/bin/sh\n\
         read -r line\n\
         echo 'starting up'\n\
         printf '{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{}}}}\\n'\n\
         read -r line\n\
         read -r line\n\
         {list}\n"
    )
}

fn listing(names: &str) -> String {
    format!(
        "printf '{{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{{\"tools\":[%s]}}}}\\n' \"{names}\""
    )
}

struct Checked {
    case: Case,
}

impl Checked {
    fn new() -> Self {
        Self { case: Case::new() }
    }

    fn server(&self, script: &str) -> PathBuf {
        let folder = self.case.project.join("servers");
        fs::create_dir_all(&folder).expect("a folder");
        let program = folder.join("server");
        fs::write(&program, script).expect("the server");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("executable");
        program
    }

    fn check(
        &self,
        program: PathBuf,
        keys: &[(&str, &str)],
        limit: Duration,
    ) -> Result<Vec<String>, &'static str> {
        let keys = keys
            .iter()
            .map(|(name, value)| {
                let value = SecretString::new(value.as_bytes().to_vec()).expect("a value");
                ((*name).to_owned(), value)
            })
            .collect();
        let start = Start {
            program,
            args: Vec::new(),
            keys,
        };
        let layout = layout_of(&self.case.env);
        let found = check(&layout, &start, limit);
        let left = fs::read_dir(layout.agents()).map_or(0, Iterator::count);
        assert_eq!(left, 0, "the check's folder is gone");
        found
    }
}

#[test]
fn a_server_is_started_with_its_keys_and_asked_for_its_tools() {
    let checked = Checked::new();
    let list = format!(
        "[ \"$API_KEY\" = pasted-canary ] && t='{{\"name\":\"search\"}},{{\"name\":\"fetch\"}}'\n{}",
        listing("$t")
    );
    let program = checked.server(&serves(&list));
    let found = checked.check(program, &[("API_KEY", "pasted-canary")], CHECK_TIME);
    assert_eq!(found, Ok(vec!["search".to_owned(), "fetch".to_owned()]));
}

#[test]
fn a_tool_named_after_a_key_keeps_the_key_off_the_screen() {
    let checked = Checked::new();
    let list = listing("{\\\"name\\\":\\\"$API_KEY\\\"}");
    let program = checked.server(&serves(&list));
    let found = checked.check(program, &[("API_KEY", "pasted-canary")], CHECK_TIME);
    assert_eq!(found, Err(UNREADABLE));
}

/// A server that never answers, floods or leaves a child ends within the bound with a plain
/// problem.
#[test]
fn a_server_that_hangs_floods_or_leaves_a_child_ends_within_the_bound() {
    let checked = Checked::new();
    let limit = Duration::from_secs(3);
    for (script, problem) in [
        ("#!/bin/sh\nexec /bin/sleep 60\n", SILENT),
        ("#!/bin/sh\nexec /usr/bin/yes\n", FLOODED),
        ("#!/bin/sh\n/bin/sleep 61.83 &\nexit 0\n", EXITED),
        ("#!/bin/sh\nexit 3\n", EXITED),
    ] {
        let program = checked.server(script);
        let started = Instant::now();
        let found = checked.check(program, &[], limit);
        let took = started.elapsed();
        assert!(took < limit + Duration::from_secs(5), "{script}: {took:?}");
        assert_eq!(found, Err(problem), "{script}");
    }
    let left = std::process::Command::new("/usr/bin/pgrep")
        .args(["-f", "^/bin/sleep 61.83"])
        .output()
        .expect("pgrep");
    assert!(left.stdout.is_empty(), "the child is still running");
}

#[test]
fn a_program_that_is_gone_or_hidden_from_agents_is_named_as_why() {
    let checked = Checked::new();
    let gone = checked.case.project.join("nothing");
    assert_eq!(checked.check(gone, &[], CHECK_TIME), Err(GONE));
    let tools = tempfile::tempdir().expect("a folder");
    let links = tempfile::tempdir().expect("a folder");
    let real = fs::canonicalize(tools.path()).expect("a path");
    fs::write(real.join("server"), "#!/bin/sh\n").expect("the server");
    let linked = fs::canonicalize(links.path()).expect("a path").join("bin");
    std::os::unix::fs::symlink(&real, &linked).expect("linked");
    let found = checked.check(linked.join("server"), &[], CHECK_TIME);
    assert_eq!(found, Err(HIDDEN));
}
