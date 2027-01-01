use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::glib::WeakRef;
use gtk::prelude::*;
use raw_window_handle::{RawDisplayHandle, RawWindowHandle};

use super::place::{Buffer, Pacing, Placed, Rect, SIDE_FIRST, key, pixels, rect, scale};
use super::signals::Signal;
use super::{wayland, x11};
use crate::render::{GPU_FAULT, Shared, Surface};
use crate::screen::Frame;

/// The plain code for a window no surface can be made in: not on screen, on a display that is
/// neither X11 nor Wayland, without a part a surface needs, or with no GPU to draw it.
pub const UNAVAILABLE: &str = "native_terminal_surface_unavailable";

/// The code for a frame that was not drawn and is still owed.
pub const SKIPPED: &str = "native_terminal_frame_skipped";

/// The system's own half of a child.
enum Native {
    X11(Box<x11::Window>),
    Wayland(Box<wayland::Subsurface>),
}

impl Native {
    /// Makes the half for the display a window is on. Inputs: a GTK window that is on screen and
    /// what to call when pixels of the child were lost. Output: the half, or
    /// `native_terminal_surface_unavailable`.
    fn new(toplevel: &gtk::Window, lost: impl Fn() + 'static) -> Result<Native, &'static str> {
        let over = toplevel.window().ok_or(UNAVAILABLE)?;
        if !on_screen(toplevel) {
            return Err(UNAVAILABLE);
        }
        let display = over.display();
        if let Some(display) = display.downcast_ref::<gdkx11::X11Display>() {
            return x11::Window::new(display, &over, lost)
                .map(Box::new)
                .map(Native::X11);
        }
        if display.type_().name() == "GdkWaylandDisplay" {
            return wayland::Subsurface::new(&display, &over)
                .map(Box::new)
                .map(Native::Wayland);
        }
        Err(UNAVAILABLE)
    }

    fn handles(&self) -> (RawDisplayHandle, RawWindowHandle) {
        match self {
            Native::X11(window) => window.handles(),
            Native::Wayland(subsurface) => subsurface.handles(),
        }
    }

    fn taken(&self) -> bool {
        match self {
            Native::X11(window) => window.left().is_zero(),
            Native::Wayland(subsurface) => subsurface.taken(),
        }
    }
}

/// Whether a window is on screen. Input: the window. Output: the answer.
pub fn on_screen(toplevel: &gtk::Window) -> bool {
    toplevel.is_mapped() && toplevel.window().is_some_and(|over| over.is_viewable())
}

/// A child's parts. The GPU surface is dropped before the native half it draws into.
struct Inner {
    drawn: Option<(Surface, i32)>,
    native: Option<Native>,
    refused: bool,
    toplevel: WeakRef<gtk::Window>,
    page: WeakRef<gtk::Widget>,
    rect: Rect,
    scale: i32,
    side_max: u32,
    placed: Placed,
    sent: Option<(Placed, i32, (u32, u32))>,
    pacing: Pacing,
    lost: Rc<Cell<bool>>,
    wake: Rc<dyn Fn()>,
}

/// What a child's native half calls when pixels of it were lost: it notes so and wakes the
/// child's owner. Inputs: the note and the wake. Output: the call.
fn losing(lost: &Rc<Cell<bool>>, wake: &Rc<dyn Fn()>) -> impl Fn() + 'static {
    let (lost, wake) = (Rc::clone(lost), Rc::clone(wake));
    move || {
        lost.set(true);
        wake();
    }
}

impl Inner {
    /// Where the child belongs now: its rectangle follows the page, and only the part inside
    /// the page and the window shows, as a Wayland surface is not clipped to its window.
    /// Output: the place, off screen while the page or the window is.
    fn look(&self) -> Placed {
        let seen = self.toplevel.upgrade().zip(self.page.upgrade());
        let found = seen
            .filter(|(toplevel, page)| toplevel.is_mapped() && page.is_mapped())
            .and_then(|(toplevel, page)| {
                let offset = page.translate_coordinates(&toplevel, 0, 0)?;
                let area = Rect {
                    x: offset.0,
                    y: offset.1,
                    w: page.allocated_width(),
                    h: page.allocated_height(),
                };
                let window = Rect {
                    x: 0,
                    y: 0,
                    w: toplevel.allocated_width(),
                    h: toplevel.allocated_height(),
                };
                Some((offset, area.inside(window)?))
            });
        let Some((offset, page)) = found else {
            return Placed {
                part: None,
                ..self.placed
            };
        };
        let rect = self.rect.moved(offset);
        Placed {
            rect,
            part: rect.inside(page),
            corner: (page.x, page.y),
        }
    }

