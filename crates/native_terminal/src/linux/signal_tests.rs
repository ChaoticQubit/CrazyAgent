use std::cell::{Cell, RefCell};
use std::ffi::{c_int, c_uint};
use std::fs::File;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::gdk::{self, EventType};
use gtk::glib::Propagation;
use gtk::glib::translate::{ToGlibPtr, from_glib_none};
use gtk::prelude::*;
use x11_dl::{xlib, xtest};

use super::super::clip::desktop::Desktop;
use super::super::clip::tests::Slow;
use super::super::clip::{Board, Boards, Clip};
use super::super::surface_tests::{SCREENS, Stage, System, pump_until, run, run_for};
use super::{HANDED, LEFT, MIDDLE, PASTE_WAIT, PUT_BACK, REST, Signals, put_back};
use crate::codec::COPY_BYTES_MAX;
use crate::event::{MouseKind, ViewEvent};
use crate::pane::{Action, Input, Pane};

/// The view's box on the page, in CSS pixels, and the cells its pane has.
const BOX: [f64; 4] = [100.0, 80.0, 400.0, 200.0];
const COLUMNS: u16 = 40;
const ROWS: u16 = 10;

/// One cell of the pane, in pixels.
const CELL: (f64, f64) = (10.0, 20.0);

/// How long a row waits before it says that nothing came.
const QUIET: Duration = Duration::from_millis(500);

/// How long a row waits for what the program is sent, shorter than `pump_until` waits.
const LONGEST: Duration = Duration::from_secs(15);

const KEYED: [System; 2] = [System::X11, System::Sway];

/// The physical C, Q, 2 and 3 keys, which have one number on every PC keyboard.
const C_KEY: u32 = 54;
const Q_KEY: u32 = 24;
const TWO_KEY: u32 = 11;
const THREE_KEY: u32 = 12;

/// What stands in for a view's host: a pane fed each event as the host feeds it, and what the
/// pane asks to send. `told` is whether it was told that keys come before the last one came.
struct Seen {
    pane: RefCell<Pane>,
    sent: RefCell<Vec<u8>>,
    menus: RefCell<Vec<(f64, f64)>>,
    active: Cell<bool>,
    told: Cell<bool>,
    clip: Rc<Clip>,
}

impl Seen {
    fn new(clip: &Rc<Clip>) -> Rc<Seen> {
        let mut pane = Pane::new(true);
        assert!(pane.on_attached(COLUMNS, ROWS));
        pane.drew();
        Rc::new(Seen {
            pane: RefCell::new(pane),
            sent: RefCell::default(),
            menus: RefCell::default(),
            active: Cell::new(false),
            told: Cell::new(false),
            clip: Rc::clone(clip),
        })
    }

    fn hear(&self, event: ViewEvent) {
        let cell = |point: (f64, f64)| {
            let across = (point.0 / CELL.0).max(0.0) as usize;
            (across, (point.1 / CELL.1).max(0.0) as usize)
        };
        let input = match event {
            ViewEvent::Key(input) => {
                self.told.set(self.active.get());
                input
            }
            ViewEvent::Copy => {
                let text = self.pane.borrow().copy(false).expect("a selection");
                assert!(self.clip.write(&text), "the board takes a copy");
                return;
            }
            ViewEvent::Selected => {
                if let Ok(text) = self.pane.borrow().copy(false) {
                    self.clip.select(&text);
                }
                return;
            }
            ViewEvent::Mouse {
                kind,
                point,
                option,
                clicks,
            } => match kind {
                MouseKind::Press => Input::Press {
                    cell: cell(point),
                    option,
                    clicks,
                },
                MouseKind::Drag => Input::Drag {
                    cell: cell(point),
                    option,
                },
                MouseKind::Release => Input::Release {
                    cell: cell(point),
                    option,
                },
            },
            ViewEvent::Wheel { point, delta, .. } => Input::Wheel {
                lines: delta as i32,
                cell: cell(point),
            },
            ViewEvent::Middle { kind, point } => Input::Middle {
                kind,
                cell: cell(point),
            },
            ViewEvent::Menu { point } => return self.menus.borrow_mut().push(point),
            ViewEvent::Focus(active) => return self.active.set(active),
            ViewEvent::Marked => return,
        };
        let mut pane = self.pane.borrow_mut();
        let action = pane.apply(input);
        if pane.dirty {
            pane.drew();
        }
        let bytes = match action {
            Action::Input { bytes, .. } => bytes,
            Action::Paste { text } => pane.paste_bytes(&text),
            Action::Local | Action::Nothing => return,
        };
        self.sent.borrow_mut().extend(bytes);
    }

    /// Prints what a program would into the pane, and draws it. Input: the output.
    fn prints(&self, output: &[u8]) {
        let mut pane = self.pane.borrow_mut();
        assert!(pane.on_output(output));
        pane.drew();
    }

    /// Tells the view what its host does after an output. Input: the view's input.
    fn says_who_reads_the_mouse(&self, signals: &Signals) {
        signals.mouse(self.pane.borrow().reads_mouse(false));
    }

    /// Waits for what the program is sent and takes it; a row that waits in vain shows what did
    /// come. Input: the bytes.
    fn gets(&self, bytes: &[u8]) {
        let wanted = String::from_utf8_lossy(bytes).escape_debug().to_string();
        let until = Instant::now() + LONGEST;
        pump_until(&format!("{wanted} sent"), || {
            self.sent.borrow().len() >= bytes.len() || Instant::now() >= until
        });
        let sent = self.sent.take();
        assert_eq!(
            String::from_utf8_lossy(&sent).escape_debug().to_string(),
            wanted
        );
    }

    fn gets_nothing(&self, why: &str) {
        run_for(QUIET);
        let sent = self.sent.take();
        assert!(sent.is_empty(), "{why}: {}", sent.escape_ascii());
    }

    fn selected(&self) -> Option<String> {
        self.pane.borrow().copy(false).ok()
    }
}

/// A view's input over the page of a stage.
fn open(stage: &Stage, clip: &Rc<Clip>, css: [f64; 4]) -> (Signals, Rc<Seen>) {
    let seen = Seen::new(clip);
    let told = Rc::clone(&seen);
    let page = stage.page.upcast_ref();
    let tell = move |event| told.hear(event);
    let signals = Signals::new(&stage.window, page, Rc::clone(clip), tell).expect("its input");
    signals.place(css).expect("a place");
    signals.show(true);
    (signals, seen)
}

/// The keyboard and mouse of an X server, driven by its own test extension.
pub struct Hands {
    pub xlib: xlib::Xlib,
    test: xtest::Xf86vmode,
    display: gdkx11::X11Display,
}

impl Hands {
    pub fn new() -> Hands {
        let display = gdk::Display::default().expect("a display");
        Hands {
            xlib: xlib::Xlib::open().expect("libX11"),
            test: xtest::Xf86vmode::open().expect("libXtst"),
            display: display.downcast().expect("an X11 display"),
        }
    }

    pub fn raw(&self) -> *mut xlib::Display {
        // SAFETY: `display` is a live X11 display object, which keeps its connection open.
        unsafe { gdkx11::ffi::gdk_x11_display_get_xdisplay(self.display.to_glib_none().0) }.cast()
    }

