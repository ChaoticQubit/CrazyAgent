use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk::glib::{self, ControlFlow, SourceId, WeakRef};
use gtk::prelude::*;

use super::caught;
use super::clip::Clip;
use super::frame::{Pace, Wait};
use super::signals::Signals;
use super::surface::{Child, SKIPPED, UNAVAILABLE, on_screen};
use crate::event::ViewEvent;
use crate::mouse::cursor_point;
use crate::pane::Pane;
use crate::render::{GPU_FAULT, Shared};
use crate::screen::Frame;

/// The box a view is made over, in CSS pixels, before its host first places it.
const FIRST: [f64; 4] = [0.0, 0.0, 1.0, 1.0];

/// What the main loop holds for a view that waits.
enum Armed {
    Frame(gtk::TickCallbackId),
    Time(SourceId),
}

/// Has the host look at a view again once what the view waits for came: a tick of the page's
/// frame clock or a timer, one at a time and none at rest. Both run no earlier than GDK's own
/// events, so no key waits behind a frame.
struct Clock {
    page: WeakRef<gtk::Widget>,
    pace: RefCell<Pace>,
    armed: RefCell<Option<(Wait, Armed)>>,
    over: Cell<bool>,
    tell: Box<dyn Fn(ViewEvent)>,
}

impl Clock {
    /// Changes what the view waits for. It calls no child and no host, so a signal handler and an
    /// X11 event filter may. Input: the change.
    fn pace(self: &Rc<Self>, change: impl FnOnce(&mut Pace)) {
        change(&mut self.pace.borrow_mut());
        self.arm();
    }

    /// Brings what the main loop holds to what the view waits for.
    fn arm(self: &Rc<Self>) {
        let wait = self.pace.borrow().wait().filter(|_| !self.over.get());
        if self.armed.borrow().as_ref().map(|(armed, _)| *armed) == wait {
            return;
        }
        self.disarm();
        let clock = Rc::downgrade(self);
        let armed = match wait {
            None => return,
            Some(Wait::For(time)) => Armed::Time(glib::timeout_add_local_once(time, move || {
                Clock::came(&clock);
            })),
            Some(Wait::Frame) => {
                let Some(page) = self.page.upgrade() else {
                    return;
                };
                Armed::Frame(page.add_tick_callback(move |_, _| {
                    Clock::came(&clock);
                    ControlFlow::Break
                }))
            }
        };
        *self.armed.borrow_mut() = wait.zip(Some(armed));
    }

    fn disarm(&self) {
        let armed = self.armed.borrow_mut().take();
        match armed {
            Some((_, Armed::Frame(tick))) => tick.remove(),
            Some((_, Armed::Time(timer))) => timer.remove(),
            None => {}
        }
    }

    /// Asks the host to draw the view once what it waited for came. The main loop lets go of that
    /// by itself, so it is forgotten and not removed. Input: the clock, which its view may have
    /// ended.
    fn came(clock: &Weak<Clock>) {
        if let Some(clock) = clock.upgrade() {
            clock.armed.borrow_mut().take();
            clock.pace.borrow_mut().came();
            caught((), || (clock.tell)(ViewEvent::Marked));
        }
    }

    /// Ends the clock: nothing is armed from here on.
    fn end(&self) {
        self.over.set(true);
        self.disarm();
    }
}

/// A terminal over the page of a GTK window, on X11 and on Wayland: the surface it draws into, its
/// input, and when it draws. Its host keeps the pane and the renderers, one for each `key`, and
/// draws a view whose pane changed once `ready` says so; a view that is not ready tells the host
/// `ViewEvent::Marked` when it may be, which asks for a redraw. Nothing here waits for a frame.
/// Every call belongs on GTK's thread, from a source whose priority is no higher than GDK's own.
/// It may go before or after its window and its page.
pub struct View {
    signals: Signals,
    child: Child,
    clock: Rc<Clock>,
    toplevel: WeakRef<gtk::Window>,
    shown: Cell<bool>,
    wanted: Cell<bool>,
}

