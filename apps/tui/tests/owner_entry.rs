//! A key and a folder the owner types, carried by the terminal app to a host the row plays.

#![cfg(unix)]

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bus_gateway::listener;
use bus_gateway::owner_client::KEYS;
use crazyagent_tui::app::confirm::CONFIRM_DWELL_MS;
use crazyagent_tui::app::places::{Place, Places};
use crazyagent_tui::app::run::Driver;
use crazyagent_tui::app::{ACT_DWELL_MS, App, screen};
use crazyagent_tui::glyphs::UNICODE;
use crazyagent_tui::keys::Key;
use crazyagent_tui::theme::{Appearance, Colors, Depth, Theme};
use host_client::session::{Session, Timing};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde_json::{Value, json};
use tokio::task::LocalSet;

const TYPED: &str = "sk-Q7Z9K4XJ";

const PAGE: &str = "export async function render() {\n\
    const button = { kind: \"button\", label: \"Add\", action: { id: \"add\", inputs: [] }, key: null };\n\
    return { page: { root: 0, nodes: [{ component: button }] }, kinds: [] };\n\
    }\n\
    export async function act(host) {\n\
    const said = await host.call(WANTED, {});\n\
    await host.call(\"probe.told\", { said: JSON.stringify(said) });\n\
    }\n";

fn key_page(_: &str) -> Option<&'static str> {
    Some(PAGE.replace("WANTED", "\"model.add\"").leak())
}

fn folder_page(_: &str) -> Option<&'static str> {
    Some(
        PAGE.replace("WANTED", "\"owner.set_projects_folder\"")
            .leak(),
    )
}

const BUSY: &str = "export async function render() {\n\
    const button = { kind: \"button\", label: \"Add\", action: { id: \"add\", inputs: [] }, key: null };\n\
    return { page: { root: 0, nodes: [{ component: button }] }, kinds: [] };\n\
    }\n\
    export async function act(host) {\n\
    for (let turn = 0; turn < 8; turn += 1) {\n\
    await host.call(\"probe.again\", {});\n\
    const until = Date.now() + 400;\n\
    while (Date.now() < until) {}\n\
    }\n\
    await host.call(\"probe.finished\", {});\n\
    }\n";

fn busy_page(_: &str) -> Option<&'static str> {
    Some(BUSY)
}

fn move_page(_: &str) -> Option<&'static str> {
    Some(PAGE.replace("WANTED", "\"projects.move_home\"").leak())
}

fn found_page(_: &str) -> Option<&'static str> {
    let call = PAGE.replace("WANTED", "\"owner.choose_project_folder\"");
    Some(call.replace("{});\n", "{ project: \"p1\" });\n").leak())
}

const WANTS_KEY: &str = r#"{"refusal":{"kind":"rejected","code":"secret_owner_entry_missing"},"ask":{"plugin":"model-access","hosts":["openrouter.ai"]}}"#;

/// The requests a played host was sent.
type Seen = Arc<Mutex<Vec<Value>>>;

async fn host() -> (tempfile::TempDir, PathBuf, Seen) {
    let base = tempfile::tempdir().unwrap();
    let run = base.path().canonicalize().unwrap().join("run");
    std::fs::DirBuilder::new().mode(0o700).create(&run).unwrap();
    for name in KEYS {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(run.join(name))
            .unwrap();
        file.write_all(&[0xc3; 32]).unwrap();
    }
    let endpoint = run.join("host.sock");
    let limits = listener::ClientLimits::default();
    let bound = listener::bind(&endpoint, &limits).await.unwrap();
    let seen = Seen::default();
    let log = Arc::clone(&seen);
    tokio::spawn(listener::serve(bound, limits, move |frame: Vec<u8>| {
        let request: Value = serde_json::from_slice(&frame[4..]).unwrap();
        log.lock().unwrap().push(request.clone());
        let hex = "b2".repeat(32);
        let reply = match request["op"].as_str().unwrap() {
            "hello" => json!({ "token": "a1".repeat(32) }),
            "open" => json!({ "session": hex }),
            "close" => json!({ "closed": true }),
            "pick" if request["picking"] == "plan_project_folder" => json!({
                "project": "p1", "folder": "/tmp/found", "made": [1, 2],
                "others": [{ "path": "/tmp/before", "there": true }],
            }),
            "pick" => json!({ "done": true }),
            "call" if request["capability"] == "model.add" => {
                serde_json::from_str(WANTS_KEY).unwrap()
            }
            _ => json!({ "output": null }),
        };
        async move { reply.to_string().into_bytes() }
    }));
    (base, endpoint, seen)
}

