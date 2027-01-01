use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use alacritty_terminal::vte::ansi::Rgb;
use gtk::gdk;
use gtk::glib::translate::ToGlibPtr;
use gtk::glib::{self, ControlFlow, Priority};
use gtk::prelude::*;

use super::super::clip::desktop::Desktop;
use super::super::clip::{Board, Clip};
use super::super::rows::{Desk, Look, ROOM, looks, style};
use super::super::signals::tests::{Hands, Plugged, TOOL_WAIT, held, made, press};
use super::super::surface_tests::{
    SCREENS, STEP_WAIT, Stage, System, bare, near, pixel, pump_until, rescale_x11, run_for, swaymsg,
};
use super::{Clock, GPU_FAULT, Pace, UNAVAILABLE, View, Wait};
use crate::pane::{Action, Input};
use crate::render::Shared;
use crate::screen;
use crate::style::{Theme, blend};

/// How long a row watches a view that is to do nothing.
const QUIET: Duration = Duration::from_millis(700);

/// The middle of a cell, and a point by its corner, which no letter reaches.
const MIDDLE: (f64, f64) = (0.5, 0.5);
const CORNER: (f64, f64) = (0.06, 0.04);

/// A view on a stage, in the style and the box most rows use.
fn open(stage: &Stage) -> Rc<Desk> {
    let desk = Desk::open(stage, style(false), ROOM).expect("a view");
    desk.drawn();
    desk
}

/// What is wrong with a picture whose first cells are to be a block of a colour. Inputs: the
/// picture and the colour.
fn block(look: &Look, color: Rgb) -> Vec<String> {
    let found = [0, 1].map(|column| look.wrong("a block", (column, 0), MIDDLE, color));
    found.into_iter().flatten().collect()
}

/// Prints a screen whose first cells are a block of one of the theme's colours. It clears from the
/// first cell on, as clearing the whole screen keeps a line of it above, which a taller view then
/// shows again.
fn fills(desk: &Desk, color: usize) {
    desk.prints(format!("\x1b[H\x1b[J\x1b[3{color}m██\x1b[0m").as_bytes());
}

#[test]
fn a_terminals_text_is_on_the_screen_as_it_was_printed() {
    let row = "a_terminals_text_is_on_the_screen_as_it_was_printed";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let desk = open(&stage);
    let lines = [
        "\x1b[31m██\x1b[42m  \x1b[0m plain",
        "漢字 wide",
        "😀 emoji",
        "select this",
        "",
    ];
    desk.prints(lines.join("\r\n").as_bytes());
    desk.with(|state| {
        let word = Input::Press {
            cell: (1, 3),
            option: false,
            clicks: 2,
        };
        assert_eq!(state.pane.apply(word), Action::Local);
    });
    desk.drawn();
    let theme = Theme::default();
    let selected = blend(theme.selection, theme.selection_alpha, theme.background);
    let bright = |color: Rgb| color.r > 130 && color.g > 130 && color.b > 130;
    let yellow = |color: Rgb| color.r > 150 && color.r.saturating_sub(color.b) > 80;
    looks(&stage, &desk, ROOM, "text", |look| {
        let mut wrong = block(look, theme.ansi[1]);
        wrong.extend(look.wrong("a green background", (2, 0), MIDDLE, theme.ansi[2]));
        wrong.extend(look.wrong("an empty cell", (30, 8), MIDDLE, theme.background));
        wrong.extend(look.wrong("a selected cell", (0, 3), CORNER, selected));
        wrong.extend(look.wrong("its last one", (5, 3), CORNER, selected));
        wrong.extend(look.wrong("the one after it", (6, 3), CORNER, theme.background));
        wrong.extend(look.wrong("the cursor", (0, 4), MIDDLE, theme.cursor));
        let mut inked = |what: &str, seen: usize, least: usize| {
            if seen < least {
                wrong.push(format!("{what}: {seen} points of ink and not {least}"));
            }
        };
        inked("plain letters", look.count((5, 0), 5, bright), 40);
        for column in 0..4 {
            let half = look.count((column, 1), 1, bright);
            inked("half a wide character", half, 8);
        }
        inked("a colour emoji", look.count((0, 2), 2, yellow), 30);
        wrong
    });
}

