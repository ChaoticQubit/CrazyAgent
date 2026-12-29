use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use bus_gateway::Confirmed;
use crazyagent_plugin_mcp::Listing;
use kernel_sandbox::policy::{AgentAccess, AgentNetwork};

use super::mcp_keys::{as_mcp, server_of, told};
use super::paste::Turn;
use super::security::server_key;
use super::{Dispatch, Security};
use crate::agents::server_check::{CHECK_TIME, Start, check};
use crate::layout::{HostLayout, installed_layout};
use crate::project_policy::{launch_paths, new_project_policy};
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::store;
use crate::switches::HostSwitches;

/// The call that has a server started once and asked for its tools.
pub(super) const CHECK: &str = "mcp.check";

const NO_KEY: &str = "a key it needs is not saved";
const NO_SANDBOX: &str = "the sandbox for the check could not be set up";
const NO_POLICY: &str = "the project's settings could not be read";

/// The first and longest waits before a read or write of a check is tried again.
const FIRST_WAIT: Duration = Duration::from_millis(500);
const LONGEST_WAIT: Duration = Duration::from_secs(30);

/// Tries until it succeeds, so a store that fails for a while leaves no server marked as
/// being checked. Inputs: the first wait, doubled after each failure up to
/// [`LONGEST_WAIT`], and the attempt. Output: what the attempt that succeeded gave.
fn patiently<T>(mut wait: Duration, mut attempt: impl FnMut() -> Option<T>) -> T {
    loop {
        if let Some(done) = attempt() {
            return done;
        }
        eprintln!("host_server_check_unkept");
        sleep(wait);
        wait = (wait * 2).min(LONGEST_WAIT);
    }
}

/// The network one check runs under. Inputs: the host's state folder and the server's
/// project, none for a server of every project. Output: the project's choice, every host under
/// Full access, which bounds no network, the choice a new project gets for a server of every
/// project, or why it could not be read.
fn network_of(state_root: &Path, project: Option<&str>) -> Result<AgentNetwork, &'static str> {
    let Some(project) = project else {
        return Ok(new_project_policy().network);
    };
    let mut db = store::reader(state_root).map_err(|_| NO_POLICY)?;
    let tx = db.transaction().map_err(|_| NO_POLICY)?;
    let log = HostLog::reading(&tx);
    let paths = launch_paths(&StorageCaps::new(&log, 0), project).map_err(|_| NO_POLICY)?;
    Ok(match paths.policy().access {
        AgentAccess::Full => AgentNetwork::Open,
        _ => paths.policy().network,
    })
}

/// A failed check's reason, with the network it ran under when that was less than every host.
/// Inputs: the reason, the network and whether the server is one project's.
fn noted(problem: &str, network: AgentNetwork, own: bool) -> String {
    let whose = match own {
        true => "this project's network",
        false => "the network new projects get",
    };
    match network {
        AgentNetwork::Open => problem.to_owned(),
        _ => format!("{problem} (checked with {whose}: {})", network.label()),
    }
}

/// Starts the server a check took, with its saved values, holding no lock. Inputs: the
/// secrets, the layout, the server and what was taken. Output: its tools, or why not.
fn started(
    state_root: &Path,
    security: &Security,
    layout: Option<&HostLayout>,
    id: &str,
    taken: &crazyagent_plugin_mcp::Taken,
) -> Result<Listing, String> {
    let mut keys = Vec::new();
    for (name, kept) in &taken.keys {
        let value = kept
            .as_deref()
            .and_then(|kept| server_key(security, id, None, kept));
        keys.push((name.clone(), value.ok_or(NO_KEY)?));
    }
    let mut words = taken.runs.iter();
    let program = words.next().map(PathBuf::from).ok_or(NO_SANDBOX)?;
    let network = network_of(state_root, taken.project.as_deref())?;
    let start = Start {
        program,
        args: words.cloned().collect(),
        keys,
        network,
    };
    let layout = layout.ok_or(NO_SANDBOX)?;
    check(layout, &start, CHECK_TIME)
        .map_err(|problem| noted(problem, network, taken.project.is_some()))
}

