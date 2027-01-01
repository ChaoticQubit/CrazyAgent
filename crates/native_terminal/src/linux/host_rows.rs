use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::vte::ansi::Rgb;
use gtk::gdk::EventType;
use gtk::glib::{self, ControlFlow};
use gtk::prelude::*;
use tauri::async_runtime::block_on;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{WebviewUrl, WebviewWindowBuilder};
use tokio::sync::mpsc::{self, error::TryRecvError};

use super::rows::{Look, ROOM, pictures, style};
use super::seat::{LEFT, RIGHT};
use super::signals::tests::{Hands, TOOL_WAIT, made, press};
use super::surface::UNAVAILABLE;
use super::surface_tests::{SCREENS, Stage, System, again, bare, named, pump_until, run_for};
use crate::host::{
    self, Command, Ending, Fed, Feeder, NativeEvent, OUTPUT_BYTES_MAX, Open, Opened, WIRE_MAX, Wire,
};
use crate::render::{GPU_FAULT, Shared};
use crate::style::Theme;

/// The window label the rows' views are opened under.
const WINDOW: &str = "main";

/// Colours a program prints, which no theme and no page has.
const FIRST: Rgb = Rgb {
    r: 200,
    g: 30,
    b: 40,
};
const SECOND: Rgb = Rgb {
    r: 30,
    g: 160,
    b: 200,
};

/// A word a program prints that no page may hear.
const SECRET: &str = "kept-from-the-page";

/// The cells a row fills with a colour.
const WIDE: usize = 10;

/// Set in the copy of this program in which a row fails on purpose.
const FAILS: &str = "NATIVE_TERMINAL_FAILS";

/// How long a row waits before it says that nothing came.
pub(super) const QUIET: Duration = Duration::from_millis(500);

/// What the app holds of one open terminal: its id and grid, what its page heard, what its program
/// was asked and what hands over the program's output.
pub(super) struct Terminal {
    pub(super) opened: Opened,
    heard: Arc<Mutex<Vec<String>>>,
    wire: RefCell<mpsc::Receiver<Wire>>,
    pub(super) feeder: Arc<Feeder>,
}

/// The output that fills the first cells of the screen with a colour and leaves a word, and the
/// cursor after it, behind them. Input: the colour. Output: what a program prints.
fn filling(color: Rgb) -> String {
    let Rgb { r, g, b } = color;
    let room = " ".repeat(WIDE);
    format!("\x1b[H\x1b[48;2;{r};{g};{b}m{room}\x1b[0m {SECRET}")
}

/// What a page asks as it opens a terminal. Inputs: where its events go and where its typing goes.
/// Output: the open.
pub(super) fn opening(heard: &Arc<Mutex<Vec<String>>>, wire: mpsc::Sender<Wire>) -> Open {
    let heard = Arc::clone(heard);
    Open {
        window: WINDOW.to_owned(),
        label: "Shell".to_owned(),
        rect: ROOM,
        viewport: 800.0,
        style: style(false),
        covered: false,
        typing: true,
        events: Channel::<NativeEvent>::new(move |body| {
            if let InvokeResponseBody::Json(event) = body {
                heard.lock().expect("the events").push(event);
            }
            Ok(())
        }),
        wire,
    }
}