#[test]
fn a_frame_the_system_holds_back_wakes_nobody_until_the_view_is_seen() {
    let row = "a_frame_the_system_holds_back_wakes_nobody_until_the_view_is_seen";
    let Some(stage) = Stage::set(row, &[System::Sway]) else {
        return;
    };
    let desk = open(&stage);
    swaymsg(&["workspace", "2"]);
    desk.rest();
    fills(&desk, 1);
    let held = || desk.ask(|state| state.pane.dirty);
    pump_until("frame the compositor does not take", || {
        if !held() {
            fills(&desk, 1);
        }
        run_for(Duration::from_millis(40));
        held()
    });
    desk.with(|state| (state.frames.clear(), state.wakes = 0));
    for _ in 0..50 {
        fills(&desk, 2);
    }
    let waits = desk.ask(|state| {
        let view = state.view.as_ref().expect("a view");
        view.canvas.clock.pace.borrow().wait()
    });
    assert_eq!(waits, Some(Wait::Taken), "the view waits by itself");
    run_for(Duration::from_secs(2));
    fills(&desk, 3);
    let (frames, wakes) = desk.counts();
    eprintln!("{row}: {frames} frames and {wakes} wakes in 2 s on a workspace nobody sees");
    assert_eq!((frames, wakes), (0, 0), "nobody sees a frame");
    swaymsg(&["workspace", "1"]);
    desk.drawn();
    looks(&stage, &desk, ROOM, "back", |look| {
        block(look, Theme::default().ansi[3])
    });
}

/// Runs GTK's loop until a condition holds and has nothing of the row wake it meanwhile, so that
/// only what the view waits for can. Inputs: what is awaited and the condition.
fn woken_until(what: &str, done: impl Fn() -> bool) {
    let late = Rc::new(Cell::new(false));
    let over = Rc::clone(&late);
    let end = glib::timeout_add_local_once(Duration::from_secs(5), move || over.set(true));
    while !done() {
        assert!(!late.get(), "nothing woke the loop for {what}");
        gtk::main_iteration_do(true);
    }
    end.remove();
}

#[test]
fn a_view_on_screen_is_drawn_while_the_clock_of_its_page_stands_still() {
    let row = "a_view_on_screen_is_drawn_while_the_clock_of_its_page_stands_still";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let desk = open(&stage);
    desk.rest();
    let over = stage.window.window().expect("a window on screen");
    let over: *mut gdk::ffi::GdkWindow = over.to_glib_none().0;
    // SAFETY: the window is on screen and GTK's own, which lives on, and it is let go below.
    unsafe { gdk::ffi::gdk_window_freeze_toplevel_updates_libgtk_only(over) };
    let ticks = Rc::new(Cell::new(0));
    let count = Rc::clone(&ticks);
    let page: &gtk::Widget = stage.page.upcast_ref();
    let counted = page.add_tick_callback(move |_, _| {
        count.set(count.get() + 1);
        ControlFlow::Continue
    });
    let mut slowest = Duration::ZERO;
    for turn in 0..20 {
        let asked = Instant::now();
        fills(&desk, 1 + turn % 2);
        fills(&desk, 3);
        woken_until("the newest output drawn", || {
            desk.ask(|state| !state.pane.dirty)
        });
        slowest = slowest.max(asked.elapsed());
    }
    eprintln!("{row}: of two outputs the newest drawn {slowest:?} after it was asked for at most");
    assert!(slowest < Duration::from_secs(1), "{slowest:?}");
    looks(&stage, &desk, ROOM, "still", |look| {
        block(look, Theme::default().ansi[3])
    });
    desk.rest();
    desk.ask(|state| {
        let view = state.view.as_ref().expect("a view");
        view.canvas.clock.pace(Pace::owed);
    });
    pump_until("a frame the view owes", || desk.counts().0 == 1);
    assert_eq!(ticks.get(), 0, "the page's clock stood still");
    // SAFETY: as above, and the window was stopped once.
    unsafe { gdk::ffi::gdk_window_thaw_toplevel_updates_libgtk_only(over) };
    pump_until("tick of a clock that goes on", || ticks.get() > 0);
    counted.remove();
}

/// What a row that waits for a copy saw by now: the events the view told, who has the window's
/// keyboard and what the pane answers a copy.
fn seen(stage: &Stage, desk: &Desk) -> String {
    let window = (
        stage.window.has_toplevel_focus(),
        stage.window.focused_widget(),
    );
    desk.ask(|state| {
        format!(
            "events heard {:?}, copies {:?}, window has the keyboard and its focused widget \
             {window:?}, the pane answers {:?}",
            state.heard,
            state.copies,
            state.pane.copy(false)
        )
    })
}