    fn pixels(&self) -> (u32, u32) {
        pixels(self.placed.rect, self.scale, self.side_max)
    }

    /// Brings the child to where it belongs, at the scale its window has now. A new size or
    /// scale owes a frame.
    fn settle(&mut self) {
        let before = (self.pixels(), self.scale);
        if let Some(toplevel) = self.toplevel.upgrade() {
            self.scale = scale(toplevel.scale_factor());
        }
        let mut placed = self.look();
        self.pacing.clip(placed.part.is_none());
        placed.part = placed.part.filter(|_| self.pacing.on_screen());
        self.placed = placed;
        let size = self.pixels();
        if (size, self.scale) != before {
            self.pacing.changed();
        }
        let now = Some((placed, self.scale, size));
        if self.native.is_none() || self.sent == now {
            return;
        }
        self.sent = now;
        let redraw = match &mut self.native {
            Some(Native::X11(window)) => {
                window.place(&placed, self.scale, size);
                false
            }
            Some(Native::Wayland(subsurface)) => subsurface.place(&placed),
            None => false,
        };
        self.redraw(redraw);
    }

    /// Has GTK draw the window on its next frame. Input: whether it must.
    fn redraw(&self, must: bool) {
        if let Some(toplevel) = self.toplevel.upgrade().filter(|_| must) {
            toplevel.queue_draw();
        }
    }

    /// Lets go of the GPU surface, then of the native half.
    fn let_go(&mut self) {
        self.drawn = None;
        self.native = None;
        self.sent = None;
        self.refused = false;
        self.pacing = self.pacing.anew();
    }

    /// Makes the native half again for a window that hid and is back. A window it was refused
    /// in is not asked again before it hides or shows. Output: whether there is one.
    fn revive(&mut self) -> bool {
        if self.native.is_none()
            && !self.refused
            && let Some(toplevel) = self.toplevel.upgrade().filter(on_screen)
        {
            let lost = losing(&self.lost, &self.wake);
            self.native = Native::new(&toplevel, lost).ok();
            self.refused = self.native.is_none();
            self.settle();
        }
        self.native.is_some()
    }

    fn ready(&mut self) -> bool {
        if !self.revive() {
            return false;
        }
        if self.lost.take() {
            self.pacing.changed();
        }
        if self.pacing.waiting() && self.native.as_ref().is_some_and(Native::taken) {
            self.pacing.taken();
        }
        self.pacing.ready()
    }

    /// Makes the GPU surface, or brings it to the child's size. One drawn at another scale goes
    /// first, as each scale has a renderer of its own.
    fn fit(&mut self, shared: &mut Shared) -> Result<(), &'static str> {
        if !self.revive() {
            return Err(UNAVAILABLE);
        }
        if self.drawn.as_ref().is_some_and(|(_, at)| *at != self.scale) {
            self.drawn = None;
        }
        if self.drawn.is_none() {
            let (width, height) = self.pixels();
            let native = self.native.as_ref().expect("a revived child");
            let (display, window) = native.handles();
            // SAFETY: both handles hold as long as `self.native` does, and `let_go` and `drop`
            // drop the surface before it.
            let made = unsafe { shared.surface_raw(display, window, width, height) };
            let surface = made.map_err(|error| {
                eprintln!("{UNAVAILABLE}: {error}");
                if error == GPU_FAULT {
                    GPU_FAULT
                } else {
                    UNAVAILABLE
                }
            })?;
            self.drawn = Some((surface, self.scale));
            let side = shared.side_max().expect("a surface has a device");
            if side.min(SIDE_FIRST) != self.side_max {
                self.side_max = side.min(SIDE_FIRST);
                self.settle();
            }
        }
        let (width, height) = self.pixels();
        let (surface, _) = self.drawn.as_mut().expect("a surface was made");
        shared.resize(surface, width, height)
    }

    fn draw(&mut self, shared: &mut Shared, frame: &Frame) -> Result<(), &'static str> {
        if !self.ready() {
            return Err(SKIPPED);
        }
        self.fit(shared)?;
        let (surface, at) = self.drawn.as_mut().expect("a fitted surface");
        let next = Buffer {
            size: surface.size(),
            scale: *at,
        };
        self.pacing.presenting();
        match self.native.as_mut().expect("a fitted child") {
            Native::X11(window) => window.presenting(),
            Native::Wayland(subsurface) => subsurface.presenting(&self.placed, next),
        }
        if let Err(error) = shared.draw(surface, frame) {
            self.pacing.not_presented();
            return Err(if error == GPU_FAULT {
                GPU_FAULT
            } else {
                SKIPPED
            });
        }
        let redraw = match &mut self.native {
            Some(Native::Wayland(subsurface)) => subsurface.presented(&self.placed),
            _ => false,
        };
        self.redraw(redraw);
        Ok(())
    }
}