impl Terminal {
    /// Has the host open a terminal over a stage's page. Input: the stage. Output: the terminal,
    /// or the code it was refused with.
    pub(super) fn open(stage: &Stage) -> Result<Terminal, &'static str> {
        let heard = Arc::default();
        let (wire, asked) = mpsc::channel(WIRE_MAX);
        let main = host::main().expect("GTK's own thread");
        let page = stage.page.clone().upcast();
        let opened = host::open_on(main, page, opening(&heard, wire))?;
        Ok(Terminal {
            opened,
            heard,
            wire: RefCell::new(asked),
            feeder: Arc::default(),
        })
    }

    pub(super) fn prints(&self, output: &[u8]) {
        let fed = Fed::Output {
            view: self.opened.view,
            bytes: output.to_vec(),
            dropped: 0,
            quiet: false,
        };
        self.feeds(fed);
    }

    /// Hands the host a message from another thread, as the app does, while GTK goes on: a view
    /// that has much to read makes its feeder wait. Input: the message.
    pub(super) fn feeds(&self, fed: Fed) {
        let feeder = Arc::clone(&self.feeder);
        let fed = std::thread::spawn(move || block_on(feeder.feed(fed)));
        pump_until("room for a message", || fed.is_finished());
        assert!(fed.join().expect("the feed"), "a host takes messages");
    }

    /// Prints a row of cells in a colour at the top of the screen, and a word after them.
    fn fills(&self, color: Rgb) {
        self.prints(filling(color).as_bytes());
    }

    pub(super) fn ask(&self, call: Command) -> Result<(), &'static str> {
        host::command(WINDOW, self.opened.view, call)
    }

    /// What the page heard so far, as it is sent. Output: the events.
    fn events(&self) -> Vec<String> {
        self.heard.lock().expect("the events").clone()
    }

    pub(super) fn hears(&self, event: &str) {
        pump_until(event, || self.events().iter().any(|heard| heard == event));
    }

    /// Takes what the program was asked since the last call. Output: it.
    fn asked(&self) -> Vec<Wire> {
        let mut wire = self.wire.borrow_mut();
        std::iter::from_fn(|| wire.try_recv().ok()).collect()
    }

    /// Waits for what the owner types to reach the program, and takes it. Input: the bytes.
    pub(super) fn gets(&self, bytes: &[u8]) {
        let mut typed = Vec::new();
        pump_until(&format!("{} typed", bytes.escape_ascii()), || {
            for wire in self.asked() {
                if let Wire::Input(bytes) = wire {
                    typed.extend(bytes);
                }
            }
            typed.len() >= bytes.len()
        });
        assert_eq!(
            typed.escape_ascii().to_string(),
            bytes.escape_ascii().to_string()
        );
    }

    pub(super) fn gets_nothing(&self, why: &str) {
        run_for(QUIET);
        let asked = self.asked();
        let typed = |wire: &Wire| !matches!(wire, Wire::Resize { .. });
        assert!(!asked.iter().any(typed), "{why}: {asked:?}");
    }

    /// Whether the host let go of the program's side. Output: the answer.
    fn let_go(&self) -> bool {
        let _ = self.asked();
        self.wire.borrow_mut().try_recv() == Err(TryRecvError::Disconnected)
    }

    /// Waits until the screen shows the colour its program filled the first cells with, and the
    /// theme's after them. Inputs: the stage, the step and the colour.
    fn shows(&self, stage: &Stage, step: &str, color: Rgb) {
        filled(stage, stage.window.scale_factor(), step, color);
    }
}

/// Waits for a picture with the first cells in a colour. Inputs: the stage, the window's scale, the
/// step and the colour.
fn filled(stage: &Stage, scale: i32, step: &str, color: Rgb) {
    let cell = Shared::new(scale as f32, &style(false))
        .expect("a renderer")
        .cell_points();
    pictures(
        stage,
        || cell,
        ROOM,
        step,
        |look: &Look| {
            let middle = (0.5, 0.5);
            let ground = Theme::default().background;
            [
                look.wrong("first cell", (0, 0), middle, color),
                look.wrong("last cell", (WIDE - 1, 0), middle, color),
                look.wrong("cell after them", (WIDE, 0), middle, ground),
                look.wrong("row under them", (0, 3), middle, ground),
            ]
            .into_iter()
            .flatten()
            .collect()
        },
    );
}

fn draws_with(stage: &Stage) {
    let adapter = host::trial_adapter();
    eprintln!("{}: {:?} draws with {adapter}", stage.row, stage.system);
}

