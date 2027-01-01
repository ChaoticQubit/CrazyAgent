use std::process::Command;
use std::time::{Duration, Instant};

use gtk::gdk;
use gtk::prelude::*;
use x11_dl::xlib;

use super::ime::REST;
use super::rows::{Desk, Look, ROOM, looks, style};
use super::signals::tests::{Chord, Hands, end, strokes};
use super::surface_tests::{Stage, System, near, pump_until, run, run_for};
use super::view::View;
use crate::style::Theme;

/// How long a row waits before it says that nothing came.
const QUIET: Duration = Duration::from_millis(500);

/// How long a row waits for another process's window, shorter than `pump_until` waits.
const LONGEST: Duration = Duration::from_secs(15);

/// How long the tool under sway stays after its keys, for a method that answers later.
const STAY: Duration = Duration::from_millis(1500);

/// The modifiers that begin a character by its number in GTK's own input method.
const HEX: &[&str] = &["ctrl", "shift"];

/// The engines the rows compose with, which m17n brings for IBus.
const KOREAN: &str = "m17n:ko:han2";
const CHINESE: &str = "m17n:zh:py";

/// The key right of the semicolon, which has one number on every PC keyboard.
const QUOTE_KEY: u32 = 48;

/// Gives a desk's view the keyboard, and waits until an input method of another process knows it.
fn sits(stage: &Stage, desk: &Desk) {
    if stage.system == System::X11 {
        Hands::new().focus(&stage.window);
    }
    desk.with(|state| state.view.as_ref().expect("a view").focus());
    run_for(QUIET);
}

/// Presses keys as the system's own test tool does, all in one go. Inputs: the stage and the keys.
fn strikes(stage: &Stage, keys: &[Chord]) {
    let tool = strokes(stage.system, keys, STAY);
    tool.into_iter()
        .for_each(|tool| assert!(end(tool).success()));
}

/// Waits for what the program is typed, and takes it. Inputs: the desk and the text.
fn gets(desk: &Desk, text: &str) {
    pump_until(&format!("{text:?} typed"), || {
        desk.ask(|state| state.typed.0.len() >= text.len())
    });
    assert_eq!(taken(desk), text);
}

fn gets_nothing(desk: &Desk, why: &str) {
    run_for(QUIET);
    assert_eq!(taken(desk), "", "{why}");
}

fn taken(desk: &Desk) -> String {
    let typed = desk.with(|state| std::mem::take(&mut state.typed).0);
    String::from_utf8(typed).expect("whole characters")
}

fn marked(desk: &Desk) -> Option<String> {
    desk.ask(|state| state.view.as_ref().and_then(View::marked))
}

/// Waits until the view shows that it is composed, and by how much. Inputs: the desk and the text.
fn composes(desk: &Desk, text: &str) {
    pump_until(&format!("{text:?} marked"), || {
        marked(desk).as_deref() == Some(text)
    });
}

/// Waits for a picture with something written in the first cells of the screen and nothing after
/// them. Inputs: the stage, the desk, the step and how many cells.
fn written(stage: &Stage, desk: &Desk, step: &str, wide: usize) {
    looks(stage, desk, ROOM, step, |look: &Look| {
        let ground = Theme::default().background;
        let ink = |cell, wide| look.count((cell, 0), wide, |color| !near(ground, Some(color)));
        let (inside, after) = (ink(0, wide), ink(wide, 3));
        (inside < 10 || after > 0)
            .then(|| format!("{inside} points in {wide} cells and {after} after them"))
            .into_iter()
            .collect()
    });
}

/// Loads a keyboard layout and waits until GTK reads a key by it. Inputs: the variant of the US
/// layout and what the key right of the semicolon types then.
fn layout(variant: &str, key: gdk::keys::Key) {
    run(Command::new("setxkbmap").args(["-layout", "us", "-variant", variant]));
    let display = gdk::Display::default().expect("a display");
    let keymap = gdk::Keymap::for_display(&display).expect("a keymap");
    let none = gdk::ModifierType::empty();
    pump_until("layout", || {
        let found = keymap.translate_keyboard_state(QUOTE_KEY, none, 0);
        found.is_some_and(|found| found.0 == *key)
    });
}

