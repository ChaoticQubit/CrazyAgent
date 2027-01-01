use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::{c_char, c_int};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use alacritty_terminal::term::Term;
use gtk::atk::{self, ffi as sys};
use gtk::glib::subclass::prelude::*;
use gtk::glib::translate::{FromGlibPtrNone, IntoGlib, ToGlibPtr};
use gtk::glib::{self, ControlFlow, Priority, Quark, SourceId, WeakRef};
use gtk::prelude::*;
use gtk::subclass::prelude::WidgetImpl;

use super::caught;
use crate::a11y::range::cell_near;
use crate::a11y::spoken::{Part, Script, Spoken};
use crate::a11y::{Grid, cell_rect};
use crate::pane::Replies;
use crate::screen::Geometry;

/// The shortest time between two tellings. Output without end is told ten times a second, each time
/// as the last frame left the screen, and one change after a pause is told at once.
const PACE: Duration = Duration::from_millis(100);

/// How long a view keeps its text after a tool last asked for it, while none listens to what it
/// tells: a tool that only asks now and then reads the last frame each time.
const KEPT: Duration = Duration::from_secs(5);

/// What a reader asks of the host: the screen while it is as the last frame showed it, and the
/// keyboard for its view, which it takes in a later turn.
struct Host {
    screen: Box<dyn Fn() -> Option<Grid>>,
    focus: Box<dyn Fn()>,
}

/// One view as assistive tools see it while it shows. Its texts are its own, so a call from the
/// desktop's bus reads no state that a host's turn may hold.
struct Inner {
    page: WeakRef<gtk::Widget>,
    label: String,
    css: Cell<[f64; 4]>,
    host: Rc<Host>,
    voice: WeakRef<atk::Object>,
    script: RefCell<Script>,
    keyed: Cell<bool>,
    told_keyed: Cell<bool>,
    telling: RefCell<Option<String>>,
    taken: Cell<bool>,
    asked: Cell<Option<Instant>>,
    armed: RefCell<Option<SourceId>>,
    last: Cell<Option<Instant>>,
}

#[cfg(test)]
thread_local! {
    /// The texts every view of this thread built.
    pub(super) static BUILT: Cell<usize> = const { Cell::new(0) };
}

impl Inner {
    /// Has what changed told in a later turn of GTK's loop, no sooner than `PACE` after the last
    /// telling. It does nothing before the desktop asked for the view's object.
    fn arm(self: &Rc<Self>) {
        if self.armed.borrow().is_some() || self.voice.upgrade().is_none() {
            return;
        }
        let since = self.last.get().map(|last| last.elapsed());
        let wait = since.map_or(Duration::ZERO, |since| PACE.saturating_sub(since));
        let view = Rc::downgrade(self);
        let armed = glib::timeout_add_local_full(wait, Priority::DEFAULT_IDLE, move || {
            if let Some(view) = view.upgrade() {
                view.armed.borrow_mut().take();
                view.last.set(Some(Instant::now()));
                caught((), || view.tell());
            }
            ControlFlow::Break
        });
        *self.armed.borrow_mut() = Some(armed);
    }

    /// Tells the desktop what changed: the focus, the text, the cursor and the selection. While no
    /// tool is known to read, it only asks whether one listens, and once none does the text goes.
    fn tell(&self) {
        let Some(voice) = self.voice.upgrade() else {
            return;
        };
        let keyed = self.keyed.get();
        if self.told_keyed.replace(keyed) != keyed {
            let focused = u64::from(sys::ATK_STATE_FOCUSED.unsigned_abs());
            voice.notify_state_change(focused, keyed);
        }
        if !self.script.borrow().is_read() {
            if self.say(&voice, true, 0, 0, String::new()) {
                self.text();
            }
            return;
        }
        let news = self.script.borrow_mut().news();
        let mut heard = news.changes.is_empty();
        for change in news.changes {
            heard |= self.say(&voice, change.added, change.at, change.chars, change.text);
        }
        if !heard {
            let asked = self.asked.get().is_some_and(|last| last.elapsed() < KEPT);
            if !asked {
                self.script.borrow_mut().rest();
            }
            return;
        }
        if let Some(caret) = news.caret {
            voice.emit_by_name::<()>("text-caret-moved", &[&int(caret)]);
        }
        if news.selection {
            voice.emit_by_name::<()>("text-selection-changed", &[]);
        }
    }