#[test]
fn a_linux_open_draws_the_bytes_the_host_sends() {
    let row = "a_linux_open_draws_the_bytes_the_host_sends";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let terminal = Terminal::open(&stage).expect("a terminal");
    draws_with(&stage);
    assert!(terminal.opened.cols > 20 && terminal.opened.rows > 5);
    terminal.fills(FIRST);
    terminal.shows(&stage, "filled", FIRST);
    terminal.prints(b"\x1b[6n");
    pump_until("answer to the program", || {
        terminal
            .asked()
            .iter()
            .any(|wire| matches!(wire, Wire::Reply(bytes) if bytes.starts_with(b"\x1b[1;")))
    });
    terminal.prints(b"\x1b[?1000h");
    terminal.hears(r#"{"type":"mouse","on":true}"#);
    let events = terminal.events();
    assert_eq!(
        events.len(),
        1,
        "the page hears of the mouse alone: {events:?}"
    );

    terminal.ask(Command::Cover(true)).expect("a covered view");
    pictures(
        &stage,
        || (10.0, 20.0),
        ROOM,
        "covered",
        |look: &Look| {
            let page = super::surface_tests::WHITE;
            look.wrong("page", (0, 0), (0.5, 0.5), page)
                .into_iter()
                .collect()
        },
    );
    terminal.ask(Command::Cover(false)).expect("a shown view");
    terminal.shows(&stage, "uncovered", FIRST);
    terminal.ask(Command::Close).expect("a closed view");
    assert!(terminal.let_go(), "a closed view lets go of its program");
    assert_eq!(
        terminal.ask(Command::Ready),
        Err("native_terminal_view_unknown")
    );
    assert!(!terminal.events().concat().contains(SECRET));
}

#[test]
fn the_owners_keys_and_the_pages_paste_reach_the_program_in_front() {
    let row = "the_owners_keys_and_the_pages_paste_reach_the_program_in_front";
    let Some(stage) = Stage::set(row, &[System::X11, System::Sway]) else {
        return;
    };
    let terminal = Terminal::open(&stage).expect("a terminal");
    draws_with(&stage);
    terminal.fills(FIRST);
    terminal.shows(&stage, "filled", FIRST);
    terminal.ask(Command::Focus).expect("the keyboard");
    let types = |key: &str| {
        if stage.system == System::X11 {
            let hands = Hands::new();
            hands.focus(&stage.window);
            hands.tap(&[], hands.code(key));
        } else {
            run_for(TOOL_WAIT);
            press(stage.system, &[], key);
        }
    };
    types("a");
    terminal.gets(b"a");

    terminal.ask(Command::Copy(true)).expect("a copied output");
    terminal.ask(Command::PasteClipboard).expect("a paste");
    let mut pasted = Vec::new();
    pump_until("pasted text", || {
        for wire in terminal.asked() {
            if let Wire::Input(bytes) = wire {
                pasted.extend(bytes);
            }
        }
        String::from_utf8_lossy(&pasted).contains(SECRET)
    });
    terminal.ask(Command::Cover(true)).expect("a covered view");
    terminal.ask(Command::PasteClipboard).expect("no refusal");
    terminal.gets_nothing("a covered view pastes nothing");
    terminal.ask(Command::Cover(false)).expect("a shown view");

    let ended = Fed::Ended {
        view: terminal.opened.view,
        ending: Ending::Exited(Some(3)),
    };
    terminal.feeds(ended);
    terminal.hears(r#"{"type":"ended","code":"terminal_ended","closed":false}"#);
    terminal.ask(Command::Focus).expect("the keyboard");
    types("b");
    terminal.ask(Command::PasteClipboard).expect("no refusal");
    terminal.gets_nothing("a program that ended is typed nothing");
    terminal.shows(&stage, "ended", FIRST);
    assert!(!terminal.events().concat().contains(SECRET));
}

#[test]
fn a_view_that_lost_its_gpu_is_opened_again_once_and_then_says_so() {
    let row = "a_view_that_lost_its_gpu_is_opened_again_once_and_then_says_so";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let terminal = Terminal::open(&stage).expect("a terminal");
    draws_with(&stage);
    terminal.fills(FIRST);
    terminal.shows(&stage, "filled", FIRST);
    host::trial_lose();
    terminal.fills(SECOND);
    terminal.shows(&stage, "again", SECOND);
    let events = terminal.events();
    assert!(events.is_empty(), "the page hears of no loss: {events:?}");
    assert!(!terminal.let_go(), "its program is still its own");

    host::trial_lose();
    terminal.fills(FIRST);
    terminal.hears(&format!(
        r#"{{"type":"ended","code":"{GPU_FAULT}","closed":true}}"#
    ));
    assert!(terminal.let_go(), "a lost view lets go of its program");
    let next = Terminal::open(&stage).expect("a view on a new device");
    next.fills(SECOND);
    next.shows(&stage, "next", SECOND);
}

/// Presses or lets go of a button in the first cell of the view. Inputs: the stage, which of the
/// two and the button.
fn clicks(stage: &Stage, kind: EventType, button: u32) {
    let corner = (ROOM[0] + 1.0, ROOM[1] + 1.0);
    let page: &gtk::Widget = stage.page.upcast_ref();
    page.event(&made(page, kind, corner, button));
}

#[test]
fn a_button_held_over_a_view_that_lost_its_gpu_goes_up_for_the_program() {
    let row = "a_button_held_over_a_view_that_lost_its_gpu_goes_up_for_the_program";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let terminal = Terminal::open(&stage).expect("a terminal");
    draws_with(&stage);
    terminal.prints(b"\x1b[?1002h\x1b[?1006h");
    terminal.hears(r#"{"type":"mouse","on":true}"#);
    terminal.fills(FIRST);
    terminal.shows(&stage, "filled", FIRST);
    clicks(&stage, EventType::ButtonPress, LEFT);
    terminal.gets(b"\x1b[<0;1;1M");
    host::trial_lose();
    terminal.fills(SECOND);
    terminal.gets(b"\x1b[<0;1;1m");
    terminal.shows(&stage, "again", SECOND);
    terminal.gets_nothing("one button goes up once");
}

#[test]
fn what_is_composed_as_the_gpu_is_lost_or_the_view_is_pressed_is_not_sent() {
    let row = "what_is_composed_as_the_gpu_is_lost_or_the_view_is_pressed_is_not_sent";
    let Some(stage) = Stage::set(row, &[System::X11]) else {
        return;
    };
    let terminal = Terminal::open(&stage).expect("a terminal");
    draws_with(&stage);
    terminal.fills(FIRST);
    terminal.shows(&stage, "filled", FIRST);
    terminal.ask(Command::Focus).expect("the keyboard");
    let hands = Hands::new();
    hands.focus(&stage.window);
    let composes = || {
        hands.tap(&["ctrl", "shift"], hands.code("U"));
        hands.tap(&[], hands.code("2"));
        hands.tap(&[], hands.code("0"));
        terminal.gets_nothing("a character's number is composed");
    };
    composes();
    clicks(&stage, EventType::ButtonPress, LEFT);
    clicks(&stage, EventType::ButtonRelease, LEFT);
    hands.tap(&[], hands.code("a"));
    terminal.gets(b"a");

    composes();
    host::trial_lose();
    terminal.fills(SECOND);
    terminal.shows(&stage, "again", SECOND);
    terminal.gets_nothing("the new view composes nothing");
    hands.tap(&[], hands.code("c"));
    terminal.gets(b"c");
    assert!(terminal.events().is_empty(), "the page hears of none of it");
}

#[test]
fn a_panic_in_the_work_on_one_view_leaves_the_input_of_the_view_it_ran_in() {
    let row = "a_panic_in_the_work_on_one_view_leaves_the_input_of_the_view_it_ran_in";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let terminal = Terminal::open(&stage).expect("a terminal");
    draws_with(&stage);
    terminal.fills(FIRST);
    terminal.shows(&stage, "filled", FIRST);
    host::trial_panic();
    clicks(&stage, EventType::ButtonPress, LEFT);
    clicks(&stage, EventType::ButtonRelease, LEFT);
    clicks(&stage, EventType::ButtonPress, RIGHT);
    pump_until("menu of the view", || {
        let menu = |event: &String| event.contains(r#""type":"menu""#);
        terminal.events().iter().any(menu)
    });
    terminal.fills(SECOND);
    terminal.shows(&stage, "after", SECOND);
}

#[test]
fn a_computer_that_can_draw_nothing_refuses_an_open_and_holds_nothing() {
    let row = "a_computer_that_can_draw_nothing_refuses_an_open_and_holds_nothing";
    if !bare(&format!("linux::host_rows::{row}")) {
        return;
    }
    let stage = Stage::set(row, &SCREENS).expect("a display");
    for _ in 0..2 {
        let heard = Arc::default();
        let (wire, mut asked) = mpsc::channel(WIRE_MAX);
        let main = host::main().expect("GTK's own thread");
        let page = stage.page.clone().upcast();
        let refused = host::open_on(main, page, opening(&heard, wire));
        assert_eq!(refused, Err(UNAVAILABLE));
        assert_eq!(asked.try_recv(), Err(TryRecvError::Disconnected));
    }
    eprintln!("{row}: {:?} refused in plain words", stage.system);
}

#[test]
fn a_row_that_fails_with_a_view_open_ends_with_its_own_words() {
    let row = "a_row_that_fails_with_a_view_open_ends_with_its_own_words";
    if std::env::var_os(FAILS).is_some() {
        let stage = Stage::set(row, &SCREENS).expect("a display");
        let terminal = Terminal::open(&stage).expect("a terminal");
        draws_with(&stage);
        terminal.fills(FIRST);
        terminal.shows(&stage, "filled", FIRST);
        panic!("failed on purpose");
    }
    if !named().is_some_and(|system| SCREENS.contains(&system)) {
        return;
    }
    let mut copy = again(&format!("linux::host_rows::{row}"));
    let end = copy.env(FAILS, "1").output().expect("the copy's end");
    let text = String::from_utf8_lossy(&end.stderr);
    eprint!("{text}");
    assert_eq!(end.status.code(), Some(101), "a failed row, not an abort");
    assert_eq!(text.matches("panicked at").count(), 1, "its one panic");
    assert!(text.contains("failed on purpose"));
}

#[test]
fn an_open_in_a_window_off_screen_is_refused_as_that() {
    let row = "an_open_in_a_window_off_screen_is_refused_as_that";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    stage.window.hide();
    run_for(QUIET);
    let refused = Terminal::open(&stage).err();
    assert_eq!(refused, Some("native_terminal_window_hidden"));
    stage.window.show();
    pump_until("window on screen", || super::on_screen(&stage.window));
    let terminal = Terminal::open(&stage).expect("a terminal");
    draws_with(&stage);
    terminal.fills(FIRST);
    terminal.shows(&stage, "back", FIRST);
}

#[test]
fn a_program_that_prints_without_end_leaves_the_page_its_turns() {
    let row = "a_program_that_prints_without_end_leaves_the_page_its_turns";
    let Some(stage) = Stage::set(row, &[System::X11, System::Sway]) else {
        return;
    };
    let terminal = Terminal::open(&stage).expect("a terminal");
    draws_with(&stage);
    terminal.fills(FIRST);
    terminal.shows(&stage, "filled", FIRST);
    let draws = Rc::new(Cell::new(0_u32));
    let drawn = Rc::clone(&draws);
    stage.page.connect_draw(move |_, _| {
        drawn.set(drawn.get() + 1);
        glib::Propagation::Proceed
    });
    let page = stage.page.clone();
    let tick = glib::timeout_add_local(Duration::from_millis(50), move || {
        page.queue_draw();
        ControlFlow::Continue
    });
    let over = Arc::new(AtomicBool::new(false));
    let (ends, feeder, view) = (
        Arc::clone(&over),
        Arc::clone(&terminal.feeder),
        terminal.opened.view,
    );
    let printing = std::thread::spawn(move || {
        let mut fed = 0_u32;
        while !ends.load(Ordering::Acquire) {
            let output = Fed::Output {
                view,
                bytes: b"without end\r\n".repeat(OUTPUT_BYTES_MAX / 13),
                dropped: 0,
                quiet: false,
            };
            assert!(block_on(feeder.feed(output)));
            fed += 1;
        }
        fed
    });
    let started = Instant::now();
    run_for(Duration::from_secs(3));
    let page_draws = draws.get();
    over.store(true, Ordering::Release);
    pump_until("end of the output", || printing.is_finished());
    let fed = printing.join().expect("the printing thread");
    let took = started.elapsed();
    tick.remove();
    eprintln!("{row}: {fed} turns of output in {took:?}, the page drawn {page_draws} times");
    assert!(fed > 16, "the host read on: {fed}");
    assert!(page_draws >= 5, "the page drew {page_draws} times");
    terminal.prints(b"\x1b[2J");
    terminal.fills(SECOND);
    terminal.shows(&stage, "after", SECOND);
}

#[test]
fn the_apps_own_webview_gets_a_terminal_over_its_page() {
    let row = "the_apps_own_webview_gets_a_terminal_over_its_page";
    let Some(mut stage) = Stage::set(row, &[System::X11, System::Sway]) else {
        return;
    };
    stage.window.hide();
    run_for(QUIET);
    for domain in ["GLib-GObject", "GLib", "Gdk", "Gtk"] {
        let levels = glib::LogLevels::LEVEL_CRITICAL;
        glib::log_set_handler(Some(domain), levels, false, false, |domain, _, text| {
            eprintln!("{domain:?} critical: {text}");
        });
    }
    let context = tauri::test::mock_context(tauri::test::noop_assets());
    let mut app = tauri::Builder::<tauri::Wry>::new()
        .any_thread()
        .build(context)
        .expect("an app");
    let blank = "about:blank".parse().expect("an address");
    let window = WebviewWindowBuilder::new(&app, WINDOW, WebviewUrl::External(blank))
        .inner_size(1280.0, 800.0)
        .position(0.0, 0.0)
        .decorations(false)
        .incognito(true)
        .build()
        .expect("a window");
    let turn = |app: &mut tauri::App| {
        #[allow(deprecated)]
        app.run_iteration(|_, _| {});
        run_for(Duration::from_millis(5));
    };
    let until = |app: &mut tauri::App, what: &str, done: &mut dyn FnMut() -> bool| {
        let end = Instant::now() + Duration::from_secs(20);
        while !done() {
            assert!(Instant::now() < end, "no {what}");
            turn(app);
        }
    };
    let shown = window.gtk_window().expect("its GTK window");
    stage.window = shown.clone().upcast();
    until(&mut app, "window on screen", &mut || {
        super::on_screen(shown.upcast_ref())
    });
    let end = Instant::now() + Duration::from_secs(1);
    until(&mut app, "quiet window", &mut || Instant::now() >= end);

    let heard: Arc<Mutex<Vec<String>>> = Arc::default();
    let (wire, mut asked) = mpsc::channel(WIRE_MAX);
    let over: tauri::Webview = window.as_ref().clone();
    let asks = opening(&heard, wire);
    let opens = std::thread::spawn(move || block_on(host::open_over(&over, asks)));
    until(&mut app, "answer to the open", &mut || opens.is_finished());
    let opened = opens.join().expect("the open").expect("a terminal");
    draws_with(&stage);

    let output = Fed::Output {
        view: opened.view,
        bytes: format!("{}\x1b[6n", filling(FIRST)).into_bytes(),
        dropped: 0,
        quiet: false,
    };
    assert!(block_on(Feeder::default().feed(output)));
    until(&mut app, "answer to the program", &mut || {
        matches!(asked.try_recv(), Ok(Wire::Reply(_)))
    });
    filled(&stage, shown.scale_factor(), "filled", FIRST);
    host::window_gone(app.handle(), WINDOW);
    until(&mut app, "end of the window's view", &mut || {
        asked.try_recv() == Err(TryRecvError::Disconnected)
    });
}

#[test]
fn a_point_of_the_page_is_found_below_a_title_bar_the_program_draws() {
    let row = "a_point_of_the_page_is_found_below_a_title_bar_the_program_draws";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let plain = host::in_window_of(stage.page.upcast_ref(), (30.0, 40.0));
    assert_eq!(plain, Ok((30.0, 40.0)), "a window with no bar of its own");
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_titlebar(Some(&gtk::HeaderBar::new()));
    window.set_default_size(400, 300);
    let page = gtk::DrawingArea::new();
    window.add(&page);
    window.show_all();
    pump_until("window with a bar", || super::on_screen(&window));
    run_for(QUIET);
    let mut inner = page.window().expect("the page's window");
    let outer = window.window().expect("the bar's window");
    let mut point = (30.0, 40.0);
    while inner != outer {
        point = inner.coords_to_parent(point.0, point.1);
        inner = inner.parent().expect("the page is in the window");
    }
    assert!(point.1 > 60.0, "the bar stands above the page: {point:?}");
    assert_eq!(
        host::in_window_of(page.upcast_ref(), (30.0, 40.0)),
        Ok(point)
    );
    window.remove(&page);
    let gone = host::in_window_of(page.upcast_ref(), (30.0, 40.0));
    assert_eq!(gone, Err("native_terminal_webview_missing"));
}
