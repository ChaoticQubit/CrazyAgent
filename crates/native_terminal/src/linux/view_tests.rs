use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use alacritty_terminal::vte::ansi::Rgb;
use gtk::prelude::*;

use super::super::clip::Clip;
use super::super::rows::{Desk, Look, ROOM, looks, style};
use super::super::surface_tests::{SCREENS, Stage, System, bare, pump_until, run_for, swaymsg};
use super::{Clock, Pace, UNAVAILABLE, View};
use crate::pane::{Action, Input};
use crate::render::Shared;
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

/// Prints a screen whose first cells are a block of one of the theme's colours.
fn fills(desk: &Desk, color: usize) {
    desk.prints(format!("\x1b[H\x1b[2J\x1b[3{color}m██\x1b[0m").as_bytes());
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
fn a_frame_the_system_holds_back_costs_one_tick_at_a_time() {
    let row = "a_frame_the_system_holds_back_costs_one_tick_at_a_time";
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
    let armed = desk.ask(|state| {
        let view = state.view.as_ref().expect("a view");
        view.clock.armed.borrow().is_some()
    });
    assert!(armed, "the view asks again by itself");
    run_for(Duration::from_secs(2));
    let (frames, wakes) = desk.counts();
    eprintln!("{row}: {frames} frames and {wakes} wakes in 2 s on a workspace nobody sees");
    assert_eq!(frames, 0, "nobody sees a frame");
    assert!((4..=24).contains(&wakes), "{wakes} wakes in 2 s");
    swaymsg(&["workspace", "1"]);
    looks(&stage, &desk, ROOM, "back", |look| {
        block(look, Theme::default().ansi[2])
    });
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
            view.clock.pace(Pace::owed);
            Rc::clone(&view.clock)
        });
        assert!(clock.armed.borrow().is_some(), "it goes with a tick armed");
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
    view.clock.pace(Pace::owed);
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
