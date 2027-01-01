use std::cell::{Cell, OnceCell, RefCell};
use std::rc::{Rc, Weak};

use gtk::gdk::{EventType, WindowState};
use gtk::glib::{self, ControlFlow, Propagation, SourceId, WeakRef};
use gtk::prelude::*;

use super::caught;
use super::clip::Clip;
use super::frame::{Blink, Pace, Wait, Wish};
use super::signals::{Signal, Signals};
use super::surface::{Child, SKIPPED, UNAVAILABLE, on_screen};
use super::until::once;
use crate::event::ViewEvent;
use crate::host::BLINK;
use crate::mouse::cursor_point;
use crate::pane::Pane;
use crate::render::{GPU_FAULT, Shared};
use crate::screen::Frame;

/// The box a view is made over, in CSS pixels, before its host first places it.
const FIRST: [f64; 4] = [0.0, 0.0, 1.0, 1.0];

/// Has the host look at a view again once what the view waits for came: a timer or the system's
/// word on its last frame, one at a time and none at rest. A cursor that blinks has a timer of its
/// own. All of them run no earlier than GDK's own events, so no key waits behind a frame.
struct Clock {
    taken: OnceCell<Box<dyn Fn() -> bool>>,
    pace: RefCell<Pace>,
    armed: RefCell<Option<(Wait, SourceId)>>,
    blink: RefCell<Blink>,
    beat: RefCell<Option<SourceId>>,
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
        let came = move || Clock::came(&clock);
        let armed = match wait {
            None => return,
            Some(Wait::For(time)) => glib::timeout_add_local_once(time, came),
            Some(Wait::Taken) => {
                let clock = Rc::downgrade(self);
                once(
                    move || clock.upgrade().is_some_and(|clock| clock.taken()),
                    came,
                )
            }
        };
        *self.armed.borrow_mut() = wait.zip(Some(armed));
    }

    /// Whether the system took the view's last frame. Output: the answer.
    fn taken(&self) -> bool {
        self.taken.get().is_some_and(|taken| taken())
    }

    fn disarm(&self) {
        let armed = self.armed.borrow_mut().take();
        if let Some((_, armed)) = armed {
            armed.remove();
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

    /// Changes whether the cursor blinks, and starts or ends its timer with it. Input: the change.
    fn blink(self: &Rc<Self>, change: impl FnOnce(&mut Blink)) {
        change(&mut self.blink.borrow_mut());
        let runs = self.blink.borrow().runs() && !self.over.get();
        if !runs {
            return self.hush();
        }
        if self.beat.borrow().is_some() {
            return;
        }
        let clock = Rc::downgrade(self);
        let beat = glib::timeout_add_local(BLINK, move || {
            let Some(clock) = clock.upgrade() else {
                return ControlFlow::Break;
            };
            clock.blink.borrow_mut().beat();
            caught((), || (clock.tell)(ViewEvent::Marked));
            ControlFlow::Continue
        });
        *self.beat.borrow_mut() = Some(beat);
    }

    fn hush(&self) {
        let beat = self.beat.borrow_mut().take();
        if let Some(beat) = beat {
            beat.remove();
        }
    }

    /// Ends the clock: nothing is armed from here on.
    fn end(&self) {
        self.over.set(true);
        self.disarm();
        self.hush();
    }
}

/// What a view draws into and when: it shows while its host shows it and its window is not
/// minimised.
struct Canvas {
    child: Child,
    clock: Rc<Clock>,
    asked: Cell<bool>,
    minimised: Cell<bool>,
}

impl Canvas {
    /// Brings the child and the clock to whether the view is to be seen. Output: whether it is.
    fn show(&self) -> bool {
        let shown = self.asked.get() && !self.minimised.get();
        self.child.show(shown);
        self.clock.blink(|blink| blink.show(shown));
        if !shown {
            self.clock.pace(Pace::rest);
        }
        shown
    }

    /// Notes what the window manager did to the window; a view that comes back owes a frame.
    /// Input: whether it is minimised.
    fn minimise(&self, minimised: bool) {
        if self.minimised.replace(minimised) != minimised && self.show() {
            self.clock.pace(Pace::owed);
        }
    }
}

thread_local! {
    /// The wish of every window with a view, so that the views over one window share one.
    static WISHES: RefCell<Vec<(WeakRef<gtk::Window>, Weak<Wish>)>> = const {
        RefCell::new(Vec::new())
    };
}

/// The wish the views over a window share. Input: the window. Output: it.
fn wish_of(toplevel: &gtk::Window) -> Rc<Wish> {
    WISHES.with(|wishes| {
        let mut wishes = wishes.borrow_mut();
        wishes.retain(|(_, wish)| wish.strong_count() > 0);
        let mut held = wishes.iter();
        let found = held.find(|(window, _)| window.upgrade().as_ref() == Some(toplevel));
        if let Some(wish) = found.and_then(|(_, wish)| wish.upgrade()) {
            return wish;
        }
        let wish = Rc::<Wish>::default();
        wishes.push((toplevel.downgrade(), Rc::downgrade(&wish)));
        wish
    })
}

/// A terminal over the page of a GTK window, on X11 and on Wayland: the surface it draws into, its
/// input, and when it draws. Its host keeps the pane and the renderers, one for each `key`, and
/// draws a view whose pane changed once `ready` says so; a view that is not ready tells the host
/// `ViewEvent::Marked` when it may be, which asks for a redraw. Nothing here waits for a frame.
/// Every call belongs on GTK's thread, from a source whose priority is no higher than GDK's own.
/// It may go before or after its window and its page.
pub struct View {
    _held: [Signal; 3],
    signals: Signals,
    canvas: Rc<Canvas>,
    toplevel: WeakRef<gtk::Window>,
    wish: Rc<Wish>,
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
            taken: OnceCell::new(),
            pace: RefCell::default(),
            armed: RefCell::default(),
            blink: RefCell::default(),
            beat: RefCell::default(),
            over: Cell::new(false),
            tell: Box::new(tell),
        });
        let owing = Rc::downgrade(&clock);
        let child = Child::new(toplevel, page, FIRST, move || {
            if let Some(clock) = owing.upgrade() {
                clock.pace(Pace::owed);
            }
        })?;
        let first = clock.taken.set(Box::new(child.taken()));
        assert!(first.is_ok(), "a clock hears of one child");
        child.fit(renderer(child.key())?)?;
        let wish = wish_of(toplevel);
        let acted = Rc::clone(&wish);
        let pressed = page.connect_event(move |_, event| {
            if event.event_type() == EventType::ButtonPress {
                acted.acted();
            }
            Propagation::Proceed
        });
        let pressed = Signal::new(page, pressed);
        let acted = Rc::clone(&wish);
        let typed = toplevel.connect_event(move |_, event| {
            if event.event_type() == EventType::KeyPress {
                acted.acted();
            }
            Propagation::Proceed
        });
        let typed = Signal::new(toplevel, typed);
        let told = Rc::clone(&clock);
        let signals = Signals::new(toplevel, page, clip, move |event| {
            if let ViewEvent::Focus(keyed) = &event {
                told.blink(|blink| blink.key(*keyed));
            }
            (told.tell)(event);
        })?;
        let state = toplevel.window().map(|over| over.state());
        let canvas = Rc::new(Canvas {
            child,
            clock,
            asked: Cell::new(false),
            minimised: Cell::new(state.is_some_and(minimised)),
        });
        let changed = Rc::downgrade(&canvas);
        let state = toplevel.connect_window_state_event(move |_, event| {
            if let Some(canvas) = changed.upgrade() {
                caught((), || canvas.minimise(minimised(event.new_window_state())));
            }
            Propagation::Proceed
        });
        Ok(View {
            _held: [Signal::new(toplevel, state), pressed, typed],
            signals,
            canvas,
            toplevel: toplevel.downgrade(),
            wish,
        })
    }

    /// Puts the view over its box and shows it, or hides it, which gives the page the keyboard
    /// back. Input: the box in the page in CSS pixels, or none for a view that is covered, has no
    /// room or has nothing to show. Output: ok, or `native_terminal_rect_invalid`, which hides it.
    pub fn place(&self, css: Option<[f64; 4]>) -> Result<(), &'static str> {
        let placed = css.map_or(Ok(()), |css| {
            self.canvas.child.place(css)?;
            self.signals.place(css)
        });
        let shown = css.is_some() && placed.is_ok();
        self.canvas.asked.set(shown);
        self.canvas.show();
        self.signals.show(shown);
        if shown && self.wish.take(self.id()) {
            self.signals.focus(true);
        }
        placed
    }

    /// Hides a view for good, as its host makes another in its place. What the owner held or pasted
    /// ends with it, as `Signals::retire` says.
    pub fn retire(&self) {
        self.canvas.asked.set(false);
        self.canvas.show();
        self.signals.retire();
    }

    /// What tells the view from the others that share its wish.
    fn id(&self) -> usize {
        Rc::as_ptr(&self.canvas) as usize
    }

    /// Whether its host shows the view. Its window may still be off screen. Output: the answer.
    pub fn shown(&self) -> bool {
        self.canvas.asked.get()
    }

    /// The key of the renderer the view draws with now: its window's scale. Output: the key in
    /// percent, 100 to 400.
    pub fn key(&self) -> u32 {
        self.canvas.child.key()
    }

    /// Makes what the view draws into, or brings it to the view's size and scale. Input: the
    /// renderer for `key`. Output: ok, also while the window is off screen and there is nothing to
    /// fit, or a code that ends the view: `native_terminal_surface_unavailable` or
    /// `native_terminal_gpu`.
    pub fn fit(&self, shared: &mut Shared) -> Result<(), &'static str> {
        match self.canvas.child.fit(shared) {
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
        self.canvas.child.changed();
        if self.canvas.child.ready() || self.canvas.child.refused() {
            return true;
        }
        if self.canvas.child.shown() {
            let left = self.canvas.child.left();
            self.canvas.clock.pace(|pace| pace.held(left));
        }
        false
    }

    /// Draws a frame. Inputs: the renderer for `key` and the frame. Output: ok,
    /// `native_terminal_frame_skipped` for a frame that is still owed, or `native_terminal_gpu`
    /// for a view that can draw no more and must end.
    pub fn paint(&self, shared: &mut Shared, frame: &Frame) -> Result<(), &'static str> {
        if self.canvas.child.refused() {
            return Err(GPU_FAULT);
        }
        match self.canvas.child.draw(shared, frame) {
            Ok(()) => {
                self.canvas.clock.pace(Pace::rest);
                let cell = self.signals.drawn(frame, shared.cell_points());
                if self.lit() {
                    let point = cursor_point(cell, Some(shared.cell_points()));
                    self.signals.cursor(point);
                }
                Ok(())
            }
            Err(SKIPPED) => {
                self.canvas.clock.pace(Pace::missed);
                Err(SKIPPED)
            }
            Err(_) => Err(GPU_FAULT),
        }
    }

    /// Notes whether the style has the cursor blink. Input: the answer.
    pub fn blink(&self, blinks: bool) {
        self.canvas.clock.blink(|blink| blink.style(blinks));
    }

    /// Whether the cursor shows in a frame made now. It blinks only on screen and with the
    /// keyboard. Output: the answer.
    pub fn lit(&self) -> bool {
        self.canvas.clock.blink.borrow().lit()
    }

    /// Notes who reads the mouse, which output may change. Input: the view's pane.
    pub fn heed(&self, pane: &Pane) {
        self.signals.mouse(pane.reads_mouse(false));
    }

    /// Gives the view its window's keyboard. A hidden view has it once it shows, unless its
    /// owner pressed a key in the window, or a button on the page or in another terminal, or
    /// another view took the keyboard or asked for it since.
    pub fn focus(&self) {
        if self.canvas.asked.get() {
            self.wish.acted();
            self.signals.focus(true);
        } else {
            self.wish.ask(self.id());
        }
    }

    /// Gives the page the keyboard back.
    pub fn blur(&self) {
        self.wish.withdraw(self.id());
        self.signals.focus(false);
    }

    /// Whether the view has its window's keyboard, or takes it once it shows. Output: the answer.
    pub fn keyboard(&self) -> bool {
        self.signals.keyboard() || self.wish.held_by(self.id())
    }

    /// What the input method composes. Output: the marked text a frame shows at the cursor, or none.
    pub fn marked(&self) -> Option<String> {
        self.signals.marked()
    }

    /// Drops what the input method composes, what the owner typed after a paste whose text has not
    /// come, and that paste.
    pub fn forget_waiting(&self) {
        self.signals.forget();
    }

    /// Types the clipboard's text for the page's own Paste command.
    pub fn paste(&self) {
        self.signals.paste_command();
    }
}

impl Drop for View {
    /// Ends the clock first, so that nothing below arms it again.
    fn drop(&mut self) {
        self.wish.withdraw(self.id());
        self.canvas.clock.end();
    }
}

/// Whether a window is minimised. Wayland tells no window so; there the compositor takes no frame
/// of one. Input: its state. Output: the answer.
fn minimised(state: WindowState) -> bool {
    state.contains(WindowState::ICONIFIED)
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
