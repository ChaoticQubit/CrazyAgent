use std::rc::Rc;

use super::super::event::ViewEvent;
use super::super::mouse::{Limits, Mouse, Notch};
use super::place::Rect;

/// The lines one wheel notch scrolls, Windows' own default; GTK has no setting for it.
const NOTCH: Notch = Notch::Lines(3);

/// The wheel steps of one notch, as the shared wheel state counts them.
const NOTCH_STEPS: f64 = 120.0;

/// The most boards one view waits for at a time.
const ASKS_MAX: usize = 16;

/// The pointer's left, middle and right buttons as GDK numbers them.
pub const LEFT: u32 = 1;
pub const MIDDLE: u32 = 2;
pub const RIGHT: u32 = 3;

/// One pointer event on the page: where, in the page's logical pixels, when, in the server's
/// milliseconds, and whether Shift is held.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct At {
    pub point: (f64, f64),
    pub time_ms: u32,
    pub shift: bool,
}

/// Where a pointer event goes: on to the page, to the view with nothing to tell, to the view's
/// host, or to the view that takes the keyboard first and then tells its host or pastes the
/// primary selection.
#[derive(Debug, PartialEq)]
pub enum Route {
    Page,
    Held,
    Tell(ViewEvent),
    Press(ViewEvent),
    Paste,
}

/// The right of one question to a board to have its answer typed, until the view loses the
/// keyboard or its place.
#[derive(Debug)]
pub struct Ticket {
    turn: u64,
    _open: Rc<()>,
}

/// What one view may take of its window's input: its box on the page and whether it shows,
/// whether it has the keyboard and its window too, the press it holds and the questions it waits
/// for.
#[derive(Debug)]
pub struct Seat {
    rect: Option<Rect>,
    shown: bool,
    keyboard: bool,
    window: bool,
    pressing: Option<u32>,
    mouse: Mouse,
    turn: u64,
    open: Rc<()>,
}

impl Seat {
    /// A hidden view with no place and no keyboard. Input: whether its window has the keyboard.
    /// Output: the seat.
    pub fn new(window: bool) -> Seat {
        Seat {
            rect: None,
            shown: false,
            keyboard: false,
            window,
            pressing: None,
            mouse: Mouse::default(),
            turn: 0,
            open: Rc::new(()),
        }
    }

    /// The view's box while it takes input. Output: the box, or none.
    fn area(&self) -> Option<Rect> {
        self.rect.filter(|_| self.shown)
    }

    /// Whether the view takes input at all: it shows and has a place. Output: the answer.
    pub fn open(&self) -> bool {
        self.area().is_some()
    }

    /// Whether the view has its window's keyboard, whoever has the window's. Output: the answer.
    pub fn keyboard(&self) -> bool {
        self.keyboard
    }

    /// Whether keys go to the view. Output: the answer.
    pub fn active(&self) -> bool {
        self.keyboard && self.window
    }

    /// Makes a change; a view that stops showing lets go of the keyboard, and one that loses
    /// its keys or its place answers no earlier question. Input: the change. Output: whether
    /// keys go to the view now, when that changed.
    fn change(&mut self, change: impl FnOnce(&mut Seat)) -> Option<bool> {
        let (active, open, keyboard) = (self.active(), self.open(), self.keyboard);
        change(self);
        self.keyboard &= self.open();
        let left = keyboard && !self.keyboard;
        let lost = left || (active && !self.active()) || (open && !self.open());
        if lost {
            self.turn += 1;
            self.open = Rc::new(());
        }
        assert!(self.open() || !self.active(), "no keys to a hidden view");
        (active != self.active()).then_some(self.active())
    }

    /// Gives the view the keyboard, which a hidden one does not take, or takes it. Input: which.
    /// Output: as `change`.
    pub fn give(&mut self, keyboard: bool) -> Option<bool> {
        self.change(|seat| seat.keyboard = keyboard)
    }

    /// Notes whether the window has the keyboard. Input: whether it has. Output: as `change`.
    pub fn window(&mut self, keyboard: bool) -> Option<bool> {
        self.change(|seat| seat.window = keyboard)
    }

    /// Moves the view. Input: its box in the page, or none for no place. Output: as `change`.
    pub fn place(&mut self, rect: Option<Rect>) -> Option<bool> {
        self.change(|seat| seat.rect = rect)
    }

    /// Shows or hides the view. Input: which. Output: as `change`.
    pub fn show(&mut self, shown: bool) -> Option<bool> {
        self.change(|seat| seat.shown = shown)
    }