impl Dispatch {
    /// Runs mcp.check: the write that marks the server, then the start of the server on a
    /// thread of its own, which records what it found. Inputs: as [`Self::call`]. Output:
    /// the reply to the mark.
    pub(super) fn check_server(
        &self,
        plugin: &'static str,
        capability: &str,
        input: &[u8],
        confirmed: Option<Confirmed>,
        turn: &Turn,
    ) -> Vec<u8> {
        let (answer, committed) = self.write(plugin, capability, input, confirmed, turn);
        if !committed {
            return answer;
        }
        let id = server_of(input);
        let security = Arc::clone(&self.security);
        let serving = Arc::clone(&self.serving);
        let state_root = self.state_root.clone();
        let grants = self.grants;
        let layout = installed_layout();
        std::thread::spawn(move || {
            let taken = patiently(FIRST_WAIT, || {
                let mut db = store::open(&state_root).ok()?;
                let switches = HostSwitches::load(&db);
                as_mcp(&mut db, grants, &switches, &serving, |host, _| {
                    crazyagent_plugin_mcp::taken(host, &id)
                })
                .ok()
            });
            let Some(taken) = taken else {
                return;
            };
            let found = started(&state_root, &security, layout.as_ref(), &id, &taken);
            patiently(FIRST_WAIT, || {
                let mut db = store::open(&state_root).ok()?;
                let switches = HostSwitches::load(&db);
                as_mcp(&mut db, grants, &switches, &serving, |host, emits| {
                    crazyagent_plugin_mcp::checked(host, &id, taken.check, found.clone())?;
                    told(emits);
                    Ok(())
                })
                .ok()
            });
        });
        answer
    }

    /// Ends every check a stopped host left running, before any call is served.
    pub(crate) fn abandon_checks(&self) {
        let ended = self.as_mcp(|host, _| crazyagent_plugin_mcp::abandon_checks(host));
        if ended.is_err() {
            eprintln!("host_server_checks_left");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use kernel_storage::fs_home::home;
    use serde_json::{Value, json};

    use super::super::Phase;
    use super::super::tests::over;
    use super::*;
    use crate::gateway::bundled_grants;
    use crate::projects_served_tests::owner_confirmed;
    use crate::serving::Serving;

    #[test]
    fn a_check_runs_under_its_projects_network_choice() {
        let root = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().canonicalize().unwrap();
        fs::create_dir(folder.join("alpha")).unwrap();
        let dispatch = over(root.path(), bundled_grants(), &Arc::new(Serving::new()));
        let mut db = store::open(root.path()).unwrap();
        let tx = db.transaction().unwrap();
        home::set_home(&tx, &folder).unwrap();
        tx.commit().unwrap();
        let asked = |plugin: &'static str, capability: &str, input: Value| -> Value {
            let confirmed = capability
                .starts_with("project_policy.save")
                .then(|| owner_confirmed(capability));
            let input = input.to_string();
            let reply = dispatch.call(plugin, Phase::Act, capability, input.as_bytes(), confirmed);
            serde_json::from_slice(&reply).expect("a reply")
        };
        let added = asked(
            "projects-ui",
            "projects.adopt",
            json!({ "folder": "alpha" }),
        );
        let id = added["output"]["id"].as_str().expect("added").to_owned();
        let network = |project| network_of(root.path(), project);
        assert_eq!(network(Some(&id)), Ok(AgentNetwork::Open));
        let policy = r#"{"access":"sandboxed","network":"none","toolchains":[]}"#;
        let input = json!({
            "project": id, "policy": policy, "read_paths": [], "hidden_paths": [], "version": "1",
        });
        let saved = asked("project-ui", "project_policy.save", input);
        assert_eq!(saved["output"], "2", "{saved}");
        assert_eq!(network(Some(&id)), Ok(AgentNetwork::None));
        assert_eq!(network(None), Ok(AgentNetwork::Open));
        assert_eq!(
            noted("it stopped", AgentNetwork::Https, true),
            "it stopped (checked with this project's network: Port 443 only)"
        );
        assert_eq!(noted("it stopped", AgentNetwork::Open, true), "it stopped");
    }

    #[test]
    fn a_write_that_fails_is_tried_until_it_is_kept() {
        let mut tries = 0;
        let kept = patiently(Duration::ZERO, || {
            tries += 1;
            (tries == 4).then_some("kept")
        });
        assert_eq!((kept, tries), ("kept", 4));
    }
}