impl View {
    /// Opens a view, hidden until it is placed, and makes what it draws into, so that a computer
    /// that can draw nothing is found at once. Inputs: a window on screen, the page in it, the
    /// boards, what each event goes to, and what gives the renderer of a scale key. `tell` is
    /// called from GTK's loop, where it may drop the view, and from calls to the view. Output: the
    /// view, `native_terminal_surface_unavailable`, `native_terminal_gpu`, or the renderer's own
    /// code.
    pub fn open<'a>(
        toplevel: &gtk::Window,
        page: &gtk::Widget,
        clip: Rc<Clip>,
        tell: impl Fn(ViewEvent) + 'static,
        renderer: impl FnOnce(u32) -> Result<&'a mut Shared, &'static str>,
    ) -> Result<View, &'static str> {
        let clock = Rc::new(Clock {
            page: page.downgrade(),
            pace: RefCell::default(),
            armed: RefCell::default(),
            over: Cell::new(false),
            tell: Box::new(tell),
        });
        let owing = Rc::downgrade(&clock);
        let child = Child::new(toplevel, page, FIRST, move || {
            if let Some(clock) = owing.upgrade() {
                clock.pace(Pace::owed);
            }
        })?;
        child.fit(renderer(child.key())?)?;
        let told = Rc::clone(&clock);
        let signals = Signals::new(toplevel, page, clip, move |event| (told.tell)(event))?;
        Ok(View {
            signals,
            child,
            clock,
            toplevel: toplevel.downgrade(),
            shown: Cell::new(false),
            wanted: Cell::new(false),
        })
    }

    /// Puts the view over its box and shows it, or hides it, which gives the page the keyboard
    /// back. Input: the box in the page in CSS pixels, or none for a view that is covered, has no
    /// room or has nothing to show. Output: ok, or `native_terminal_rect_invalid`, which hides it.
    pub fn place(&self, css: Option<[f64; 4]>) -> Result<(), &'static str> {
        let placed = css.map_or(Ok(()), |css| {
            self.child.place(css)?;
            self.signals.place(css)
        });
        let shown = css.is_some() && placed.is_ok();
        self.shown.set(shown);
        self.child.show(shown);
        if !shown {
            self.clock.pace(Pace::rest);
        }
        self.signals.show(shown);
        if shown && self.wanted.take() {
            self.signals.focus(true);
        }
        placed
    }

    /// Whether its host shows the view. Its window may still be off screen. Output: the answer.
    pub fn shown(&self) -> bool {
        self.shown.get()
    }

    /// The key of the renderer the view draws with now: its window's scale. Output: the key in
    /// percent, 100 to 400.
    pub fn key(&self) -> u32 {
        self.child.key()
    }

    /// Makes what the view draws into, or brings it to the view's size and scale. Input: the
    /// renderer for `key`. Output: ok, also while the window is off screen and there is nothing to
    /// fit, or a code that ends the view: `native_terminal_surface_unavailable` or
    /// `native_terminal_gpu`.
    pub fn fit(&self, shared: &mut Shared) -> Result<(), &'static str> {
        match self.child.fit(shared) {
            Err(UNAVAILABLE) if !self.on_screen() => Ok(()),
            fitted => fitted,
        }
    }

    fn on_screen(&self) -> bool {
        self.toplevel
            .upgrade()
            .is_some_and(|toplevel| on_screen(&toplevel))
    }

    /// Whether a view whose pane changed can be drawn now. One that waits for the system to take
    /// its last frame tells its host when to ask again, and one that is not on screen does so when
    /// it is back. Output: the answer; true as well for a view `paint` has to refuse.
    pub fn ready(&self) -> bool {
        self.child.changed();
        if self.child.ready() || self.child.refused() {
            return true;
        }
        if self.child.shown() {
            let left = self.child.left();
            self.clock.pace(|pace| pace.held(left));
        }
        false
    }

    /// Draws a frame. Inputs: the renderer for `key` and the frame. Output: ok,
    /// `native_terminal_frame_skipped` for a frame that is still owed, or `native_terminal_gpu`
    /// for a view that can draw no more and must end.
    pub fn paint(&self, shared: &mut Shared, frame: &Frame) -> Result<(), &'static str> {
        if self.child.refused() {
            return Err(GPU_FAULT);
        }
        match self.child.draw(shared, frame) {
            Ok(()) => {
                self.clock.pace(Pace::rest);
                let cell = frame
                    .cursor
                    .as_ref()
                    .map(|cursor| (cursor.row, cursor.column));
                self.signals
                    .cursor(cursor_point(cell, Some(shared.cell_points())));
                Ok(())
            }
            Err(SKIPPED) => {
                self.clock.pace(Pace::missed);
                Err(SKIPPED)
            }
            Err(_) => Err(GPU_FAULT),
        }
    }

    /// Notes who reads the mouse, which output may change. Input: the view's pane.
    pub fn heed(&self, pane: &Pane) {
        self.signals.mouse(pane.reads_mouse(false));
    }

    /// Gives the view its window's keyboard. A hidden view has it once it shows.
    pub fn focus(&self) {
        if self.shown.get() {
            self.signals.focus(true);
        } else {
            self.wanted.set(true);
        }
    }

    /// Gives the page the keyboard back.
    pub fn blur(&self) {
        self.wanted.set(false);
        self.signals.focus(false);
    }

    /// Types the clipboard's text for the page's own Paste command.
    pub fn paste(&self) {
        self.signals.paste_command();
    }
}

impl Drop for View {
    /// Ends the clock first, so that nothing below arms it again.
    fn drop(&mut self) {
        self.clock.end();
    }
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