impl Drop for Inner {
    /// Takes the child off its window, which GTK then draws again.
    fn drop(&mut self) {
        let shown = self.native.is_some();
        self.let_go();
        self.redraw(shown);
    }
}

/// A surface over a page in a GTK window that the GPU renderer draws into: a child window on
/// X11, a subsurface on Wayland. It shows only inside the page, follows it, takes no pointer
/// and no keys, and never waits for a frame. It lets go of its window before that hides or
/// goes, and comes back with it. Every call belongs on GTK's thread, from a source whose
/// priority is no higher than GDK's own.
pub struct Child {
    signals: Vec<Signal>,
    inner: Rc<RefCell<Inner>>,
}

impl Child {
    /// Makes a hidden child. Inputs: a window on screen, the page in it, the child's box in the
    /// page in CSS pixels, and what to call when the child comes to owe a frame on its own, as
    /// its window shows again, changes scale or lost pixels of it. Output: the child, `native_terminal_rect_invalid`
    /// or `native_terminal_surface_unavailable`.
    pub fn new(
        toplevel: &gtk::Window,
        page: &gtk::Widget,
        css: [f64; 4],
        wake: impl Fn() + 'static,
    ) -> Result<Child, &'static str> {
        let rect = rect(css)?;
        if page.toplevel().as_ref() != Some(toplevel.upcast_ref::<gtk::Widget>()) {
            return Err(UNAVAILABLE);
        }
        let lost = Rc::new(Cell::new(false));
        let wake: Rc<dyn Fn()> = Rc::new(wake);
        let mut inner = Inner {
            drawn: None,
            native: Some(Native::new(toplevel, losing(&lost, &wake))?),
            refused: false,
            toplevel: toplevel.downgrade(),
            page: page.downgrade(),
            rect,
            scale: scale(toplevel.scale_factor()),
            side_max: SIDE_FIRST,
            placed: Placed {
                rect,
                part: None,
                corner: (0, 0),
            },
            sent: None,
            pacing: Pacing::new(true),
            lost,
            wake: Rc::clone(&wake),
        };
        inner.settle();
        let inner = Rc::new(RefCell::new(inner));
        let signals = signals(toplevel, page, &inner, wake);
        Ok(Child { signals, inner })
    }

    /// Moves the child. Input: its box in the page in CSS pixels. Output: ok, or
    /// `native_terminal_rect_invalid`, which leaves it in place.
    pub fn place(&self, css: [f64; 4]) -> Result<(), &'static str> {
        let rect = rect(css)?;
        let mut inner = self.inner.borrow_mut();
        inner.rect = rect;
        inner.settle();
        Ok(())
    }

    /// Shows the child, which owes a frame then, or hides it. Input: whether it shows.
    pub fn show(&self, shown: bool) {
        let mut inner = self.inner.borrow_mut();
        inner.pacing.hide(!shown);
        inner.settle();
    }

    /// Whether a part of the child is on screen. Output: the answer.
    pub fn shown(&self) -> bool {
        let inner = self.inner.borrow();
        inner.native.is_some() && inner.placed.part.is_some()
    }

    /// The scale key its renderer must have. Output: the key in percent, 100 to 400.
    pub fn key(&self) -> u32 {
        key(self.inner.borrow().scale)
    }

    /// The size it is drawn at. Output: width and height in device pixels.
    pub fn size(&self) -> (u32, u32) {
        self.inner.borrow().pixels()
    }

    /// Notes a change to draw.
    pub fn changed(&self) {
        self.inner.borrow_mut().pacing.changed();
    }

    /// Whether a frame is owed and can be presented now. Output: the answer; it never waits.
    pub fn ready(&self) -> bool {
        self.inner.borrow_mut().ready()
    }

    /// How long the system still has for the last frame, where that can be known. Output: the time,
    /// or none under Wayland, whose compositor says so when it takes the frame.
    pub fn left(&self) -> Option<Duration> {
        match &self.inner.borrow().native {
            Some(Native::X11(window)) => Some(window.left()),
            _ => None,
        }
    }

    /// A question to ask on each turn of GTK's loop: whether the system took the last frame. It
    /// holds no part of the child, and is no for one that is gone or has nothing on screen.
    /// Output: the question.
    pub fn taken(&self) -> impl Fn() -> bool + 'static {
        let inner = Rc::downgrade(&self.inner);
        move || {
            inner.upgrade().is_some_and(|inner| {
                let inner = inner.try_borrow();
                inner.is_ok_and(|inner| inner.native.as_ref().is_some_and(Native::taken))
            })
        }
    }

    /// Whether the system refused a child again in a window that hid and is back. Output: the
    /// answer.
    pub fn refused(&self) -> bool {
        self.inner.borrow().refused
    }

    /// Makes what the GPU draws into, so a computer that cannot is found before a first frame.
    /// Input: the renderer for `key`. Output: ok, `native_terminal_surface_unavailable`, or
    /// `native_terminal_gpu` when the device is lost or refused the size.
    pub fn fit(&self, shared: &mut Shared) -> Result<(), &'static str> {
        self.inner.borrow_mut().fit(shared)
    }

    /// Draws and presents a frame. Inputs: the renderer for `key` and the frame. Output: ok,
    /// `native_terminal_frame_skipped` when it is not ready or the frame is still owed, or a
    /// code `fit` gives.
    pub fn draw(&self, shared: &mut Shared, frame: &Frame) -> Result<(), &'static str> {
        self.inner.borrow_mut().draw(shared, frame)
    }
}