    /// Gives a window the keyboard, as a window manager does. Input: the window.
    pub fn focus(&self, window: &gtk::Window) {
        let over = window.window().expect("a window on screen");
        let over = over.downcast::<gdkx11::X11Window>().expect("an X11 window");
        // SAFETY: the connection is open and the window is on screen.
        unsafe {
            (self.xlib.XSetInputFocus)(self.raw(), over.xid(), xlib::RevertToParent, 0);
            (self.xlib.XFlush)(self.raw());
        }
        pump_until("keyboard in the window", || window.has_toplevel_focus());
    }

    pub fn code(&self, name: &str) -> u32 {
        let name = std::ffi::CString::new(name).expect("a key's name");
        // SAFETY: the name ends with its nul and the connection is open.
        let code = unsafe {
            let symbol = (self.xlib.XStringToKeysym)(name.as_ptr());
            (self.xlib.XKeysymToKeycode)(self.raw(), symbol)
        };
        assert_ne!(code, 0, "no key types {name:?}");
        u32::from(code)
    }

    /// Presses a key and lets go of it with modifiers held. Inputs: their names and its number.
    pub fn tap(&self, mods: &[&str], code: u32) {
        let held: Vec<u32> = mods.iter().map(|name| self.code(modifier(name))).collect();
        // SAFETY: the connection is open and every key is one the server named.
        unsafe {
            for key in &held {
                (self.test.XTestFakeKeyEvent)(self.raw(), *key, 1, 0);
            }
            for down in [1, 0] {
                (self.test.XTestFakeKeyEvent)(self.raw(), code, down, 0);
            }
            for key in held.iter().rev() {
                (self.test.XTestFakeKeyEvent)(self.raw(), *key, 0, 0);
            }
            (self.xlib.XFlush)(self.raw());
        }
    }

    fn point(&self, at: (i32, i32)) {
        // SAFETY: the connection is open.
        unsafe {
            (self.test.XTestFakeMotionEvent)(self.raw(), -1, at.0, at.1, 0);
            (self.xlib.XFlush)(self.raw());
        }
    }

    fn button(&self, button: u32, down: bool) {
        // SAFETY: the connection is open.
        unsafe {
            (self.test.XTestFakeButtonEvent)(self.raw(), button, i32::from(down), 0);
            (self.xlib.XFlush)(self.raw());
        }
    }

    pub(in crate::linux) fn click(&self, button: u32, at: (i32, i32)) {
        self.point(at);
        self.button(button, true);
        self.button(button, false);
    }

    pub fn drag(&self, button: u32, from: (i32, i32), to: (i32, i32)) {
        self.point(from);
        self.button(button, true);
        self.point(to);
        self.button(button, false);
    }

    fn key(&self, code: u32, down: bool) {
        // SAFETY: the connection is open and the key is the server's own.
        unsafe {
            (self.test.XTestFakeKeyEvent)(self.raw(), code, i32::from(down), 0);
            (self.xlib.XFlush)(self.raw());
        }
    }

    /// Loads a keyboard layout and waits until GTK reads keys by it. Inputs: the layouts and
    /// what the C key types then.
    fn layout(&self, layouts: &str, c: gdk::keys::Key) {
        run(Command::new("setxkbmap").args(["-layout", layouts]));
        let keymap = gdk::Keymap::for_display(self.display.upcast_ref()).expect("a keymap");
        let none = gdk::ModifierType::empty();
        pump_until(layouts, || {
            let found = keymap.translate_keyboard_state(C_KEY, none, 0);
            found.is_some_and(|found| found.0 == *c)
        });
    }
}

fn modifier(name: &str) -> &'static str {
    match name {
        "ctrl" => "Control_L",
        "shift" => "Shift_L",
        "alt" => "Alt_L",
        other => panic!("no modifier is named {other}"),
    }
}

/// A key and the modifiers held with it, by their names.
pub(in crate::linux) type Chord<'a> = (&'a [&'a str], &'a str);

/// How long the tool under sway waits before it presses a key, as its keyboard is new then.
pub(in crate::linux) const TOOL_WAIT: Duration = Duration::from_millis(300);

/// Presses a key as the system's own test tool does. Inputs: the system, the modifiers and the
/// key's name.
pub(in crate::linux) fn press(system: System, mods: &[&str], key: &str) {
    let tool = strokes(system, &[(mods, key)], Duration::from_millis(700));
    tool.into_iter()
        .for_each(|tool| assert!(end(tool).success()));
}

/// Presses keys in one go. The tool under sway reads a key's name as a small letter's, so a
/// capital goes to it as text, of which it takes one in a call. Inputs: the system, the keys and
/// how long that tool stays after the last, as the only keyboard goes with it. Output: that tool,
/// or none on X11.
pub(in crate::linux) fn strokes(system: System, keys: &[Chord], stay: Duration) -> Option<Child> {
    if system == System::X11 {
        let hands = Hands::new();
        for (mods, key) in keys {
            hands.tap(mods, hands.code(key));
        }
        return None;
    }
    let mut tool = Command::new("wtype");
    tool.args(["-s", &TOOL_WAIT.as_millis().to_string()]);
    for (mods, key) in keys {
        for name in *mods {
            tool.args(["-M", name]);
        }
        if matches!(key.as_bytes(), [b'A'..=b'Z']) {
            tool.arg(key);
        } else {
            tool.args(["-k", key]);
        }
        for name in *mods {
            tool.args(["-m", name]);
        }
    }
    tool.args(["-s", &stay.as_millis().to_string()]);
    Some(tool.stdin(Stdio::null()).spawn().expect("wtype"))
}

/// Waits for a tool to end while GTK goes on. Input: the tool. Output: how it ended.
pub(in crate::linux) fn end(mut tool: Child) -> ExitStatus {
    let mut status = None;
    pump_until("end of a tool", || {
        status = tool.try_wait().expect("a tool's end");
        status.is_some()
    });
    status.expect("an end")
}

/// How long the keyboard a row plugs in under sway stays at most, longer than the row takes.
const PLUGGED: Duration = Duration::from_secs(120);

/// A keyboard under sway, which has none of its own and gives no window the keyboard without one. It
/// presses Shift once, which types nothing, and is unplugged as it is dropped.
pub(in crate::linux) struct Plugged(Child);

impl Plugged {
    pub(in crate::linux) fn new() -> Plugged {
        let (wait, stay) = (TOOL_WAIT.as_millis(), PLUGGED.as_millis());
        let mut tool = Command::new("wtype");
        tool.args(["-s", &wait.to_string(), "-k", "Shift_L"]);
        tool.args(["-s", &stay.to_string()]);
        Plugged(tool.stdin(Stdio::null()).spawn().expect("wtype"))
    }

    /// Plugs a keyboard in and waits until the row's window has it and its Shift is over, so that
    /// keys other tools press reach the window however late GTK serves it. Input: the stage.
    /// Output: the keyboard, or none on X11, which has one.
    pub(in crate::linux) fn into(stage: &Stage) -> Option<Plugged> {
        if stage.system != System::Sway {
            return None;
        }
        let plugged = Plugged::new();
        pump_until("system's keyboard in the row's own window", || {
            stage.window.has_toplevel_focus()
        });
        run_for(2 * TOOL_WAIT);
        Some(plugged)
    }
}