/// Presses the copy key and waits for the view to ask for the copy, then for another app to paste
/// the text from the clipboard. Inputs: the row, the stage, the desk and the text.
fn copies(row: &str, stage: &Stage, desk: &Desk, text: &str) {
    let before = desk.ask(|state| state.copies.len());
    let asked = Instant::now();
    press(stage.system, &["ctrl", "shift"], "c");
    let told = || desk.ask(|state| state.copies.len() > before);
    let late = Instant::now() + STEP_WAIT / 2;
    pump_until("copy, or the end of the wait for it", || {
        told() || Instant::now() >= late
    });
    assert!(
        told(),
        "no copy of {text:?} was asked for: {}",
        seen(stage, desk)
    );
    let came = asked.elapsed();
    let took = desk.ask(|state| state.copies[before].clone());
    assert_eq!(
        took,
        (Ok(text.to_owned()), true),
        "what the pane answered and whether the board took it: {}",
        seen(stage, desk)
    );
    let late = Instant::now() + STEP_WAIT / 2;
    loop {
        let found = held(stage.system, Board::Clipboard);
        if found.as_deref() == Some(text) {
            break;
        }
        assert!(
            Instant::now() < late,
            "the view copied {text:?} and another app pastes {found:?}: {}",
            seen(stage, desk)
        );
        run_for(Duration::from_millis(50));
    }
    eprintln!(
        "{row}: {text:?} copied {came:?} and pasted by another app {:?} after it was asked for",
        asked.elapsed()
    );
}

#[test]
fn a_copy_takes_the_text_as_the_last_frame_showed_it() {
    let row = "a_copy_takes_the_text_as_the_last_frame_showed_it";
    let Some(stage) = Stage::set(row, &[System::X11, System::Sway]) else {
        return;
    };
    let clip = Clip::over(Desktop);
    let desk = Desk::open_over(&stage, style(false), ROOM, clip).expect("a view");
    desk.drawn();
    if stage.system == System::X11 {
        Hands::new().focus(&stage.window);
    }
    desk.with(|state| state.view.as_ref().expect("a view").focus());
    desk.prints(b"first words");
    desk.drawn();
    desk.with(|state| {
        let word = Input::Press {
            cell: (1, 0),
            option: false,
            clicks: 2,
        };
        assert_eq!(state.pane.apply(word), Action::Local);
    });
    desk.drawn();
    copies(row, &stage, &desk, "first");
    let copied = desk.with(|state| {
        assert!(state.pane.on_output(b"\rother"));
        state.pane.copy(false)
    });
    assert_eq!(
        copied.as_deref(),
        Ok("first"),
        "no frame shows the new text"
    );
    desk.drawn();
    copies(row, &stage, &desk, "other");
}

#[test]
fn a_view_that_shows_nothing_draws_nothing_and_wakes_nobody() {
    let row = "a_view_that_shows_nothing_draws_nothing_and_wakes_nobody";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let desk = open(&stage);
    let none = [0.0; 4];
    for (step, css, covered) in [("covered", ROOM, true), ("no-room", none, false)] {
        fills(&desk, 1);
        desk.place(css, covered);
        desk.with(|state| (state.frames.clear(), state.wakes = 0));
        for _ in 0..20 {
            fills(&desk, 2);
        }
        run_for(QUIET);
        assert_eq!(desk.counts(), (0, 0), "{step}");
        desk.place(ROOM, false);
        looks(&stage, &desk, ROOM, step, |look| {
            block(look, Theme::default().ansi[2])
        });
    }
    stage.window.hide();
    desk.with(|state| (state.frames.clear(), state.wakes = 0));
    fills(&desk, 3);
    desk.place(ROOM, false);
    run_for(QUIET);
    assert_eq!(desk.counts(), (0, 0), "a hidden window");
    assert_eq!(desk.ask(|state| state.ended), None, "it is only hidden");
    stage.window.show();
    looks(&stage, &desk, ROOM, "window-back", |look| {
        block(look, Theme::default().ansi[3])
    });
}

#[test]
fn a_view_asked_for_the_keyboard_before_it_shows_has_it_then() {
    let row = "a_view_asked_for_the_keyboard_before_it_shows_has_it_then";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let page: &gtk::Widget = stage.page.upcast_ref();
    page.set_can_focus(true);
    page.grab_focus();
    let on_page = || stage.window.focused_widget().as_ref() == Some(page);
    let desk = Desk::open(&stage, style(false), [0.0; 4]).expect("a view");
    let view = |ask: fn(&View)| desk.with(|state| ask(state.view.as_ref().expect("a view")));
    view(View::focus);
    assert!(on_page(), "a hidden view takes no keys");
    desk.place(ROOM, false);
    assert!(
        !on_page(),
        "a view that shows has the keyboard it was given"
    );
    desk.with(|state| assert!(state.clip.write("kept")));
    view(View::paste);
    pump_until("text of the page's Paste command", || {
        desk.ask(|state| state.typed.0 == b"kept")
    });
    desk.place(ROOM, true);
    assert!(on_page(), "a covered view gives it back");
    view(View::focus);
    view(View::blur);
    desk.place(ROOM, false);
    assert!(on_page(), "the page asked for it back meanwhile");
    desk.place(ROOM, true);
    view(View::focus);
    page.event(&made(page, gdk::EventType::ButtonPress, (5.0, 5.0), 1));
    desk.place(ROOM, false);
    assert!(on_page(), "the owner went on to the page meanwhile");
}