#[test]
fn dead_keys_and_a_characters_number_type_one_character() {
    use gdk::keys::constants as key;
    let row = "dead_keys_and_a_characters_number_type_one_character";
    let Some(stage) = Stage::set(row, &[System::X11, System::Sway]) else {
        return;
    };
    let on_x11 = stage.system == System::X11;
    let desk = Desk::open(&stage, style(false), ROOM).expect("a view");
    desk.drawn();
    sits(&stage, &desk);
    if on_x11 {
        layout("intl", key::dead_acute);
        Hands::new().tap(&[], QUOTE_KEY);
        gets_nothing(&desk, "a dead key waits for its letter");
        eprintln!("{row}: a dead key shows {:?}", marked(&desk));
        strikes(&stage, &[(&[], "e")]);
    } else {
        strikes(&stage, &[(&[], "dead_acute"), (&[], "e")]);
    }
    gets(&desk, "é");
    gets_nothing(&desk, "one character, once");
    assert_eq!(marked(&desk), None);

    if on_x11 {
        layout("", key::apostrophe);
        strikes(&stage, &[(HEX, "U"), (&[], "2"), (&[], "0")]);
        composes(&desk, "u20");
        written(&stage, &desk, "marked", 3);
        gets_nothing(&desk, "marked text is not sent");
        strikes(&stage, &[(&[], "a"), (&[], "c"), (&[], "space")]);
    } else {
        let keys = ["U", "2", "0", "a", "c", "space"];
        strikes(&stage, &keys.map(|key| (HEX, key)));
    }
    gets(&desk, "€");
    assert_eq!(marked(&desk), None);

    let keys: [Chord; 4] = [(&[], "a"), (&["ctrl"], "c"), (&[], "Left"), (&["alt"], "x")];
    strikes(&stage, &keys);
    gets(&desk, "a\x03\x1b[D\x1bx");
    gets_nothing(&desk, "each key was sent once");
}

#[test]
fn what_is_composed_goes_with_the_views_keys_and_types_nothing() {
    let row = "what_is_composed_goes_with_the_views_keys_and_types_nothing";
    let Some(stage) = Stage::set(row, &[System::X11, System::Sway]) else {
        return;
    };
    let desk = Desk::open(&stage, style(false), ROOM).expect("a view");
    desk.drawn();
    sits(&stage, &desk);
    if stage.system == System::Sway {
        let keys: [Chord; 3] = [(HEX, "U"), (HEX, "2"), (HEX, "0")];
        let tool = strokes(stage.system, &keys, STAY);
        composes(&desk, "u20");
        assert!(end(tool.expect("the tool")).success());
        pump_until("end of the marked text", || marked(&desk).is_none());
        gets_nothing(&desk, "the only keyboard went in the middle");
        strikes(&stage, &[(&[], "a")]);
        return gets(&desk, "a");
    }
    let keys: [Chord; 3] = [(HEX, "U"), (&[], "2"), (&[], "0")];
    let with = |ends: &dyn Fn(&View)| {
        desk.with(|state| ends(state.view.as_ref().expect("a view")));
    };
    let ends: [(&str, &dyn Fn()); 3] = [
        ("the page took the keyboard", &|| with(&View::blur)),
        ("the program ended", &|| with(&View::forget_waiting)),
        ("the page covered the view", &|| {
            desk.place(ROOM, true);
            desk.place(ROOM, false);
        }),
    ];
    for (why, lose) in ends {
        strikes(&stage, &keys);
        composes(&desk, "u20");
        lose();
        assert_eq!(marked(&desk), None, "{why}");
        gets_nothing(&desk, why);
        sits(&stage, &desk);
        strikes(&stage, &[(&[], "a")]);
        gets(&desk, "a");
    }
    strikes(&stage, &keys);
    composes(&desk, "u20");
    drop(desk.close());
    gets_nothing(&desk, "the view is gone");
}

/// Has the desktop's IBus compose with one of its engines. Input: the engine's name.
fn engine(name: &str) {
    let ibus = |args: &[&str]| {
        let told = Command::new("ibus").args(args).output().expect("ibus");
        String::from_utf8_lossy(&told.stdout).trim().to_owned()
    };
    pump_until(name, || {
        ibus(&["engine", name]);
        run_for(QUIET);
        ibus(&["engine"]) == name
    });
}

