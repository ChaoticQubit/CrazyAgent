use super::{Held, NATIVE, Native, NativeEvent, PARKED, PARKED_MAX, sink, with_native};
use crate::a11y::{self, Grid};
use crate::linux::{self, Reader, Request, caught, on_screen};
use crate::pane::{Pane, Replies};
use crate::render::{GPU_FAULT, Shared};
use crate::screen::{Frame, Geometry};
use crate::style::Style;
use alacritty_terminal::term::Term;
use gtk::glib::{self, ControlFlow, Priority, WeakRef};
use gtk::prelude::*;
use std::marker::PhantomData;
use std::rc::Rc;
use tauri::ipc::Channel;

pub use crate::linux::Clip;

const MISSING: &str = "native_terminal_webview_missing";

/// The code for an open over a window that is not on screen, where nothing can be drawn yet.
const HIDDEN: &str = "native_terminal_window_hidden";

/// When the host's work runs: after GDK's own events and GTK's redraws, so a program that prints
/// without end holds up neither a key nor the page. GLib runs a source of this priority only once
/// GDK's read of its connection is over, so a question to a Wayland compositor gets its answer.
const TURN: Priority = Priority::DEFAULT_IDLE;

/// The proof that code runs on GTK's thread, which every widget call here needs; it never leaves
/// that thread.
pub struct Main(PhantomData<*const ()>);

/// The page's webview as the host is handed it.
pub type Webview = gtk::Widget;

/// The marker of GTK's thread. Output: the marker, or none on another thread or before GTK started.
pub fn main() -> Option<Main> {
    gtk::is_initialized_main_thread().then_some(Main(PhantomData))
}

/// Queues work for GTK's loop, in order and never inside the caller. It may be called on any
/// thread. Input: the work.
pub fn on_loop(work: impl FnOnce() + Send + 'static) {
    glib::idle_add_full(TURN, once(work));
}

/// Queues work that stays on GTK's thread, in one line with the work of `on_loop`. It is called on
/// that thread. Input: the work.
pub fn on_loop_here(work: impl FnOnce() + 'static) {
    glib::idle_add_local_full(TURN, once(work));
}

/// A source's call that runs its work once and keeps a panic out of GLib. Input: the work. Output:
/// the call.
fn once<W: FnOnce()>(work: W) -> impl FnMut() -> ControlFlow + use<W> {
    let mut work = Some(work);
    move || {
        if let Some(work) = work.take() {
            caught((), work);
        }
        ControlFlow::Break
    }
}

/// The screen of a view while it is as its last frame showed it. Input: the page id. Output: the
/// visible grid, or none for a screen that changed since and while a host's turn holds the state.
fn screen(page: u64) -> Option<Grid> {
    NATIVE.with(|cell| {
        let held = cell.try_borrow().ok()?;
        let entry = held.as_ref()?.table.get(page)?;
        entry.pane.as_drawn().map(a11y::visible)
    })
}

/// Gives a view the keyboard in a later turn, as a screen reader asks for it. However often it is
/// asked for before that turn is over, it is done once. Inputs: the page id and the view's request
/// for the keyboard.
fn focus_later(page: u64, request: &Request) {
    let Some(waiting) = request.ask() else {
        return;
    };
    on_loop_here(move || {
        let focus = move |native: &mut Native| {
            let entry = native.table.get(page).filter(|entry| !entry.covered);
            entry
                .into_iter()
                .for_each(|entry| focus_view(&entry.platform));
            drop(waiting);
        };
        if let Err((Held::Busy, focus)) = with_native(focus) {
            PARKED.with(|parked| {
                let mut parked = parked.borrow_mut();
                if parked.len() < PARKED_MAX {
                    parked.push_back(Box::new(focus));
                }
            });
        }
    });
}

/// A view over the page, what screen readers read of it, the webview it is over, whether it was
/// made again after its GPU was lost, and the fields every host reads.
pub struct View {
    shown: linux::View,
    reader: Reader,
    over: (WeakRef<gtk::Window>, WeakRef<gtk::Widget>),
    renewed: bool,
    pub(super) scale: u32,
    pub(super) events: Channel<NativeEvent>,
}

