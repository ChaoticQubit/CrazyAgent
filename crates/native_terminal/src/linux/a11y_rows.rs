use std::cell::RefCell;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use gtk::glib;
use gtk::prelude::*;
use serde_json::Value;
use tauri::async_runtime::block_on;
use tauri::{WebviewUrl, WebviewWindowBuilder};

use super::a11y::BUILT;
use super::host_rows::{QUIET, Terminal, opening};
use super::rows::ROOM;
use super::signals::tests::{Hands, TOOL_WAIT, press};
use super::surface_tests::{SCREENS, STEP_WAIT, Stage, System, pump_until, run_for};
use crate::host::{self, Command as Call, Ending, Fed, Feeder, OUTPUT_BYTES_MAX, WIRE_MAX};

/// The program that reads this process over the desktop's accessibility bus.
const READER: &str = include_str!("reader.py");

/// How long a program prints without end.
const FLOOD: Duration = Duration::from_secs(2);

/// The most events one telling sends: three of the text, one of the cursor, one of the selection.
const EVENTS_A_TELLING: usize = 5;

/// How long the keyboard a row plugs in under sway stays at most, longer than the row takes.
const PLUGGED: Duration = Duration::from_secs(120);

/// A keyboard under sway, which has none of its own and gives no window the keyboard without one. It
/// presses Shift once, which types nothing, and is unplugged as it is dropped.
struct Plugged(Child);

impl Plugged {
    fn new() -> Plugged {
        let (wait, stay) = (TOOL_WAIT.as_millis(), PLUGGED.as_millis());
        let mut tool = Command::new("wtype");
        tool.args(["-s", &wait.to_string(), "-k", "Shift_L"]);
        tool.args(["-s", &stay.to_string()]);
        Plugged(tool.stdin(Stdio::null()).spawn().expect("wtype"))
    }
}