impl Drop for Plugged {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Another app that holds the clipboard, which a row stops and lets go on. It ends with the row.
struct Owner {
    app: Child,
    _text: tempfile::TempDir,
}

impl Owner {
    /// Starts the app and waits until others paste from it. Inputs: the system and the text.
    fn of(system: System, text: &str) -> Owner {
        let folder = tempfile::tempdir().expect("a folder");
        let file = folder.path().join("text");
        std::fs::write(&file, text).expect("the text");
        let mut app = if system == System::X11 {
            let mut app = Command::new("xclip");
            app.args(["-quiet", "-selection", "clipboard", "-in"]);
            app.arg(&file);
            app
        } else {
            let mut app = Command::new("wl-copy");
            app.args(["--foreground", "--type", "text/plain;charset=utf-8"]);
            app.args(["--", text]);
            app
        };
        app.stdin(Stdio::null());
        app.stdout(Stdio::null()).stderr(Stdio::null());
        let owner = Owner {
            app: app.spawn().expect("a clipboard's app"),
            _text: folder,
        };
        until_held(system, Board::Clipboard, text);
        owner
    }

    fn signal(&self, name: &str) {
        run(Command::new("kill").args([name, &self.app.id().to_string()]));
    }
}

impl Drop for Owner {
    /// Ends the app, stopped or not.
    fn drop(&mut self) {
        let _ = self.app.kill();
        let _ = self.app.wait();
    }
}

/// What stands in for an input method that answers late. As IBus and Fcitx do, it takes each key
/// before any widget has it, and puts a marked copy back, here once the row says so. It ends with
/// the row.
struct Late {
    look: c_uint,
    kept: Rc<RefCell<Vec<gdk::Event>>>,
}

impl Late {
    fn new() -> Late {
        let kept = Rc::new(RefCell::default());
        let data = Rc::as_ptr(&kept).cast_mut().cast();
        // SAFETY: it runs on GTK's thread, and `data` lives until `drop` has GTK forget it.
        let look = unsafe { gtk::ffi::gtk_key_snooper_install(Some(keep), data) };
        Late { look, kept }
    }

    /// Waits until the method has a number of key events, and the rest of the last chord.
    fn has(&self, events: usize) {
        pump_until("keys with the method", || {
            self.kept.borrow().len() >= events
        });
        run_for(QUIET);
    }

    fn puts_back(&self) {
        for event in self.kept.take() {
            let raw: *mut gdk::ffi::GdkEvent = event.to_glib_none().0;
            // SAFETY: the event is a copy of a key event, which nobody else holds.
            unsafe { (*raw).key.state |= PUT_BACK };
            event.put();
        }
    }
}

impl Drop for Late {
    fn drop(&mut self) {
        // SAFETY: it runs on GTK's thread, and `look` was not removed before.
        unsafe { gtk::ffi::gtk_key_snooper_remove(self.look) };
    }
}

/// GTK's call with a key for `Late`. Inputs: the widget with GTK's grab, the event and where the
/// copies go. Output: whether the method took it, as it does any but those put back.
unsafe extern "C" fn keep(
    _grab: *mut gtk::ffi::GtkWidget,
    event: *mut gdk::ffi::GdkEventKey,
    data: gtk::glib::ffi::gpointer,
) -> c_int {
    // SAFETY: GTK hands over a live key event, and `data` is the list a `Late` that lives holds.
    let (key, kept) = unsafe { (&*event, &*data.cast::<RefCell<Vec<gdk::Event>>>()) };
    if put_back(key) {
        return 0;
    }
    // SAFETY: a key event is an event, and it is copied here.
    kept.borrow_mut()
        .push(unsafe { from_glib_none(event.cast::<gdk::ffi::GdkEvent>()) });
    1
}

/// GTK's call with a key for a method that answers at once and leaves every key, which marks the
/// event itself as IBus does then. Inputs: the widget with GTK's grab, the event and no data.
/// Output: whether the method took it, as it never does.
unsafe extern "C" fn leave(
    _grab: *mut gtk::ffi::GtkWidget,
    event: *mut gdk::ffi::GdkEventKey,
    _data: gtk::glib::ffi::gpointer,
) -> c_int {
    // SAFETY: GTK hands over a live key event, which nobody else reads during the call.
    unsafe { (*event).state |= PUT_BACK };
    0
}

/// Gives the view its window's keyboard, and the window the system's.
fn sit(stage: &Stage, signals: &Signals) {
    if stage.system == System::X11 {
        Hands::new().focus(&stage.window);
    }
    signals.focus(true);
    assert!(signals.inner.seat.borrow().keyboard());
}

/// Puts text on a board as another app does. Inputs: the system, the board and the text.
fn fill(system: System, board: Board, text: &str) {
    let folder = tempfile::tempdir().expect("a folder");
    let file = folder.path().join("text");
    std::fs::write(&file, text).expect("the text");
    let mut tool = if system == System::X11 {
        let mut tool = Command::new("xclip");
        tool.args(["-selection", board_name(board), "-in"])
            .arg(&file);
        tool
    } else {
        let mut tool = Command::new("wl-copy");
        if board == Board::Primary {
            tool.arg("--primary");
        }
        tool.args(["--type", "text/plain;charset=utf-8", "--", text]);
        tool
    };
    run(tool.stdout(Stdio::null()).stderr(Stdio::null()));
    run_for(Duration::from_millis(200));
}

/// What another app pastes from a board. Inputs: the system and the board. Output: the text, or
/// none from a board nobody holds.
pub(in crate::linux) fn held(system: System, board: Board) -> Option<String> {
    let folder = tempfile::tempdir().expect("a folder");
    let file = folder.path().join("text");
    let mut tool = if system == System::X11 {
        let mut tool = Command::new("xclip");
        tool.args(["-selection", board_name(board), "-out"]);
        tool
    } else {
        let mut tool = Command::new("wl-paste");
        tool.arg("--no-newline");
        if board == Board::Primary {
            tool.arg("--primary");
        }
        tool
    };
    tool.stdin(Stdio::null()).stderr(Stdio::null());
    let tool = tool.stdout(File::create(&file).expect("a file")).spawn();
    let held = end(tool.expect("a tool that pastes")).success();
    held.then(|| std::fs::read_to_string(&file).expect("the text"))
}

/// Waits until another app pastes a text from a board. Inputs: the system, the board and the
/// text with no line break at its end.
fn until_held(system: System, board: Board, text: &str) {
    let started = Instant::now();
    loop {
        let found = held(system, board);
        if found.as_deref().map(str::trim_end) == Some(text) {
            return;
        }
        let waited = started.elapsed();
        let soon = waited < Duration::from_secs(10);
        assert!(soon, "{board:?} holds {found:?} and not {text:?}");
    }
}

fn board_name(board: Board) -> &'static str {
    match board {
        Board::Clipboard => "clipboard",
        Board::Primary => "primary",
    }
}

/// An event of a button or of a key that GTK never handed over itself. Inputs: the widget it is
/// for, its type, its point and its button or key.
pub(in crate::linux) fn made(
    on: &gtk::Widget,
    kind: EventType,
    at: (f64, f64),
    code: u32,
) -> gdk::Event {
    let event = gdk::Event::new(kind);
    let window = on.window().expect("a window of its own");
    let raw: *mut gdk::ffi::GdkEvent = event.to_glib_none().0;
    // SAFETY: the event is a new one of `kind`, so the fields written are those of its type, and
    // it owns the window reference it is given.
    unsafe {
        (*raw).any.window = window.to_glib_full();
        if kind == EventType::KeyPress {
            (*raw).key.keyval = code;
            (*raw).key.state = gdk::ffi::GDK_CONTROL_MASK | gdk::ffi::GDK_SHIFT_MASK;
        } else {
            (*raw).button.button = code;
            (*raw).button.x = at.0;
            (*raw).button.y = at.1;
        }
    }
    event
}