    /// Tells of one change. GTK's bridge to the desktop hears it only while a tool is connected,
    /// and then takes the changed text from the object before the signal returns. Inputs: the
    /// object, whether text was added or removed, where, how many characters and the text. Output:
    /// whether the text was taken.
    fn say(&self, voice: &atk::Object, added: bool, at: usize, chars: usize, text: String) -> bool {
        self.taken.set(false);
        *self.telling.borrow_mut() = Some(text);
        let kind = Quark::from_str(if added { "insert" } else { "delete" });
        let change: [&dyn ToValue; 2] = [&int(at), &int(chars)];
        voice.emit_by_name_with_details::<()>("text-changed", kind, &change);
        *self.telling.borrow_mut() = None;
        self.taken.get()
    }

    /// The text of the last frame, for a tool that asks. Output: it, or none before there is one.
    fn text(&self) -> Option<Rc<Spoken>> {
        self.asked.set(Some(Instant::now()));
        let mut script = self.script.borrow_mut();
        let text = script.read(|| (self.host.screen)());
        #[cfg(test)]
        BUILT.set(BUILT.get().max(script.built()));
        text
    }

    /// A part of the text, or the change being told while one is. Inputs: the part's start and end.
    /// Output: the part.
    fn part(&self, start: usize, end: usize) -> Option<String> {
        if let Some(text) = self.telling.borrow().as_ref() {
            self.taken.set(true);
            return Some(text.clone());
        }
        Some(self.text()?.slice(start, end))
    }

    /// Where the view's top left corner is. Input: what the point counts from. Output: the point in
    /// logical pixels, or none while the page is not in a window.
    fn corner(&self, from: sys::AtkCoordType) -> Option<(f64, f64)> {
        let page = self.page.upgrade()?;
        let (x, y) = if from == sys::ATK_XY_PARENT {
            page.translate_coordinates(&page.parent()?, 0, 0)?
        } else {
            let over = page.window()?;
            let (_, x, y) = over.origin();
            let (_, left, top) = match from {
                sys::ATK_XY_WINDOW => over.toplevel().origin(),
                _ => (0, 0, 0),
            };
            (x - left, y - top)
        };
        let [left, top, ..] = self.css.get();
        Some((f64::from(x) + left, f64::from(y) + top))
    }

    /// The box of a part of the text. Inputs: its start and end and what the box counts from.
    /// Output: the box in logical pixels, or none past the end.
    fn extents(&self, start: usize, end: usize, from: sys::AtkCoordType) -> Option<[c_int; 4]> {
        let text = self.text()?;
        let geometry = self.script.borrow().geometry()?;
        let ((row, column), (rows, columns)) = text.cells(start, end)?;
        let (x, y, width, height) = cell_rect(geometry, row, column, columns);
        let (left, top) = self.corner(from)?;
        Some(whole([left + x, top + y, width, height * rows as f64]))
    }

    /// The character at a point. Inputs: the point and what it counts from. Output: its offset, or
    /// none outside the view.
    fn under(&self, point: (c_int, c_int), from: sys::AtkCoordType) -> Option<usize> {
        let (left, top) = self.corner(from)?;
        let (x, y) = (f64::from(point.0) - left, f64::from(point.1) - top);
        let [_, _, width, height] = self.css.get();
        if !(0.0..width).contains(&x) || !(0.0..height).contains(&y) {
            return None;
        }
        let text = self.text()?;
        let geometry = self.script.borrow().geometry()?;
        let (rows, columns) = text.size();
        let (row, column) = cell_near(geometry, (x, y), rows, columns);
        text.at(row, column)
    }
}