fn drawn(driver: &mut Driver) -> String {
    let area = Rect::new(0, 0, 100, 30);
    let mut buffer = Buffer::empty(area);
    let theme = Theme::new(Depth::NoColor, Colors::Dark, Appearance::Dark);
    screen::draw(&mut driver.app, &mut buffer, area, &theme, &UNICODE);
    buffer.content().iter().map(|cell| cell.symbol()).collect()
}

/// Turns the driver until the check holds, or fails with the screen.
async fn until(driver: &mut Driver, wanted: impl Fn(&Driver, &str) -> bool) -> String {
    let started = Instant::now();
    loop {
        driver.turn(Instant::now());
        let shown = drawn(driver);
        if wanted(driver, &shown) {
            return shown;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "{shown}");
        tokio::task::yield_now().await;
    }
}

fn later() -> Instant {
    Instant::now() + Duration::from_millis(CONFIRM_DWELL_MS.max(ACT_DWELL_MS) + 50)
}

fn placed(endpoint: PathBuf, bundles: fn(&str) -> Option<&'static str>) -> Driver {
    let places = Places {
        rows: vec![Place {
            route: "home".into(),
            slot: "main".into(),
            plugin: "probe-ui".into(),
            page: "main".into(),
            label: "Probe".into(),
            target: None,
        }],
        ..Places::default()
    };
    let arrows = ui::Arrows {
        left: "<".into(),
        right: ">".into(),
        up: "^".into(),
        down: "v".into(),
    };
    let session = Session::new(Ok(endpoint), Box::new(|| false), Timing::default());
    let app = App::with_bundles(places, bundles, arrows, Instant::now());
    Driver::new(app, session.for_terminal())
}

fn sent(seen: &Seen, op: &str) -> Vec<Value> {
    let seen = seen.lock().unwrap();
    let of_op = seen.iter().filter(|request| request["op"] == op);
    of_op.cloned().collect()
}

fn run(work: impl AsyncFnOnce()) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    LocalSet::new().block_on(&runtime, work());
}

#[test]
fn a_typed_key_reaches_the_host_once_and_the_screen_never() {
    run(async || {
        let (_base, endpoint, seen) = host().await;
        let mut driver = placed(endpoint, key_page);
        until(&mut driver, |_, shown| shown.contains("Add")).await;
        driver.app.key(&Key::Enter, Instant::now());
        until(&mut driver, |_, shown| shown.contains("openrouter.ai")).await;
        for letter in TYPED.chars() {
            driver.app.key(&Key::Char(letter), later());
            let shown = drawn(&mut driver);
            for part in [&TYPED[..4], &TYPED[3..7], &TYPED[7..]] {
                assert!(!shown.contains(part), "{shown}");
            }
        }
        driver.app.key(&Key::Enter, later());
        let told = |driver: &Driver, _: &str| !driver.app.busy();
        until(&mut driver, told).await;
        let pasted = sent(&seen, "paste");
        assert_eq!(pasted.len(), 1, "{pasted:?}");
        let hex: String = TYPED.bytes().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(pasted[0]["secret"], hex.as_str());
        assert!(!drawn(&mut driver).contains("openrouter.ai"));
    });
}

#[test]
fn escape_leaves_the_key_prompt_and_sends_nothing() {
    run(async || {
        let (_base, endpoint, seen) = host().await;
        let mut driver = placed(endpoint, key_page);
        until(&mut driver, |_, shown| shown.contains("Add")).await;
        driver.app.key(&Key::Enter, Instant::now());
        until(&mut driver, |_, shown| shown.contains("openrouter.ai")).await;
        driver.app.key(&Key::paste(TYPED.to_owned()), later());
        assert!(!drawn(&mut driver).contains(&TYPED[3..]));
        driver.app.key(&Key::Esc, later());
        until(&mut driver, |driver, _| !driver.app.busy()).await;
        assert_eq!(sent(&seen, "paste"), Vec::<Value>::new());
        let told = sent(&seen, "call");
        let said = told.last().unwrap()["input"].as_str().unwrap();
        assert!(said.contains("owner_declined"), "{said}");
    });
}