/// Types one letter into the window of a row, as its owner does. Inputs: the stage and what
/// says the letter came.
fn types(stage: &Stage, came: impl Fn() -> bool) {
    press(stage.system, &[], "a");
    pump_until("typed letter", came);
}

#[test]
fn a_key_in_the_page_ends_a_wish_for_the_keyboard() {
    let row = "a_key_in_the_page_ends_a_wish_for_the_keyboard";
    let Some(stage) = Stage::set(row, &[System::X11, System::Sway]) else {
        return;
    };
    if stage.system == System::X11 {
        Hands::new().focus(&stage.window);
    }
    let page: &gtk::Widget = stage.page.upcast_ref();
    page.set_can_focus(true);
    page.grab_focus();
    let keys = Rc::new(Cell::new(0));
    let count = Rc::clone(&keys);
    page.connect_key_press_event(move |_, _| {
        count.set(count.get() + 1);
        glib::Propagation::Proceed
    });
    let desk = Desk::open(&stage, style(false), [0.0; 4]).expect("a view");
    desk.with(|state| state.view.as_ref().expect("a view").focus());
    types(&stage, || keys.get() > 0);
    desk.place(ROOM, false);
    assert_eq!(
        stage.window.focused_widget().as_ref(),
        Some(page),
        "the owner went on typing in the page"
    );
    assert_eq!(desk.ask(|state| state.typed.0.clone()), b"");
}

#[test]
fn a_press_in_another_terminal_ends_a_wish_for_the_keyboard() {
    let row = "a_press_in_another_terminal_ends_a_wish_for_the_keyboard";
    let Some(stage) = Stage::set(row, &[System::X11, System::Sway]) else {
        return;
    };
    if stage.system == System::X11 {
        Hands::new().focus(&stage.window);
    }
    let page: &gtk::Widget = stage.page.upcast_ref();
    let first = open(&stage);
    let later = Desk::open(&stage, style(false), [0.0; 4]).expect("a second view");
    let ask = |desk: &Desk, ask: fn(&View)| {
        desk.with(|state| ask(state.view.as_ref().expect("a view")));
    };
    ask(&first, View::focus);
    ask(&later, View::focus);
    let inside = (ROOM[0] + 20.0, ROOM[1] + 20.0);
    for kind in [gdk::EventType::ButtonPress, gdk::EventType::ButtonRelease] {
        page.event(&made(page, kind, inside, 1));
    }
    let below = [ROOM[0], ROOM[1] + ROOM[3] + 20.0, ROOM[2], 200.0];
    later.place(below, false);
    later.drawn();
    types(&stage, || {
        [&first, &later]
            .iter()
            .any(|desk| desk.ask(|state| !state.typed.0.is_empty()))
    });
    assert_eq!(first.ask(|state| state.typed.0.clone()), b"a");
    assert_eq!(later.ask(|state| state.typed.0.clone()), b"");
    later.place(below, true);
    ask(&later, View::focus);
    ask(&first, View::blur);
    ask(&first, View::focus);
    later.place(below, false);
    later.drawn();
    first.with(|state| state.typed = (Vec::new(), None));
    types(&stage, || {
        [&first, &later]
            .iter()
            .any(|desk| desk.ask(|state| !state.typed.0.is_empty()))
    });
    assert_eq!(first.ask(|state| state.typed.0.clone()), b"a");
    assert_eq!(later.ask(|state| state.typed.0.clone()), b"");
}

/// Ends a view's page or its window before the view.
type Ends = fn(&Stage);

#[test]
fn a_view_goes_in_any_order_of_window_page_and_view() {
    let row = "a_view_goes_in_any_order_of_window_page_and_view";
    // SAFETY: nothing of the row uses a widget after this but through GTK, which refuses a
    // destroyed one.
    let page: Ends = |stage| unsafe { stage.page.destroy() };
    // SAFETY: as for the page.
    let window: Ends = |stage| unsafe { stage.window.destroy() };
    let orders: [(&[Ends], &[Ends]); 4] = [
        (&[], &[window]),
        (&[page], &[window]),
        (&[window], &[]),
        (&[page, window], &[]),
    ];
    for (first, last) in orders {
        let Some(stage) = Stage::set(row, &SCREENS) else {
            return;
        };
        let desk = open(&stage);
        let clock: Rc<Clock> = desk.ask(|state| {
            let view = state.view.as_ref().expect("a view");
            view.canvas.clock.pace(Pace::owed);
            Rc::clone(&view.canvas.clock)
        });
        assert!(clock.armed.borrow().is_some(), "it goes with a wait armed");
        for end in first {
            end(&stage);
            fills(&desk, 1);
            desk.place(ROOM, false);
            run_for(Duration::from_millis(100));
        }
        drop(desk.close());
        assert!(clock.armed.borrow().is_none());
        assert_eq!((Rc::weak_count(&clock), Rc::strong_count(&clock)), (0, 1));
        clock.pace(Pace::owed);
        assert!(
            clock.armed.borrow().is_none(),
            "nothing arms an ended clock"
        );
        desk.with(|state| state.wakes = 0);
        run_for(Duration::from_millis(200));
        assert_eq!(desk.counts().1, 0, "a view that is gone asks for nothing");
        last.iter().for_each(|end| end(&stage));
        run_for(Duration::from_millis(50));
    }
}

