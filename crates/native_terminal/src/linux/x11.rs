use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::gdk;
use gtk::glib::translate::ToGlibPtr;
use gtk::prelude::*;
use raw_window_handle::{RawDisplayHandle, RawWindowHandle, XlibDisplayHandle, XlibWindowHandle};
use x11_dl::{xfixes, xlib};

use super::place::{Placed, Rect};
use super::surface::UNAVAILABLE;

/// The Shape extension's kinds: what of a window shows, and what of it takes the pointer.
const SHAPE_BOUNDING: i32 = 0;
const SHAPE_INPUT: i32 = 2;

/// The refresh rate a window paces to when GDK names none or one out of reason, in millihertz.
const REFRESH_MHZ: i32 = 60_000;

/// What GDK's event filter reads: the window it is about, and what to call when the server lost
/// pixels of it, which may drop the window.
struct Lost {
    id: xlib::Window,
    tell: Rc<dyn Fn()>,
}

/// Tells a window's owner that pixels of it were lost, as when another window uncovers it or
/// more of it shows. A window that went off screen since lost nothing. Inputs: the X event, GDK's own, which is not read, and the `Lost` the
/// filter was added with. Output: GDK goes on with the event.
unsafe extern "C" fn watch(
    event: *mut gdk::ffi::GdkXEvent,
    _: *mut gdk::ffi::GdkEvent,
    lost: *mut c_void,
) -> gdk::ffi::GdkFilterReturn {
    // SAFETY: GDK's X11 half calls a filter with a live XEvent, and `lost` is the box its
    // `Window` holds until after it removed the filter.
    let (event, lost) = unsafe { (&*event.cast::<xlib::XEvent>(), &*lost.cast::<Lost>()) };
    // SAFETY: every kind of event starts with its type, which says that `expose` is the one
    // this is.
    let last = unsafe {
        event.type_ == xlib::Expose && event.expose.window == lost.id && event.expose.count == 0
    };
    let tell = last.then(|| Rc::clone(&lost.tell));
    if let Some(tell) = tell {
        tell();
    }
    gdk::ffi::GDK_FILTER_CONTINUE
}

/// A child window of a GTK window on GDK's own X11 connection. It takes no pointer and no
/// keys: both reach the GTK window under it.
pub struct Window {
    xlib: xlib::Xlib,
    xfixes: xfixes::Xlib,
    gdk: gdkx11::X11Display,
    over: gdk::Window,
    display: NonNull<xlib::Display>,
    screen: i32,
    id: xlib::Window,
    lost: NonNull<Lost>,
    mapped: Rc<Cell<bool>>,
    frame: Duration,
    presented: Option<Instant>,
}

