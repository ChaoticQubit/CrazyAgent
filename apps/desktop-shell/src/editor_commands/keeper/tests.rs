use std::collections::BTreeMap;
use std::fs;
use std::sync::{Arc, Mutex};

use super::*;

const TOKEN: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
const BOX: [f64; 4] = [10.0, 20.0, 300.0, 200.0];

type Log = Arc<Mutex<Vec<String>>>;

struct View {
    name: String,
    log: Log,
}

impl View {
    fn did(&self, what: &str) -> Result<(), &'static str> {
        let line = format!("{} {what}", self.name);
        self.log.lock().unwrap().push(line);
        Ok(())
    }
}

impl Pane for View {
    fn label(&self) -> String {
        self.name.clone()
    }
    fn place(&self, _: [f64; 4], _: f64, covered: bool) -> Result<(), &'static str> {
        self.did(if covered { "hidden" } else { "shown" })
    }
    fn focus(&self) -> Result<(), &'static str> {
        self.did("focused")
    }
    fn load(&self, _: &Url) -> Result<(), &'static str> {
        self.did("loaded again")
    }
    fn close(self) -> Result<(), &'static str> {
        self.did("closed")
    }
}

#[derive(Default)]
struct Panes {
    log: Log,
    opened: Mutex<usize>,
}

impl Window for Panes {
    type View = View;
    fn open(&self, found: &Workbench) -> Result<View, &'static str> {
        let mut opened = self.opened.lock().unwrap();
        *opened += 1;
        let view = View {
            name: format!("v{opened}"),
            log: Arc::clone(&self.log),
        };
        view.did(&format!("opened on {}", found.webview_port))?;
        Ok(view)
    }
    fn menu(&self, editor: bool) {
        let menu = if editor { "editor" } else { "default" };
        self.log.lock().unwrap().push(format!("{menu} menu"));
    }
}

/// A host whose editors run on the ports given, and which notes what it is asked.
struct Rig {
    root: tempfile::TempDir,
    keeper: Keeper<Panes>,
    ports: Mutex<BTreeMap<String, u16>>,
    unsaved: Mutex<Value>,
    asked: Mutex<Vec<String>>,
}

impl Rig {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("token"), TOKEN).unwrap();
        fs::write(root.path().join("workspace"), "{}").unwrap();
        let ports = [("a", 4001), ("b", 4002)];
        Self {
            root,
            keeper: Keeper::new(Panes::default()),
            ports: Mutex::new(ports.map(|(name, port)| (name.to_owned(), port)).into()),
            unsaved: Mutex::default(),
            asked: Mutex::default(),
        }
    }

    async fn ask(&self, action: Value) -> Result<Value, Lost> {
        let project = action["project"].as_str().unwrap();
        let verb = action["do"].as_str().unwrap();
        self.asked.lock().unwrap().push(format!("{verb} {project}"));
        let port = self.ports.lock().unwrap().get(project).copied();
        let path = |name: &str| self.root.path().join(name);
        Ok(match (verb, port) {
            ("open", Some(port)) => json!({
                "address": format!("http://127.0.0.1:{port}"), "webview_port": port,
                "token_file": path("token"), "workspace": path("workspace"),
            }),
            ("open", None) => json!({ "refused": "editor_server_exited" }),
            (_, port) => {
                json!({ "running": port.is_some(), "unsaved": *self.unsaved.lock().unwrap() })
            }
        })
    }

    fn open(&self, project: &str) -> Result<(), String> {
        let ask = |_: Phase, action: Value| self.ask(action);
        let (within, pause) = (Duration::from_secs(5), Duration::from_millis(1));
        let opened = self
            .keeper
            .open(ask, project, self.root.path(), within, pause);
        tauri::async_runtime::block_on(opened)
    }

    fn beat(&self) {
        let ask = |_: Phase, action: Value| self.ask(action);
        tauri::async_runtime::block_on(self.keeper.beat(ask));
    }

    fn show(&self, project: &str) -> Result<bool, &'static str> {
        self.keeper.place(project, BOX, 600.0, false)
    }

    /// What was done since the last look.
    fn did(&self) -> Vec<String> {
        std::mem::take(&mut *self.keeper.window.log.lock().unwrap())
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }

    fn moves_to(&self, project: &str, port: Option<u16>) {
        let mut ports = self.ports.lock().unwrap();
        match port {
            Some(port) => ports.insert(project.to_owned(), port),
            None => ports.remove(project),
        };
    }
}

#[test]
fn a_view_is_opened_hidden_then_placed_with_the_keys_and_the_menu() {
    let rig = Rig::new();
    assert_eq!(rig.open("a"), Ok(()));
    assert_eq!(rig.did(), ["v1 opened on 4001"]);
    assert_eq!(rig.show("a"), Ok(false));
    assert_eq!(rig.did(), ["v1 shown", "editor menu", "v1 focused"]);
    assert_eq!(rig.show("a"), Ok(false));
    assert_eq!(rig.did(), [""; 0], "the same place twice does nothing");
    assert_eq!(rig.keeper.place("a", BOX, 600.0, true), Ok(false));
    assert_eq!(rig.did(), ["v1 hidden", "default menu"]);
}

#[test]
fn opening_another_project_hides_the_first_editor_and_keeps_it_loaded() {
    let rig = Rig::new();
    rig.open("a").unwrap();
    rig.show("a").unwrap();
    rig.did();
    rig.open("b").unwrap();
    assert_eq!(
        rig.did(),
        ["v1 hidden", "default menu", "v2 opened on 4002"]
    );
    assert_eq!(rig.show("a"), Err("editor_view_missing"));
    rig.show("b").unwrap();
    rig.keeper.leave();
    rig.did();
    rig.open("a").unwrap();
    assert_eq!(rig.show("a"), Ok(false));
    assert_eq!(rig.did(), ["v1 shown", "editor menu", "v1 focused"]);
}

