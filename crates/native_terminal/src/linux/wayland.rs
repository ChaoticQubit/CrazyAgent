use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gtk::gdk;
use gtk::glib::translate::ToGlibPtr;
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
};
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_region::WlRegion;
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
use wayland_client::protocol::wl_subsurface::WlSubsurface;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

use super::place::{Buffer, Cut, Placed, Spot, Step};
use super::surface::UNAVAILABLE;

thread_local! {
    /// The link to GTK's compositor, made with the first surface. GTK runs on one thread.
    static LINK: Cell<Option<&'static Link>> = const { Cell::new(None) };
}

/// What answers the events of this crate's own Wayland objects; each answer goes to the
/// surface its object belongs to.
struct Events;

/// A frame asked for: its number, and where its surface reads the last number answered.
struct Asked {
    number: u64,
    answered: Arc<AtomicU64>,
}

delegate_noop!(Events: WlCompositor);
delegate_noop!(Events: WlSubcompositor);
delegate_noop!(Events: WlSubsurface);
delegate_noop!(Events: WlRegion);
delegate_noop!(Events: ignore WlSurface);
delegate_noop!(Events: WpViewporter);
delegate_noop!(Events: WpViewport);

impl Dispatch<WlRegistry, GlobalListContents> for Events {
    /// Ignores what the compositor adds or removes later.
    fn event(
        _: &mut Events,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Events>,
    ) {
    }
}

impl Dispatch<WlCallback, Asked> for Events {
    /// Notes the number of a frame the compositor took. Inputs: the event and what was asked.
    fn event(
        _: &mut Events,
        _: &WlCallback,
        event: wl_callback::Event,
        asked: &Asked,
        _: &Connection,
        _: &QueueHandle<Events>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            asked.answered.fetch_max(asked.number, Ordering::Relaxed);
        }
    }
}

/// This crate's own event queue on GTK's connection, and the compositor's parts a surface is
/// made of. One is made for a display and kept until the app ends.
struct Link {
    gdk: gdk::Display,
    display: NonNull<c_void>,
    conn: Connection,
    queue: RefCell<EventQueue<Events>>,
    compositor: WlCompositor,
    subcompositor: WlSubcompositor,
    viewporter: WpViewporter,
}

impl Link {
    /// The link to a display; the first call asks the compositor what it has and waits for the
    /// answer. Input: GDK's Wayland display. Output: the link, or
    /// `native_terminal_surface_unavailable` for a compositor without the parts.
    fn to(gdk: &gdk::Display) -> Result<&'static Link, &'static str> {
        if let Some(link) = LINK.get().filter(|link| link.gdk == *gdk) {
            return Ok(link);
        }
        let raw: *mut gdk::ffi::GdkDisplay = gdk.to_glib_none().0;
        // SAFETY: `gdk` is a live Wayland display object for the length of the call.
        let raw = unsafe { gdk_wayland_sys::gdk_wayland_display_get_wl_display(raw.cast()) };
        let display = NonNull::new(raw.cast::<c_void>()).ok_or(UNAVAILABLE)?;
        // SAFETY: the connection is GDK's, and the link holds GDK's display until the app ends.
        let backend = unsafe { Backend::from_foreign_display(display.as_ptr().cast()) };
        let conn = Connection::from_backend(backend);
        let (globals, queue) = registry_queue_init::<Events>(&conn).map_err(|_| UNAVAILABLE)?;
        let handle = queue.handle();
        let link = Link {
            gdk: gdk.clone(),
            display,
            conn,
            compositor: globals.bind(&handle, 3..=4, ()).map_err(|_| UNAVAILABLE)?,
            subcompositor: globals.bind(&handle, 1..=1, ()).map_err(|_| UNAVAILABLE)?,
            viewporter: globals.bind(&handle, 1..=1, ()).map_err(|_| UNAVAILABLE)?,
            queue: RefCell::new(queue),
        };
        let link: &'static Link = Box::leak(Box::new(link));
        LINK.set(Some(link));
        Ok(link)
    }
}

/// A subsurface of a GTK window on GTK's own connection, with a viewport that cuts it to the
/// page and sizes it. It takes no pointer and no keys.
pub struct Subsurface {
    link: &'static Link,
    surface: WlSurface,
    subsurface: WlSubsurface,
    viewport: WpViewport,
    over: gdk::Window,
    parent: NonNull<c_void>,
    asked: u64,
    answered: Arc<AtomicU64>,
    held: Option<Buffer>,
    next: Option<Buffer>,
}