impl Drop for Child {
    /// Disconnects from the window first, so no signal finds a child half gone.
    fn drop(&mut self) {
        self.signals.clear();
    }
}

/// Connects a child to what moves, rescales, hides or ends its window and its page. GDK destroys
/// a hidden window's Wayland surface, and any closed window's own, so the child lets go there.
/// Inputs: the window, the page, the child's parts and its wake. Output: the handlers.
fn signals(
    toplevel: &gtk::Window,
    page: &gtk::Widget,
    inner: &Rc<RefCell<Inner>>,
    wake: Rc<dyn Fn()>,
) -> Vec<Signal> {
    let settle = {
        let inner = Rc::downgrade(inner);
        move || {
            let Some(inner) = inner.upgrade() else {
                return;
            };
            inner.borrow_mut().settle();
            let owes = inner.borrow().pacing.owes();
            if owes {
                wake();
            }
        }
    };
    let settle = Rc::new(settle);
    let again = || {
        let settle = Rc::clone(&settle);
        move || settle()
    };
    let (moved, rescaled, mapped) = (again(), again(), again());
    let (page_shown, page_hidden) = (again(), again());
    let hidden = Rc::downgrade(inner);
    let unmapped = toplevel.connect_unmap(move |_| {
        let Some(inner) = hidden.upgrade() else {
            return;
        };
        let mut inner = inner.borrow_mut();
        if matches!(inner.native, Some(Native::X11(_))) {
            inner.settle();
        } else {
            inner.let_go();
            inner.settle();
        }
    });
    let gone = Rc::downgrade(inner);
    let unrealized = toplevel.connect_unrealize(move |_| {
        if let Some(inner) = gone.upgrade() {
            inner.borrow_mut().let_go();
        }
    });
    let paced = Rc::downgrade(inner);
    let configured = toplevel.connect_configure_event(move |_, _| {
        if let Some(inner) = paced.upgrade()
            && let Some(Native::X11(window)) = &mut inner.borrow_mut().native
        {
            window.pace();
        }
        false
    });
    vec![
        Signal::new(toplevel, configured),
        Signal::new(toplevel, unmapped),
        Signal::new(toplevel, unrealized),
        Signal::new(toplevel, toplevel.connect_map(move |_| mapped())),
        Signal::new(
            toplevel,
            toplevel.connect_scale_factor_notify(move |_| rescaled()),
        ),
        Signal::new(page, page.connect_size_allocate(move |_, _| moved())),
        Signal::new(page, page.connect_map(move |_| page_shown())),
        Signal::new(page, page.connect_unmap(move |_| page_hidden())),
    ]
}
