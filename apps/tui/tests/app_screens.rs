//! The screens over a real host: what the terminal draws and what a key press does.

#![cfg(unix)]

use std::time::{Duration, Instant};

use crazyagent_tui::app::places::{Place, Places};
use crazyagent_tui::app::route::Route;
use crazyagent_tui::app::run::Driver;
use crazyagent_tui::app::{App, screen};
use crazyagent_tui::glyphs::UNICODE;
use crazyagent_tui::keys::Key;
use crazyagent_tui::theme::{Appearance, Colors, Depth, Theme};
use host_client::session::{Phase, Session, Timing};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use tokio::task::LocalSet;

mod common;

use common::{Host, fixture_base, state_root};

const WIDTH: u16 = 120;
const HEIGHT: u16 = 40;

fn arrows() -> ui::Arrows {
    ui::Arrows {
        left: "←".into(),
        right: "→".into(),
        up: "↑".into(),
        down: "↓".into(),
    }
}

/// The screen as text, one line per row.
fn text(driver: &mut Driver) -> String {
    let area = Rect::new(0, 0, WIDTH, HEIGHT);
    let mut buffer = Buffer::empty(area);
    let theme = Theme::new(Depth::NoColor, Colors::Dark, Appearance::Dark);
    screen::draw(&mut driver.app, &mut buffer, area, &theme, &UNICODE);
    let mut out = String::new();
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            out.push_str(buffer[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

/// Turns the driver until the screen satisfies the wanted check, or fails with the screen.
async fn until(driver: &mut Driver, wanted: impl Fn(&str) -> bool) -> String {
    let started = Instant::now();
    loop {
        driver.turn(Instant::now());
        let shown = text(driver);
        if wanted(&shown) && !driver.app.busy() {
            return shown;
        }
        assert!(started.elapsed() < Duration::from_secs(20), "{shown}");
        tokio::task::yield_now().await;
    }
}

/// A driver over a running host, its home pages starting.
fn driver(base: &std::path::Path) -> Driver {
    let endpoint = bus_gateway::listener::host_endpoint(&state_root(base));
    let session = Session::new(Ok(endpoint), Box::new(|| false), Timing::default());
    let app = App::new(Places::shipped(), arrows(), Instant::now());
    Driver::new(app, session.for_terminal())
}

fn run(work: impl AsyncFnOnce(Driver)) {
    let (_folder, base) = fixture_base();
    let mut host = Host::start(&base);
    host.serving();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    LocalSet::new().block_on(&runtime, async { work(driver(&base)).await });
}

#[test]
fn home_draws_the_placed_pages_and_settings_opens_from_the_links() {
    run(async |mut driver| {
        let home = until(&mut driver, |shown| !shown.contains("Loading")).await;
        println!("{home}");
        assert!(home.contains("Home"), "{home}");
        assert!(home.contains("Settings"), "{home}");
        assert!(!home.contains("background service"), "{home}");
        assert!(!home.contains("Couldn't load"), "{home}");
        driver.app.go(
            crazyagent_tui::app::route::Route::Settings {
                area: "accounts".into(),
            },
            Instant::now(),
        );
        let settings = until(&mut driver, |shown| !shown.contains("Loading")).await;
        println!("{settings}");
        assert!(settings.contains("Coming in later builds"), "{settings}");
        driver.app.key(&Key::Char('?'), Instant::now());
        let help = until(&mut driver, |shown| shown.contains("Change section")).await;
        println!("{help}");
        driver.app.key(&Key::Esc, Instant::now());
        until(&mut driver, |shown| !shown.contains("Change section")).await;
    });
}

#[test]
fn the_host_runs_an_owner_capability_only_with_the_token_the_terminal_mints() {
    let (_folder, base) = fixture_base();
    let mut host = Host::start(&base);
    host.serving();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let endpoint = bus_gateway::listener::host_endpoint(&state_root(&base));
        let session = Session::new(Ok(endpoint), Box::new(|| false), Timing::default());
        let session = session.for_terminal();
        let input = serde_json::json!({ "id": "1", "version": "1" });
        let bare = session
            .call("questions-ui", Phase::Act, "questions.dismiss", &input)
            .await;
        let needs =
            |answer: &serde_json::Value| answer.to_string().contains("capability_needs_owner");
        assert!(needs(&bare), "{bare}");
        let with = session
            .confirmed_call("questions-ui", "questions.dismiss", &input)
            .await;
        println!("{with}");
        assert!(!needs(&with), "{with}");
        assert!(!with.to_string().contains("confirm_refused"), "{with}");
        assert_eq!(with["uncertain"], false);
    });
}

#[test]
fn a_subscription_account_shows_its_sign_in_state_and_asks_the_owner_to_start() {
    let (_folder, base) = fixture_base();
    let mut host = Host::start(&base);
    host.serving();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    LocalSet::new().block_on(&runtime, async {
        let endpoint = bus_gateway::listener::host_endpoint(&state_root(&base));
        let session = Session::new(Ok(endpoint), Box::new(|| false), Timing::default());
        let session = session.for_terminal();
        let draft = serde_json::json!({ "draft": {
            "provider": "claude", "method": "subscription", "name": "Mine",
            "url": null, "model": null, "with_key": false,
        }});
        let added = session
            .call("models-ui", Phase::Act, "model.add", &draft)
            .await;
        println!("{added}");
        let mut driver = driver(&base);
        driver.app.go(
            crazyagent_tui::app::route::Route::Settings {
                area: "accounts".into(),
            },
            Instant::now(),
        );
        let list = until(&mut driver, |shown| shown.contains("Mine")).await;
        println!("{list}");
        assert!(list.contains("Not signed in"), "{list}");
        let row = |shown: &str| {
            let line = shown.lines().find(|line| line.contains("Mine"));
            line.map(str::to_owned)
        };
        let unfocused = row(&list);
        for _ in 0..40 {
            if row(&text(&mut driver)) != unfocused {
                break;
            }
            driver.app.key(&Key::Tab, Instant::now());
        }
        assert_ne!(row(&text(&mut driver)), unfocused, "the row takes focus");
        driver.app.key(&Key::Enter, Instant::now());
        let drawer = until(&mut driver, |shown| shown.contains("Get ready for agents")).await;
        println!("{drawer}");
        for words in ["It isn't signed in.", "[ Sign in ]"] {
            assert!(drawer.contains(words), "{words}: {drawer}");
        }
        driver.app.key(&Key::PageDown, Instant::now());
        let lower = until(&mut driver, |shown| shown.contains("Open pools")).await;
        println!("{lower}");
        assert!(lower.contains("No project uses a pool"), "{lower}");
        let start = serde_json::json!({
            "harness": "claude-code", "account": "1", "device_code": false,
        });
        let bare = session
            .call("models-ui", Phase::Act, "harness.sign_in", &start)
            .await;
        assert!(
            bare.to_string().contains("capability_needs_owner"),
            "{bare}"
        );
    });
}

/// Turns a client that has no host until its effects are carried.
fn carried(driver: &mut Driver) -> String {
    driver.turn(Instant::now());
    text(driver)
}

#[test]
fn a_kept_light_survives_a_restart() {
    let (_folder, base) = fixture_base();
    let file = crazyagent_tui::prefs::path(&base.join("kept"));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let terminal = Route::Settings {
        area: "terminal".to_owned(),
    };
    LocalSet::new().block_on(&runtime, async {
        let mut first = driver(&base).keeping(file.clone());
        first.app.go(terminal.clone(), Instant::now());
        let shown = carried(&mut first);
        assert!(shown.contains("Colors"), "{shown}");
        assert!(shown.contains("Shift-Enter"), "{shown}");
        assert!(!shown.contains("comes in a later build"), "{shown}");
        first.app.key(&Key::Right, Instant::now());
        first.app.key(&Key::Right, Instant::now());
        first.app.key(&Key::Down, Instant::now());
        first.app.key(&Key::Enter, Instant::now());
        carried(&mut first);
        let mut second = driver(&base).keeping(file.clone());
        second.app.go(terminal.clone(), Instant::now());
        let kept = second.app.prefs();
        assert_eq!(kept.colors, Colors::Light);
        assert!(!kept.shift_enter);
        let shown = carried(&mut second);
        assert!(shown.contains("Light"), "{shown}");
        std::fs::write(&file, "{").unwrap();
        let third = driver(&base).keeping(file.clone());
        assert_eq!(third.app.prefs(), Default::default());
    });
}

const CLOCK: &str = "export async function render() {\n\
    const offset = String(new Date(0).getTimezoneOffset());\n\
    return { page: { root: 0, nodes: [{ component:\n\
    { kind: \"text\", tone: \"muted\", text: \"offset \" + offset } }] }, kinds: [] };\n\
    }\n\
    export async function act() {}\n";

#[test]
fn a_pages_clock_reads_local_time() {
    const ZONE: &str = "Asia/Kolkata";
    if std::env::var("TZ").as_deref() != Ok(ZONE) {
        let again = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "a_pages_clock_reads_local_time", "--nocapture"])
            .env("TZ", ZONE)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&again.stdout);
        let why = String::from_utf8_lossy(&again.stderr);
        assert!(
            again.status.success() && said.contains("1 passed"),
            "{said}{why}"
        );
        return;
    }
    let mut places = Places::default();
    places.rows.push(Place {
        route: "home".into(),
        slot: "main".into(),
        plugin: "clock-ui".into(),
        page: "main".into(),
        label: "Clock".into(),
        target: None,
    });
    let mut app = App::with_bundles(places, |_| Some(CLOCK), arrows(), Instant::now());
    let area = Rect::new(0, 0, WIDTH, HEIGHT);
    let theme = Theme::new(Depth::NoColor, Colors::Dark, Appearance::Dark);
    let mut shown = String::new();
    for _ in 0..1_000 {
        app.pump(Instant::now());
        let mut buffer = Buffer::empty(area);
        screen::draw(&mut app, &mut buffer, area, &theme, &UNICODE);
        shown = buffer.content().iter().map(|cell| cell.symbol()).collect();
        if !app.busy() {
            break;
        }
    }
    assert!(shown.contains("offset -330"), "{shown}");
}