#[test]
fn a_host_may_drop_a_view_from_what_the_view_tells_it() {
    let row = "a_host_may_drop_a_view_from_what_the_view_tells_it";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let held: Rc<RefCell<Option<View>>> = Rc::default();
    let told = Rc::new(Cell::new(0));
    let (drops, count) = (Rc::clone(&held), Rc::clone(&told));
    let tell = move |_| {
        count.set(count.get() + 1);
        drop(drops.borrow_mut().take());
    };
    let mut shared = Shared::new(1.0, &style(false)).expect("a renderer");
    let page = stage.page.upcast_ref();
    let clip = Rc::new(Clip::new());
    let view = View::open(&stage.window, page, clip, tell, |_| Ok(&mut shared)).expect("a view");
    view.canvas.clock.pace(Pace::owed);
    *held.borrow_mut() = Some(view);
    pump_until("view dropped by its host", || held.borrow().is_none());
    run_for(Duration::from_millis(100));
    assert_eq!(told.get(), 1);
}

#[test]
fn a_computer_that_can_draw_nothing_is_told_so_as_a_view_opens() {
    let row = "a_computer_that_can_draw_nothing_is_told_so_as_a_view_opens";
    if !bare(&format!("linux::view::tests::{row}")) {
        return;
    }
    let stage = Stage::set(row, &SCREENS).expect("a display");
    let refused = Desk::open(&stage, style(false), ROOM).err();
    assert_eq!(refused, Some(UNAVAILABLE));
}

#[test]
fn at_rest_only_the_cursor_of_a_view_with_the_keyboard_is_drawn() {
    let row = "at_rest_only_the_cursor_of_a_view_with_the_keyboard_is_drawn";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let desk = Desk::open(&stage, style(true), ROOM).expect("a view");
    fills(&desk, 1);
    let rests = |what: &str, time: Duration| {
        desk.rest();
        run_for(time);
        let (frames, wakes) = desk.counts();
        eprintln!("{row}: {frames} frames and {wakes} wakes in {time:?} at rest, {what}");
        (frames, wakes)
    };
    let long = Duration::from_secs(5);
    assert_eq!(rests("the page has the keyboard", long), (0, 0));
    if stage.system != System::X11 {
        return;
    }
    Hands::new().focus(&stage.window);
    let view = |ask: fn(&View)| desk.with(|state| ask(state.view.as_ref().expect("a view")));
    view(View::focus);
    desk.drawn();
    desk.with(|state| (state.frames.clear(), state.wakes = 0));
    run_for(long);
    let (frames, wakes) = desk.counts();
    eprintln!("{row}: {frames} frames and {wakes} wakes in {long:?} with a cursor that blinks");
    assert!((6..=9).contains(&frames) && (6..=9).contains(&wakes));
    let lit = || desk.ask(|state| state.view.as_ref().is_some_and(View::lit));
    pump_until("dark half of the blink", || !lit());
    view(View::blur);
    assert!(lit(), "a view without the keyboard shows its cursor");
    let after = rests("the page has it again", Duration::from_secs(2));
    assert_eq!(after, (0, 0));
}

/// Takes a window off an X11 screen or puts it back there, as a window manager does to minimise
/// it. Inputs: the window and whether it goes.
fn minimise(window: &gtk::Window, gone: bool) {
    let hands = Hands::new();
    let over = window.window().expect("a window on screen");
    let over = over.downcast::<gdkx11::X11Window>().expect("an X11 window");
    let change = if gone {
        hands.xlib.XUnmapWindow
    } else {
        hands.xlib.XMapWindow
    };
    // SAFETY: the connection is open and the window is GTK's own, which lives on.
    unsafe {
        change(hands.raw(), over.xid());
        (hands.xlib.XFlush)(hands.raw());
    }
}

