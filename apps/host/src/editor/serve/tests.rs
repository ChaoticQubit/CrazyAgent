use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;

use kernel_storage::fs_home::home;

use crate::daemon::dispatch::{Dispatch, Phase};
use crate::editor::{hide, proxy};
use crate::gateway::bundled_grants;
use crate::projects_served_tests::owner_confirmed;
use crate::serving::Serving;
use crate::switches::HostSwitches;

/// A stand-in editor that listens on its `--port` and does nothing else.
const STAND_IN: &str = "#!/usr/bin/perl\nuse IO::Socket::INET;\nmy %a; $a{$ARGV[$_]} = $ARGV[$_+1] for 0..$#ARGV-1;\nmy $s = IO::Socket::INET->new(LocalAddr=>'127.0.0.1', LocalPort=>$a{'--port'}, Listen=>8) or die;\nalarm 60;\n1 while $s->accept;\n";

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
    let confirmed = capability
        .starts_with("project_policy.save")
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

    fn install(&self) {
        let pin = build::pinned().unwrap();
        let root = self
            .state
            .join("ide/build")
            .join(format!("{}-{}", pin.version, hide::REVISION));
        fs::create_dir_all(root.join(proxy::PRE)).unwrap();
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("out")).unwrap();
        fs::write(root.join("node"), "").unwrap();
        fs::write(root.join("out/server-main.js"), "").unwrap();
        let launcher = root.join("bin/codium-server");
        fs::write(&launcher, STAND_IN).unwrap();
        fs::set_permissions(launcher, fs::Permissions::from_mode(0o755)).unwrap();
    }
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
    let opened = rig.ask("open");
    let port = opened["webview_port"].as_u64().unwrap();
    assert_eq!(opened["address"], format!("http://127.0.0.1:{port}"));
    let folder = rig.state.join("ide/project").join(&rig.project);
    assert_eq!(opened["token_file"], json!(folder.join("token")));
    assert_eq!(
        opened["workspace"],
        json!(folder.join("crazyagent.code-workspace"))
    );
    assert_eq!(opened.as_object().unwrap().len(), 4);
    assert_eq!(rig.ask("touch"), json!({"running": true}));
    assert_eq!(rig.ask("state")["running"], json!(true));
    assert_eq!(rig.ask("stop"), json!({"running": false}));
    assert_eq!(rig.ask("touch"), json!({"running": false}));
    assert!(!folder.join("token").exists());
}

#[test]
fn saving_another_access_level_stops_the_running_editor() {
    let rig = rig();
    rig.install();
    rig.save("sandboxed", "1");
    assert!(rig.ask("open")["address"].is_string());
    let token = rig
        .state
        .join("ide/project")
        .join(&rig.project)
        .join("token");
    rig.save("sandboxed", "2");
    assert!(token.exists(), "an equal save leaves it running");
    rig.save("own_branch", "3");
    assert!(!token.exists());
    assert_eq!(rig.ask("state")["running"], json!(false));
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

#[test]
fn a_host_on_a_test_root_starts_no_download() {
    let held = tempfile::tempdir().unwrap();
    let pin = Pin {
        version: "1.0.0".into(),
        url: "file:///nonexistent".into(),
        sha256: "0".repeat(64),
        bytes: 1,
    };
    let host = EditorHost::with(held.path(), Ok(pin.clone()), Timing::default());
    assert!(!host.at_start());
    assert_eq!(host.builds.state(&pin), State::Missing);
}