/// Clicks by way of GTK's own loop, which takes the events for the pointer's. Inputs: the page,
/// the button and the point.
fn click_by_gtk(page: &gtk::DrawingArea, button: u32, at: (f64, f64)) {
    let seat = page.display().default_seat().expect("a seat");
    let pointer = seat.pointer().expect("a pointer");
    for kind in [EventType::ButtonPress, EventType::ButtonRelease] {
        let mut event = made(page.upcast_ref(), kind, at, button);
        event.set_device(Some(&pointer));
        gtk::main_do_event(&mut event);
    }
}

#[test]
fn typed_keys_reach_the_program_as_a_terminal_sends_them() {
    let row = "typed_keys_reach_the_program_as_a_terminal_sends_them";
    let Some(stage) = Stage::set(row, &KEYED) else {
        return;
    };
    let clip = Rc::new(Clip::new());
    let (signals, seen) = open(&stage, &clip, BOX);
    sit(&stage, &signals);
    for (mods, key, bytes) in [
        (&[][..], "a", &b"a"[..]),
        (&[], "Return", b"\r"),
        (&["ctrl"], "c", b"\x03"),
        (&["alt"], "x", b"\x1bx"),
        (&[], "Up", b"\x1b[A"),
        (&["ctrl"], "Left", b"\x1b[1;5D"),
        (&[], "F5", b"\x1b[15~"),
        (&[], "BackSpace", b"\x7f"),
    ] {
        press(stage.system, mods, key);
        seen.gets(bytes);
        assert!(seen.told.take(), "{key}: the host was told that keys come");
    }
    if stage.system == System::Sway {
        pump_until("end of the keys with the only keyboard", || {
            !seen.active.get()
        });
        let text = "-s 300 aé -k EuroSign -k Return -s 700".split(' ');
        run(Command::new("wtype").env("LC_ALL", "C.UTF-8").args(text));
        seen.gets("aé€\r".as_bytes());
        assert!(seen.told.take(), "a keyboard that comes back is heard");
    } else {
        assert!(seen.active.get(), "the keyboard is still the view's");
    }
    seen.prints(b"\x1b[?1h");
    press(stage.system, &[], "Up");
    seen.gets(b"\x1bOA");
    signals.cursor((30.0, 40.0));
    press(stage.system, &[], "Menu");
    pump_until("menu", || *seen.menus.borrow() == [(30.0, 40.0)]);
    signals.focus(false);
    press(stage.system, &[], "a");
    seen.gets_nothing("the keyboard is the page's");
}

/// What a display system tells a window: a key, by its time and letter, or whether the window has
/// the system's keyboard.
#[derive(Clone, Copy)]
enum Told {
    Key(u32, char),
    Keyboard(bool),
}

/// Puts events in GTK's line in one go, as a loop that was held up finds them, with no keyboard
/// and no tool. Inputs: the stage and the events.
fn at_once(stage: &Stage, events: &[Told]) {
    let window = stage.window.window().expect("a window on screen");
    let seat = window.display().default_seat().expect("a seat");
    let keyboard = seat.keyboard().expect("GTK's own keyboard");
    for told in events {
        let kind = match told {
            Told::Key(..) => EventType::KeyPress,
            Told::Keyboard(_) => EventType::FocusChange,
        };
        let mut event = gdk::Event::new(kind);
        event.set_device(Some(&keyboard));
        let raw: *mut gdk::ffi::GdkEvent = event.to_glib_none().0;
        // SAFETY: the event is a new one of `kind`, so the fields written are those of its type,
        // and it owns the window reference it is given.
        unsafe {
            (*raw).any.window = window.to_glib_full();
            match *told {
                Told::Key(time_ms, letter) => {
                    (*raw).key.time = time_ms;
                    (*raw).key.keyval = u32::from(letter);
                }
                Told::Keyboard(has) => (*raw).focus_change.in_ = i16::from(has),
            }
        }
        event.put();
    }
}

#[test]
fn a_key_right_behind_the_keyboard_is_typed_whatever_its_time() {
    let row = "a_key_right_behind_the_keyboard_is_typed_whatever_its_time";
    let Some(stage) = Stage::set(row, &[System::Sway]) else {
        return;
    };
    let clip = Rc::new(Clip::new());
    let (signals, seen) = open(&stage, &clip, BOX);
    sit(&stage, &signals);
    assert!(!seen.active.get(), "this system has no keyboard yet");
    let (gone, back) = (Told::Keyboard(false), Told::Keyboard(true));
    at_once(&stage, &[back, Told::Key(0, 'a')]);
    seen.gets(b"a");
    at_once(&stage, &[gone, back, Told::Key(9_000, 'b')]);
    seen.gets(b"b");
    at_once(&stage, &[gone, back, Told::Key(8_000, 'c')]);
    seen.gets(b"c");
    at_once(
        &stage,
        &[Told::Key(9_500, 'd'), gone, Told::Key(9_600, 'e')],
    );
    seen.gets(b"d");
    seen.gets_nothing("the window had lost the keyboard before the last key");
}

#[test]
fn probe_keys_of_a_held_up_gtk() {
    let row = "probe_keys_of_a_held_up_gtk";
    let Some(stage) = Stage::set(row, &[System::Sway]) else {
        return;
    };
    let clip = Rc::new(Clip::new());
    let (signals, seen) = open(&stage, &clip, BOX);
    for bare in [true, false] {
        let _plugged = (!bare).then(|| Plugged::into(&stage));
        sit(&stage, &signals);
        for held in [0, 100, 200, 250, 290, 310, 350, 400, 600, 900, 1_200] {
            super::trace(&format!("PRESS bare {bare} held {held}"));
            let tool = strokes(stage.system, &[(&[], "a")], Duration::from_millis(700));
            std::thread::sleep(Duration::from_millis(held));
            super::trace("GOES ON");
            run_for(Duration::from_millis(1_500));
            tool.into_iter()
                .for_each(|tool| assert!(end(tool).success()));
            run_for(Duration::from_millis(100));
            let sent = seen.sent.take();
            super::trace(&format!("TYPED {sent:?}"));
            eprintln!("PROBE bare {bare} held {held} ms: {}", sent.escape_ascii());
        }
    }
}

#[test]
fn keys_typed_while_gtk_is_held_up_come_once_it_goes_on() {
    let row = "keys_typed_while_gtk_is_held_up_come_once_it_goes_on";
    let Some(stage) = Stage::set(row, &KEYED) else {
        return;
    };
    let clip = Rc::new(Clip::new());
    let (signals, seen) = open(&stage, &clip, BOX);
    let _plugged = Plugged::into(&stage);
    sit(&stage, &signals);
    for (key, held) in [
        ("a", TOOL_WAIT / 2),
        ("b", 2 * TOOL_WAIT),
        ("c", 4 * TOOL_WAIT),
    ] {
        let tool = strokes(stage.system, &[(&[], key)], Duration::from_millis(700));
        std::thread::sleep(held);
        seen.gets(key.as_bytes());
        tool.into_iter()
            .for_each(|tool| assert!(end(tool).success()));
        seen.gets_nothing("each key was sent once");
    }
}