/// A count as ATK takes it. Input: the count. Output: it, held to what an int holds.
fn int(count: usize) -> c_int {
    c_int::try_from(count).unwrap_or(c_int::MAX)
}

/// A box in whole pixels. Input: its place and size. Output: both.
fn whole(edges: [f64; 4]) -> [c_int; 4] {
    edges.map(|edge| edge.round() as c_int)
}

/// Puts a number where a caller of ATK's wants it. Inputs: the place, which may be none, and the
/// number.
fn put(place: *mut c_int, number: c_int) {
    if !place.is_null() {
        // SAFETY: a place that ATK's caller gives is an int of its own for the length of the call.
        unsafe { *place = number };
    }
}

glib::wrapper! {
    /// The accessible object GTK gives a widget, which its Rust crate has no type for.
    pub struct WidgetAccessible(Object<gtk::ffi::GtkWidgetAccessible, gtk::ffi::GtkWidgetAccessibleClass>)
        @extends atk::Object;

    match fn {
        type_ => || gtk::ffi::gtk_widget_accessible_get_type(),
    }
}

// SAFETY: the class is GTK's own, and a subclass that overrides none of it is as it is.
unsafe impl IsSubclassable<Voice> for WidgetAccessible {}

// SAFETY: the two functions replaced keep to what ATK asks of them, and each calls GTK's own.
unsafe impl IsSubclassable<Voice> for atk::Object {
    fn class_init(class: &mut glib::Class<Self>) {
        Self::parent_class_init::<Voice>(class);
        let class = class.as_mut();
        class.initialize = Some(initialize);
        class.ref_state_set = Some(ref_state_set);
    }
}

/// The accessible object of a terminal: GTK's own for a widget, with a text that can be read and
/// not changed. It knows its view while that shows, and answers nothing after.
#[derive(Default)]
pub struct Voice {
    view: OnceCell<Weak<Inner>>,
}

#[glib::object_subclass]
impl ObjectSubclass for Voice {
    const NAME: &'static str = "CrazyAgentTerminalAccessible";
    type Type = Terminal;
    type ParentType = WidgetAccessible;
    type Interfaces = (atk::Component, atk::Text);
}

impl ObjectImpl for Voice {}

glib::wrapper! {
    pub struct Terminal(ObjectSubclass<Voice>)
        @extends WidgetAccessible, atk::Object, @implements atk::Component, atk::Text;
}

/// Runs a call from the desktop's bus on the view its object stands for, and keeps a panic out of
/// ATK. Inputs: the object, the answer without a view and the work. Output: the work's answer.
fn on<O, T>(object: *mut O, otherwise: T, work: impl FnOnce(&Rc<Inner>) -> Option<T>) -> T {
    // SAFETY: only the class of `Voice` has the functions that call this, so ATK hands each an
    // instance of it, which lives for the call.
    let voice = unsafe { &*object.cast::<<Voice as ObjectSubclass>::Instance>() }.imp();
    let answer = caught(None, || work(&voice.view.get()?.upgrade()?));
    answer.unwrap_or(otherwise)
}

/// The class a terminal's object is made from, whose functions it calls for what it adds to.
/// Output: the class.
fn parent() -> &'static sys::AtkObjectClass {
    // SAFETY: the type is registered, as one of its objects is calling, and its data stays.
    let class = unsafe { Voice::type_data().as_ref() }.parent_class();
    // SAFETY: the parent class is GTK's widget accessible, which begins with ATK's object class and
    // is never unloaded.
    unsafe { &*class.cast::<sys::AtkObjectClass>() }
}