    /// The release of a drag that ends with no button going up, as the view hid or another
    /// window took the pointer. The press is the view's no more. Output: the release, if a drag
    /// was on.
    pub fn lost(&mut self) -> Option<ViewEvent> {
        self.pressing = None;
        self.mouse.lost()
    }

    /// A ticket for one question to a board. Output: the ticket, or none for a view that takes
    /// no input or waits for `ASKS_MAX` answers already.
    pub fn ticket(&self) -> Option<Ticket> {
        let room = Rc::strong_count(&self.open) <= ASKS_MAX;
        (self.open() && room).then(|| Ticket {
            turn: self.turn,
            _open: Rc::clone(&self.open),
        })
    }

    /// Whether an answer may still be typed. Input: its question's ticket, used up. Output: the
    /// answer.
    pub fn lands(&self, ticket: Ticket) -> bool {
        self.open() && ticket.turn == self.turn
    }

    /// A point of the page in the view's own, held to the box unless a press is. Input: the
    /// point. Output: the point, or none outside.
    fn inside(&self, point: (f64, f64)) -> Option<(f64, f64)> {
        let rect = self.area()?;
        let own = own(rect, point);
        let fits = (0.0..f64::from(rect.w)).contains(&own.0);
        (fits && (0.0..f64::from(rect.h)).contains(&own.1)).then_some(own)
    }

    /// A button going down. One in the view's box is the view's until it goes up, wherever the
    /// pointer goes, unless the page holds another. Inputs: the button, where, whether another
    /// button is down and the double-click limits. Output: the route.
    pub fn press(&mut self, button: u32, at: At, others: bool, limits: Limits) -> Route {
        if self.pressing.is_some() {
            return Route::Held;
        }
        let Some(point) = self.inside(at.point).filter(|_| !others) else {
            return Route::Page;
        };
        self.pressing = Some(button);
        if button != LEFT {
            self.mouse.right();
        }
        match button {
            LEFT => {
                let px = (at.point.0.round() as i32, at.point.1.round() as i32);
                let press = self.mouse.press(at.time_ms, px, point, at.shift, limits);
                Route::Press(press)
            }
            MIDDLE => Route::Paste,
            RIGHT => Route::Tell(ViewEvent::Menu { point }),
            _ => Route::Held,
        }
    }

    /// GDK's own double and triple presses, which follow presses that were counted. Output: the
    /// route.
    pub fn repeat(&self) -> Route {
        match self.pressing {
            Some(_) => Route::Held,
            None => Route::Page,
        }
    }

    /// The pointer moving. Input: where. Output: the route.
    pub fn moved(&mut self, at: At) -> Route {
        let Some((rect, _)) = self.area().zip(self.pressing) else {
            return Route::Page;
        };
        let moved = self.mouse.moved(own(rect, at.point), at.shift);
        moved.map_or(Route::Held, Route::Tell)
    }

    /// A button going up. Inputs: the button and where. Output: the route.
    pub fn release(&mut self, button: u32, at: At) -> Route {
        let Some((rect, pressing)) = self.area().zip(self.pressing) else {
            return Route::Page;
        };
        if pressing != button {
            return Route::Held;
        }
        self.pressing = None;
        let released = self.mouse.release(own(rect, at.point), at.shift);
        released.map_or(Route::Held, Route::Tell)
    }

    /// The wheel or two fingers over the view, whoever has the keyboard. Inputs: where and how
    /// far in GDK's units, a notch each and down positive. Output: the route, with whole lines
    /// only, the rest kept for the next one.
    pub fn scroll(&mut self, at: At, down: f64) -> Route {
        let Some(point) = self.inside(at.point) else {
            return Route::Page;
        };
        let most = f64::from(i16::MAX);
        let steps = (-down * NOTCH_STEPS).round().clamp(-most, most) as i16;
        if steps == 0 {
            return Route::Held;
        }
        let wheel = self.mouse.wheel(steps, NOTCH, 0, point);
        wheel.map_or(Route::Held, Route::Tell)
    }
}