/// Composes a syllable with the Korean engine. Inputs: the stage and the desk.
fn syllable(stage: &Stage, desk: &Desk) {
    strikes(stage, &[(&[], "g"), (&[], "k"), (&[], "s")]);
    composes(desk, "한");
}

#[test]
fn an_engine_of_another_process_composes_at_the_cursor_and_types_each_syllable_once() {
    let row = "an_engine_of_another_process_composes_at_the_cursor_and_types_each_syllable_once";
    let Some(stage) = Stage::set(row, &[System::X11, System::Sway]) else {
        return;
    };
    engine(KOREAN);
    let desk = Desk::open(&stage, style(false), ROOM).expect("a view");
    desk.drawn();
    sits(&stage, &desk);
    strikes(&stage, &[(&[], "Left")]);
    gets(&desk, "\x1b[D");
    if stage.system == System::X11 {
        syllable(&stage, &desk);
        written(&stage, &desk, "marked", 2);
        gets_nothing(&desk, "marked text is not sent");
        strikes(&stage, &[(&[], "space")]);
        gets(&desk, "한 ");
        assert_eq!(marked(&desk), None);
    }
    let keys: [Chord; 9] = [
        (&[], "g"),
        (&[], "k"),
        (&[], "s"),
        (&[], "space"),
        (&[], "1"),
        (&[], "Return"),
        (&["ctrl"], "c"),
        (&["alt"], "1"),
        (&[], "Up"),
    ];
    strikes(&stage, &keys);
    gets(&desk, "한 1\r\x03\x1b1\x1b[A");
    gets_nothing(&desk, "each key was sent once");
    assert_eq!(marked(&desk), None);
}

#[test]
fn a_syllable_an_engine_still_composes_is_not_sent_when_the_view_lets_go() {
    let row = "a_syllable_an_engine_still_composes_is_not_sent_when_the_view_lets_go";
    let Some(stage) = Stage::set(row, &[System::X11]) else {
        return;
    };
    engine(KOREAN);
    let desk = Desk::open(&stage, style(false), ROOM).expect("a view");
    desk.drawn();
    let covers = || {
        desk.place(ROOM, true);
        desk.place(ROOM, false);
    };
    let blurs = || desk.with(|state| state.view.as_ref().expect("a view").blur());
    let ends: [(&str, &dyn Fn()); 2] = [("covered", &covers), ("the page's turn", &blurs)];
    for (why, lose) in ends {
        sits(&stage, &desk);
        syllable(&stage, &desk);
        lose();
        assert_eq!(marked(&desk), None, "{why}");
        gets_nothing(&desk, why);
        sits(&stage, &desk);
        gets_nothing(&desk, "nor once the keys are back");
        strikes(&stage, &[(&[], "1")]);
        gets(&desk, "1");
    }
}

#[test]
fn a_press_ends_the_syllable_an_engine_composes_and_the_next_is_typed_once() {
    let row = "a_press_ends_the_syllable_an_engine_composes_and_the_next_is_typed_once";
    let Some(stage) = Stage::set(row, &[System::X11]) else {
        return;
    };
    engine(KOREAN);
    let desk = Desk::open(&stage, style(false), ROOM).expect("a view");
    desk.drawn();
    sits(&stage, &desk);
    let scale = stage.window.scale_factor();
    for (at, why) in [
        ((300, 200), "a press in the view"),
        ((50, 50), "a press on the page beside it"),
    ] {
        syllable(&stage, &desk);
        Hands::new().click(1, (at.0 * scale, at.1 * scale));
        pump_until("end of the syllable", || marked(&desk).is_none());
        gets_nothing(&desk, why);
        syllable(&stage, &desk);
        strikes(&stage, &[(&[], "space")]);
        gets(&desk, "한 ");
        gets_nothing(&desk, "one syllable, once");
    }
}

/// The desktop's IBus, stopped in the middle of its work until it is dropped.
struct Hung(i32);

