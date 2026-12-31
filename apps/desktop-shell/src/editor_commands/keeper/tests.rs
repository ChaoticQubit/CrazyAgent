use std::collections::BTreeMap;
use std::fs;
use std::sync::{Arc, Mutex};

use super::*;

const TOKEN: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
const BOX: [f64; 4] = [10.0, 20.0, 300.0, 200.0];

const IN_ITS_TAB: Placed = Placed {
    lost: false,
    apart: false,
};
const APART: Placed = Placed {
    lost: false,
    apart: true,
};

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
    /// Why no window of its own can be made, if so.
    refuses: Mutex<Option<&'static str>>,
    /// The window that has the keys: `Some(None)` the main one, none while another app has them.
    keys: Mutex<Option<Option<String>>>,
}

impl Window for Panes {
    type View = View;
    type Apart = String;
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
    fn move_out(&self, project: &str, title: &str, view: &View) -> Result<String, &'static str> {
        if let Some(code) = *self.refuses.lock().unwrap() {
            return Err(code);
        }
        view.did(&format!("moved to {title:?}"))?;
        Ok(project.to_owned())
    }
    fn forward(&self, apart: &String, title: &str) -> Result<(), &'static str> {
        self.did(format!("window {apart} forward as {title:?}"))
    }
    fn keyed(&self, apart: Option<&String>) -> bool {
        *self.keys.lock().unwrap() == Some(apart.cloned())
    }
    fn move_home(&self, view: &View) -> Result<(), &'static str> {
        view.did("moved home")
    }
    fn remember(&self, apart: &String) {
        self.did(format!("window {apart} remembered")).unwrap();
    }
    fn shut(&self, apart: String) {
        self.did(format!("window {apart} shut")).unwrap();
    }
}