unsafe extern "C" fn initialize(object: *mut sys::AtkObject, widget: *mut glib::ffi::gpointer) {
    if let Some(initialize) = parent().initialize {
        // SAFETY: both are as GTK handed them to this function of the same kind.
        unsafe { initialize(object, widget) };
    }
    caught((), || {
        // SAFETY: GTK makes an object of this class for a widget alone, and hands it here.
        let widget = unsafe { gtk::Widget::from_glib_none(widget.cast::<gtk::ffi::GtkWidget>()) };
        // SAFETY: the object lives, as its maker is calling.
        let voice = unsafe { atk::Object::from_glib_none(object) };
        let view = widget.downcast_ref::<Place>();
        let Some(view) = view.and_then(|place| place.imp().view.get()) else {
            return;
        };
        if let Some(terminal) = voice.downcast_ref::<Terminal>() {
            let _ = terminal.imp().view.set(Weak::clone(view));
        }
        if let Some(view) = view.upgrade() {
            voice.set_name(&view.label);
            view.voice.set(Some(&voice));
            view.told_keyed.set(view.keyed.get());
            view.arm();
        }
    });
}

unsafe extern "C" fn ref_state_set(object: *mut sys::AtkObject) -> *mut sys::AtkStateSet {
    let Some(states) = parent().ref_state_set else {
        return std::ptr::null_mut();
    };
    // SAFETY: the object is as ATK handed it to this function of the same kind.
    let states = unsafe { states(object) };
    let shown = [
        sys::ATK_STATE_VISIBLE,
        sys::ATK_STATE_SHOWING,
        sys::ATK_STATE_FOCUSABLE,
        sys::ATK_STATE_MULTI_LINE,
    ];
    let keyed = on(object, None, |view| Some(Some(view.keyed.get())));
    let more = keyed.into_iter().flat_map(|keyed| {
        let focused = keyed.then_some(sys::ATK_STATE_FOCUSED);
        shown.into_iter().chain(focused)
    });
    for state in more {
        // SAFETY: GTK just made the set for this call.
        unsafe { sys::atk_state_set_add_state(states, state) };
    }
    states
}

// SAFETY: the functions put in keep to what ATK asks of them. Those that move or resize a widget
// are taken out.
unsafe impl IsImplementable<Voice> for atk::Component {
    fn interface_init(iface: &mut glib::Interface<Self>) {
        let iface = iface.as_mut();
        iface.get_extents = Some(get_extents);
        iface.grab_focus = Some(grab_focus);
        iface.set_extents = None;
        iface.set_position = None;
        iface.set_size = None;
    }
}

unsafe extern "C" fn get_extents(
    component: *mut sys::AtkComponent,
    x: *mut c_int,
    y: *mut c_int,
    width: *mut c_int,
    height: *mut c_int,
    from: sys::AtkCoordType,
) {
    let edges = on(component, [0; 4], |view| {
        let (left, top) = view.corner(from)?;
        let [_, _, width, height] = view.css.get();
        Some(whole([left, top, width, height]))
    });
    for (place, edge) in [x, y, width, height].into_iter().zip(edges) {
        put(place, edge);
    }
}

unsafe extern "C" fn grab_focus(component: *mut sys::AtkComponent) -> glib::ffi::gboolean {
    let taken = on(component, false, |view| {
        (view.host.focus)();
        Some(true)
    });
    taken.into_glib()
}

// SAFETY: the functions put in keep to what ATK asks of them. Those that would move the cursor,
// select or scroll stay empty, which ATK answers as a refusal. The one that gives the text in an area
// is taken out, which ATK answers with an empty list: its own would ask for the box of each character
// there, and the display server for the view's place each time.
unsafe impl IsImplementable<Voice> for atk::Text {
    fn interface_init(iface: &mut glib::Interface<Self>) {
        let iface = iface.as_mut();
        iface.get_text = Some(get_text);
        iface.get_text_at_offset = Some(get_text_at_offset);
        iface.get_text_before_offset = Some(get_text_before_offset);
        iface.get_text_after_offset = Some(get_text_after_offset);
        iface.get_string_at_offset = Some(get_string_at_offset);
        iface.get_character_at_offset = Some(get_character_at_offset);
        iface.get_character_count = Some(get_character_count);
        iface.get_caret_offset = Some(get_caret_offset);
        iface.get_n_selections = Some(get_n_selections);
        iface.get_selection = Some(get_selection);
        iface.get_run_attributes = Some(get_run_attributes);
        iface.get_character_extents = Some(get_character_extents);
        iface.get_range_extents = Some(get_range_extents);
        iface.get_offset_at_point = Some(get_offset_at_point);
        iface.get_bounded_ranges = None;
    }
}