#[test]
fn keys_of_other_layouts_send_what_linux_terminals_send() {
    use gdk::keys::constants as key;
    let row = "keys_of_other_layouts_send_what_linux_terminals_send";
    let Some(stage) = Stage::set(row, &[System::X11]) else {
        return;
    };
    let clip = Rc::new(Clip::new());
    let (signals, seen) = open(&stage, &clip, BOX);
    sit(&stage, &signals);
    let hands = Hands::new();
    hands.layout("ru,us", key::Cyrillic_es);
    hands.tap(&[], C_KEY);
    seen.gets("с".as_bytes());
    hands.tap(&["ctrl"], C_KEY);
    seen.gets(b"\x03");
    seen.prints(b"hello world");
    let mark = |clicks| Input::Press {
        cell: (1, 0),
        option: false,
        clicks,
    };
    assert_eq!(seen.pane.borrow_mut().apply(mark(2)), Action::Local);
    hands.tap(&["ctrl", "shift"], C_KEY);
    run_for(QUIET);
    let copied = Rc::new(RefCell::new(String::new()));
    let into = Rc::clone(&copied);
    clip.read_command(move |text| *into.borrow_mut() = text.expect("a copy"));
    assert_eq!(*copied.borrow(), "hello");
    hands.layout("fr", key::c);
    hands.tap(&["ctrl"], Q_KEY);
    seen.gets(b"\x01");
    hands.tap(&[], TWO_KEY);
    seen.gets("é".as_bytes());
    hands.tap(&["ctrl"], TWO_KEY);
    seen.gets("é".as_bytes());
    hands.tap(&["ctrl", "shift"], THREE_KEY);
    seen.gets(b"\x1b");
}

#[test]
fn the_owners_keys_paste_from_and_copy_to_other_apps() {
    let row = "the_owners_keys_paste_from_and_copy_to_other_apps";
    let Some(stage) = Stage::set(row, &KEYED) else {
        return;
    };
    let clip = Rc::new(Clip::over(Desktop));
    let (signals, seen) = open(&stage, &clip, BOX);
    sit(&stage, &signals);
    let chord = &["ctrl", "shift"][..];
    fill(stage.system, Board::Clipboard, "a\nb\u{1b}[201~\u{3}c");
    press(stage.system, chord, "v");
    seen.gets(b"a\rb[201~c");
    seen.prints(b"\x1b[?2004h");
    press(stage.system, &["shift"], "Insert");
    seen.gets(b"\x1b[200~a\rb[201~c\x1b[201~");

    fill(stage.system, Board::Clipboard, &"x".repeat(70_000));
    press(stage.system, chord, "v");
    seen.gets(format!("\x1b[200~{}\x1b[201~", "x".repeat(70_000)).as_bytes());

    seen.prints(b"hello world");
    let word = Input::Press {
        cell: (1, 0),
        option: false,
        clicks: 2,
    };
    assert_eq!(seen.pane.borrow_mut().apply(word), Action::Local);
    press(stage.system, &["ctrl"], "c");
    seen.gets(b"\x03");
    press(stage.system, chord, "c");
    seen.gets_nothing("a copy types nothing");
    let copied = held(stage.system, Board::Clipboard);
    assert_eq!(copied.as_deref(), Some("hello"));
}

#[test]
fn what_is_typed_after_a_paste_comes_after_its_text() {
    let row = "what_is_typed_after_a_paste_comes_after_its_text";
    let Some(stage) = Stage::set(row, &KEYED) else {
        return;
    };
    let system = stage.system;
    let clip = Rc::new(Clip::over(Desktop));
    let (signals, seen) = open(&stage, &clip, BOX);
    sit(&stage, &signals);
    let paste: Chord = (&["ctrl", "shift"], "v");
    let keys = [paste, (&[], "Return"), (&[], "a")];
    let stays = PASTE_WAIT + Duration::from_secs(4);
    let behind = || {
        let waiting = || signals.inner.seat.borrow().waiting();
        pump_until("keys behind the paste", || waiting() == keys.len());
        seen.gets_nothing("the clipboard's app has not answered");
    };

    let quick = Owner::of(system, "one");
    let tool = strokes(system, &keys, Duration::from_millis(700));
    seen.gets(b"one\ra");
    tool.into_iter()
        .for_each(|tool| assert!(end(tool).success()));
    drop(quick);

    let slow = Owner::of(system, "two");
    slow.signal("-STOP");
    let tool = strokes(system, &keys, stays);
    behind();
    slow.signal("-CONT");
    seen.gets(b"two\ra");
    tool.into_iter()
        .for_each(|tool| assert!(end(tool).success()));
    drop(slow);

    let hung = Owner::of(system, "three");
    hung.signal("-STOP");
    let tool = strokes(system, &keys, stays);
    behind();
    let from = Instant::now();
    let waiting = || signals.inner.seat.borrow().waiting();
    pump_until("end of the paste", || waiting() == 0);
    assert!(from.elapsed() < PASTE_WAIT, "the keyboard is free again");
    hung.signal("-CONT");
    seen.gets_nothing("the answer came too late, and the rest went with the paste");
    assert_eq!(signals.inner.bells.get(), 1, "the owner is told");
    tool.into_iter()
        .for_each(|tool| assert!(end(tool).success()));
    press(system, &[], "a");
    seen.gets(b"a");
    press(system, paste.0, paste.1);
    seen.gets(b"three");
}

#[test]
fn a_desktop_board_is_not_read_outside_the_owners_key() {
    let row = "a_desktop_board_is_not_read_outside_the_owners_key";
    let Some(stage) = Stage::set(row, &KEYED) else {
        return;
    };
    let clip = Rc::new(Clip::over(Desktop));
    let (signals, seen) = open(&stage, &clip, BOX);
    sit(&stage, &signals);
    fill(stage.system, Board::Clipboard, "secret");
    fill(stage.system, Board::Primary, "secret");
    for board in [Board::Clipboard, Board::Primary] {
        signals.inner.paste(board);
        let inner = Rc::clone(&signals.inner);
        gtk::glib::timeout_add_local_once(Duration::from_millis(5), move || inner.paste(board));
    }
    let chord = made(
        stage.window.upcast_ref(),
        EventType::KeyPress,
        (0.0, 0.0),
        u32::from('V'),
    );
    stage.window.event(&chord);
    seen.prints(b"\x1b]52;c;?\x07");
    seen.gets_nothing("nobody pressed a key");
    press(stage.system, &["ctrl", "shift"], "v");
    seen.gets(b"secret");
    signals.paste_command();
    seen.gets(b"secret");
}

