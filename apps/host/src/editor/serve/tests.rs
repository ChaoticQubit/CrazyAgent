use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use kernel_storage::fs_home::home;

use kernel_processes::exec::Containment;
use kernel_sandbox::policy::{AgentAccess, AgentPolicy};

use crate::agents::tests::Case;
use crate::daemon::dispatch::{Dispatch, Phase};
use crate::editor::{hide, proxy};
use crate::gateway::bundled_grants;
use crate::projects_served_tests::owner_confirmed;
use crate::serving::Serving;
use crate::switches::HostSwitches;

/// A stand-in editor that notes its start, writes its access level into its data folder,
/// waits while a file named `hold` is there, exits when one named `fail` is, and then listens
/// on its `--port`.
const STAND_IN: &str = r#"#!/usr/bin/perl
use IO::Socket::INET;
my %a; $a{$ARGV[$_]} = $ARGV[$_+1] for 0..$#ARGV-1;
alarm 60;
open(my $out, '>', 'level') or die; print $out $ENV{CRAZYAGENT_IDE_ACCESS}; close $out;
open($out, '>>', 'starts') or die; print $out 'x'; close $out;
select(undef, undef, undef, 0.02) while -e 'hold';
exit 3 if -e 'fail';
my $s = IO::Socket::INET->new(LocalAddr=>'127.0.0.1', LocalPort=>$a{'--port'}, Listen=>8) or die;
1 while $s->accept;
"#;

struct Rig {
    _state: tempfile::TempDir,
    _projects: tempfile::TempDir,
    state: PathBuf,
    project: String,
    dispatch: Dispatch,
}

fn rig() -> Rig {
    let state_held = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let state = state_held.path().canonicalize().unwrap();
    let folder = projects.path().canonicalize().unwrap();
    fs::create_dir(folder.join("alpha")).unwrap();
    let mut db = store::open(&state).unwrap();
    let tx = db.transaction().unwrap();
    home::set_home(&tx, &folder).unwrap();
    tx.commit().unwrap();
    let writer = store::open(&state).unwrap();
    let switches = HostSwitches::load(&writer);
    let dispatch = Dispatch::new(
        state.clone(),
        bundled_grants(),
        switches,
        writer,
        Arc::new(Serving::new()),
    );
    let added = call(
        &dispatch,
        "projects-ui",
        "projects.adopt",
        &json!({"folder": "alpha"}),
    );
    let project = added["output"]["id"].as_str().unwrap().to_owned();
    Rig {
        _state: state_held,
        _projects: projects,
        state,
        project,
        dispatch,
    }
}

fn call(dispatch: &Dispatch, plugin: &'static str, capability: &str, input: &Value) -> Value {
    let owned = ["project_policy.save", "projects.remove"];
    let confirmed = owned
        .contains(&capability)
        .then(|| owner_confirmed(capability));
    let input = input.to_string();
    let reply = dispatch.call(plugin, Phase::Act, capability, input.as_bytes(), confirmed);
    serde_json::from_slice(&reply).unwrap()
}

impl Rig {
    fn ask(&self, verb: &str) -> Value {
        let action = json!({"do": verb, "project": self.project});
        serde_json::from_slice(&self.dispatch.editor(action)).unwrap()
    }

    fn save(&self, access: &str, version: &str) {
        let saved = call(
            &self.dispatch,
            "project-ui",
            "project_policy.save",
            &json!({
                "project": self.project,
                "policy": format!(r#"{{"access":"{access}","toolchains":[]}}"#),
                "read_paths": [], "hidden_paths": [], "version": version,
            }),
        );
        assert!(saved["output"].is_string(), "{saved}");
    }

    /// Opens the project's editor and follows its start, as the shell does.
    fn opened(&self) -> Value {
        let mut reply = self.ask("open");
        while reply["starting"] == true {
            let ended = self.followed();
            if ended["refused"].is_string() {
                return ended;
            }
            reply = self.ask("open");
        }
        reply
    }

    /// Asks after a start until it has ended. Output: what it came to.
    fn followed(&self) -> Value {
        let mut reply = Value::Null;
        let ended =
            crate::poll_support::poll_until(Instant::now() + Duration::from_secs(20), || {
                reply = self.ask("progress");
                reply["starting"] != true
            });
        assert!(ended, "the start did not end: {reply}");
        reply
    }

    /// Puts a file that changes what the next stand-in does into its data folder.
    fn mark(&self, name: &str) -> PathBuf {
        let file = self.folder().join("server-data").join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "").unwrap();
        file
    }