/// An offset a tool asks with. Input: ATK's. Output: it, and 0 for one before the text.
fn offset(at: c_int) -> usize {
    usize::try_from(at).unwrap_or(0)
}

/// The end of a part a tool asks for. Input: ATK's. Output: it, and the end of any text for -1.
fn until(end: c_int) -> usize {
    usize::try_from(end).unwrap_or(usize::MAX)
}

unsafe extern "C" fn get_text(text: *mut sys::AtkText, start: c_int, end: c_int) -> *mut c_char {
    let part = on(text, None, |view| {
        Some(view.part(offset(start), until(end)))
    });
    part.to_glib_full()
}

/// Answers a question for the part of the text at, before or after an offset. Inputs: the object,
/// the offset, the kind of part, which of the three, and the places for its start and end. Output:
/// the part, which the caller frees, or null without a text.
fn parted(
    text: *mut sys::AtkText,
    at: c_int,
    part: Part,
    which: fn(&Spoken, usize, Part) -> (usize, usize),
    (start, end): (*mut c_int, *mut c_int),
) -> *mut c_char {
    let found = on(text, None, |view| {
        let text = view.text()?;
        let (start, end) = which(&text, offset(at), part);
        Some(Some((text.slice(start, end), int(start), int(end))))
    });
    let Some((said, from, to)) = found else {
        return std::ptr::null_mut();
    };
    put(start, from);
    put(end, to);
    said.to_glib_full()
}

/// The part ATK's older questions mean. A terminal has no sentences, so they are its lines. Input:
/// ATK's boundary. Output: the part.
fn bounded(boundary: sys::AtkTextBoundary) -> Part {
    match boundary {
        sys::ATK_TEXT_BOUNDARY_CHAR => Part::Character,
        sys::ATK_TEXT_BOUNDARY_WORD_START => Part::WordStart,
        sys::ATK_TEXT_BOUNDARY_WORD_END => Part::WordEnd,
        sys::ATK_TEXT_BOUNDARY_SENTENCE_END | sys::ATK_TEXT_BOUNDARY_LINE_END => Part::LineEnd,
        _ => Part::LineStart,
    }
}

unsafe extern "C" fn get_text_at_offset(
    text: *mut sys::AtkText,
    at: c_int,
    boundary: sys::AtkTextBoundary,
    start: *mut c_int,
    end: *mut c_int,
) -> *mut c_char {
    parted(text, at, bounded(boundary), Spoken::around, (start, end))
}

unsafe extern "C" fn get_text_before_offset(
    text: *mut sys::AtkText,
    at: c_int,
    boundary: sys::AtkTextBoundary,
    start: *mut c_int,
    end: *mut c_int,
) -> *mut c_char {
    parted(text, at, bounded(boundary), Spoken::before, (start, end))
}

unsafe extern "C" fn get_text_after_offset(
    text: *mut sys::AtkText,
    at: c_int,
    boundary: sys::AtkTextBoundary,
    start: *mut c_int,
    end: *mut c_int,
) -> *mut c_char {
    parted(text, at, bounded(boundary), Spoken::after, (start, end))
}

unsafe extern "C" fn get_string_at_offset(
    text: *mut sys::AtkText,
    at: c_int,
    granularity: sys::AtkTextGranularity,
    start: *mut c_int,
    end: *mut c_int,
) -> *mut c_char {
    let part = match granularity {
        sys::ATK_TEXT_GRANULARITY_CHAR => Part::Character,
        sys::ATK_TEXT_GRANULARITY_WORD => Part::WordStart,
        _ => Part::LineStart,
    };
    parted(text, at, part, Spoken::around, (start, end))
}

unsafe extern "C" fn get_character_at_offset(text: *mut sys::AtkText, at: c_int) -> u32 {
    let found = on(text, '\0', |view| {
        view.text()?.character(usize::try_from(at).ok()?)
    });
    u32::from(found)
}