/// The webview and the window it is in.
pub struct Parent {
    window: gtk::Window,
    page: gtk::Widget,
}

/// The window a webview is in. Input: the webview. Output: both, `native_terminal_webview_missing`
/// for one in no window, or `native_terminal_window_hidden` while that is not on screen.
pub fn parent(page: Webview) -> Result<Parent, &'static str> {
    let window = page
        .toplevel()
        .and_then(|window| window.downcast::<gtk::Window>().ok())
        .ok_or(MISSING)?;
    if !on_screen(&window) {
        return Err(HIDDEN);
    }
    Ok(Parent { window, page })
}

/// The scale of the webview's window. Input: the parent. Output: the scale.
pub fn parent_scale(parent: &Parent) -> f64 {
    f64::from(parent.window.scale_factor())
}

/// Where a point of the page is in the system's window around it, whose title bar and shadow may be
/// the program's own. Inputs: the page's widget and the point, both in logical pixels. Output: the
/// point from the window's top left corner, or `native_terminal_webview_missing` for a page in no
/// window.
pub fn in_window(page: &gtk::Widget, point: (f64, f64)) -> Result<(f64, f64), &'static str> {
    let window = page
        .toplevel()
        .filter(WidgetExt::is_toplevel)
        .ok_or(MISSING)?;
    let (left, top) = page.translate_coordinates(&window, 0, 0).ok_or(MISSING)?;
    Ok((point.0 + f64::from(left), point.1 + f64::from(top)))
}

/// Makes a view over a webview, its events going to the host's sink. Inputs: the webview and its
/// window, the page id, the boards and what gives the renderer of a scale key. Output: the view, or
/// the code it was refused with.
fn over<'a>(
    parent: &Parent,
    page: u64,
    clip: &Clip,
    renderer: impl FnOnce(u32) -> Result<&'a mut Shared, &'static str>,
) -> Result<linux::View, &'static str> {
    linux::View::open(
        &parent.window,
        &parent.page,
        Rc::new(clip.clone()),
        move |event| sink(page, event),
        renderer,
    )
}

/// Opens a hidden view over the webview with what it draws into, so a computer that can draw
/// nothing refuses it; its first layout places it, so the open rect is not read here. Inputs: the
/// marker, the parent, the page id, the scale key, the open rect, the label, the style, the events
/// channel, the boards and what gives the renderer of a scale key. Output: the view, or a plain
/// code: `native_terminal_surface_unavailable` on such a computer.
#[allow(clippy::too_many_arguments)]
pub fn open_view<'a>(
    _mtm: Main,
    parent: Parent,
    page: u64,
    key: u32,
    _rect: [f64; 4],
    label: &str,
    style: &Style,
    events: Channel<NativeEvent>,
    clip: &Clip,
    renderer: impl FnOnce(u32) -> Result<&'a mut Shared, &'static str>,
) -> Result<View, &'static str> {
    let shown = over(&parent, page, clip, renderer)?;
    shown.blink(style.blink);
    let request = Request::default();
    let focus = move || focus_later(page, &request);
    Ok(View {
        shown,
        reader: Reader::new(&parent.page, label, move || screen(page), focus),
        over: (parent.window.downgrade(), parent.page.downgrade()),
        renewed: false,
        scale: key,
        events,
    })
}

/// Makes a view again in its place after its GPU was lost, once in its life. The new one is hidden
/// until it is placed, and then takes the keyboard the old one had. The program is told that a button
/// held over the old one went up, and a paste on its way there goes with the bell. Inputs: the view, the page id,
/// the boards, the style and what gives the renderer of a scale key. Output: ok, or the code that
/// ends the view.
pub fn renew<'a>(
    view: &mut View,
    page: u64,
    clip: &Clip,
    style: &Style,
    renderer: impl FnOnce(u32) -> Result<&'a mut Shared, &'static str>,
) -> Result<(), &'static str> {
    if std::mem::replace(&mut view.renewed, true) {
        return Err(GPU_FAULT);
    }
    let held = view.over.0.upgrade().zip(view.over.1.upgrade());
    let parent = held.map(|(window, page)| Parent { window, page });
    let parent = parent.ok_or(MISSING)?;
    let keyed = view.shown.keyboard();
    let next = over(&parent, page, clip, renderer)?;
    next.blink(style.blink);
    view.scale = next.key();
    view.shown.retire();
    drop(std::mem::replace(&mut view.shown, next));
    if keyed {
        view.shown.focus();
    }
    Ok(())
}