    /// Asks to open on a thread of its own. Output: the reply, or none while the request
    /// still waits after five seconds.
    fn opens_within<'a>(&'a self, threads: &'a std::thread::Scope<'a, '_>) -> Option<Value> {
        let (tell, told) = mpsc::channel();
        threads.spawn(move || {
            let _ = tell.send(self.ask("open"));
        });
        told.recv_timeout(Duration::from_secs(5)).ok()
    }

    fn folder(&self) -> PathBuf {
        self.state.join("ide/project").join(&self.project)
    }

    fn started_at(&self, level: &str) -> bool {
        crate::poll_support::poll_until(Instant::now() + Duration::from_secs(20), || {
            fs::read_to_string(self.folder().join("server-data/level"))
                .is_ok_and(|found| found == level)
        })
    }

    fn install(&self) {
        install(&self.state, STAND_IN);
    }
}

/// Keeps that a stop of a project's editor was not confirmed. Inputs: the host's editor, the
/// project and what asks again.
pub(crate) fn unconfirm(editor: &EditorHost, project: &str, ends: Box<dyn Containment>) {
    crate::editor::server::tests::unconfirm(&editor.servers, project, ends);
}

/// Puts a stand-in where a state root's editor build is. Inputs: the state root and its text.
pub(crate) fn install(state: &Path, text: &str) {
    let pin = build::pinned().unwrap();
    let root = state
        .join("ide/build")
        .join(format!("{}-{}", pin.version, hide::REVISION));
    fs::create_dir_all(root.join(proxy::PRE)).unwrap();
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::create_dir_all(root.join("out")).unwrap();
    fs::write(root.join("node"), "").unwrap();
    fs::write(root.join("out/server-main.js"), "").unwrap();
    let launcher = root.join("bin/codium-server");
    fs::write(&launcher, text).unwrap();
    fs::set_permissions(launcher, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn the_owner_opens_touches_and_stops_a_projects_editor() {
    let rig = rig();
    let state = rig.ask("state");
    assert_eq!(state, json!({"state": "missing", "running": false}));
    assert_eq!(rig.ask("open")["refused"], "editor_build_missing");
    rig.install();
    rig.save("sandboxed", "1");
    assert_eq!(rig.ask("state")["state"], "ready");
    let opened = rig.opened();
    let port = opened["webview_port"].as_u64().unwrap();
    assert_eq!(opened["address"], format!("http://127.0.0.1:{port}"));
    let folder = rig.folder();
    assert_eq!(opened["token_file"], json!(folder.join("token")));
    assert_eq!(
        opened["workspace"],
        json!(folder.join("crazyagent.code-workspace"))
    );
    assert_eq!(opened["network_open"], false);
    assert_eq!(opened.as_object().unwrap().len(), 5);
    assert_eq!(
        rig.ask("touch"),
        json!({"running": true, "unsaved": null, "address": opened["address"]})
    );
    assert_eq!(rig.ask("state")["running"], json!(true));
    assert_eq!(rig.ask("stop"), json!({"running": false}));
    assert_eq!(rig.ask("touch")["running"], false);
    assert!(!folder.join("token").exists());
}

#[test]
fn saving_another_access_level_stops_the_running_editor() {
    let rig = rig();
    rig.install();
    rig.save("sandboxed", "1");
    assert!(rig.opened()["address"].is_string());
    let token = rig.folder().join("token");
    rig.save("sandboxed", "2");
    assert!(token.exists(), "an equal save leaves it running");
    rig.save("own_branch", "3");
    assert!(!token.exists());
    assert_eq!(rig.ask("state")["running"], json!(false));
    assert_eq!(rig.opened()["network_open"], true);
}

#[test]
fn a_save_during_a_start_answers_at_once_and_the_editor_comes_up_at_the_new_level() {
    let rig = rig();
    rig.install();
    rig.save("sandboxed", "1");
    let hold = rig.mark("hold");
    std::thread::scope(|threads| {
        let opening = threads.spawn(|| rig.opened());
        let first = rig.started_at("sandboxed");
        let (tell, told) = mpsc::channel();
        let saving = &rig;
        threads.spawn(move || {
            saving.save("own_branch", "2");
            let _ = tell.send(());
        });
        let answered = told.recv_timeout(Duration::from_secs(5));
        let second = answered.is_ok() && rig.started_at("own_branch");
        fs::remove_file(&hold).unwrap();
        let opened = opening.join().unwrap();
        assert!(first);
        assert_eq!(answered, Ok(()), "the save waited for the start");
        assert!(second, "the start went on at the old level");
        assert!(opened["address"].is_string(), "{opened}");
    });
    assert_eq!(rig.ask("touch")["running"], true);
}

#[test]
fn only_the_accounts_default_state_root_is_fetched_for_unasked() {
    let home = Path::new("/Users/someone");
    let default = home.join("Library/Application Support/CrazyAgent/host");
    assert!(is_default_root(&default, home));
    for other in [
        home.join("CrazyAgent/project/.scratch/host"),
        home.join("Library/Application Support/CrazyAgent"),
        default.join("demo"),
        PathBuf::from("/private/tmp/state"),
    ] {
        assert!(!is_default_root(&other, home), "{}", other.display());
    }
}

/// A pin whose download fails at once.
fn missing() -> Pin {
    Pin {
        version: "1.0.0".into(),
        url: "file:///nonexistent".into(),
        sha256: "0".repeat(64),
        bytes: 1,
    }
}

#[test]
fn a_host_on_a_test_root_starts_no_download() {
    let held = tempfile::tempdir().unwrap();
    let host = EditorHost::with(held.path(), Ok(missing()), Timing::default());
    assert!(!host.at_start());
    assert_eq!(host.builds.state(&missing()), State::Missing);
}

#[test]
fn the_accounts_own_root_is_fetched_for_unasked_but_not_again_after_a_failure() {
    let home = tempfile::tempdir().unwrap();
    let root = home
        .path()
        .join("Library/Application Support/CrazyAgent/host");
    fs::create_dir_all(&root).unwrap();
    let host = EditorHost::with(&root, Ok(missing()), Timing::default());
    assert!(!host.start_of(None));
    assert!(host.start_of(Some(home.path())));
    let failed = State::Failed {
        code: "editor_build_download_failed".into(),
    };
    assert!(crate::poll_support::poll_until(
        Instant::now() + Duration::from_secs(10),
        || host.builds.state(&missing()) == failed
    ));
    assert!(!host.start_of(Some(home.path())));
}

#[test]
fn nothing_is_fetched_where_no_editor_can_start() {
    let held = tempfile::tempdir().unwrap();
    let host = EditorHost::with(held.path(), pin_where(false), Timing::default());
    let reply = host.serve(None, json!({"do": "fetch"}));
    let reply: Value = serde_json::from_slice(&reply).unwrap();
    assert_eq!(reply, json!({"refused": "editor_platform_unqualified"}));
    assert_eq!(fs::read_dir(held.path()).unwrap().count(), 0);
}

#[test]
fn removing_a_project_stops_its_editor() {
    let rig = rig();
    rig.install();
    rig.save("sandboxed", "1");
    assert!(rig.opened()["address"].is_string());
    let token = rig.folder().join("token");
    assert!(token.exists());
    let removed = call(
        &rig.dispatch,
        "project-ui",
        "projects.remove",
        &json!({"project": rig.project}),
    );
    assert!(removed["output"].is_boolean(), "{removed}");
    assert!(!token.exists());
    assert_eq!(rig.ask("open")["address"], Value::Null);
}

#[test]
fn a_reveal_is_checked_here_and_asked_only_of_an_open_editor_that_listens() {
    let case = Case::new();
    let mut rig = rig();
    rig.install();
    rig.save("sandboxed", "1");
    rig.dispatch = rig.dispatch.with_agents(Arc::new(case.restarted()));
    let reveal = |rig: &Rig, path: &str| {
        let action = json!({"do": "reveal", "project": rig.project, "path": path});
        serde_json::from_slice::<Value>(&rig.dispatch.editor(action)).unwrap()["refused"].clone()
    };
    assert_eq!(reveal(&rig, ""), "editor_not_open");
    assert_eq!(rig.opened()["refused"], Value::Null);
    assert_eq!(reveal(&rig, "../x"), "editor_path_invalid");
    assert_eq!(reveal(&rig, "gone"), "editor_path_missing");
    assert_eq!(reveal(&rig, ""), "editor_not_listening");
    assert_eq!(rig.ask("stop")["running"], false);
    assert_eq!(reveal(&rig, ""), "editor_not_open");
}

#[test]
fn only_an_open_editor_can_ask_for_the_changes_page() {
    let case = Case::new();
    let mut rig = rig();
    rig.install();
    rig.save("sandboxed", "1");
    rig.dispatch = rig.dispatch.with_agents(Arc::new(case.restarted()));
    assert_eq!(rig.ask("page")["refused"], "editor_not_open");
    assert_eq!(rig.opened()["refused"], Value::Null);
    assert_eq!(rig.ask("page"), json!({"changes": false, "push": null}));
}

#[test]
fn only_a_host_with_agents_hands_its_editor_the_bridges_capability() {
    let case = Case::new();
    let mut rig = rig();
    rig.install();
    rig.save("sandboxed", "1");
    let capability = rig.folder().join("capability");
    assert_eq!(rig.opened()["refused"], Value::Null);
    assert!(!capability.exists());
    assert_eq!(rig.ask("stop")["running"], false);

    rig.dispatch = rig.dispatch.with_agents(Arc::new(case.restarted()));
    assert_eq!(rig.opened()["refused"], Value::Null);
    assert!(capability.exists());
    assert!(crate::editor::builtin::shipped(
        &rig.folder().join("extensions")
    ));
    assert_eq!(rig.ask("stop")["running"], false);
    assert!(!capability.exists());
}

#[test]
fn open_answers_while_its_server_starts_and_a_second_open_joins_that_start() {
    let rig = rig();
    rig.install();
    rig.save("sandboxed", "1");
    let hold = rig.mark("hold");
    std::thread::scope(|threads| {
        let first = rig.opens_within(threads);
        let second = first.as_ref().and_then(|_| rig.opens_within(threads));
        let asked = rig.ask("progress");
        let ran = rig.started_at("sandboxed");
        fs::remove_file(&hold).unwrap();
        assert!(ran);
        assert_eq!(first, Some(json!({"starting": true})));
        assert_eq!(second, Some(json!({"starting": true})));
        assert_eq!(asked, json!({"starting": true}));
    });
    assert_eq!(rig.followed(), json!({"running": true}));
    assert!(rig.ask("open")["address"].is_string(), "a running editor");
    let starts = fs::read_to_string(rig.folder().join("server-data/starts")).unwrap();
    assert_eq!(starts, "x", "one server for every open");
}

#[test]
fn a_refused_start_keeps_its_code_until_an_open_starts_anew() {
    let rig = rig();
    rig.install();
    rig.save("sandboxed", "1");
    let fail = rig.mark("fail");
    assert_eq!(rig.ask("open"), json!({"starting": true}));
    let refused = json!({"refused": "editor_server_exited"});
    assert_eq!(rig.followed(), refused);
    assert_eq!(rig.ask("progress"), refused, "every follower reads it");
    fs::remove_file(fail).unwrap();
    let hold = rig.mark("hold");
    assert_eq!(rig.ask("open"), json!({"starting": true}));
    assert_eq!(rig.ask("progress"), json!({"starting": true}));
    fs::remove_file(hold).unwrap();
    assert_eq!(rig.followed(), json!({"running": true}));
}

#[test]
fn a_stop_right_after_an_open_leaves_no_server_and_says_why() {
    let rig = rig();
    rig.install();
    rig.save("sandboxed", "1");
    let hold = rig.mark("hold");
    std::thread::scope(|threads| {
        let opened = rig.opens_within(threads);
        let stopped = opened.as_ref().map(|_| rig.ask("stop"));
        fs::remove_file(&hold).unwrap();
        assert_eq!(opened, Some(json!({"starting": true})));
        assert_eq!(stopped, Some(json!({"running": false})));
    });
    assert_eq!(rig.ask("progress"), json!({"refused": "editor_stopped"}));
    assert_eq!(rig.ask("touch")["running"], false);
    assert!(!rig.folder().join("token").exists());
}

#[test]
fn a_project_removed_during_a_start_leaves_no_server() {
    let rig = rig();
    rig.install();
    rig.save("sandboxed", "1");
    let hold = rig.mark("hold");
    assert_eq!(rig.ask("open"), json!({"starting": true}));
    assert!(rig.started_at("sandboxed"));
    let removed = call(
        &rig.dispatch,
        "project-ui",
        "projects.remove",
        &json!({"project": rig.project}),
    );
    assert!(removed["output"].is_boolean(), "{removed}");
    let ended = rig.followed();
    fs::remove_file(hold).unwrap();
    assert_eq!(ended, json!({"refused": "editor_stopped"}));
    assert!(!rig.folder().join("token").exists());
}

/// Agents as the host lists them, a page at a time already put together.
struct Listed(Vec<sdk::generated::agents::Agent>);

impl crate::editor::bridge::Agents for Listed {
    fn listed(&self, _: &str) -> Result<Vec<sdk::generated::agents::Agent>, String> {
        Ok(self.0.clone())
    }

    fn sent(&self, _: &str, _: String) -> Result<(), String> {
        unreachable!("a list sends nothing")
    }
}

#[test]
fn an_agent_that_runs_is_in_the_explorer_however_long_ago_it_started() {
    let agent = |id: String, state: &str, started_ms| sdk::generated::agents::Agent {
        id,
        project: "p1".into(),
        harness: "claude".into(),
        task: String::new(),
        state: state.into(),
        branch: String::new(),
        base: String::new(),
        target: String::new(),
        terminal: true,
        started_ms,
        session: true,
        refused: None,
        copy_left: false,
    };
    let mut all: Vec<_> = (1..=200)
        .map(|at| agent(format!("done-{at}"), "exited", at + 10))
        .collect();
    all.push(agent("old".into(), "running", 1));
    let shown = sections(&Listed(all), "p1", Path::new("/w"));
    let first: Vec<&str> = shown
        .iter()
        .take(crate::editor::workspace::AGENTS_MAX)
        .map(|section| section.name.as_str())
        .collect();
    assert_eq!(first[..3], ["old", "done-200", "done-199"]);
}

#[test]
fn a_saved_policy_is_told_apart_by_whether_the_running_editor_would_be_kept() {
    let rig = rig();
    let keeps = |policy: Option<String>| {
        let action = json!({"do": "keeps", "project": rig.project, "policy": policy});
        let reply: Value = serde_json::from_slice(&rig.dispatch.editor(action)).unwrap();
        reply["keeps"].clone()
    };
    let level = |access: &str, more: &str| {
        Some(format!(r#"{{"access":"{access}","toolchains":[]{more}}}"#))
    };
    assert_eq!(keeps(level("sandboxed", "")), false, "no editor runs");
    rig.install();
    rig.save("sandboxed", "1");
    rig.opened();
    assert_eq!(keeps(level("sandboxed", "")), true);
    assert_eq!(
        keeps(level("sandboxed", r#","tool_cache":"per_agent""#)),
        true
    );
    assert_eq!(keeps(level("own_branch", "")), false);
    assert_eq!(keeps(level("full", "")), false);
    assert_eq!(keeps(level("sandboxed", r#","ide_git_hooks":true"#)), false);
    assert_eq!(
        keeps(None),
        AgentPolicy::default().access == AgentAccess::Sandboxed
    );
    assert_eq!(keeps(Some("not json".into())), false);
    assert_eq!(rig.ask("stop"), json!({"running": false}));
}

#[test]
fn the_open_editors_are_listed_with_their_projects_names() {
    let rig = rig();
    let seats = || {
        let reply = rig.dispatch.editor(json!({"do": "seats"}));
        serde_json::from_slice::<Value>(&reply).unwrap()
    };
    assert_eq!(seats(), json!({"open": []}));
    rig.install();
    rig.save("sandboxed", "1");
    rig.opened();
    assert_eq!(
        seats(),
        json!({"open": [{"project": rig.project, "name": "alpha"}]})
    );
    assert_eq!(rig.ask("stop"), json!({"running": false}));
    assert_eq!(seats(), json!({"open": []}));
}