fn own(rect: Rect, point: (f64, f64)) -> (f64, f64) {
    (point.0 - f64::from(rect.x), point.1 - f64::from(rect.y))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::MouseKind;

    const BOX: Rect = Rect {
        x: 100,
        y: 80,
        w: 200,
        h: 120,
    };

    const LIMITS: Limits = Limits {
        time_ms: 400,
        box_px: (10, 10),
    };

    fn at(x: f64, y: f64) -> At {
        At {
            point: (x, y),
            time_ms: 0,
            shift: false,
        }
    }

    fn seat() -> Seat {
        let mut seat = Seat::new(true);
        assert_eq!(seat.place(Some(BOX)), None);
        assert_eq!(seat.show(true), None);
        seat
    }

    fn mouse(kind: MouseKind, point: (f64, f64), option: bool, clicks: u8) -> ViewEvent {
        ViewEvent::Mouse {
            kind,
            point,
            option,
            clicks,
        }
    }

    fn lines(delta: f64) -> Route {
        Route::Tell(ViewEvent::Wheel {
            point: (10.0, 20.0),
            delta,
            precise: false,
        })
    }

    #[test]
    fn keys_go_to_a_shown_view_that_has_the_keyboard_in_a_window_that_has_it() {
        let mut seat = Seat::new(false);
        assert_eq!(seat.give(true), None, "a hidden view takes no keyboard");
        assert!(!seat.keyboard());
        assert_eq!(seat.place(Some(BOX)), None);
        assert_eq!(seat.show(true), None);
        assert_eq!(seat.give(true), None);
        assert!(seat.keyboard() && !seat.active());
        assert_eq!(seat.window(true), Some(true));
        assert_eq!(seat.window(true), None, "no change is told twice");
        assert_eq!(seat.window(false), Some(false));
        assert!(
            seat.keyboard(),
            "a window that comes back has its view back"
        );
        assert_eq!(seat.window(true), Some(true));
        assert_eq!(seat.show(false), Some(false));
        assert_eq!(seat.show(true), None, "a hidden view let go of it");
        assert_eq!(seat.give(true), Some(true));
        assert_eq!(seat.place(None), Some(false));
    }

    #[test]
    fn an_answer_lands_only_while_nothing_was_lost_since_its_question() {
        type Loss = fn(&mut Seat);
        let losses: [Loss; 4] = [
            |seat| {
                seat.give(false);
                seat.give(true);
            },
            |seat| {
                seat.window(false);
                seat.window(true);
            },
            |seat| {
                seat.show(false);
                seat.show(true);
                seat.give(true);
            },
            |seat| {
                seat.place(None);
                seat.place(Some(BOX));
                seat.give(true);
            },
        ];
        for (case, lose) in losses.into_iter().enumerate() {
            let mut seat = seat();
            seat.give(true);
            let ticket = seat.ticket().expect("a ticket");
            assert!(seat.lands(ticket));
            let ticket = seat.ticket().expect("a ticket");
            lose(&mut seat);
            assert!(seat.active(), "case {case}: the keyboard came back");
            assert!(!seat.lands(ticket), "case {case}");
        }
        let mut behind = seat();
        behind.window(false);
        behind.give(true);
        let ticket = behind.ticket().expect("a ticket");
        behind.give(false);
        assert!(!behind.lands(ticket), "the page took it in a window behind");
        let mut seat = seat();
        let asked_by_the_page = seat.ticket().expect("a ticket");
        seat.give(true);
        assert!(seat.lands(asked_by_the_page), "nothing was lost");
        seat.show(false);
        assert!(seat.ticket().is_none(), "a hidden view asks for nothing");
    }

    #[test]
    fn a_view_waits_for_no_more_than_the_most_answers() {
        let mut seat = seat();
        seat.give(true);
        let mut open: Vec<_> = (0..ASKS_MAX).filter_map(|_| seat.ticket()).collect();
        assert_eq!(open.len(), ASKS_MAX);
        assert!(seat.ticket().is_none(), "one too many");
        drop(open.pop());
        open.extend(seat.ticket());
        assert_eq!(open.len(), ASKS_MAX, "room for one again");
        seat.window(false);
        seat.window(true);
        assert!(
            seat.ticket().is_some(),
            "answers that never come are let go"
        );
    }

    #[test]
    fn a_press_in_the_box_counts_clicks_and_holds_the_drag_outside_it() {
        let mut seat = seat();
        let (inside, outside) = (at(110.0, 100.0), at(20.0, 400.0));
        for clicks in [1, 2, 3, 3] {
            let press = mouse(MouseKind::Press, (10.0, 20.0), false, clicks);
            assert_eq!(seat.press(LEFT, inside, false, LIMITS), Route::Press(press));
            assert_eq!(seat.repeat(), Route::Held);
            let release = mouse(MouseKind::Release, (10.0, 20.0), false, clicks);
            assert_eq!(seat.release(LEFT, inside), Route::Tell(release));
        }
        assert_eq!(seat.repeat(), Route::Page);
        assert_eq!(seat.moved(inside), Route::Page, "no button is down");
        let shifted = At {
            shift: true,
            time_ms: 5_000,
            ..inside
        };
        let press = mouse(MouseKind::Press, (10.0, 20.0), true, 1);
        assert_eq!(
            seat.press(LEFT, shifted, false, LIMITS),
            Route::Press(press)
        );
        let drag = mouse(MouseKind::Drag, (-80.0, 320.0), false, 1);
        assert_eq!(seat.moved(outside), Route::Tell(drag));
        assert_eq!(seat.moved(outside), Route::Held, "the same point again");
        assert_eq!(seat.press(RIGHT, outside, true, LIMITS), Route::Held);
        assert_eq!(seat.release(RIGHT, outside), Route::Held);
        let release = mouse(MouseKind::Release, (-80.0, 320.0), false, 1);
        assert_eq!(seat.release(LEFT, outside), Route::Tell(release));
        assert_eq!(seat.release(LEFT, outside), Route::Page);
    }

    #[test]
    fn what_is_outside_the_box_or_over_a_hidden_view_is_the_pages() {
        let mut seat = seat();
        for (x, y) in [(99.9, 90.0), (300.0, 90.0), (110.0, 79.9), (110.0, 200.0)] {
            let outside = at(x, y);
            for button in [LEFT, MIDDLE, RIGHT] {
                let route = seat.press(button, outside, false, LIMITS);
                assert_eq!(route, Route::Page, "{x} {y}");
            }
            assert_eq!(seat.scroll(outside, 1.0), Route::Page);
        }
        let inside = at(110.0, 100.0);
        let held_by_the_page = seat.press(LEFT, inside, true, LIMITS);
        assert_eq!(held_by_the_page, Route::Page);
        assert_eq!(
            seat.press(LEFT, at(f64::NAN, 1.0), false, LIMITS),
            Route::Page
        );
        seat.show(false);
        assert_eq!(seat.press(LEFT, inside, false, LIMITS), Route::Page);
        assert_eq!(seat.scroll(inside, 1.0), Route::Page);
    }

    #[test]
    fn the_middle_button_pastes_the_right_one_opens_the_menu_and_others_do_nothing() {
        let mut seat = seat();
        let inside = at(110.0, 100.0);
        assert!(matches!(
            seat.press(LEFT, inside, false, LIMITS),
            Route::Press(_)
        ));
        assert!(matches!(seat.release(LEFT, inside), Route::Tell(_)));
        assert_eq!(seat.press(MIDDLE, inside, false, LIMITS), Route::Paste);
        assert_eq!(seat.moved(at(120.0, 100.0)), Route::Held);
        assert_eq!(seat.release(MIDDLE, inside), Route::Held);
        let menu = ViewEvent::Menu {
            point: (10.0, 20.0),
        };
        assert_eq!(seat.press(RIGHT, inside, false, LIMITS), Route::Tell(menu));
        assert_eq!(seat.release(RIGHT, inside), Route::Held);
        assert_eq!(seat.press(8, inside, false, LIMITS), Route::Held);
        assert_eq!(seat.release(8, inside), Route::Held);
        let press = mouse(MouseKind::Press, (10.0, 20.0), false, 1);
        assert_eq!(
            seat.press(LEFT, inside, false, LIMITS),
            Route::Press(press),
            "another button ends a run of clicks"
        );
    }

    #[test]
    fn a_drag_cut_short_is_released_once_at_its_last_point() {
        let mut seat = seat();
        let inside = at(110.0, 100.0);
        assert!(matches!(
            seat.press(LEFT, inside, false, LIMITS),
            Route::Press(_)
        ));
        let release = mouse(MouseKind::Release, (10.0, 20.0), false, 1);
        assert_eq!(seat.lost(), Some(release));
        assert_eq!(seat.lost(), None);
        assert_eq!(seat.release(LEFT, inside), Route::Page);
    }

    #[test]
    fn notches_and_fingers_scroll_whole_lines_and_lose_nothing() {
        let mut seat = seat();
        let inside = at(110.0, 100.0);
        assert_eq!(seat.scroll(inside, 1.0), lines(-3.0), "a notch down");
        assert_eq!(seat.scroll(inside, -1.0), lines(3.0), "a notch up");
        assert_eq!(seat.scroll(inside, 1.5), lines(-4.0));
        assert_eq!(seat.scroll(inside, 1.5), lines(-5.0), "the half line kept");
        assert_eq!(seat.scroll(inside, 0.1), Route::Held, "under a line");
        for nothing in [0.0, f64::NAN] {
            assert_eq!(seat.scroll(inside, nothing), Route::Held);
        }
        assert_eq!(seat.scroll(inside, f64::MAX), lines(-819.0), "bounded");
    }
}