impl Panes {
    fn did(&self, what: String) -> Result<(), &'static str> {
        self.log.lock().unwrap().push(what);
        Ok(())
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
            (_, port) => json!({
                "running": port.is_some(), "unsaved": *self.unsaved.lock().unwrap(),
                "address": port.map(|port| format!("http://127.0.0.1:{port}")),
            }),
        })
    }

    fn open(&self, project: &str) -> Result<(), String> {
        self.keeper.enter(project);
        let ask = |_: Phase, action: Value| self.ask(action);
        let (within, pause) = (Duration::from_secs(5), Duration::from_millis(1));
        let opened = self
            .keeper
            .open(ask, project, self.root.path(), within, pause);
        tauri::async_runtime::block_on(opened)
    }

    fn beat(&self) {
        let ask = |_: Phase, action: Value| self.ask(action);
        tauri::async_runtime::block_on(self.keeper.beat(ask, None));
    }

    /// Shows a project's editor in its tab. Output: whether it ended by itself before.
    fn show(&self, project: &str) -> Result<bool, &'static str> {
        let placed = self.keeper.place(project, BOX, 600.0, false)?;
        assert!(!placed.apart);
        Ok(placed.lost)
    }

    /// Opens a project's editor, shows it in its tab and moves it to a window of its own.
    fn out(&self, project: &str) {
        self.open(project).unwrap();
        self.show(project).unwrap();
        self.keeper.move_out(project, project).unwrap();
        self.did();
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
    let covered = rig.keeper.place("a", BOX, 600.0, true);
    assert_eq!(covered, Ok(IN_ITS_TAB));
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
    rig.keeper.enter("a");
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
fn a_view_goes_once_its_editor_runs_at_another_address() {
    let rig = Rig::new();
    rig.open("a").unwrap();
    rig.open("b").unwrap();
    rig.did();
    rig.moves_to("a", Some(4009));
    rig.beat();
    assert_eq!(rig.did(), ["v1 closed"]);
    assert_eq!(rig.keeper.loaded(), Some(vec!["b".to_owned()]));
    assert!(rig.keeper.rooms().lost.contains("a"));
}

#[test]
fn a_host_that_does_not_say_its_editor_has_stopped_takes_no_view_out() {
    let rig = Rig::new();
    rig.open("a").unwrap();
    rig.did();
    let replies: [fn() -> Result<Value, Lost>; 3] = [
        || Err(Lost::NoFrame("exchange_timed_out")),
        || Ok(json!({ "refused": "editor_stop_unconfirmed" })),
        || Ok(json!({})),
    ];
    for reply in replies {
        let ask = |_: Phase, _: Value| async move { reply() };
        tauri::async_runtime::block_on(rig.keeper.beat(ask, None));
        assert_eq!(rig.did(), [""; 0], "{:?}", reply());
    }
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

#[test]
fn a_loaded_editor_is_shown_on_the_way_in_before_the_host_is_asked_anything() {
    let rig = Rig::new();
    assert!(!rig.keeper.enter("a"), "nothing is loaded yet");
    rig.open("a").unwrap();
    rig.keeper.leave();
    rig.asked();
    assert!(rig.keeper.enter("a"));
    assert_eq!(rig.show("a"), Ok(false));
    assert_eq!(rig.asked(), [""; 0]);
    rig.open("b").unwrap();
    rig.keeper.enter("a");
    rig.asked();
    rig.moves_to("a", None);
    let ask = |_: Phase, action: Value| rig.ask(action);
    tauri::async_runtime::block_on(rig.keeper.beat(ask, Some("a")));
    assert_eq!(rig.asked(), ["touch a"]);
    assert!(!rig.keeper.holds("a") && rig.keeper.holds("b"));
    assert_eq!(
        rig.show("a"),
        Err("editor_view_missing"),
        "so the page opens it"
    );
}

#[test]
fn an_editor_whose_page_stopped_for_good_is_not_shown_on_the_way_in() {
    let rig = Rig::new();
    rig.open("a").unwrap();
    rig.keeper.ended("v1");
    assert!(rig.keeper.enter("a"));
    rig.keeper.ended("v1");
    assert!(!rig.keeper.enter("a"));
}

#[test]
fn closing_the_editors_own_window_returns_the_same_view_to_the_tab_with_no_reload() {
    let rig = Rig::new();
    rig.open("a").unwrap();
    rig.show("a").unwrap();
    rig.did();
    assert_eq!(rig.keeper.move_out("a", "Shop IDE"), Ok(()));
    assert_eq!(
        rig.did(),
        ["v1 moved to \"Shop IDE\""],
        "the menu stays the editor's"
    );
    assert_eq!(rig.keeper.place("a", BOX, 600.0, false), Ok(APART));
    assert_eq!(rig.did(), [""; 0], "the tab only says where it would be");
    rig.keeper.come_home("a");
    assert_eq!(
        rig.did(),
        [
            "v1 moved home",
            "v1 shown",
            "v1 focused",
            "window a remembered",
            "window a shut"
        ]
    );
    assert_eq!(rig.keeper.place("a", BOX, 600.0, false), Ok(IN_ITS_TAB));
    rig.keeper.come_home("a");
    assert_eq!(rig.did(), [""; 0], "a second close finds nothing to do");
}

#[test]
fn a_window_closed_while_the_owner_stands_elsewhere_returns_its_view_hidden() {
    let rig = Rig::new();
    rig.out("a");
    rig.keeper.leave();
    assert_eq!(
        rig.did(),
        [""; 0],
        "leaving the tab leaves the window alone"
    );
    rig.keeper.come_home("a");
    assert_eq!(
        rig.did(),
        [
            "v1 moved home",
            "window a remembered",
            "window a shut",
            "default menu"
        ]
    );
    rig.open("a").unwrap();
    assert_eq!(rig.show("a"), Ok(false));
    assert_eq!(rig.did(), ["v1 shown", "editor menu", "v1 focused"]);
}

#[test]
fn a_view_returns_hidden_under_a_sheet_of_the_page() {
    let rig = Rig::new();
    rig.out("a");
    assert_eq!(rig.keeper.place("a", BOX, 600.0, true), Ok(APART));
    rig.keeper.come_home("a");
    assert!(rig.did().contains(&"v1 hidden".to_owned()));
}

#[test]
fn a_second_press_brings_the_window_forward_with_the_projects_name_now() {
    let rig = Rig::new();
    rig.out("a");
    assert_eq!(rig.keeper.move_out("a", "New name IDE"), Ok(()));
    assert_eq!(rig.did(), ["window a forward as \"New name IDE\""]);
    assert_eq!(rig.keeper.move_out("b", "B"), Err("editor_view_missing"));
}

#[test]
fn a_window_that_cannot_be_made_leaves_the_editor_in_its_tab() {
    let rig = Rig::new();
    rig.open("a").unwrap();
    rig.show("a").unwrap();
    rig.did();
    *rig.keeper.window.refuses.lock().unwrap() = Some("editor_apart_failed");
    assert_eq!(rig.keeper.move_out("a", "A"), Err("editor_apart_failed"));
    assert_eq!(rig.did(), ["v1 moved home", "v1 shown", "v1 focused"]);
    assert_eq!(rig.show("a"), Ok(false));
}

#[test]
fn the_app_menu_follows_the_window_that_has_the_keys() {
    let rig = Rig::new();
    rig.out("a");
    rig.keeper.leave();
    let keys = |project: Option<&str>| {
        rig.keeper.has_keys(project);
        rig.keeper.keys_moved();
        rig.did()
    };
    assert_eq!(keys(None), ["default menu"]);
    assert_eq!(keys(Some("a")), ["editor menu"]);
    assert_eq!(keys(Some("a")), [""; 0]);
    rig.open("b").unwrap();
    rig.show("b").unwrap();
    assert!(!rig.did().contains(&"default menu".to_owned()));
    assert_eq!(keys(None), [""; 0], "the main window shows an editor too");
    rig.keeper.leave();
    assert_eq!(rig.did(), ["v2 hidden", "default menu"]);
}

#[test]
fn two_projects_have_a_window_each_and_the_tab_of_a_third_is_free() {
    let rig = Rig::new();
    rig.moves_to("c", Some(4003));
    rig.out("a");
    rig.out("b");
    rig.open("c").unwrap();
    rig.show("c").unwrap();
    assert_eq!(rig.did(), ["v3 opened on 4003", "v3 shown", "v3 focused"]);
    rig.keeper.come_home("b");
    assert_eq!(
        rig.did(),
        ["v2 moved home", "window b remembered", "window b shut"]
    );
    assert_eq!(
        rig.keeper.loaded().unwrap().len(),
        3,
        "a quit asks about every one"
    );
    rig.keeper.remember();
    assert_eq!(rig.did(), ["window a remembered"]);
}

#[test]
fn a_window_goes_with_its_editor() {
    type End = fn(&Rig);
    let ends: [(&str, End); 3] = [
        ("the owner closed the editor", |rig| {
            rig.keeper.drop_view("a")
        }),
        ("its server is gone", |rig| {
            rig.moves_to("a", None);
            rig.beat();
        }),
        ("its server was started anew", |rig| {
            rig.moves_to("a", Some(4009));
            rig.open("a").unwrap();
        }),
    ];
    for (why, end) in ends {
        let rig = Rig::new();
        rig.out("a");
        end(&rig);
        let did = rig.did();
        let gone = [
            "default menu",
            "v1 closed",
            "window a remembered",
            "window a shut",
        ];
        assert_eq!(did[..4], gone, "{why}");
    }
}

#[test]
fn a_page_that_stops_twice_in_its_own_window_ends_the_window_and_the_tab_says_so() {
    let rig = Rig::new();
    rig.out("a");
    rig.keeper.ended("v1");
    assert_eq!(
        rig.did(),
        ["v1 loaded again"],
        "the first time it stays where it is"
    );
    let told = rig.keeper.place("a", BOX, 600.0, false).unwrap();
    assert!(told.lost && told.apart);
    rig.keeper.ended("v1");
    assert_eq!(
        rig.did(),
        [
            "v1 moved home",
            "window a remembered",
            "window a shut",
            "default menu"
        ]
    );
    assert_eq!(rig.show("a"), Err("editor_view_crashed"));
    assert_eq!(rig.keeper.move_out("a", "A"), Err("editor_view_crashed"));
}

#[test]
fn an_editor_is_used_only_where_the_owner_has_the_keys_and_sees_it() {
    let rig = Rig::new();
    let keys = |to: Option<Option<&str>>| {
        *rig.keeper.window.keys.lock().unwrap() = to.map(|window| window.map(str::to_owned));
    };
    keys(Some(None));
    assert_eq!(rig.keeper.used("a"), (false, false), "no editor");
    rig.open("a").unwrap();
    assert_eq!(rig.keeper.used("a"), (false, false), "not shown yet");
    rig.show("a").unwrap();
    assert_eq!(rig.keeper.used("a"), (false, true));
    keys(None);
    assert_eq!(
        rig.keeper.used("a"),
        (false, false),
        "another app has the keys"
    );
    keys(Some(None));
    rig.keeper.leave();
    assert_eq!(rig.keeper.used("a"), (false, false), "its tab was left");
    rig.out("b");
    assert_eq!(
        rig.keeper.used("b"),
        (true, false),
        "the main window has the keys"
    );
    keys(Some(Some("b")));
    assert_eq!(rig.keeper.used("b"), (true, true));
    rig.keeper.come_home("b");
    assert_eq!(
        rig.keeper.used("b"),
        (false, false),
        "its window was closed"
    );
}

/// Follows the server of the only view on a thread of its own. Inputs: the rig and what to do
/// meanwhile. Output: how often the host was looked at.
fn followed(rig: &Rig, port: u16, meanwhile: impl FnOnce()) -> usize {
    let address = rig.keeper.rooms().held["a"].address.clone();
    assert_eq!(address.port(), Some(port));
    let looks = Mutex::new(0);
    std::thread::scope(|threads| {
        threads.spawn(|| {
            let look = || async { *looks.lock().unwrap() += 1 };
            tauri::async_runtime::block_on(rig.keeper.follow(&address, look));
        });
        meanwhile();
    });
    looks.into_inner().unwrap()
}

#[test]
fn a_view_goes_as_soon_as_nothing_serves_its_port() {
    let rig = Rig::new();
    let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = server.local_addr().unwrap().port();
    rig.moves_to("a", Some(port));
    rig.out("a");
    let looks = followed(&rig, port, || {
        let (held, _) = server.accept().unwrap();
        assert_eq!(rig.keeper.loaded(), Some(vec!["a".to_owned()]));
        drop(server);
        drop(held);
    });
    assert_eq!(rig.keeper.loaded(), Some(Vec::new()));
    assert_eq!(
        looks, 0,
        "a host that is stopping the editor is not waited for"
    );
    assert_eq!(
        rig.did(),
        [
            "default menu",
            "v1 closed",
            "window a remembered",
            "window a shut"
        ]
    );
    assert!(rig.keeper.rooms().lost.contains("a"));
}

#[test]
fn a_port_that_hangs_up_early_has_the_host_asked_and_a_view_that_is_gone_is_not_followed() {
    let rig = Rig::new();
    let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = server.local_addr().unwrap().port();
    rig.moves_to("a", Some(port));
    rig.open("a").unwrap();
    let looks = followed(&rig, port, || {
        drop(server.accept().unwrap());
        drop(server.accept().unwrap());
        drop(server.accept().unwrap());
        rig.keeper.drop_view("a");
        drop(server);
    });
    assert!(looks >= 1);
}

#[test]
fn a_port_that_stays_silent_has_the_host_asked() {
    let rig = Rig::new();
    let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = server.local_addr().unwrap().port();
    rig.moves_to("a", Some(port));
    rig.open("a").unwrap();
    let looks = followed(&rig, port, || {
        let (mut silent, _) = server.accept().unwrap();
        let limit = Some(Duration::from_secs(12));
        silent.set_read_timeout(limit).unwrap();
        let ended = std::io::Read::read(&mut silent, &mut [0]);
        assert_eq!(ended.ok(), Some(0), "the silent connection is left");
        rig.keeper.drop_view("a");
        drop(server);
    });
    assert!(looks >= 1);
}