/// Gives the view its window's keyboard. Input: the view.
pub fn focus_view(view: &View) {
    view.shown.focus();
}

/// Puts a view over its page place and shows it, or hides it. The webview starts where its page
/// does, so the page's viewport height moves nothing here. Inputs: the view, the place in CSS
/// pixels, the viewport height and whether it shows. Output: the scale of a view that shows, or
/// none for a hidden or unplaceable one.
pub fn place_view(view: &mut View, rect: [f64; 4], _viewport: f64, shown: bool) -> Option<f64> {
    let placed = view.shown.place(shown.then_some(rect));
    let shown = shown && placed.is_ok();
    view.reader.place(shown.then_some(rect));
    shown.then(|| scale(view))
}

/// Gives the view a new scale key; its next fit draws with that key's renderer. Inputs: the view
/// and the key.
pub fn rescale(view: &mut View, key: u32) {
    view.scale = key;
}

/// Brings what the view draws into to the view's own size and scale. Inputs: the view, the renderer
/// and the size the host reckons. Output: whether the view can go on.
pub fn fit(view: &mut View, shared: &mut Shared, _pixels: (u32, u32)) -> bool {
    view.shown.fit(shared).is_ok()
}

/// Draws a frame. Inputs: the view, the renderer and the frame. Output: ok, `native_terminal_gpu`
/// for a view that can draw no more, or the skipped code.
pub fn paint(view: &mut View, shared: &mut Shared, frame: Frame) -> Result<(), &'static str> {
    view.shown.paint(shared, &frame)
}

/// Whether the view can take a frame now; one that cannot asks for a redraw when it can. Input: the
/// view. Output: the answer.
pub fn ready(view: &mut View) -> bool {
    view.shown.ready()
}

/// Whether the host shows the view. Input: the view. Output: the answer.
pub fn shown(view: &View) -> bool {
    view.shown.shown()
}

/// The scale of the view's window now. Input: the view. Output: the scale.
pub fn scale(view: &View) -> f64 {
    f64::from(view.shown.key()) / 100.0
}

/// Whether the cursor shows in a frame made now, which the view's own clock decides. Input: the
/// view. Output: the answer.
pub fn lit(view: &View) -> bool {
    view.shown.lit()
}

/// Notes whether the style has the view's cursor blink. Inputs: the view and the answer.
pub fn blink(view: &View, blinks: bool) {
    view.shown.blink(blinks);
}

/// Notes who reads the mouse. Inputs: the view and its pane.
pub fn heed(view: &View, pane: &Pane) {
    view.shown.heed(pane);
}

/// Types the clipboard's text for the page's own Paste command. Input: the view.
pub fn paste(view: &View) {
    view.shown.paste();
}

/// Drops the owner's input that still waits for a board, as the program it was for has ended.
/// Input: the view.
pub fn ended(view: &View) {
    view.shown.forget_waiting();
}

/// The input method's marked text. Input: the view. Output: the text, or none while nothing is
/// composed.
pub fn marked(view: &View) -> Option<String> {
    view.shown.marked()
}

/// Takes what a frame showed for screen readers. Inputs: the view, the cell geometry and the
/// terminal the frame came from.
pub fn drawn(view: &View, geometry: Geometry, term: &Term<Replies>) {
    let window = view.over.0.upgrade();
    let active = window.is_some_and(|window| window.has_toplevel_focus());
    let keyed = active && view.shown.keyboard();
    view.reader.drawn(geometry, term, keyed);
}

/// Gives the keyboard back to the page when this view holds it. Input: the view.
pub fn blur_view(view: &View) {
    view.shown.blur();
}

/// Takes a view down. Input: the view. Output: its events channel.
pub fn dismiss_view(view: View) -> Channel<NativeEvent> {
    let View { shown, events, .. } = view;
    drop(shown);
    events
}