#[test]
fn a_typed_folder_path_is_what_the_host_is_asked_to_take() {
    run(async || {
        let (base, endpoint, seen) = host().await;
        let folder = base.path().display().to_string();
        let mut driver = placed(endpoint, folder_page);
        until(&mut driver, |_, shown| shown.contains("Add")).await;
        driver.app.key(&Key::Enter, Instant::now());
        until(&mut driver, |_, shown| shown.contains("full path")).await;
        for letter in "projects".chars() {
            driver.app.key(&Key::Char(letter), later());
        }
        driver.app.key(&Key::Enter, later());
        driver.turn(Instant::now());
        assert!(drawn(&mut driver).contains("full path"));
        assert_eq!(sent(&seen, "pick"), Vec::<Value>::new());
        driver.app.key(&Key::Ctrl('u'), later());
        driver.app.key(&Key::paste(format!("{folder}/\n")), later());
        driver.app.key(&Key::Enter, later());
        until(&mut driver, |driver, _| !driver.app.busy()).await;
        let picked = sent(&seen, "pick");
        assert_eq!(picked.len(), 1, "{picked:?}");
        assert_eq!(picked[0]["picking"], "set_home");
        assert_eq!(picked[0]["value"], folder.as_str());
    });
}

#[test]
fn a_page_that_keeps_calling_the_host_is_still_stopped() {
    run(async || {
        let (_base, endpoint, seen) = host().await;
        let mut driver = placed(endpoint, busy_page);
        until(&mut driver, |_, shown| shown.contains("Add")).await;
        driver.app.key(&Key::Enter, Instant::now());
        until(&mut driver, |_, shown| shown.contains("was stopped")).await;
        let calls = sent(&seen, "call");
        assert!(
            calls
                .iter()
                .all(|call| call["capability"] != "probe.finished")
        );
    });
}

#[test]
fn moving_the_projects_folder_asks_for_the_path() {
    run(async || {
        let (_base, endpoint, seen) = host().await;
        let mut driver = placed(endpoint, move_page);
        until(&mut driver, |_, shown| shown.contains("Add")).await;
        driver.app.key(&Key::Enter, Instant::now());
        until(&mut driver, |_, shown| shown.contains("full path")).await;
        driver.app.key(&Key::paste("/tmp/next".to_owned()), later());
        driver.app.key(&Key::Enter, later());
        let review = drawn(&mut driver);
        assert!(review.contains("Folder: /tmp/next"), "{review}");
        driver.app.key(&Key::Char('y'), later());
        until(&mut driver, |_, _| !sent(&seen, "pick").is_empty()).await;
        assert_eq!(sent(&seen, "pick")[0]["picking"], "move_home");
        assert_eq!(sent(&seen, "pick")[0]["value"], "/tmp/next");
        assert_eq!(sent(&seen, "confirm"), Vec::<Value>::new());
    });
}

#[test]
fn a_typed_folder_of_a_lost_move_is_shown_with_the_other_place_before_it_is_used() {
    run(async || {
        let (_base, endpoint, seen) = host().await;
        let mut driver = placed(endpoint, found_page);
        until(&mut driver, |_, shown| shown.contains("Add")).await;
        driver.app.key(&Key::Enter, Instant::now());
        until(&mut driver, |_, shown| shown.contains("full path")).await;
        driver
            .app
            .key(&Key::paste("/tmp/found".to_owned()), later());
        driver.app.key(&Key::Enter, later());
        let sheet = until(&mut driver, |_, shown| shown.contains("Not used")).await;
        assert!(sheet.contains("This project: /tmp/found"), "{sheet}");
        assert!(sheet.contains("/tmp/before"), "{sheet}");
        assert_eq!(sent(&seen, "pick").len(), 1);
        driver.app.key(&Key::Char('y'), later());
        until(&mut driver, |driver, _| !driver.app.busy()).await;
        let picked = sent(&seen, "pick");
        assert_eq!(picked.len(), 2, "{picked:?}");
        assert_eq!(picked[1]["picking"], "use_project_folder");
    });
}