unsafe extern "C" fn get_character_count(text: *mut sys::AtkText) -> c_int {
    on(text, 0, |view| Some(int(view.text()?.count())))
}

unsafe extern "C" fn get_caret_offset(text: *mut sys::AtkText) -> c_int {
    on(text, 0, |view| Some(int(view.text()?.caret())))
}

unsafe extern "C" fn get_n_selections(text: *mut sys::AtkText) -> c_int {
    on(text, 0, |view| view.text()?.selection().map(|_| 1))
}

unsafe extern "C" fn get_selection(
    text: *mut sys::AtkText,
    number: c_int,
    start: *mut c_int,
    end: *mut c_int,
) -> *mut c_char {
    let found = on(text, None, |view| {
        let text = view.text().filter(|_| number == 0)?;
        let (start, end) = text.selection()?;
        Some(Some((text.slice(start, end), start, end)))
    });
    let (said, from, to) = match found {
        Some((said, from, to)) => (Some(said), from, to),
        None => (None, 0, 0),
    };
    put(start, int(from));
    put(end, int(to));
    said.to_glib_full()
}

unsafe extern "C" fn get_run_attributes(
    text: *mut sys::AtkText,
    _at: c_int,
    start: *mut c_int,
    end: *mut c_int,
) -> *mut sys::AtkAttributeSet {
    put(start, 0);
    put(end, on(text, 0, |view| Some(int(view.text()?.count()))));
    std::ptr::null_mut()
}

unsafe extern "C" fn get_character_extents(
    text: *mut sys::AtkText,
    at: c_int,
    x: *mut c_int,
    y: *mut c_int,
    width: *mut c_int,
    height: *mut c_int,
    from: sys::AtkCoordType,
) {
    let edges = on(text, [0; 4], |view| {
        view.extents(offset(at), offset(at).saturating_add(1), from)
    });
    for (place, edge) in [x, y, width, height].into_iter().zip(edges) {
        put(place, edge);
    }
}

unsafe extern "C" fn get_range_extents(
    text: *mut sys::AtkText,
    start: c_int,
    end: c_int,
    from: sys::AtkCoordType,
    room: *mut sys::AtkTextRectangle,
) {
    let [x, y, width, height] = on(text, [0; 4], |view| {
        view.extents(offset(start), until(end), from)
    });
    let edges = sys::AtkTextRectangle {
        x,
        y,
        width,
        height,
    };
    if !room.is_null() {
        // SAFETY: a place that ATK's caller gives is a rectangle of its own for the length of the
        // call.
        unsafe { *room = edges };
    }
}

unsafe extern "C" fn get_offset_at_point(
    text: *mut sys::AtkText,
    x: c_int,
    y: c_int,
    from: sys::AtkCoordType,
) -> c_int {
    on(text, -1, |view| view.under((x, y), from).map(int))
}

/// The widget that holds a terminal's place in the accessibility tree, beside the page under it.
/// It is never shown, so it takes no room, draws nothing and has no keyboard of its own.
#[derive(Default)]
pub struct Stand {
    view: OnceCell<Weak<Inner>>,
}

#[glib::object_subclass]
impl ObjectSubclass for Stand {
    const NAME: &'static str = "CrazyAgentTerminalPlace";
    type Type = Place;
    type ParentType = gtk::Widget;

    fn class_init(class: &mut Self::Class) {
        let class = class.upcast_ref_mut::<gtk::Widget>().as_mut();
        // SAFETY: the class is being made, and the type is one of a widget's accessible object.
        unsafe {
            gtk::ffi::gtk_widget_class_set_accessible_type(
                class,
                Terminal::static_type().into_glib(),
            );
        }
        // SAFETY: the class is being made.
        unsafe { gtk::ffi::gtk_widget_class_set_accessible_role(class, sys::ATK_ROLE_TERMINAL) };
    }
}

impl ObjectImpl for Stand {}
impl WidgetImpl for Stand {}