impl Subsurface {
    /// Makes a subsurface, which shows nothing before its first present. Inputs: GDK's Wayland
    /// display and the GTK window's own window. Output: the subsurface, or
    /// `native_terminal_surface_unavailable` when the window has no surface or the compositor
    /// lacks a part.
    pub fn new(gdk: &gdk::Display, over: &gdk::Window) -> Result<Subsurface, &'static str> {
        let link = Link::to(gdk)?;
        let raw = wl_surface(over).ok_or(UNAVAILABLE)?;
        let parent = borrowed(&link.conn, raw).ok_or(UNAVAILABLE)?;
        let handle = link.queue.borrow().handle();
        let surface = link.compositor.create_surface(&handle, ());
        let subsurface = link
            .subcompositor
            .get_subsurface(&surface, &parent, &handle, ());
        subsurface.set_desync();
        let viewport = link.viewporter.get_viewport(&surface, &handle, ());
        let nothing = link.compositor.create_region(&handle, ());
        surface.set_input_region(Some(&nothing));
        nothing.destroy();
        Ok(Subsurface {
            link,
            surface,
            subsurface,
            viewport,
            over: over.clone(),
            parent: raw,
            asked: 0,
            answered: Arc::new(AtomicU64::new(0)),
            held: None,
            next: None,
        })
    }

    /// Sends requests in order. Input: them. Output: whether GTK must draw the window, whose
    /// commit puts a spot in place.
    fn send(&mut self, steps: &[Step]) -> bool {
        let mut redraw = false;
        for step in steps {
            match *step {
                Step::AskFrame => {
                    self.asked += 1;
                    let asked = Asked {
                        number: self.asked,
                        answered: Arc::clone(&self.answered),
                    };
                    let handle = self.link.queue.borrow().handle();
                    self.surface.frame(&handle, asked);
                }
                Step::Cut(cut) => self.cut(cut),
                Step::Spot(spot) => self.spot(spot),
                Step::Commit => self.surface.commit(),
                Step::Redraw => redraw = true,
            }
        }
        redraw
    }

    fn cut(&self, cut: Cut) {
        let [x, y, w, h] = cut.source.map(f64::from);
        self.viewport.set_source(x, y, w, h);
        self.viewport.set_destination(cut.size.0, cut.size.1);
    }

    /// Asks for a spot; nothing is asked of a window whose surface is no longer the one this
    /// was made on. Input: the spot.
    fn spot(&self, spot: Spot) {
        let same = wl_surface(&self.over).filter(|raw| *raw == self.parent);
        let Some(parent) = same.and_then(|raw| borrowed(&self.link.conn, raw)) else {
            return;
        };
        self.subsurface.set_position(spot.at.0, spot.at.1);
        if spot.over {
            self.subsurface.place_above(&parent);
        } else {
            self.subsurface.place_below(&parent);
        }
    }

    /// Moves the subsurface with the buffer it holds. Input: the place. Output: whether GTK
    /// must draw the window.
    pub fn place(&mut self, placed: &Placed) -> bool {
        self.send(&placed.moving(self.held))
    }

    /// The handles a GPU surface is made on. They hold as long as this subsurface does. Output:
    /// the display's and the surface's.
    pub fn handles(&self) -> (RawDisplayHandle, RawWindowHandle) {
        let surface = NonNull::new(self.surface.id().as_ptr().cast::<c_void>())
            .expect("a surface lives until its owner drops it");
        (
            RawDisplayHandle::Wayland(WaylandDisplayHandle::new(self.link.display)),
            RawWindowHandle::Wayland(WaylandWindowHandle::new(surface)),
        )
    }

    /// Readies the subsurface for a buffer about to be presented. Inputs: the place and the
    /// buffer.
    pub fn presenting(&mut self, placed: &Placed, next: Buffer) {
        self.next = Some(next);
        let redraw = self.send(&placed.presenting(next));
        assert!(!redraw, "a window is drawn only after the present");
    }

    /// Notes that the present went out. Input: the place. Output: whether GTK must draw the
    /// window.
    pub fn presented(&mut self, placed: &Placed) -> bool {
        let now = self.next.take().expect("a buffer was presented");
        let steps = placed.presented(self.held.replace(now), now);
        self.send(&steps)
    }

    /// Whether the compositor took the last frame. It reads only what GTK's loop already took
    /// from the connection and never waits. Output: the answer.
    pub fn taken(&self) -> bool {
        let mut queue = self.link.queue.borrow_mut();
        let read = queue.dispatch_pending(&mut Events);
        read.is_ok() && self.answered.load(Ordering::Relaxed) == self.asked
    }
}

impl Drop for Subsurface {
    /// Destroys the viewport, the subsurface and the surface; whatever draws into the surface
    /// is gone by then.
    fn drop(&mut self) {
        self.viewport.destroy();
        self.subsurface.destroy();
        self.surface.destroy();
    }
}

/// A GTK window's Wayland surface, which GDK destroys when the window hides. Input: GDK's
/// window. Output: the surface, or none while there is none.
fn wl_surface(window: &gdk::Window) -> Option<NonNull<c_void>> {
    let raw: *mut gdk::ffi::GdkWindow = window.to_glib_none().0;
    // SAFETY: `window` is a live Wayland window object for the length of the call.
    let surface = unsafe { gdk_wayland_sys::gdk_wayland_window_get_wl_surface(raw.cast()) };
    NonNull::new(surface.cast::<c_void>())
}

/// A GTK window's surface as requests name it, for use before GTK runs again. Inputs: its
/// connection and what `wl_surface` just gave. Output: the surface, or none for
/// another kind of object.
fn borrowed(conn: &Connection, raw: NonNull<c_void>) -> Option<WlSurface> {
    // SAFETY: GDK destroys the surface only in its own calls, and none runs before the caller
    // is done with it.
    let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), raw.as_ptr().cast()) };
    WlSurface::from_id(conn, id.ok()?).ok()
}