#[test]
fn clicks_select_report_and_scroll() {
    let row = "clicks_select_report_and_scroll";
    let Some(stage) = Stage::set(row, &[System::X11]) else {
        return;
    };
    let clip = Rc::new(Clip::over(Desktop));
    let (signals, seen) = open(&stage, &clip, BOX);
    let on_page = Rc::new(Cell::new(0));
    let count = Rc::clone(&on_page);
    stage.page.connect_button_press_event(move |_, _| {
        count.set(count.get() + 1);
        Propagation::Stop
    });
    let hands = Hands::new();
    hands.focus(&stage.window);
    seen.prints(b"hello world\r\nsecond line");
    hands.click(1, (50, 50));
    pump_until("click on the page", || on_page.get() == 1);
    assert!(!signals.inner.seat.borrow().keyboard());

    let settings = gtk::Settings::default().expect("settings");
    settings.set_gtk_double_click_time(3_000);
    let first = (115, 90);
    hands.click(1, first);
    hands.click(1, first);
    pump_until("word", || seen.selected().as_deref() == Some("hello"));
    assert!(seen.active.get(), "a click gives the view the keyboard");
    hands.click(1, first);
    pump_until("line", || {
        seen.selected()
            .is_some_and(|text| text.trim_end() == "hello world")
    });
    settings.set_gtk_double_click_time(200);
    run_for(QUIET);
    hands.drag(1, (102, 110), (157, 110));
    pump_until("dragged text", || {
        seen.selected().as_deref() == Some("second")
    });
    seen.gets_nothing("selecting types nothing");

    seen.prints(b"\x1b[?1000h\x1b[?1002h\x1b[?1006h");
    seen.says_who_reads_the_mouse(&signals);
    run_for(QUIET);
    hands.drag(1, (102, 90), (122, 110));
    seen.gets(b"\x1b[<0;1;1M\x1b[<32;3;2M\x1b[<0;3;2m");
    hands.point(first);
    hands.button(4, true);
    hands.button(4, false);
    hands.button(5, true);
    hands.button(5, false);
    seen.gets(b"\x1b[<64;2;1M\x1b[<65;2;1M");
    let shift = hands.code("Shift_L");
    hands.key(shift, true);
    run_for(QUIET);
    hands.drag(1, (102, 90), (147, 90));
    pump_until("text selected with Shift", || {
        seen.selected().as_deref() == Some("hello")
    });
    hands.key(shift, false);
    seen.gets_nothing("Shift keeps the mouse from the program");

    hands.click(3, first);
    pump_until("menu", || *seen.menus.borrow() == [(15.0, 10.0)]);
    assert_eq!(on_page.get(), 1, "the page heard only its own click");
    signals.show(false);
    hands.click(1, first);
    pump_until("click through a hidden view", || on_page.get() == 2);
}

#[test]
fn a_middle_click_is_the_programs_while_it_reads_the_mouse_and_else_pastes() {
    let row = "a_middle_click_is_the_programs_while_it_reads_the_mouse_and_else_pastes";
    let Some(stage) = Stage::set(row, &[System::X11]) else {
        return;
    };
    let clip = Rc::new(Clip::over(Desktop));
    let (signals, seen) = open(&stage, &clip, BOX);
    let hands = Hands::new();
    hands.focus(&stage.window);
    let (first, second) = ((115, 90), (125, 110));
    fill(stage.system, Board::Clipboard, "the clipboard");
    fill(stage.system, Board::Primary, "one\u{7}two");
    hands.click(2, first);
    seen.gets(b"onetwo");
    assert!(seen.active.get(), "the click gives the view the keyboard");

    seen.prints(b"\x1b[?1000h\x1b[?1002h\x1b[?1006h");
    seen.says_who_reads_the_mouse(&signals);
    hands.click(2, first);
    seen.gets(b"\x1b[<1;2;1M\x1b[<1;2;1m");
    hands.drag(2, first, second);
    seen.gets(b"\x1b[<1;2;1M\x1b[<33;3;2M\x1b[<1;3;2m");
    let shift = hands.code("Shift_L");
    hands.key(shift, true);
    run_for(QUIET);
    hands.click(2, first);
    seen.gets(b"onetwo");
    hands.key(shift, false);

    seen.prints(b"\x1b[?1000l\x1b[?1002l");
    seen.says_who_reads_the_mouse(&signals);
    hands.click(2, first);
    seen.gets(b"onetwo");
    let settings = gtk::Settings::default().expect("settings");
    settings.set_gtk_enable_primary_paste(false);
    hands.click(2, first);
    seen.gets_nothing("the desktop's setting is off");
    assert_eq!(signals.inner.bells.get(), 0, "no paste failed");
}

#[test]
fn a_selection_by_the_owners_mouse_is_the_primary_selection() {
    let row = "a_selection_by_the_owners_mouse_is_the_primary_selection";
    let Some(stage) = Stage::set(row, &[System::X11]) else {
        return;
    };
    let clip = Rc::new(Clip::over(Desktop));
    let (signals, seen) = open(&stage, &clip, BOX);
    let hands = Hands::new();
    hands.focus(&stage.window);
    let on_primary = |text| until_held(System::X11, Board::Primary, text);
    let still = |text: &str, why: &str| {
        run_for(QUIET);
        let found = held(System::X11, Board::Primary);
        assert_eq!(found.as_deref(), Some(text), "{why}");
    };
    fill(System::X11, Board::Clipboard, "kept");
    seen.prints(b"hello world\r\nsecond line");
    let first = (115, 90);
    let second = ((102, 110), (157, 110));
    let settings = gtk::Settings::default().expect("settings");
    settings.set_gtk_double_click_time(5_000);
    hands.click(1, first);
    hands.click(1, first);
    on_primary("hello");
    hands.click(1, first);
    on_primary("hello world");
    settings.set_gtk_double_click_time(200);
    run_for(QUIET);
    hands.drag(1, second.0, second.1);
    on_primary("second");

    fill(System::X11, Board::Primary, "another app's");
    seen.prints(b"\x1b]52;p;c3RvbGVu\x07\x1b]52;s;c3RvbGVu\x07\x1b[2;1Hthird");
    still("another app's", "no output is a selection");
    seen.prints(b"\x1b[?1000h\x1b[?1002h\x1b[?1006h");
    seen.says_who_reads_the_mouse(&signals);
    hands.drag(1, second.0, second.1);
    seen.gets(b"\x1b[<0;1;2M\x1b[<32;6;2M\x1b[<0;6;2m");
    still("another app's", "the program got that drag");
    let shift = hands.code("Shift_L");
    hands.key(shift, true);
    run_for(QUIET);
    hands.drag(1, (102, 90), (147, 90));
    on_primary("hello");
    hands.key(shift, false);
    seen.prints(b"\x1b[?1000l\x1b[?1002l");
    seen.says_who_reads_the_mouse(&signals);
    fill(System::X11, Board::Primary, "another app's");
    hands.click(1, first);
    still("another app's", "a click selects nothing");
    seen.gets_nothing("selecting types nothing");
    until_held(System::X11, Board::Clipboard, "kept");
}

#[test]
fn a_selected_word_pastes_with_the_middle_button_on_every_desktop() {
    let row = "a_selected_word_pastes_with_the_middle_button_on_every_desktop";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let shared = stage.system != System::Weston;
    let clip = Rc::new(Clip::over(Desktop));
    let (signals, seen) = open(&stage, &clip, BOX);
    let mut tool = None;
    if shared {
        sit(&stage, &signals);
        fill(stage.system, Board::Clipboard, "kept");
        let stay = Duration::from_secs(6);
        tool = strokes(stage.system, &[(&[], "a")], stay);
        seen.gets(b"a");
    }
    seen.prints(b"hello world");
    for _ in 0..2 {
        click_by_gtk(&stage.page, LEFT, (115.0, 90.0));
    }
    assert_eq!(seen.selected().as_deref(), Some("hello"));
    if shared {
        until_held(stage.system, Board::Primary, "hello");
        until_held(stage.system, Board::Clipboard, "kept");
    }
    click_by_gtk(&stage.page, MIDDLE, (115.0, 90.0));
    seen.gets(b"hello");
    tool.into_iter()
        .for_each(|tool| assert!(end(tool).success()));
}