#[test]
fn a_minimised_window_draws_nothing_and_is_drawn_once_it_is_back() {
    let row = "a_minimised_window_draws_nothing_and_is_drawn_once_it_is_back";
    let Some(stage) = Stage::set(row, &[System::X11]) else {
        return;
    };
    let desk = Desk::open(&stage, style(true), ROOM).expect("a view");
    let minimised = || {
        desk.ask(|state| {
            let view = state.view.as_ref().expect("a view");
            view.canvas.minimised.get()
        })
    };
    Hands::new().focus(&stage.window);
    desk.with(|state| state.view.as_ref().expect("a view").focus());
    desk.drawn();
    minimise(&stage.window, true);
    pump_until("news of a minimised window", minimised);
    desk.with(|state| (state.frames.clear(), state.wakes = 0));
    for _ in 0..20 {
        fills(&desk, 2);
    }
    run_for(Duration::from_millis(1_500));
    assert_eq!(desk.counts(), (0, 0), "output and blink with nobody to see");
    desk.place(ROOM, false);
    run_for(QUIET);
    assert_eq!(desk.counts(), (0, 0), "its page lays it out meanwhile");
    minimise(&stage.window, false);
    pump_until("news of a window that is back", || !minimised());
    looks(&stage, &desk, ROOM, "back", |look| {
        block(look, Theme::default().ansi[2])
    });
}

#[test]
fn a_new_size_reaches_the_program_once_and_is_drawn_at_once() {
    let row = "a_new_size_reaches_the_program_once_and_is_drawn_at_once";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let desk = Desk::open(&stage, style(false), [0.0; 4]).expect("a view with no room yet");
    assert!(desk.ask(|state| state.sizes.is_empty()), "no size yet");
    desk.place(ROOM, false);
    let first = desk.ask(|state| state.sizes.clone());
    assert_eq!(first.len(), 1);
    fills(&desk, 1);
    let larger = [40.0, 30.0, 560.0, 340.0];
    let paper = Theme::default().background;
    for (step, css) in [("larger", larger), ("smaller", ROOM)] {
        desk.rest();
        desk.with(|state| state.sizes.clear());
        let asked = Instant::now();
        for _ in 0..5 {
            desk.place(css, false);
        }
        pump_until("frame of the new size", || desk.counts().0 > 0);
        let (handed, drew) = desk.ask(|state| state.frames[0]);
        let took = handed - asked;
        let laid = took.saturating_sub(drew);
        eprintln!(
            "{row}: {step} drawn {took:?} after it was asked for: {laid:?} to lay it out and \
             {drew:?} to draw it, with no wait between"
        );
        desk.drawn();
        let told = desk.ask(|state| state.sizes.clone());
        assert_eq!(told.len(), 1, "{step}: the program was told {told:?}");
        looks(&stage, &desk, css, step, |look| {
            let last = (usize::from(told[0].0) - 1, usize::from(told[0].1) - 1);
            let mut wrong = block(look, Theme::default().ansi[1]);
            wrong.extend(look.wrong("its last cell", last, MIDDLE, paper));
            wrong
        });
        desk.place([css[0], css[1], 0.0, 0.0], false);
        desk.place([0.0; 4], true);
        run_for(Duration::from_millis(100));
        desk.place(css, false);
        let told = desk.ask(|state| state.sizes.len());
        assert_eq!(
            told, 1,
            "{step}: no room is no size, and the old one is not new"
        );
    }
    let none = desk.ask(|state| {
        let view = state.view.as_ref().expect("a view");
        view.place(Some([0.0, 0.0, f64::NAN, 9.0]))
    });
    assert_eq!(none, Err("native_terminal_rect_invalid"));
    assert!(!desk.ask(|state| state.view.as_ref().is_some_and(View::shown)));
}

#[test]
fn a_new_scale_or_monitor_has_the_text_drawn_again() {
    let row = "a_new_scale_or_monitor_has_the_text_drawn_again";
    let Some(mut stage) = Stage::set(row, &[System::X11, System::Sway]) else {
        return;
    };
    let desk = open(&stage);
    fills(&desk, 1);
    let drawn = |stage: &Stage, key: u32, step: &str| {
        pump_until(step, || {
            desk.ask(|state| {
                let view = state.view.as_ref().expect("a view");
                view.key() == key && state.shared.contains_key(&key) && !state.pane.dirty
            })
        });
        looks(stage, &desk, ROOM, step, |look| {
            block(look, Theme::default().ansi[1])
        });
    };
    if stage.system == System::X11 {
        for (scale, step) in [(2, "twice"), (1, "once")] {
            rescale_x11(scale);
            drawn(&stage, scale.unsigned_abs() * 100, step);
        }
        return;
    }
    swaymsg(&["output", "HEADLESS-1", "scale", "2"]);
    drawn(&stage, 200, "twice");
    swaymsg(&["create_output"]);
    let other = ["output", "HEADLESS-2", "resolution", "1280x800", "scale"];
    swaymsg(&[other.as_slice(), &["1"]].concat());
    swaymsg(&["move", "container", "to", "output", "HEADLESS-2"]);
    stage.output = "HEADLESS-2";
    drawn(&stage, 100, "other-screen");
}