#[test]
fn a_place_that_lands_after_the_tab_was_left_shows_nothing() {
    let rig = Rig::new();
    rig.open("a").unwrap();
    rig.show("a").unwrap();
    rig.keeper.leave();
    assert_eq!(rig.did().last().unwrap(), "default menu");
    assert_eq!(rig.show("a"), Err("editor_view_missing"));
    assert_eq!(rig.did(), [""; 0]);
}

#[test]
fn a_kept_editor_asks_the_host_to_open_so_new_agents_get_their_folder() {
    let rig = Rig::new();
    rig.open("a").unwrap();
    rig.keeper.leave();
    rig.asked();
    rig.open("a").unwrap();
    assert_eq!(rig.asked(), ["open a"]);
    assert_eq!(rig.did(), ["v1 opened on 4001"], "it is not loaded again");
}

#[test]
fn an_editor_that_was_started_anew_replaces_the_view_and_says_so_once() {
    let rig = Rig::new();
    rig.open("a").unwrap();
    rig.show("a").unwrap();
    rig.did();
    rig.moves_to("a", Some(4009));
    rig.open("a").unwrap();
    assert_eq!(
        rig.did(),
        ["default menu", "v1 closed", "v2 opened on 4009"]
    );
    assert_eq!(rig.show("a"), Ok(true));
    assert_eq!(rig.show("a"), Ok(false));
}

#[test]
fn a_refused_open_leaves_no_view_and_keeps_the_code() {
    let rig = Rig::new();
    rig.moves_to("a", None);
    assert_eq!(rig.open("a"), Err("editor_server_exited".to_owned()));
    assert_eq!(rig.show("a"), Err("editor_view_missing"));
    assert_eq!(rig.did(), [""; 0]);
}

#[test]
fn an_open_the_owner_left_shows_nothing_later() {
    let rig = Rig::new();
    let ask = |_: Phase, action: Value| {
        rig.keeper.leave();
        rig.ask(action)
    };
    let (within, pause) = (Duration::from_secs(5), Duration::from_millis(1));
    let opened = rig.keeper.open(ask, "a", rig.root.path(), within, pause);
    let opened = tauri::async_runtime::block_on(opened);
    assert_eq!(opened, Err("editor_open_left".to_owned()));
    assert_eq!(rig.did(), [""; 0]);
}

#[test]
fn a_web_process_that_ends_is_loaded_again_once_and_then_the_tab_is_told() {
    let rig = Rig::new();
    rig.open("a").unwrap();
    rig.show("a").unwrap();
    rig.did();
    rig.keeper.ended("editor-of-nobody");
    rig.keeper.ended("v1");
    assert_eq!(rig.did(), ["v1 loaded again"]);
    assert_eq!(rig.show("a"), Ok(true));
    rig.keeper.ended("v1");
    assert_eq!(rig.did(), ["v1 hidden", "default menu"]);
    assert_eq!(rig.show("a"), Err("editor_view_crashed"));
    rig.open("a").unwrap();
    assert_eq!(rig.did(), ["v1 closed", "v2 opened on 4001"]);
    assert_eq!(rig.show("a"), Ok(true));
}

#[test]
fn every_loaded_editor_is_kept_from_idling_and_a_dead_ones_view_is_taken_out() {
    let rig = Rig::new();
    rig.open("a").unwrap();
    rig.open("b").unwrap();
    rig.keeper.leave();
    rig.did();
    rig.asked();
    rig.beat();
    assert_eq!(rig.asked(), ["touch a", "touch b"]);
    assert_eq!(rig.did(), [""; 0]);
    rig.moves_to("a", None);
    rig.beat();
    assert_eq!(rig.did(), ["v1 closed"]);
    assert_eq!(rig.keeper.loaded(), Some(vec!["b".to_owned()]));
    rig.moves_to("a", Some(4001));
    rig.open("a").unwrap();
    assert_eq!(rig.show("a"), Ok(true), "the owner is told what happened");
    rig.keeper.drop_view("a");
    assert_eq!(rig.did().last().unwrap(), "v3 closed");
    rig.open("a").unwrap();
    assert_eq!(rig.show("a"), Ok(false), "a close by the owner is no loss");
}

#[test]
fn a_host_that_does_not_answer_takes_no_view_out() {
    let rig = Rig::new();
    rig.open("a").unwrap();
    rig.did();
    let silent = |_: Phase, _: Value| async { Err(Lost::NoFrame("exchange_timed_out")) };
    tauri::async_runtime::block_on(rig.keeper.beat(silent));
    assert_eq!(rig.did(), [""; 0]);
}

#[test]
fn only_an_editor_that_says_it_holds_nothing_unsaved_counts_as_saved() {
    let rig = Rig::new();
    let saved = |projects: &[&str]| {
        let projects: Vec<String> = projects.iter().map(|&name| name.to_owned()).collect();
        let ask = |_: Phase, action: Value| rig.ask(action);
        tauri::async_runtime::block_on(all_saved(ask, &projects))
    };
    for (said, expected) in [
        (json!(null), false),
        (json!(true), false),
        (json!(false), true),
    ] {
        *rig.unsaved.lock().unwrap() = said;
        assert_eq!(saved(&["a", "b"]), expected);
    }
    assert!(!saved(&["a", "gone"]));
    assert!(saved(&[]));
}