impl Hung {
    fn new() -> Hung {
        let number = std::env::var("IBUS_DAEMON").ok();
        let number = number.and_then(|number| number.parse().ok());
        let hung = Hung(
            number
                .filter(|number| *number > 0)
                .expect("the daemon's number"),
        );
        run(Command::new("kill").args(["-STOP", &hung.0.to_string()]));
        hung
    }
}

impl Drop for Hung {
    /// Lets the daemon go on.
    fn drop(&mut self) {
        let _ = Command::new("kill")
            .args(["-CONT", &self.0.to_string()])
            .status();
    }
}

#[test]
fn keys_a_hung_ibus_had_as_the_view_let_go_type_nothing() {
    let row = "keys_a_hung_ibus_had_as_the_view_let_go_type_nothing";
    let Some(stage) = Stage::set(row, &[System::X11]) else {
        return;
    };
    engine(KOREAN);
    let desk = Desk::open(&stage, style(false), ROOM).expect("a view");
    desk.drawn();
    sits(&stage, &desk);
    let keys: [Chord; 2] = [(&[], "1"), (&[], "Return")];
    strikes(&stage, &keys);
    gets(&desk, "1\r");

    let hung = Hung::new();
    strikes(&stage, &keys);
    gets_nothing(&desk, "IBus has the keys");
    drop(hung);
    gets(&desk, "1\r");

    let hung = Hung::new();
    strikes(&stage, &keys);
    gets_nothing(&desk, "IBus has the keys");
    desk.with(|state| state.view.as_ref().expect("a view").blur());
    sits(&stage, &desk);
    drop(hung);
    gets_nothing(&desk, "the page had the keyboard meanwhile");
    strikes(&stage, &[(&[], "2")]);
    gets(&desk, "2");

    syllable(&stage, &desk);
    let hung = Hung::new();
    let scale = stage.window.scale_factor();
    Hands::new().click(1, (300 * scale, 200 * scale));
    pump_until("end of the syllable", || marked(&desk).is_none());
    run_for(2 * REST);
    drop(hung);
    gets_nothing(&desk, "the press ended the syllable");
    strikes(&stage, &[(&[], "3")]);
    gets(&desk, "3");
}

/// Puts a field of GTK's own on the page's window, under the page. Input: the stage. Output: the
/// field, with the keyboard.
fn field(stage: &Stage) -> gtk::Entry {
    let column = stage.window.child().expect("a column");
    let column = column.downcast::<gtk::Box>().expect("a box");
    let field = gtk::Entry::new();
    column.pack_end(&field, false, false, 0);
    field.show();
    field.grab_focus();
    run_for(QUIET);
    field
}

#[test]
fn keys_a_hung_ibus_had_from_the_page_type_nothing_in_a_terminal() {
    let row = "keys_a_hung_ibus_had_from_the_page_type_nothing_in_a_terminal";
    let Some(stage) = Stage::set(row, &[System::X11]) else {
        return;
    };
    engine(KOREAN);
    let desk = Desk::open(&stage, style(false), ROOM).expect("a view");
    desk.drawn();
    Hands::new().focus(&stage.window);
    let field = field(&stage);
    let typed = |text: &str| {
        pump_until(&format!("{text:?} in the field"), || field.text() == text);
        run_for(QUIET);
        assert_eq!(field.text(), text, "each key once");
        gets_nothing(&desk, "the field has the keyboard");
        field.set_text("");
    };
    let blurs = || {
        desk.with(|state| state.view.as_ref().expect("a view").blur());
        assert!(field.has_focus(), "the field has the keyboard again");
        run_for(QUIET);
    };
    let held = |key| {
        let hung = Hung::new();
        strikes(&stage, &[(&[], key), (&[], "Return")]);
        run_for(QUIET);
        assert_eq!(field.text(), "", "IBus has the keys");
        hung
    };
    drop(held("1"));
    typed("1");

    let hung = held("2");
    sits(&stage, &desk);
    drop(hung);
    gets_nothing(&desk, "typed in the field, before a key in the terminal");
    strikes(&stage, &[(&[], "3"), (&[], "Return")]);
    gets(&desk, "3\r");

    blurs();
    let hung = held("4");
    sits(&stage, &desk);
    strikes(&stage, &[(&[], "5")]);
    drop(hung);
    gets(&desk, "5");
    gets_nothing(&desk, "typed in the field, and a key in the terminal since");
    assert_eq!(field.text(), "", "nor in the field it was typed in");

    blurs();
    drop(held("6"));
    typed("6");
}