#[test]
fn a_lost_gpu_ends_its_view_in_plain_words_and_the_next_one_draws() {
    let row = "a_lost_gpu_ends_its_view_in_plain_words_and_the_next_one_draws";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let desk = open(&stage);
    desk.ask(|state| state.shared.values().for_each(Shared::trial_lose));
    fills(&desk, 1);
    pump_until("end of the view", || {
        desk.ask(|state| state.ended == Some(GPU_FAULT))
    });
    desk.view(&stage).expect("a view on a new device");
    fills(&desk, 2);
    looks(&stage, &desk, ROOM, "next", |look| {
        block(look, Theme::default().ansi[2])
    });
}

#[test]
fn a_frame_is_drawn_after_a_draw_that_panicked() {
    let row = "a_frame_is_drawn_after_a_draw_that_panicked";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let desk = open(&stage);
    fills(&desk, 1);
    desk.drawn();
    desk.with(|state| {
        let view = state.view.as_ref().expect("a view");
        pump_until("a view to draw", || view.ready());
        let term = state.pane.term().expect("an attached pane");
        let mut frame = screen::frame(term, &state.style.theme, view.lit(), None);
        frame.keys.pop().expect("a row's key");
        let shared = state.shared.get_mut(&view.key()).expect("a renderer");
        let broke = catch_unwind(AssertUnwindSafe(|| view.paint(shared, &frame)));
        assert!(broke.is_err(), "a frame with a row short of its key");
    });
    fills(&desk, 2);
    looks(&stage, &desk, ROOM, "after-panic", |look| {
        block(look, Theme::default().ansi[2])
    });
}

/// The most frames a screen takes in a time. A sway with no screen of its own ends each frame
/// after whole milliseconds, 16 at 60 Hz, and so takes some more than its rate says. Inputs: the
/// stage and the time.
fn most_frames(stage: &Stage, time: Duration) -> usize {
    let over = stage.window.window().expect("a window on screen");
    let monitor = over.display().monitor_at_window(&over);
    let rate = monitor.map_or(0, |monitor| monitor.refresh_rate());
    let mut frame = 1_000_000.0 / f64::from(rate.max(60_000));
    if stage.system == System::Sway {
        frame = frame.floor();
    }
    (time.as_secs_f64() * 1_000.0 / frame).ceil() as usize + 2
}

#[test]
fn keys_come_through_a_flood_of_output_drawn_at_most_once_a_frame() {
    let row = "keys_come_through_a_flood_of_output_drawn_at_most_once_a_frame";
    let Some(stage) = Stage::set(row, &[System::X11, System::Sway]) else {
        return;
    };
    let desk = open(&stage);
    let hands = (stage.system == System::X11).then(Hands::new);
    if let Some(hands) = &hands {
        hands.focus(&stage.window);
    }
    let bare = std::env::var_os("NATIVE_TERMINAL_BARE").is_some();
    let _plugged = (!bare).then(|| Plugged::into(&stage));
    desk.with(|state| state.view.as_ref().expect("a view").focus());
    let wait = hands.as_ref().map_or(TOOL_WAIT, |_| Duration::ZERO);
    let key = || {
        desk.with(|state| state.typed = (Vec::new(), None));
        let asked = Instant::now();
        super::super::signals::trace("PRESS");
        match &hands {
            Some(hands) => hands.tap(&[], hands.code("a")),
            None => press(stage.system, &[], "a"),
        }
        let late = Instant::now() + Duration::from_secs(8);
        pump_until("key or the end of the wait", || {
            desk.ask(|state| state.typed.0 == b"a") || Instant::now() >= late
        });
        let typed = desk.ask(|state| state.typed.0.clone());
        let slow = desk.ask(|state| state.frames.iter().map(|frame| frame.1).max());
        super::super::signals::trace(&format!("TYPED {typed:?} slowest draw {slow:?}"));
        assert_eq!(typed, b"a", "no key");
        let came = desk.ask(|state| state.typed.1).expect("a key that came");
        run_for(Duration::from_millis(100));
        (came - asked).saturating_sub(wait)
    };
    let quiet = [key(), key(), key()];
    desk.rest();
    let turns = Rc::new(Cell::new(0_u32));
    let (count, printed) = (Rc::clone(&turns), Rc::clone(&desk));
    let line = b"a line of a program that says more than anyone reads\r\n".repeat(300);
    let started = Instant::now();
    let flood = glib::idle_add_local_full(Priority::DEFAULT, move || {
        printed.prints(&line);
        count.set(count.get() + 1);
        ControlFlow::Continue
    });
    let flooded: Vec<Duration> = (0..10).map(|_| key()).collect();
    let lasted = started.elapsed();
    flood.remove();
    let (frames, _) = desk.counts();
    let held = desk.ask(|state| state.frames.iter().map(|frame| frame.1).max());
    let most = most_frames(&stage, lasted);
    eprintln!(
        "{row}: {frames} frames, at most {most}, for {} turns of output in {lasted:?}, the \
         slowest to draw {held:?}",
        turns.get()
    );
    eprintln!("{row}: turns of output and a key: {quiet:?} before them, {flooded:?} among them");
    assert!(frames <= most, "{frames} frames and not {most}");
    assert!(frames >= 5, "a flood is drawn while it goes on");
    let slowest = flooded.iter().max().expect("some keys");
    assert!(
        *slowest < Duration::from_millis(500),
        "a key took {slowest:?}"
    );
    fills(&desk, 2);
    looks(&stage, &desk, ROOM, "after", |look| {
        block(look, Theme::default().ansi[2])
    });
}

