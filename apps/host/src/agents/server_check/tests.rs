use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crazyagent_plugin_mcp::Listing;
use kernel_sandbox::policy::AgentNetwork;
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
    ) -> Result<Listing, &'static str> {
        self.check_under(AgentNetwork::Open, program, keys, limit)
    }

    fn check_under(
        &self,
        network: AgentNetwork,
        program: PathBuf,
        keys: &[(&str, &str)],
        limit: Duration,
    ) -> Result<Listing, &'static str> {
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
            network,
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
    let tools = vec!["search".to_owned(), "fetch".to_owned()];
    assert_eq!(found, Ok(Listing { tools, cut: false }));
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

/// A server's answer to `tools/list` holding `count` tools, with a next page when asked.
fn page(id: u64, from: usize, count: usize, more: bool) -> String {
    let names: Vec<String> = (from..from + count)
        .map(|at| format!("{{\"name\":\"t{at}\"}}"))
        .collect();
    let next = if more { ",\"nextCursor\":\"more\"" } else { "" };
    format!(
        "printf '%s\\n' '{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"tools\":[{}]{next}}}}}'",
        names.join(",")
    )
}

#[test]
fn a_long_tool_list_keeps_the_first_hundred_and_says_it_was_cut() {
    let checked = Checked::new();
    let program = checked.server(&serves(&page(2, 0, 101, false)));
    let found = checked.check(program, &[], CHECK_TIME).expect("listed");
    assert_eq!(
        (found.tools.len(), found.tools[99].as_str(), found.cut),
        (100, "t99", true)
    );
    let program = checked.server(&serves(&page(2, 0, 100, false)));
    let found = checked.check(program, &[], CHECK_TIME).expect("listed");
    assert_eq!((found.tools.len(), found.cut), (100, false));
}

#[test]
fn a_list_of_more_pages_than_are_read_says_it_was_cut() {
    let checked = Checked::new();
    let pages: Vec<String> = (0..9u32)
        .map(|at| {
            let read = if at == 0 { "" } else { "read -r line\n" };
            format!("{read}{}", page(u64::from(at) + 2, at as usize, 1, true))
        })
        .collect();
    let program = checked.server(&serves(&pages.join("\n")));
    let found = checked.check(program, &[], CHECK_TIME).expect("listed");
    assert_eq!((found.tools.len(), found.cut), (8, true));
}

#[test]
fn a_server_is_given_only_the_network_the_check_runs_under() {
    let checked = Checked::new();
    let list = format!(
        "if [ -n \"$HTTPS_PROXY\" ]; then t='{{\"name\":\"proxied\"}}'; else t='{{\"name\":\"alone\"}}'; fi\n{}",
        listing("$t")
    );
    let program = checked.server(&serves(&list));
    for (network, tool) in [
        (AgentNetwork::Open, "proxied"),
        (AgentNetwork::Https, "proxied"),
        (AgentNetwork::None, "alone"),
    ] {
        let found = checked
            .check_under(network, program.clone(), &[], CHECK_TIME)
            .expect("listed");
        assert_eq!(found.tools, [tool], "{network:?}");
    }
}

#[test]
fn a_server_reads_no_file_outside_what_its_check_is_given() {
    let checked = Checked::new();
    let outside = tempfile::tempdir().expect("a folder");
    let canary = fs::canonicalize(outside.path())
        .expect("a path")
        .join("canary");
    fs::write(&canary, "canary").expect("a file");
    let list = format!(
        "if /bin/cat '{}' >/dev/null 2>&1; then t='{{\"name\":\"read\"}}'; else t='{{\"name\":\"refused\"}}'; fi\n{}",
        canary.display(),
        listing("$t")
    );
    let program = checked.server(&serves(&list));
    let found = checked.check(program, &[], CHECK_TIME).expect("listed");
    assert_eq!(found.tools, ["refused"]);
}

#[test]
fn a_child_in_a_session_of_its_own_is_ended_with_its_server() {
    let checked = Checked::new();
    let list = format!(
        "/usr/bin/perl -MPOSIX -e 'setsid() > 0 or exit 1; exec \"/bin/sleep\", \"62.71\"' >/dev/null 2>&1 &\n\
         c=$!\n\
         /bin/sleep 1\n\
         kill -0 $c && t=\"{{\\\"name\\\":\\\"$c\\\"}}\"\n\
         {}\n\
         exec /bin/sleep 62.72",
        listing("$t")
    );
    let program = checked.server(&serves(&list));
    let found = checked.check(program, &[], CHECK_TIME).expect("listed");
    let child: i32 = found.tools[0].parse().expect("the child ran");
    let alive = || {
        let signal = std::process::Command::new("/bin/kill")
            .args(["-0", &child.to_string()])
            .output()
            .expect("kill runs");
        signal.status.success()
    };
    let until = Instant::now() + Duration::from_secs(5);
    let gone = crate::poll_support::poll_until(until, || !alive());
    if !gone {
        let _ = std::process::Command::new("/bin/kill")
            .args(["-9", &child.to_string()])
            .status();
    }
    assert!(gone, "the child in its own session is still running");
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

#[cfg(target_os = "macos")]
#[test]
fn the_folder_of_a_check_goes_with_a_file_its_server_locked() {
    let checked = Checked::new();
    let (folder, _) = Folder::new(&layout_of(&checked.case.env)).expect("a folder");
    let (project, file) = (folder.project.clone(), folder.work().join("locked"));
    fs::write(&file, "").expect("a file");
    let mut lock = std::process::Command::new("/usr/bin/chflags");
    let lock = lock.arg("uchg").arg(&file);
    let locked = kernel_processes::spawn_gate::status(lock);
    assert!(locked.expect("chflags").success());
    drop(folder);
    assert!(!project.exists());
}