impl Window {
    /// Makes a child window, not on screen yet. Inputs: GDK's display, the GTK window's own
    /// window and what to call when the server lost pixels of the child, from GTK's loop.
    /// Output: the child, or `native_terminal_surface_unavailable` when the server or its
    /// libraries refuse one.
    pub fn new(
        gdk: &gdkx11::X11Display,
        over: &gdk::Window,
        tell: impl Fn() + 'static,
    ) -> Result<Window, &'static str> {
        let parent = over
            .downcast_ref::<gdkx11::X11Window>()
            .ok_or(UNAVAILABLE)?
            .xid();
        // SAFETY: `gdk` is a live X11 display object for the length of the call.
        let raw = unsafe { gdkx11::ffi::gdk_x11_display_get_xdisplay(gdk.to_glib_none().0) };
        let display = NonNull::new(raw.cast::<xlib::Display>()).ok_or(UNAVAILABLE)?;
        let xlib = xlib::Xlib::open().map_err(|_| UNAVAILABLE)?;
        let xfixes = xfixes::Xlib::open().map_err(|_| UNAVAILABLE)?;
        gdk.error_trap_push();
        // SAFETY: `gdk` holds the connection open, and the server checks the parent's id.
        let (screen, id) = unsafe {
            let screen = (xlib.XDefaultScreen)(display.as_ptr());
            let make = xlib.XCreateSimpleWindow;
            let id = make(display.as_ptr(), parent, 0, 0, 1, 1, 0, 0, 0);
            (xlib.XSelectInput)(display.as_ptr(), id, xlib::ExposureMask);
            (screen, id)
        };
        let mapped = Rc::new(Cell::new(false));
        let shows = Rc::clone(&mapped);
        let tell = Rc::new(move || {
            if shows.get() {
                tell();
            }
        });
        let lost = NonNull::from(Box::leak(Box::new(Lost { id, tell })));
        // SAFETY: a filter for no window in particular sees every event; `lost` is freed only
        // after the filter is removed.
        unsafe { gdk::ffi::gdk_window_add_filter(null_mut(), Some(watch), lost.as_ptr().cast()) };
        let mut window = Window {
            xlib,
            xfixes,
            gdk: gdk.clone(),
            over: over.clone(),
            display,
            screen,
            id,
            lost,
            mapped,
            frame: Duration::ZERO,
            presented: None,
        };
        window.shape(SHAPE_INPUT, None);
        window.pace();
        if gdk.error_trap_pop() != 0 {
            return Err(UNAVAILABLE);
        }
        Ok(window)
    }

    /// Sets one of the window's shapes. Inputs: the kind, and the one rectangle it is made of
    /// in the window's device pixels, or none for an empty shape.
    fn shape(&self, kind: i32, part: Option<xlib::XRectangle>) {
        let mut part = part;
        let count = i32::from(part.is_some());
        let first = part.as_mut().map_or(null_mut(), |part| part as *mut _);
        let display = self.display.as_ptr();
        // SAFETY: `self.gdk` holds the connection open, and `first` points to `count`
        // rectangles of `part`, which outlives the calls.
        unsafe {
            let region = (self.xfixes.XFixesCreateRegion)(display, first, count);
            (self.xfixes.XFixesSetWindowShapeRegion)(display, self.id, kind, 0, 0, region);
            (self.xfixes.XFixesDestroyRegion)(display, region);
        }
    }

    /// Puts the window over its place at a size, showing only the part on screen, or takes it
    /// off screen. The requests are sent before the call returns, so a surface configured next
    /// finds the new size. Inputs: the place, the window's scale and the size in device pixels.
    pub fn place(&mut self, placed: &Placed, scale: i32, size: (u32, u32)) {
        self.gdk.error_trap_push();
        let (x, y) = (placed.rect.x * scale, placed.rect.y * scale);
        let display = self.display.as_ptr();
        // SAFETY: `self.gdk` holds the connection open; the trap keeps an error about a window
        // the server no longer has from ending the app.
        unsafe { (self.xlib.XMoveResizeWindow)(display, self.id, x, y, size.0, size.1) };
        if let Some(part) = placed.part {
            self.shape(SHAPE_BOUNDING, Some(shown(placed.rect, part, scale)));
        }
        let shows = placed.part.is_some();
        if self.mapped.replace(shows) != shows {
            let change = if shows {
                self.xlib.XMapRaised
            } else {
                self.xlib.XUnmapWindow
            };
            // SAFETY: as for the move above.
            unsafe { change(display, self.id) };
        }
        // SAFETY: as for the move above.
        unsafe { (self.xlib.XFlush)(display) };
        self.gdk.error_trap_pop_ignored();
    }

    /// Paces the window to the screen the GTK window is on now.
    pub fn pace(&mut self) {
        let display: &gdk::Display = self.gdk.upcast_ref();
        self.frame = frame_time(display.monitor_at_window(&self.over));
    }

    /// The handles a GPU surface is made on. They hold as long as this window does. Output: the
    /// display's and the window's.
    pub fn handles(&self) -> (RawDisplayHandle, RawWindowHandle) {
        let display = XlibDisplayHandle::new(Some(self.display.cast::<c_void>()), self.screen);
        (
            RawDisplayHandle::Xlib(display),
            RawWindowHandle::Xlib(XlibWindowHandle::new(self.id)),
        )
    }

    /// Notes a present about to happen.
    pub fn presenting(&mut self) {
        self.presented = Some(Instant::now());
    }

    /// How long the screen still has for the last frame: X11 says nothing of it, so one counts as
    /// taken once the screen had the time to draw it. Output: the time, zero once it was taken.
    pub fn left(&self) -> Duration {
        self.presented
            .map_or(Duration::ZERO, |at| self.frame.saturating_sub(at.elapsed()))
    }
}

impl Drop for Window {
    /// Destroys the window; whatever draws into it is gone by then.
    fn drop(&mut self) {
        let lost = self.lost.as_ptr();
        // SAFETY: this takes away the filter `new` added, after which nothing reads `lost`,
        // which `new` leaked from a box.
        unsafe {
            gdk::ffi::gdk_window_remove_filter(null_mut(), Some(watch), lost.cast());
            drop(Box::from_raw(lost));
        }
        self.gdk.error_trap_push();
        // SAFETY: `self.gdk` holds the connection open until this returns; the trap takes the
        // error when the server destroyed the window with its parent.
        unsafe {
            (self.xlib.XDestroyWindow)(self.display.as_ptr(), self.id);
            (self.xlib.XFlush)(self.display.as_ptr());
        }
        self.gdk.error_trap_pop_ignored();
    }
}

/// The part of a window that shows, in its own device pixels. Inputs: the window's rectangle,
/// the part of it on screen and the scale. Output: the part, held to what X11 can name.
fn shown(rect: Rect, part: Rect, scale: i32) -> xlib::XRectangle {
    let offset = |logical: i32| {
        let device = (logical * scale).clamp(0, i32::from(i16::MAX));
        i16::try_from(device).expect("clamped to an i16")
    };
    let side = |logical: i32| {
        let device = (logical * scale).clamp(1, i32::from(u16::MAX));
        u16::try_from(device).expect("clamped to a u16")
    };
    xlib::XRectangle {
        x: offset(part.x - rect.x),
        y: offset(part.y - rect.y),
        width: side(part.w),
        height: side(part.h),
    }
}

/// How long a screen shows one frame. Input: the screen, when GDK knows it. Output: the time,
/// 1 ms to 1 s.
fn frame_time(monitor: Option<gdk::Monitor>) -> Duration {
    let told = monitor.map_or(REFRESH_MHZ, |monitor| monitor.refresh_rate());
    let rate = if (1_000..=1_000_000).contains(&told) {
        told
    } else {
        REFRESH_MHZ
    };
    Duration::from_micros(1_000_000_000 / u64::from(rate.unsigned_abs()))
}