/// Runs GTK's loop with no rest of its own until a condition holds, so that a row may time it.
/// Inputs: what is awaited and the condition. Output: the moment it held.
fn spin_until(what: &str, mut done: impl FnMut() -> bool) -> Instant {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < STEP_WAIT, "no {what}");
        gtk::main_iteration_do(false);
    }
    Instant::now()
}

/// Whether the system took the newest frame: X11's screen shows its colour, and a Wayland
/// compositor said so. Inputs: the stage, the desk and the colour of its first cell.
fn taken(stage: &Stage, desk: &Desk, color: Rgb) -> bool {
    if stage.system == System::X11 {
        let root = gdk::Screen::default().and_then(|screen| screen.root_window());
        let root = root.expect("a root window");
        let (wide, high) = desk.cell();
        let at = (ROOM[0] + wide / 2.0, ROOM[1] + high / 2.0);
        let point = root
            .pixbuf(at.0 as i32, at.1 as i32, 1, 1)
            .expect("a point");
        return near(color, pixel(&point, 1.0, (0, 0)));
    }
    desk.ask(|state| {
        let child = &state.view.as_ref().expect("a view").canvas.child;
        child.changed();
        child.ready()
    })
}

/// Times outputs of a view at rest, from the program's bytes to the frame handed to the system
/// and to the system showing or taking it. Inputs: the stage, the desk and the words the times are
/// printed with. Output: the middle one of the latter.
fn time(stage: &Stage, desk: &Desk, load: &str) -> Duration {
    let mut handed = Vec::new();
    let mut seen = Vec::new();
    for turn in 0..40 {
        let color = 1 + turn % 2;
        desk.rest();
        let asked = Instant::now();
        fills(desk, color);
        let drawn = || desk.ask(|state| state.frames.len()) > 0;
        spin_until("frame", drawn);
        handed.push(desk.ask(|state| state.frames[0].0) - asked);
        let color = Theme::default().ansi[color];
        seen.push(spin_until("picture", || taken(stage, desk, color)) - asked);
    }
    let end = if stage.system == System::X11 {
        "on the screen"
    } else {
        "taken by the compositor"
    };
    for (what, times) in [("handed over", &mut handed), (end, &mut seen)] {
        times.sort_unstable();
        eprintln!(
            "{}: {:?}, {load}: output {what} after {:?}, 95 of 100 within {:?}, longest {:?}",
            stage.row, stage.system, times[20], times[37], times[39]
        );
    }
    seen[20]
}

#[test]
fn output_is_a_picture_soon_on_a_quiet_and_on_a_busy_computer() {
    let row = "output_is_a_picture_soon_on_a_quiet_and_on_a_busy_computer";
    let Some(stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let desk = open(&stage);
    let quiet = time(&stage, &desk, "quiet");
    let over = Arc::new(AtomicBool::new(false));
    let cores = std::thread::available_parallelism().map_or(2, usize::from);
    let busy: Vec<_> = (0..cores)
        .map(|_| {
            let over = Arc::clone(&over);
            std::thread::spawn(move || {
                while !over.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            })
        })
        .collect();
    let loaded = time(&stage, &desk, &format!("all {cores} processors busy"));
    over.store(true, Ordering::Relaxed);
    for thread in busy {
        thread.join().expect("a thread that only spins");
    }
    assert!(quiet < Duration::from_millis(100), "{quiet:?} when quiet");
    assert!(loaded < Duration::from_secs(1), "{loaded:?} when busy");
}