glib::wrapper! {
    pub struct Place(ObjectSubclass<Stand>)
        @extends gtk::Widget;
}

/// A view that shows, in the tree until it is dropped. The widget goes before the view, so its object
/// can still be read while GTK says that it is gone, and answers nothing once the view went too.
struct Shown {
    inner: Rc<Inner>,
    place: Place,
}

impl Shown {
    /// Puts a view in the tree, beside its page. Inputs: the page and the view. Output: it, or none
    /// for a page in a container that takes no other widget.
    fn new(page: &gtk::Widget, inner: Rc<Inner>) -> Option<Shown> {
        let beside = page.parent()?.downcast::<gtk::Container>().ok()?;
        if beside.is::<gtk::Bin>() || beside.in_destruction() {
            return None;
        }
        let place: Place = glib::Object::new();
        place.set_has_window(false);
        place.set_no_show_all(true);
        place.imp().view.set(Rc::downgrade(&inner)).ok()?;
        beside.add(&place);
        Some(Shown { place, inner })
    }
}

impl Drop for Shown {
    /// Takes the view out of the tree, where its object says that it is gone.
    fn drop(&mut self) {
        let armed = self.inner.armed.borrow_mut().take();
        if let Some(armed) = armed {
            armed.remove();
        }
        // SAFETY: the widget is this view's own, and nothing else uses it.
        unsafe { self.place.destroy() };
    }
}

/// What gives one terminal to screen readers, in the tree of its window beside its page. A view
/// that is hidden or covered is not in it. It outlives what the view draws into. Every call belongs
/// on GTK's thread.
pub struct Reader {
    page: WeakRef<gtk::Widget>,
    label: String,
    host: Rc<Host>,
    shown: Option<Shown>,
}

impl Reader {
    /// Makes a reader of a view that does not show yet. Inputs: the page, the name a reader says,
    /// what gives the screen while it is as the last frame showed it, and what gives the view the
    /// keyboard in a later turn. Output: it.
    pub fn new(
        page: &gtk::Widget,
        label: &str,
        screen: impl Fn() -> Option<Grid> + 'static,
        focus: impl Fn() + 'static,
    ) -> Reader {
        Reader {
            page: page.downgrade(),
            label: label.to_owned(),
            host: Rc::new(Host {
                screen: Box::new(screen),
                focus: Box::new(focus),
            }),
            shown: None,
        }
    }

    /// Puts the view in the tree at its place, or takes it out. Input: its box in the page in CSS
    /// pixels, or none for a view that does not show.
    pub fn place(&mut self, css: Option<[f64; 4]>) {
        let Some(css) = css else {
            self.shown = None;
            return;
        };
        if let Some(shown) = self.shown.as_ref() {
            return shown.inner.css.set(css);
        }
        let Some(page) = self.page.upgrade() else {
            return;
        };
        let inner = Inner {
            page: self.page.clone(),
            label: self.label.clone(),
            css: Cell::new(css),
            host: Rc::clone(&self.host),
            voice: WeakRef::new(),
            script: RefCell::default(),
            keyed: Cell::new(false),
            told_keyed: Cell::new(false),
            telling: RefCell::default(),
            taken: Cell::new(false),
            asked: Cell::new(None),
            armed: RefCell::default(),
            last: Cell::new(None),
        };
        self.shown = Shown::new(&page, Rc::new(inner));
    }

    /// Takes the frame the view has just drawn, and has a listener told of it in a later turn.
    /// Inputs: the cell geometry, the terminal the frame came from and whether the view has the
    /// keyboard.
    pub fn drawn(&self, geometry: Geometry, term: &Term<Replies>, keyed: bool) {
        let Some(Shown { inner, .. }) = self.shown.as_ref() else {
            return;
        };
        let [_, _, width, height] = inner.css.get();
        inner.keyed.set(keyed);
        let mut script = inner.script.borrow_mut();
        script.drawn(geometry, (width, height), term);
        #[cfg(test)]
        BUILT.set(BUILT.get().max(script.built()));
        drop(script);
        inner.arm();
    }
}