#[test]
fn a_view_on_a_display_with_no_keyboard_or_pointer_opens_and_leaves_the_boards_alone() {
    let row = "a_view_on_a_display_with_no_keyboard_or_pointer_opens_and_leaves_the_boards_alone";
    let Some(stage) = Stage::set(row, &[System::Weston]) else {
        return;
    };
    assert!(stage.page.display().default_seat().is_none());
    let clip = Rc::new(Clip::over(Desktop));
    let (signals, seen) = open(&stage, &clip, BOX);
    signals.focus(true);
    seen.prints(b"hello world");
    for kind in [EventType::ButtonPress, EventType::ButtonRelease] {
        let click = made(stage.page.upcast_ref(), kind, (115.0, 90.0), LEFT);
        stage.page.event(&click);
    }
    assert!(!clip.write("hello") && !Desktop.put(Board::Primary, "hello"));
    signals.paste_command();
    assert_eq!(signals.inner.bells.get(), 1, "there is no board to ask");
    signals.show(false);
    signals.show(true);
    seen.gets_nothing("no board, no text");
    drop(signals);
    run_for(QUIET);
}

#[test]
fn an_answer_after_the_focus_moved_or_the_view_went_types_nothing() {
    let row = "an_answer_after_the_focus_moved_or_the_view_went_types_nothing";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let slow = Rc::new(Slow::default());
    slow.pressing.set(true);
    let clip = Rc::new(Clip::over(Rc::clone(&slow)));
    stage.page.set_can_focus(true);
    stage.page.grab_focus();
    let (signals, seen) = open(&stage, &clip, BOX);
    let ask = || {
        signals.focus(true);
        signals.inner.paste(Board::Clipboard);
        assert_eq!(slow.asked.borrow().len(), 1);
        let key = Input::Text(b"\r".to_vec());
        signals.inner.pass(ViewEvent::Key(key));
        assert!(seen.sent.borrow().is_empty(), "the key waits");
    };
    ask();
    slow.answer(Some("kept"));
    seen.gets(b"kept\r");
    let bells = || signals.inner.bells.get();
    assert_eq!(bells(), 0);
    let over = "x".repeat(COPY_BYTES_MAX + 1);
    for (told, text) in [None, Some(""), Some(over.as_str())]
        .into_iter()
        .enumerate()
    {
        ask();
        slow.answer(text);
        seen.gets_nothing("the key went with the paste that failed");
        assert_eq!(bells(), told + 1, "the owner is told once");
    }
    slow.pressing.set(false);
    signals.inner.paste(Board::Clipboard);
    slow.pressing.set(true);
    assert_eq!(bells(), 3, "no board was asked");

    seen.prints(b"\x1b[?1000h\x1b[?1006h");
    seen.says_who_reads_the_mouse(&signals);
    ask();
    for kind in [EventType::ButtonPress, EventType::ButtonRelease] {
        let click = made(stage.page.upcast_ref(), kind, (115.0, 90.0), LEFT);
        stage.page.event(&click);
    }
    assert!(seen.sent.borrow().is_empty(), "the reports wait");
    slow.answer(Some("kept"));
    seen.gets(b"kept\r\x1b[<0;2;1M\x1b[<0;2;1m");
    seen.prints(b"\x1b[?1000l");
    seen.says_who_reads_the_mouse(&signals);
    ask();
    stage.page.grab_focus();
    assert!(!signals.inner.seat.borrow().keyboard(), "the page took it");
    signals.focus(true);
    slow.answer(Some("late"));
    seen.gets_nothing("the page had the keyboard meanwhile");
    ask();
    signals.show(false);
    signals.show(true);
    slow.answer(Some("late"));
    seen.gets_nothing("the view was hidden meanwhile");
    let told = bells();
    signals.retire();
    signals.show(true);
    assert_eq!(bells(), told, "no paste went with the view");
    ask();
    signals.retire();
    assert_eq!(bells(), told + 1, "the owner is told of the paste");
    signals.show(true);
    slow.answer(Some("late"));
    seen.gets_nothing("another view took its place");
    ask();
    drop(signals);
    slow.answer(Some("late"));
    seen.gets_nothing("the view is gone");
}

#[test]
fn a_key_a_method_puts_back_late_is_typed_in_its_own_turn_or_nowhere() {
    let row = "a_key_a_method_puts_back_late_is_typed_in_its_own_turn_or_nowhere";
    let Some(stage) = Stage::set(row, &KEYED) else {
        return;
    };
    let clip = Rc::new(Clip::new());
    assert!(clip.write("pasted"));
    let on_page = Rc::new(Cell::new(0));
    let count = Rc::clone(&on_page);
    stage.page.set_can_focus(true);
    stage.page.grab_focus();
    stage.page.connect_key_press_event(move |_, _| {
        count.set(count.get() + 1);
        Propagation::Proceed
    });
    let (first, one) = open(&stage, &clip, BOX);
    let (second, two) = open(&stage, &clip, [600.0, 80.0, 100.0, 100.0]);
    let late = Late::new();
    let keys: [Chord; 3] = [(&[], "a"), (&["ctrl", "shift"], "v"), (&[], "Return")];
    let typed_as = |keys: &[Chord], moved: &mut dyn FnMut(), then: &dyn Fn()| {
        let tool = strokes(stage.system, keys, Duration::from_secs(5));
        late.has(2 * keys.len());
        assert!(one.sent.borrow().is_empty() && two.sent.borrow().is_empty());
        moved();
        late.puts_back();
        then();
        tool.into_iter()
            .for_each(|tool| assert!(end(tool).success()));
    };
    let nowhere = |why: &str| {
        one.gets_nothing(why);
        assert!(two.sent.take().is_empty(), "{why}");
        assert_eq!(on_page.get(), 0, "{why}");
    };

    sit(&stage, &first);
    typed_as(&keys, &mut || (), &|| one.gets(b"apasted\r"));
    typed_as(&keys, &mut || second.focus(true), &|| {
        nowhere("another terminal has the keyboard");
    });
    typed_as(&keys, &mut || stage.page.grab_focus(), &|| {
        nowhere("the page has the keyboard");
    });
    first.focus(true);
    let away = &mut || {
        first.focus(false);
        first.focus(true);
    };
    typed_as(&keys, away, &|| nowhere("the page had it meanwhile"));
    let mut first = Some(first);
    typed_as(&keys, &mut || drop(first.take()), &|| {
        nowhere("the view is gone");
    });
    typed_as(&keys, &mut || second.focus(true), &|| {
        nowhere("the page had the keyboard as they were typed");
    });
    second.focus(false);
    typed_as(&[(&[], "a")], &mut || (), &|| {
        run_for(QUIET);
        assert_eq!(on_page.get(), 1, "the page's own key");
    });
    second.focus(true);
    typed_as(&[(&[], "b")], &mut || (), &|| two.gets(b"b"));
    drop(late);
    press(stage.system, &[], "c");
    two.gets(b"c");
}