impl Drop for Plugged {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A screen reader's stand-in: a program of its own, which knows this one by its process id alone.
struct Outside {
    child: Child,
    asks: RefCell<ChildStdin>,
    answers: mpsc::Receiver<String>,
    _folder: tempfile::TempDir,
}

impl Outside {
    /// Starts the reader. It listens once it answered the first question.
    fn start() -> Outside {
        let folder = tempfile::tempdir().expect("a folder");
        let script = folder.path().join("reader.py");
        std::fs::write(&script, READER).expect("the reader");
        let started = Command::new("python3")
            .arg(&script)
            .arg(std::process::id().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn();
        let mut child = started.expect("python3");
        let asks = child.stdin.take().expect("its input");
        let said = BufReader::new(child.stdout.take().expect("its output"));
        let (tells, answers) = mpsc::channel();
        std::thread::spawn(move || {
            for line in said.lines().map_while(Result::ok) {
                if tells.send(line).is_err() {
                    return;
                }
            }
        });
        Outside {
            child,
            asks: RefCell::new(asks),
            answers,
            _folder: folder,
        }
    }

    /// Asks the reader, while GTK goes on so that the reader gets its own answers. Input: the
    /// question. Output: the answer, or what went wrong.
    fn asks(&self, question: &str) -> Result<Value, String> {
        writeln!(self.asks.borrow_mut(), "{question}").expect("a reader that runs");
        let mut answer = None;
        pump_until(&format!("answer to {question}"), || {
            answer = answer.take().or_else(|| self.answers.try_recv().ok());
            answer.is_some()
        });
        let answer: Value = serde_json::from_str(&answer.unwrap_or_default()).expect("JSON");
        match answer.get("answer") {
            Some(answer) => Ok(answer.clone()),
            None => Err(answer["error"].to_string()),
        }
    }

    /// The terminals of this process and its whole tree, as the reader finds them now.
    fn sees(&self) -> (Vec<Value>, String) {
        match self.asks("find") {
            Ok(seen) => {
                let list = |name: &str| seen[name].as_array().cloned().unwrap_or_default();
                let tree = list("tree");
                let lines: Vec<&str> = tree.iter().filter_map(Value::as_str).collect();
                (list("terminals"), lines.join("\n"))
            }
            Err(error) => (Vec::new(), error),
        }
    }

    /// Waits until the reader finds one terminal that a question holds for. Inputs: what is awaited
    /// and the question. Output: the terminal.
    fn finds(&self, what: &str, mut holds: impl FnMut(&Value) -> bool) -> Value {
        let end = Instant::now() + STEP_WAIT;
        loop {
            let (seen, tree) = self.sees();
            assert!(seen.len() <= 1, "{what}: more than one terminal:\n{tree}");
            if let Some(found) = seen.first().filter(|one| holds(one)) {
                eprintln!("{what}:\n{tree}\n{found}");
                return found.clone();
            }
            assert!(Instant::now() < end, "no {what}: {seen:?} in\n{tree}");
            run_for(Duration::from_millis(100));
        }
    }

    /// Waits until the reader finds the app and no terminal in it. Input: why there is none.
    fn finds_none(&self, why: &str) {
        let end = Instant::now() + STEP_WAIT;
        loop {
            let (seen, tree) = self.sees();
            if seen.is_empty() && tree.contains("frame") {
                return;
            }
            assert!(Instant::now() < end, "{why}: {seen:?} in\n{tree}");
            run_for(Duration::from_millis(100));
        }
    }

    /// The events the terminal sent since the last time. Output: each one's type, two numbers and
    /// text.
    fn heard(&self) -> Vec<Value> {
        let heard = self.asks("heard").expect("the events");
        heard.as_array().cloned().unwrap_or_default()
    }

    /// Waits for an event. Inputs: what is awaited, the start of its type and a question to it.
    fn hears(&self, what: &str, kind: &str, holds: impl Fn(&Value) -> bool) {
        let mut all = Vec::new();
        let end = Instant::now() + STEP_WAIT;
        loop {
            all.extend(self.heard());
            let of = |event: &&Value| event[0].as_str().is_some_and(|name| name.starts_with(kind));
            if all.iter().filter(of).any(&holds) {
                return;
            }
            assert!(Instant::now() < end, "no {what} in {all:?}");
            run_for(Duration::from_millis(50));
        }
    }
}

impl Drop for Outside {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn says(terminal: &Value, text: &str) -> bool {
    terminal["text"]
        .as_str()
        .is_some_and(|said| said.contains(text))
}

fn draws_with(stage: &Stage) {
    let adapter = host::trial_adapter();
    eprintln!("{}: {:?} draws with {adapter}", stage.row, stage.system);
}

#[test]
fn a_screen_reader_outside_reads_the_terminal_below_its_window() {
    let row = "a_screen_reader_outside_reads_the_terminal_below_its_window";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let terminal = Terminal::open(&stage).expect("a terminal");
    draws_with(&stage);
    terminal.prints("a界😀e\r\n$ ".as_bytes());
    run_for(QUIET);
    assert_eq!(BUILT.get(), 0, "no text is built while no tool listens");

    let outside = Outside::start();
    let seen = outside.finds("first text", |one| says(one, "a界😀e\n$ "));
    assert_eq!(seen["name"], "Shell");
    let path = seen["path"].as_array().expect("the roles above it");
    assert!(path.iter().any(|role| role == "frame"), "{path:?}");
    assert!(seen["beside"].as_u64() >= Some(1), "the page is beside it");
    assert_eq!(
        seen["caret"], 7,
        "a wide character and an emoji are one each"
    );
    let said = seen["text"].as_str().expect("a text");
    assert_eq!(seen["count"], said.chars().count());
    for (state, is) in [("showing", true), ("focusable", true), ("editable", false)] {
        assert_eq!(seen[state], is, "{state}");
    }
    for (edge, asked) in ROOM.iter().enumerate() {
        let edge = seen["box"][edge].as_f64().expect("an edge");
        assert!((edge - asked).abs() <= 1.0, "{}", seen["box"]);
    }
    let width = |at: usize| seen["widths"][at].as_f64().expect("a width");
    assert!(width(1) > 1.5 * width(0) && width(2) > 1.5 * width(0));
    assert_eq!(outside.asks("line 3"), Ok("a界😀e\n".into()));
    assert_eq!(outside.asks("change"), Ok(false.into()), "it is only read");
    assert_eq!(outside.asks("ranges"), Ok(0.into()), "no part of an area");

    outside.heard();
    terminal.prints(b"more\r\n$ ");
    let inserted = "object:text-changed:insert";
    outside.hears("new text", inserted, |event| {
        event[3].as_str().is_some_and(|said| said.contains("more"))
    });
    terminal.prints(b"x");
    outside.hears("one more character", inserted, |event| event[3] == "x");
    terminal.prints(b"\x1b[2D");
    outside.hears("a moved caret", "object:text-caret-moved", |event| {
        event[1] == 13
    });
    if stage.system == System::X11 {
        let hands = Hands::new();
        let cell = width(0);
        let at = |cells: f64| ((ROOM[0] + cells * cell) as i32, ROOM[1] as i32 + 5);
        hands.drag(1, at(1.1), at(4.9));
        outside.finds("selection", |one| {
            one["chosen"] == serde_json::json!([[1, 3]])
        });
    }

    terminal.ask(Call::Cover(true)).expect("a covered view");
    outside.finds_none("a covered view is not in the tree");
    terminal.prints(b"\r\ncovered-words");
    run_for(QUIET);
    let old = outside.asks("old");
    assert!(
        old.as_ref().is_ok_and(|text| text == "") || old.is_err(),
        "a covered view gives no text: {old:?}"
    );
    terminal.ask(Call::Cover(false)).expect("a shown view");
    outside.finds("uncovered", |one| says(one, "covered-words"));

    host::trial_lose();
    terminal.prints(b"\r\non-a-new-device");
    outside.finds("made again", |one| says(one, "on-a-new-device"));
    terminal.feeds(Fed::Ended {
        view: terminal.opened.view,
        ending: Ending::Exited(Some(0)),
    });
    terminal.hears(r#"{"type":"ended","code":"terminal_ended","closed":false}"#);
    outside.finds("ended", |one| says(one, "on-a-new-device"));
    terminal.ask(Call::Close).expect("a closed view");
    outside.finds_none("a closed view is not in the tree");
}

#[test]
fn a_screen_reader_outside_gives_the_terminal_the_keyboard_and_types_nothing() {
    let row = "a_screen_reader_outside_gives_the_terminal_the_keyboard_and_types_nothing";
    let Some(stage) = Stage::set(row, &[System::X11, System::Sway]) else {
        return;
    };
    let terminal = Terminal::open(&stage).expect("a terminal");
    draws_with(&stage);
    terminal.prints(b"$ ");
    let before = stage.window.has_toplevel_focus();
    let hands = (stage.system == System::X11).then(Hands::new);
    let plugged = (stage.system == System::Sway).then(Plugged::new);
    if let Some(hands) = hands.as_ref() {
        hands.focus(&stage.window);
    }
    pump_until("system's keyboard in the row's own window", || {
        stage.window.has_toplevel_focus()
    });
    eprintln!("{row}: its window had the system's keyboard as it opened: {before}, and has it now");
    let outside = Outside::start();
    outside.finds("without the keyboard", |one| one["focused"] == false);
    outside.heard();
    assert_eq!(outside.asks("grab"), Ok(true.into()));
    outside.hears("focus", "object:state-changed:focused", |event| {
        event[1] == 1
    });
    outside.finds("with the keyboard", |one| one["focused"] == true);
    terminal.gets_nothing("taking the focus types nothing");
    terminal.ask(Call::Cover(true)).expect("a covered view");
    outside.finds_none("a covered view is not in the tree");
    terminal.ask(Call::Cover(false)).expect("a shown view");
    outside.finds("no keyboard after a cover", |one| one["focused"] == false);
    assert_eq!(outside.asks("grab"), Ok(true.into()));
    outside.finds("with the keyboard again", |one| one["focused"] == true);
    drop(plugged);
    match hands {
        Some(hands) => hands.tap(&[], hands.code("a")),
        None => {
            run_for(TOOL_WAIT);
            press(stage.system, &[], "a");
        }
    }
    terminal.gets(b"a");
}

/// Has a program print without end for a while. Input: its terminal. Output: how many of the
/// fullest messages the host read.
fn flood(terminal: &Terminal) -> u32 {
    let over = Arc::new(AtomicBool::new(false));
    let (ends, feeder, view) = (
        Arc::clone(&over),
        Arc::clone(&terminal.feeder),
        terminal.opened.view,
    );
    let printing = std::thread::spawn(move || {
        let mut fed = 0;
        while !ends.load(Ordering::Acquire) {
            let output = Fed::Output {
                view,
                bytes: format!("without end {fed}\r\n")
                    .repeat(OUTPUT_BYTES_MAX / 32)
                    .into_bytes(),
                dropped: 0,
                quiet: false,
            };
            assert!(block_on(feeder.feed(output)));
            fed += 1;
        }
        fed
    });
    run_for(FLOOD);
    over.store(true, Ordering::Release);
    pump_until("end of the output", || printing.is_finished());
    printing.join().expect("the printing thread")
}

#[test]
fn output_without_end_is_told_in_short_turns_and_its_last_state_wins() {
    let row = "output_without_end_is_told_in_short_turns_and_its_last_state_wins";
    let Some(stage) = Stage::set(row, &[System::X11, System::Sway]) else {
        return;
    };
    let terminal = Terminal::open(&stage).expect("a terminal");
    draws_with(&stage);
    terminal.prints(b"$ ");
    run_for(QUIET);
    flood(&terminal);
    let alone = flood(&terminal);
    assert_eq!(BUILT.get(), 0, "no text is built while no tool listens");
    let outside = Outside::start();
    outside.finds("text", |one| says(one, "without end"));
    outside.heard();
    let started = Instant::now();
    let read = flood(&terminal);
    terminal.prints(b"\r\nthe-last-line");
    outside.finds("last state", |one| says(one, "the-last-line"));
    let tellings = started.elapsed().as_millis() / 100 + 2;
    let told = outside.heard().len();
    eprintln!("{row}: {alone} turns of output alone, {read} with a listener told {told} times");
    assert!(told > 0, "a listener hears of output without end");
    assert!(
        told as u128 <= tellings * EVENTS_A_TELLING as u128,
        "{told} events in {tellings} tellings"
    );
    assert!(read * 2 >= alone, "a listener holds the output up");
}

#[test]
fn a_screen_reader_outside_reads_a_terminal_over_the_apps_own_page() {
    let row = "a_screen_reader_outside_reads_a_terminal_over_the_apps_own_page";
    let Some(stage) = Stage::set(row, &[System::X11, System::Sway]) else {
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
    let app = tauri::Builder::<tauri::Wry>::new()
        .any_thread()
        .build(context)
        .expect("an app");
    let blank = "about:blank".parse().expect("an address");
    let window = WebviewWindowBuilder::new(&app, "main", WebviewUrl::External(blank))
        .inner_size(1280.0, 800.0)
        .decorations(false)
        .incognito(true)
        .build()
        .expect("a window");
    let mut app = app;
    let mut until = |what: &str, done: &mut dyn FnMut() -> bool| {
        let end = Instant::now() + STEP_WAIT;
        while !done() {
            assert!(Instant::now() < end, "no {what}");
            #[allow(deprecated)]
            app.run_iteration(|_, _| {});
            run_for(Duration::from_millis(5));
        }
    };
    let shown = window.gtk_window().expect("its GTK window");
    until("window on screen", &mut || {
        super::on_screen(shown.upcast_ref())
    });
    let heard = Arc::default();
    let (wire, _asked) = tokio::sync::mpsc::channel(WIRE_MAX);
    let over: tauri::Webview = window.as_ref().clone();
    let asks = opening(&heard, wire);
    let opens = std::thread::spawn(move || block_on(host::open_over(&over, asks)));
    until("answer to the open", &mut || opens.is_finished());
    let opened = opens.join().expect("the open").expect("a terminal");
    draws_with(&stage);
    let output = Fed::Output {
        view: opened.view,
        bytes: b"over the page".to_vec(),
        dropped: 0,
        quiet: false,
    };
    assert!(block_on(Feeder::default().feed(output)));
    let outside = Outside::start();
    let seen = outside.finds("text over the page", |one| says(one, "over the page"));
    assert_eq!(seen["name"], "Shell");
    assert!(
        seen["beside"].as_u64() >= Some(1),
        "the webview is beside it"
    );
    for (edge, asked) in ROOM.iter().enumerate() {
        let edge = seen["box"][edge].as_f64().expect("an edge");
        assert!((edge - asked).abs() <= 1.0, "{}", seen["box"]);
    }
    let closed = host::command("main", opened.view, Call::Close);
    closed.expect("a closed view");
    outside.finds_none("a closed view is not in the tree");
}