/// The windows on screen that no window manager places, such as an input method's. Output: the
/// corner of each in the screen's own pixels.
fn popups() -> Vec<(i32, i32)> {
    let hands = Hands::new();
    let display = gdk::Display::default().expect("a display");
    let display: gdkx11::X11Display = display.downcast().expect("an X11 display");
    let (mut root, mut parent) = (0, 0);
    let (mut children, mut count) = (std::ptr::null_mut(), 0);
    let mut found = Vec::new();
    display.error_trap_push();
    // SAFETY: the connection is open, every out pointer is a live local, and the list the server
    // answers with holds `count` windows until it is freed once. A window that went meanwhile is
    // an error the trap takes.
    unsafe {
        let top = (hands.xlib.XDefaultRootWindow)(hands.raw());
        let (roots, parents) = (&raw mut root, &raw mut parent);
        let (list, counted) = (&raw mut children, &raw mut count);
        if (hands.xlib.XQueryTree)(hands.raw(), top, roots, parents, list, counted) != 0
            && !children.is_null()
        {
            for at in 0..count as usize {
                let mut seen: xlib::XWindowAttributes = std::mem::zeroed();
                let window = *children.add(at);
                if (hands.xlib.XGetWindowAttributes)(hands.raw(), window, &raw mut seen) != 0
                    && seen.override_redirect != 0
                    && seen.map_state == xlib::IsViewable
                    && seen.width > 20
                {
                    found.push((seen.x, seen.y));
                }
            }
            (hands.xlib.XFree)(children.cast());
        }
    }
    display.error_trap_pop_ignored();
    found
}

/// An open window of IBus takes its new place with the next key that changes what it shows. It opens
/// under the end of the marked text, which is at most as long as the letters typed.
#[test]
fn an_engines_window_opens_under_the_marked_text_and_moves_with_it() {
    let row = "an_engines_window_opens_under_the_marked_text_and_moves_with_it";
    let Some(stage) = Stage::set(row, &[System::X11]) else {
        return;
    };
    engine(CHINESE);
    let desk = Desk::open(&stage, style(false), ROOM).expect("a view");
    desk.prints(b"abc");
    desk.drawn();
    sits(&stage, &desk);
    strikes(&stage, &[(&[], "n"), (&[], "i")]);
    pump_until("text marked", || marked(&desk).is_some());
    let scale = f64::from(stage.window.scale_factor());
    let (wide, high) = desk.cell();
    let under = |css: [f64; 4], line: f64| {
        let y = (css[1] + (line + 1.0) * high) * scale;
        let first = (css[0] + 3.0 * wide) * scale;
        let last = first + 4.0 * wide * scale;
        move |(x, top): &(i32, i32)| {
            let (x, top) = (f64::from(*x), f64::from(*top));
            (first - 3.0..=last + 3.0).contains(&x) && (top - y).abs() <= 3.0
        }
    };
    let opens = |step: &str, css: [f64; 4], line: f64| {
        let until = Instant::now() + LONGEST;
        let here = under(css, line);
        pump_until(step, || {
            popups().iter().any(&here) || Instant::now() >= until
        });
        let found = popups();
        assert!(found.iter().any(&here), "{step}: {found:?}");
        eprintln!("{row}: {step}: {:?} under {found:?}", marked(&desk));
    };
    opens("first line", ROOM, 0.0);
    desk.prints(b"\r\n\n\nabc");
    desk.drawn();
    strikes(&stage, &[(&[], "a"), (&[], "n")]);
    opens("fourth line", ROOM, 3.0);
    let moved = [ROOM[0] + 60.0, ROOM[1] + 40.0, ROOM[2], ROOM[3]];
    desk.place(moved, false);
    strikes(&stage, &[(&[], "g")]);
    opens("view moved", moved, 3.0);
    gets_nothing(&desk, "a list of candidates is not sent");
    desk.place(moved, true);
    pump_until("end of the list", || popups().is_empty());
    gets_nothing(&desk, "a covered view sends none of them");
}