#[test]
fn a_key_a_method_leaves_at_once_is_not_taken_for_one_it_still_has() {
    let row = "a_key_a_method_leaves_at_once_is_not_taken_for_one_it_still_has";
    let Some(stage) = Stage::set(row, &[System::X11]) else {
        return;
    };
    let clip = Rc::new(Clip::new());
    let (signals, seen) = open(&stage, &clip, BOX);
    // SAFETY: it runs on GTK's thread, and `leave` lives as long as the program and has no data.
    let look = unsafe { gtk::ffi::gtk_key_snooper_install(Some(leave), std::ptr::null_mut()) };
    sit(&stage, &signals);
    press(stage.system, &[], "a");
    seen.gets(b"a");
    run_for(QUIET);
    let holds = HANDED.with_borrow_mut(|handed| handed.holds(Instant::now()));
    assert!(!holds, "the method is done with the key");
    // SAFETY: it runs on GTK's thread, and `look` was not removed before.
    unsafe { gtk::ffi::gtk_key_snooper_remove(look) };
}

/// Begins a character by its number with GTK's own input method, and waits until it is marked.
/// Inputs: the hands and the view.
fn composes(hands: &Hands, signals: &Signals) {
    hands.tap(&["ctrl", "shift"], hands.code("U"));
    hands.tap(&[], hands.code("2"));
    hands.tap(&[], hands.code("0"));
    pump_until("marked text", || signals.marked().as_deref() == Some("u20"));
}

#[test]
fn what_a_method_commits_in_answer_to_a_press_in_the_view_is_not_typed() {
    let row = "what_a_method_commits_in_answer_to_a_press_in_the_view_is_not_typed";
    let Some(stage) = Stage::set(row, &[System::X11]) else {
        return;
    };
    let clip = Rc::new(Clip::new());
    let (signals, seen) = open(&stage, &clip, BOX);
    sit(&stage, &signals);
    let hands = Hands::new();
    let (a, inside) = (hands.code("a"), (115, 90));
    let method = signals.inner.method.clone();
    let says = |text: &str| method.emit_by_name::<()>("commit", &[&text]);

    hands.click(1, inside);
    run_for(QUIET);
    says("é");
    seen.gets("é".as_bytes());

    signals.inner.composer.borrow_mut().mark("か", 1);
    hands.click(1, inside);
    pump_until("end of the marked text", || signals.marked().is_none());
    says("か");
    seen.gets_nothing("the press ended what was composed with no key");
    run_for(REST);
    says("é");
    seen.gets("é".as_bytes());

    composes(&hands, &signals);
    hands.click(1, inside);
    pump_until("end of the marked text", || signals.marked().is_none());
    says("u20");
    seen.gets_nothing("the press ended what was composed");
    run_for(REST);
    says("u20");
    seen.gets_nothing("the method may still answer a key");
    hands.tap(&[], a);
    seen.gets(b"a");
    says("é");
    seen.gets("é".as_bytes());

    signals.focus(false);
    let late = Late::new();
    signals.focus(true);
    hands.tap(&[], a);
    late.has(2);
    hands.click(1, inside);
    run_for(QUIET);
    says("late");
    seen.gets_nothing("the method had a key as the view was pressed");
    late.puts_back();
    seen.gets(b"a");
    says("late");
    seen.gets_nothing("the key put back is no new one");
    drop(late);
    hands.tap(&[], a);
    seen.gets(b"a");
    says("é");
    seen.gets("é".as_bytes());
}

#[test]
fn what_a_method_commits_at_a_press_on_the_page_is_not_typed() {
    let row = "what_a_method_commits_at_a_press_on_the_page_is_not_typed";
    let Some(stage) = Stage::set(row, &[System::X11]) else {
        return;
    };
    let clip = Rc::new(Clip::new());
    let (signals, seen) = open(&stage, &clip, BOX);
    sit(&stage, &signals);
    let hands = Hands::new();
    let presses = Rc::new(Cell::new(0));
    let (count, method) = (Rc::clone(&presses), signals.inner.method.clone());
    stage.page.set_can_focus(true);
    stage.page.connect_button_press_event(move |page, _| {
        method.emit_by_name::<()>("commit", &[&"u20"]);
        count.set(count.get() + 1);
        if count.get() == 2 {
            page.grab_focus();
        }
        Propagation::Proceed
    });
    for (press, keyed) in [(1, true), (2, false)] {
        composes(&hands, &signals);
        hands.click(1, (50, 50));
        pump_until("press on the page", || presses.get() == press);
        assert_eq!(signals.marked(), None);
        seen.gets_nothing("the press ended what was composed");
        assert_eq!(signals.keyboard(), keyed);
        signals.focus(true);
        hands.tap(&[], hands.code("a"));
        seen.gets(b"a");
    }
}

#[test]
fn a_view_that_goes_leaves_no_handler_and_the_page_its_keyboard() {
    let row = "a_view_that_goes_leaves_no_handler_and_the_page_its_keyboard";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let clip = Rc::new(Clip::new());
    stage.page.set_can_focus(true);
    stage.page.grab_focus();
    let on_page = || stage.window.focused_widget().as_ref() == Some(stage.page.upcast_ref());
    assert!(on_page());
    let (first, _) = open(&stage, &clip, BOX);
    let (second, _) = open(&stage, &clip, [600.0, 80.0, 100.0, 100.0]);
    let keyboard = |view: &Signals| view.inner.seat.borrow().keyboard();
    first.focus(true);
    assert!(keyboard(&first) && !on_page());
    second.focus(true);
    assert!(keyboard(&second) && !keyboard(&first) && !on_page());
    let inner = Rc::clone(&second.inner);
    assert!(Rc::weak_count(&inner) > 1, "its handlers know it");
    drop(second);
    assert_eq!((Rc::weak_count(&inner), Rc::strong_count(&inner)), (0, 1));
    assert!(on_page(), "the page has its keyboard back");

    first.focus(true);
    let inner = Rc::clone(&first.inner);
    // SAFETY: nothing of the row uses the window's widgets after this but through GTK, which
    // refuses a destroyed one.
    unsafe { stage.window.destroy() };
    assert!(
        inner.closed.get(),
        "the window took the view's input with it"
    );
    first.focus(true);
    first.show(false);
    first.show(true);
    first.focus(true);
    assert!(!keyboard(&first));
    run_for(Duration::from_millis(100));
    drop(first);
    assert_eq!((Rc::weak_count(&inner), Rc::strong_count(&inner)), (0, 1));
}

#[test]
fn a_panic_in_the_host_closes_the_views_input_and_stays_out_of_gtk() {
    let row = "a_panic_in_the_host_closes_the_views_input_and_stays_out_of_gtk";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let page: &gtk::Widget = stage.page.upcast_ref();
    page.set_can_focus(true);
    page.grab_focus();
    let heard = Rc::new(Cell::new(0));
    let count = Rc::clone(&heard);
    let tell = move |event| {
        if matches!(event, ViewEvent::Mouse { .. }) {
            count.set(count.get() + 1);
            panic!("a host's bug");
        }
    };
    let clip = Rc::new(Clip::new());
    let signals = Signals::new(&stage.window, page, clip, tell).expect("its input");
    signals.place(BOX).expect("a place");
    signals.show(true);
    let click = made(page, EventType::ButtonPress, (115.0, 90.0), LEFT);
    page.event(&click);
    assert_eq!(heard.get(), 1, "the press reached the host");
    assert!(signals.inner.closed.get());
    let focused = stage.window.focused_widget();
    assert_eq!(focused.as_ref(), Some(page), "the page has the keyboard");
    page.event(&click);
    run_for(Duration::from_millis(100));
    assert_eq!(heard.get(), 1, "a closed view tells nothing more");
}
