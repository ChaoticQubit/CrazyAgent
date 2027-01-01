use std::cell::{Cell, RefCell};
use std::ffi::{c_int, c_uint};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gtk::gdk::{self, EventKey, EventType, ModifierType, ScrollDirection};
use gtk::glib::object::ObjectType;
use gtk::glib::translate::ToGlibPtr;
use gtk::glib::{self, Propagation, SignalHandlerId, WeakRef};
use gtk::prelude::*;

use super::caught;
use super::clip::{Board, Clip};
use super::handed::{Handed, Key};
use super::ime::{Composer, REST};
use super::keys::{self, Command, Mods, Stroke};
use super::place::{Rect, rect};
use super::seat::{At, LEFT, MIDDLE, RIGHT, Route, Seat, Ticket};
use super::surface::UNAVAILABLE;
use crate::event::ViewEvent;
use crate::mouse::Limits;
use crate::screen::Frame;

/// The most layouts one X or Wayland keymap holds.
const LAYOUTS: i32 = 4;

/// The most windows between an event's own and the page's.
const DEPTH_MAX: usize = 16;

/// How long what the owner does after a paste waits for its text. An app that is slow to hand over
/// the most text a paste takes still makes it, and a clipboard whose app hangs holds the keyboard
/// for no longer than a pause; GTK itself gives up after 30 seconds on X11 and never on Wayland.
const PASTE_WAIT: Duration = Duration::from_secs(2);

/// Prints a step of a key with the clock `WAYLAND_DEBUG` prints. Input: the step.
#[cfg(test)]
pub(super) fn trace(step: &str) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let now = now.map_or(0, |now| now.as_micros()) as u32;
    eprintln!("[{}.{:03}] TRACE {step}", now / 1_000, now % 1_000);
}

/// The bit of a key's state that IBus and Fcitx set on a key they took and put back in GTK's line.
const PUT_BACK: u32 = 1 << 25;

/// A handler on a GTK object, disconnected when dropped unless the object let go of it first.
pub struct Signal {
    on: WeakRef<glib::Object>,
    id: Option<SignalHandlerId>,
}

impl Signal {
    /// Keeps a handler. Inputs: the object and the handler's number on it. Output: it.
    pub fn new(on: &impl IsA<glib::Object>, id: SignalHandlerId) -> Signal {
        Signal {
            on: on.upcast_ref::<glib::Object>().downgrade(),
            id: Some(id),
        }
    }
}

impl Drop for Signal {
    /// Disconnects a handler its object still has.
    fn drop(&mut self) {
        let Some((on, id)) = self.on.upgrade().zip(self.id.take()) else {
            return;
        };
        // SAFETY: `on` is held for the call, which only looks the handler's number up.
        let held = unsafe {
            glib::gobject_ffi::g_signal_handler_is_connected(
                on.as_object_ref().to_glib_none().0,
                id.as_raw(),
            )
        };
        if held != glib::ffi::GFALSE {
            on.disconnect(id);
        }
    }
}

/// The modifiers GDK reports that the key map reads. Lock keys, pointer buttons and an input
/// method's own mark are none. Input: GDK's state. Output: the modifiers.
fn mods(state: ModifierType) -> Mods {
    let desktop = ModifierType::SUPER_MASK | ModifierType::HYPER_MASK | ModifierType::MOD4_MASK;
    Mods {
        shift: state.contains(ModifierType::SHIFT_MASK),
        control: state.contains(ModifierType::CONTROL_MASK),
        alt: state.contains(ModifierType::MOD1_MASK),
        desktop: state.intersects(desktop),
    }
}

/// The press the key map reads for a key event. Input: the event. Output: the press.
fn stroke(event: &EventKey) -> Stroke {
    let state = event.state();
    let mods = mods(state);
    let keymap = event
        .window()
        .and_then(|window| gdk::Keymap::for_display(&window.display()));
    let code = u32::from(event.hardware_keycode());
    let layouts = (0..LAYOUTS).filter_map(|layout| {
        let found = keymap
            .as_ref()?
            .translate_keyboard_state(code, state, layout)?;
        Some(found.0)
    });
    let key = keys::latin(*event.keyval(), mods, layouts);
    Stroke {
        key,
        typed: gdk::keys::Key::from(key).to_unicode(),
        mods,
    }
}

/// Whether a button other than one is down. Inputs: GDK's state and the button. Output: the
/// answer.
fn others_down(state: ModifierType, button: u32) -> bool {
    [
        (LEFT, ModifierType::BUTTON1_MASK),
        (MIDDLE, ModifierType::BUTTON2_MASK),
        (RIGHT, ModifierType::BUTTON3_MASK),
    ]
    .into_iter()
    .any(|(other, mask)| other != button && state.contains(mask))
}

/// The desktop's double-click limits, held to sane ones. Output: the limits.
fn limits() -> Limits {
    let (time, distance) = gtk::Settings::default().map_or((400, 5), |settings| {
        (
            settings.gtk_double_click_time(),
            settings.gtk_double_click_distance(),
        )
    });
    let reach = 2 * distance.clamp(0, 100);
    Limits {
        time_ms: time.clamp(1, 5_000).unsigned_abs(),
        box_px: (reach, reach),
    }
}

/// How far a scroll event goes up or down. Input: the event. Output: GDK's units, down positive,
/// and 0 for a sideways one.
fn scrolled(event: &gdk::Event) -> f64 {
    match event.scroll_direction() {
        Some(ScrollDirection::Up) => -1.0,
        Some(ScrollDirection::Down) => 1.0,
        Some(ScrollDirection::Left | ScrollDirection::Right) => 0.0,
        _ => event.scroll_deltas().map_or(0.0, |(_, down)| down),
    }
}

/// Where a pointer event is on the page. Inputs: the page and the event. Output: the point in the
/// page's logical pixels, or none for an event of no window in the page.
fn on_page(page: &gtk::Widget, event: &gdk::Event) -> Option<(f64, f64)> {
    let over = page.window()?;
    let mut window = event.window()?;
    let mut point = event.coords()?;
    for _ in 0..DEPTH_MAX {
        if window == over {
            return Some(point);
        }
        point = window.coords_to_parent(point.0, point.1);
        window = window.effective_parent()?;
    }
    None
}

thread_local! {
    /// Every view that takes input, so that one window's keyboard is one view's.
    static VIEWS: RefCell<Vec<Weak<Inner>>> = const { RefCell::new(Vec::new()) };

    /// The keys the input methods of all views have.
    static HANDED: RefCell<Handed> = RefCell::default();

    /// GTK's number for `first_look`, or 0 before a view first had keys.
    static LOOK: Cell<c_uint> = const { Cell::new(0) };
}

/// Has GTK show every key to `first_look` ahead of the input methods loaded so far. IBus and Fcitx
/// take a key by a snooper of their own, before any widget has it, and GTK asks the latest first.
fn look_first() {
    let old = LOOK.take();
    // SAFETY: it runs on GTK's thread, `old` is this function's own and was not removed since, and
    // `first_look` lives as long as the program and reads no data of its own.
    let look = unsafe {
        if old != 0 {
            gtk::ffi::gtk_key_snooper_remove(old);
        }
        gtk::ffi::gtk_key_snooper_install(Some(first_look), std::ptr::null_mut())
    };
    LOOK.set(look);
}

/// GTK's call with a key no widget and no input method has seen. Inputs: the widget with GTK's
/// grab, the key event and no data. Output: whether the key ends here, for everyone.
unsafe extern "C" fn first_look(
    _grab: *mut gtk::ffi::GtkWidget,
    event: *mut gdk::ffi::GdkEventKey,
    _data: glib::ffi::gpointer,
) -> c_int {
    // SAFETY: GTK hands over the key event it is about to deliver, which outlives the call.
    let event = unsafe { &*event };
    let goes = caught(true, || goes_on(event));
    #[cfg(test)]
    trace(&format!(
        "snooper {:?} state {:#x} goes {goes}",
        key(event),
        event.state
    ));
    c_int::from(!goes)
}

/// Notes a new key that a view's input method is about to have, which the view hears from a new
/// press on, and stops one a method puts back after the turn it was typed in. Input: the event.
/// Output: whether the key goes on.
fn goes_on(event: &gdk::ffi::GdkEventKey) -> bool {
    let (key, now) = (key(event), Instant::now());
    if put_back(event) {
        return HANDED.with_borrow_mut(|handed| handed.back(key, now));
    }
    HANDED.with_borrow_mut(|handed| handed.take(key, now));
    if key.down {
        hear_again();
    }
    true
}

/// Has the view that keys go to hear its input method, if one does.
fn hear_again() {
    let keyed = VIEWS.with(|views| {
        let views = views.borrow();
        let mut views = views.iter().filter_map(Weak::upgrade);
        views.find(|view| view.seat.borrow().active())
    });
    if let Some(view) = keyed.filter(|view| !view.composer.borrow().hears()) {
        view.composer.borrow_mut().hear();
    }
}

fn key(event: &gdk::ffi::GdkEventKey) -> Key {
    Key {
        time_ms: event.time,
        code: event.hardware_keycode,
        down: event.type_ == gdk::ffi::GDK_KEY_PRESS,
    }
}

fn put_back(event: &gdk::ffi::GdkEventKey) -> bool {
    event.state & PUT_BACK != 0
}

/// What takes a board's text for the program, or none when there is no text to paste.
type Typing = Box<dyn FnOnce(Option<String>)>;

/// What a view's handlers share. No borrow of it is held while the host, GTK's focus, the input
/// method or a board is called, as each may call back.
struct Inner {
    toplevel: WeakRef<gtk::Window>,
    page: WeakRef<gtk::Widget>,
    seat: RefCell<Seat>,
    back: RefCell<Option<WeakRef<gtk::Widget>>>,
    cursor: Cell<(f64, f64)>,
    method: gtk::IMMulticontext,
    composer: RefCell<Composer>,
    turn: Cell<u64>,
    spoke: Cell<bool>,
    clip: Rc<Clip>,
    tell: Box<dyn Fn(ViewEvent)>,
    closed: Cell<bool>,
    #[cfg(test)]
    bells: Cell<usize>,
}

/// Runs a handler's work on a view that is still open. A panic in it closes the view's input,
/// gives the page its keyboard back and goes no further. Inputs: the view, the answer without it
/// and the work. Output: the work's answer.
fn with<T>(view: &Weak<Inner>, otherwise: T, work: impl FnOnce(&Rc<Inner>) -> T) -> T {
    let Some(view) = view.upgrade().filter(|view| !view.closed.get()) else {
        return otherwise;
    };
    match caught(None, || Some(work(&view))) {
        Some(answer) => answer,
        None => {
            caught((), || view.close());
            otherwise
        }
    }
}

impl Inner {
    fn send(&self, event: ViewEvent) {
        if !self.closed.get() {
            #[cfg(test)]
            trace(&format!("told {event:?}"));
            (self.tell)(event);
        }
    }

    /// Tells the host an event: at once, or behind a paste that waits for its board when it is for
    /// the program. Input: the event.
    fn pass(&self, event: ViewEvent) {
        let waits = self.seat.borrow().in_line(&event);
        if !waits {
            return self.send(event);
        }
        self.seat.borrow_mut().wait(event);
        self.send_ready();
    }

    /// Tells the host what the program may have now, in order, and the owner when a paste failed.
    fn send_ready(&self) {
        loop {
            let ready = self.seat.borrow_mut().ready();
            let Some(event) = ready else {
                break;
            };
            self.send(event);
        }
        let failed = self.seat.borrow_mut().failed();
        if failed {
            self.ring();
        }
    }

    /// Rings the desktop's bell for what the owner did in vain, unless they turned GTK's off.
    fn ring(&self) {
        #[cfg(test)]
        self.bells.set(self.bells.get() + 1);
        if let Some(page) = self.page.upgrade() {
            page.error_bell();
        }
    }

    /// Changes what the view may take and tells the host when its keys start or stop. Inputs: the
    /// change, and whether the page gets the keyboard back when the view lets go of it.
    fn change(&self, back: bool, change: impl FnOnce(&mut Seat) -> Option<bool>) {
        let (had, changed, has) = {
            let mut seat = self.seat.borrow_mut();
            let had = seat.keyboard();
            let changed = change(&mut seat);
            (had, changed, seat.keyboard())
        };
        if changed == Some(false) {
            self.leave_method();
        }
        self.send_ready();
        if let Some(active) = changed {
            self.send(ViewEvent::Focus(active));
        }
        if changed == Some(true) {
            self.enter_method();
        }
        if had && !has {
            let widget = self.back.borrow_mut().take();
            if back {
                self.hand_back(widget);
            }
        }
    }

    /// Has the desktop's input method read the view's keys, and hears it from here on.
    fn enter_method(&self) {
        if !self.seat.borrow().active() {
            return;
        }
        let over = self.page.upgrade().and_then(|page| page.window());
        self.turn.set(HANDED.with_borrow_mut(Handed::begin));
        self.composer.borrow_mut().hear();
        self.method.set_client_window(over.as_ref());
        self.place_method();
        self.method.focus_in();
        look_first();
    }

    /// Ends what the input method composes, with nothing sent, and its reading of the view's keys.
    /// A method may commit what it composed as it is told so, which is not heard.
    fn leave_method(&self) {
        HANDED.with_borrow_mut(|handed| handed.end(self.turn.get()));
        let told = self.composer.borrow_mut().end();
        self.method.reset();
        self.method.focus_out();
        self.method.set_client_window(None);
        told.into_iter().for_each(|event| self.send(event));
    }

    /// Ends what the input method composes, with nothing sent, in a view that keeps its keys. A
    /// method may commit what it had in answer, also later, so one that had marked text or a key
    /// is heard again only from the next press of a key on, or as `wait_to_hear` says. One that
    /// had neither stays heard, as it may type with no key, such as an on-screen keyboard does.
    fn drop_marked(self: &Rc<Self>) {
        if !self.composer.borrow().hears() {
            return;
        }
        let told = self.composer.borrow_mut().end();
        let keys = HANDED.with_borrow_mut(|handed| handed.holds(Instant::now()));
        self.method.reset();
        if told.is_none() && !keys && self.seat.borrow().active() {
            self.composer.borrow_mut().hear();
        }
        self.wait_to_hear();
        told.into_iter().for_each(|event| self.send(event));
    }

    /// Has an ended input method heard again with no key pressed, `REST` after it shows no marked
    /// text of its own, which says that it is through with the end. A method that hangs still
    /// shows it, and is not heard.
    fn wait_to_hear(self: &Rc<Self>) {
        if self.composer.borrow().hears() || !self.seat.borrow().active() {
            return;
        }
        let shows = !self.method.preedit_string().0.is_empty();
        if !shows && self.composer.borrow_mut().cleared(Instant::now()) {
            self.hear_after_rest();
        }
    }

    /// Hears the input method once it has rested, and later while it still has a key of this
    /// turn, which it may yet answer with a text. A key it never gives back counts for as long as
    /// `Handed` keeps it.
    fn hear_after_rest(self: &Rc<Self>) {
        let view = Rc::downgrade(self);
        glib::timeout_add_local_once(REST, move || {
            with(&view, (), |view| {
                let rested = view.composer.borrow().rested(Instant::now());
                if !rested || !view.seat.borrow().active() {
                    return;
                }
                if HANDED.with_borrow_mut(|handed| handed.holds(Instant::now())) {
                    return view.hear_after_rest();
                }
                view.composer.borrow_mut().hear();
                view.place_method();
                view.composed();
            });
        });
    }

    /// Tells the input method where the cursor is on the page, when that changed.
    fn place_method(&self) {
        let area = self.seat.borrow().keyed();
        let place = area.and_then(|area| self.composer.borrow_mut().place(area));
        if let Some(Rect { x, y, w, h }) = place {
            let place = gdk::Rectangle::new(x, y, w, h);
            self.method.set_cursor_location(&place);
        }
    }

    /// Moves the input method's window with the marked text.
    fn follow_marked(&self) {
        let composing = self.composer.borrow().marked().is_some();
        if composing {
            self.place_method();
        }
    }

    /// Hands a key to the input method. Input: the event. Output: whether the method took it. One
    /// that answers later takes every key and puts those it leaves back in GTK's line, marked. What
    /// it commits at once is the key's own text, and heard even while the method is not.
    fn method_takes(self: &Rc<Self>, event: &EventKey) -> bool {
        let unheard = !self.composer.borrow().hears();
        if unheard {
            self.composer.borrow_mut().hear();
        }
        self.place_method();
        self.spoke.set(false);
        let taken = self.method.filter_keypress(event);
        #[cfg(test)]
        trace(&format!(
            "method {:?} taken {taken} spoke {}",
            key(event.as_ref()),
            self.spoke.get()
        ));
        if !taken || self.spoke.get() {
            self.done(event);
        }
        if unheard {
            let told = self.composer.borrow_mut().end();
            self.wait_to_hear();
            told.into_iter().for_each(|event| self.send(event));
        }
        taken
    }

    /// Notes that the input method left a key or is done with it. A method that answers at once
    /// may have marked the event as put back by now, so its mark says nothing here. Input: the
    /// event.
    fn done(&self, event: &EventKey) {
        HANDED.with_borrow_mut(|handed| handed.done(key(event.as_ref())));
    }

    /// Shows what the input method composes now.
    fn composed(self: &Rc<Self>) {
        if !self.composer.borrow().hears() {
            return self.wait_to_hear();
        }
        let (text, _, caret) = self.method.preedit_string();
        let told = self.composer.borrow_mut().mark(&text, caret);
        told.into_iter().for_each(|event| self.send(event));
    }

    /// Types what the input method committed, in line with the keys around it. A text too long to
    /// wait for a paste goes with that paste, whole. Input: the text.
    fn committed(&self, text: &str) {
        self.spoke.set(true);
        let typed = self.composer.borrow().commit(text);
        for event in typed {
            let room = self.seat.borrow_mut().wait(event);
            self.send_ready();
            if !room || !self.composer.borrow().hears() {
                break;
            }
        }
    }

    /// Gives the keyboard to the widget that had it, while that and the window live. Input: the
    /// widget.
    fn hand_back(&self, widget: Option<WeakRef<gtk::Widget>>) {
        let widget = widget.and_then(|widget| widget.upgrade());
        let (Some(widget), Some(toplevel)) = (widget, self.toplevel.upgrade()) else {
            return;
        };
        let ours = widget.toplevel().as_ref() == Some(toplevel.upcast_ref());
        if ours && !widget.in_destruction() && !toplevel.in_destruction() {
            widget.grab_focus();
        }
    }

    /// Takes the window's keyboard from the page, or from another view over it, and remembers
    /// which widget of the page had it. A view that takes no input takes no keyboard.
    fn take_keyboard(self: &Rc<Self>) {
        let wants = {
            let seat = self.seat.borrow();
            !self.closed.get() && seat.open() && !seat.keyboard()
        };
        let Some(toplevel) = self.toplevel.upgrade().filter(|_| wants) else {
            return;
        };
        let others: Vec<Rc<Inner>> = VIEWS.with(|views| {
            let views = views.borrow();
            let others = views.iter().filter_map(Weak::upgrade);
            others.filter(|other| !Rc::ptr_eq(other, self)).collect()
        });
        let mut had = toplevel.focused_widget().map(|widget| widget.downgrade());
        for other in others {
            if other.toplevel.upgrade().as_ref() != Some(&toplevel) {
                continue;
            }
            let theirs = other.back.borrow().clone();
            if other.seat.borrow().keyboard() {
                had = had.or(theirs);
                other.change(false, |seat| seat.give(false));
            }
        }
        if self.closed.get() || !self.seat.borrow().open() {
            return self.hand_back(had);
        }
        toplevel.set_focus(None::<&gtk::Widget>);
        *self.back.borrow_mut() = had;
        self.change(true, |seat| seat.give(true));
    }

    /// Ends the view's input: nothing more is told, and the page has the keyboard again.
    fn close(&self) {
        if self.closed.replace(true) {
            return;
        }
        self.change(true, |seat| {
            seat.lost();
            seat.show(false)
        });
    }

    /// A key going down, ahead of the page. The input method has it before anything else, so that
    /// what it leaves, and answers later, keeps its place among the keys; only the desktop's own
    /// chords pass it by. Input: the event. Output: whether GTK goes
    /// on with the key, as it does while the keyboard is the page's.
    fn key_down(self: &Rc<Self>, event: &EventKey) -> Propagation {
        #[cfg(test)]
        trace(&format!(
            "key_down {:?} active {} hears {}",
            key(event.as_ref()),
            self.seat.borrow().active(),
            self.composer.borrow().hears()
        ));
        if !self.seat.borrow().active() {
            return Propagation::Proceed;
        }
        let stroke = stroke(event);
        let command = keys::command(stroke);
        let desktops = command == Some(Command::Desktop);
        if !desktops && (self.method_takes(event) || !self.seat.borrow().active()) {
            return Propagation::Stop;
        }
        match command {
            Some(Command::Desktop) => {
                self.done(event);
                return Propagation::Proceed;
            }
            Some(Command::Copy) => self.send(ViewEvent::Copy),
            Some(Command::Paste) => self.paste(Board::Clipboard),
            Some(Command::Menu) => self.send(ViewEvent::Menu {
                point: self.cursor.get(),
            }),
            None => {
                if let Some(input) = keys::input(stroke) {
                    self.pass(ViewEvent::Key(input));
                }
            }
        }
        Propagation::Stop
    }

    /// A key going up, ahead of the page. Only the input method reads it. Input: the event.
    /// Output: as `key_down`.
    fn key_up(self: &Rc<Self>, event: &EventKey) -> Propagation {
        if !self.seat.borrow().active() {
            return Propagation::Proceed;
        }
        self.method_takes(event);
        Propagation::Stop
    }

    /// Asks a board for what the owner pastes with the key or click being handled. Input: the
    /// board.
    fn paste(self: &Rc<Self>, board: Board) {
        self.ask(|take| self.clip.read(board, take));
    }

    /// Keeps a place for a paste in the line while a board is asked for its text. The paste fails
    /// after `PASTE_WAIT`. Input: the question, which takes what the answer goes to and says
    /// whether the board was asked.
    fn ask(self: &Rc<Self>, question: impl FnOnce(Typing) -> bool) {
        let ticket = self.seat.borrow_mut().ticket();
        let Some(ticket) = ticket else {
            return self.send_ready();
        };
        let place = ticket.place();
        if !question(self.typing(ticket)) {
            self.seat.borrow_mut().withdraw(place);
        }
        self.send_ready();
        if self.seat.borrow().waits_for(place) {
            let view = Rc::downgrade(self);
            glib::timeout_add_local_once(PASTE_WAIT, move || {
                with(&view, (), |view| view.give_up(place));
            });
        }
    }

    /// Fails a paste that still waits for its board. Input: its place.
    fn give_up(&self, place: u64) {
        self.seat.borrow_mut().give_up(place);
        self.send_ready();
    }

    /// What types a board's answer, as one paste, unless the view was closed, lost its keyboard or
    /// its place, or gave the question up since. Input: the question's ticket. Output: it.
    fn typing(self: &Rc<Self>, ticket: Ticket) -> Typing {
        let view = Rc::downgrade(self);
        Box::new(move |text| {
            with(&view, (), |view| {
                view.seat.borrow_mut().answer(ticket, text);
                view.send_ready();
            });
        })
    }

    /// A pointer event of the page, ahead of the page and of the input method, which may commit
    /// what it composes at a left press beside the view too. Input: the event. Output: whether GTK
    /// goes on with it, as it does with any that is not the view's.
    fn pointer(self: &Rc<Self>, event: &gdk::Event) -> Propagation {
        let kind = event.event_type();
        if kind == EventType::GrabBroken {
            let lost = self.seat.borrow_mut().lost();
            lost.into_iter().for_each(|release| self.pass(release));
            return Propagation::Proceed;
        }
        let ours = matches!(
            kind,
            EventType::ButtonPress
                | EventType::DoubleButtonPress
                | EventType::TripleButtonPress
                | EventType::ButtonRelease
                | EventType::MotionNotify
                | EventType::Scroll
        );
        let point = self.page.upgrade().filter(|_| ours);
        let Some(point) = point.and_then(|page| on_page(&page, event)) else {
            return Propagation::Proceed;
        };
        let state = event.state().unwrap_or(ModifierType::empty());
        let button = event.button().unwrap_or(0);
        let at = At {
            point,
            time_ms: event.time(),
            shift: state.contains(ModifierType::SHIFT_MASK),
        };
        let route = {
            let mut seat = self.seat.borrow_mut();
            match kind {
                EventType::ButtonPress => {
                    seat.press(button, at, others_down(state, button), limits())
                }
                EventType::ButtonRelease => seat.release(button, at),
                EventType::MotionNotify => seat.moved(at),
                EventType::Scroll => seat.scroll(at, scrolled(event)),
                _ => seat.repeat(),
            }
        };
        match route {
            Route::Page => {
                if kind == EventType::ButtonPress && button == LEFT {
                    self.drop_marked();
                }
                return Propagation::Proceed;
            }
            Route::Held => {}
            Route::Tell(event) => self.pass(event),
            Route::Select(release) => {
                self.pass(release);
                self.send(ViewEvent::Selected);
            }
            Route::Press(event) => {
                self.take_keyboard();
                self.drop_marked();
                self.pass(event);
            }
            Route::Paste => {
                self.take_keyboard();
                self.drop_marked();
                self.paste(Board::Primary);
            }
        }
        Propagation::Stop
    }
}

/// One view's input on Linux. It reads the keys of its window while the owner gave it the
/// keyboard, and the pointer over its box on the page, both before the page does, and tells its
/// host the same events the other systems' views tell. Every call belongs on GTK's thread.
pub struct Signals {
    held: Vec<Signal>,
    inner: Rc<Inner>,
}

impl Signals {
    /// Connects a view, hidden and with no place. Inputs: the window, the page in it, the boards
    /// and what is told each event. Output: the input, or
    /// `native_terminal_surface_unavailable` for a page that is not in the window or has no
    /// window of its own.
    pub fn new(
        toplevel: &gtk::Window,
        page: &gtk::Widget,
        clip: Rc<Clip>,
        tell: impl Fn(ViewEvent) + 'static,
    ) -> Result<Signals, &'static str> {
        let inside = page.toplevel().as_ref() == Some(toplevel.upcast_ref::<gtk::Widget>());
        if !inside || !page.has_window() {
            return Err(UNAVAILABLE);
        }
        page.add_events(
            gdk::EventMask::BUTTON_PRESS_MASK
                | gdk::EventMask::BUTTON_RELEASE_MASK
                | gdk::EventMask::BUTTON_MOTION_MASK
                | gdk::EventMask::SCROLL_MASK
                | gdk::EventMask::SMOOTH_SCROLL_MASK,
        );
        let inner = Rc::new(Inner {
            toplevel: toplevel.downgrade(),
            page: page.downgrade(),
            seat: RefCell::new(Seat::new(toplevel.has_toplevel_focus())),
            back: RefCell::new(None),
            cursor: Cell::new((0.0, 0.0)),
            method: gtk::IMMulticontext::new(),
            composer: RefCell::default(),
            turn: Cell::new(0),
            spoke: Cell::new(false),
            clip,
            tell: Box::new(tell),
            closed: Cell::new(false),
            #[cfg(test)]
            bells: Cell::new(0),
        });
        VIEWS.with(|views| views.borrow_mut().push(Rc::downgrade(&inner)));
        inner.method.set_input_purpose(gtk::InputPurpose::Terminal);
        let held = connect(toplevel, page, &inner);
        Ok(Signals { held, inner })
    }

    /// Moves the view. Input: its box in the page in CSS pixels. Output: ok, or
    /// `native_terminal_rect_invalid`, which leaves it in place.
    pub fn place(&self, css: [f64; 4]) -> Result<(), &'static str> {
        let rect = rect(css)?;
        self.inner.change(true, |seat| seat.place(Some(rect)));
        self.inner.follow_marked();
        Ok(())
    }

    /// Lets the view take input as it shows, or ends a drag and gives the page the keyboard as it
    /// hides or is covered. Input: whether it shows.
    pub fn show(&self, shown: bool) {
        if !shown {
            let lost = self.inner.seat.borrow_mut().lost();
            lost.into_iter()
                .for_each(|release| self.inner.pass(release));
        }
        self.inner.change(true, |seat| seat.show(shown));
    }

    /// Hides a view that another takes the place of: a drag ends, and the owner hears the bell for
    /// a paste that goes with it.
    pub fn retire(&self) {
        if self.inner.seat.borrow().pastes() {
            self.inner.ring();
        }
        self.show(false);
    }

    /// Gives the view its window's keyboard, as a press in it does, or the page. A hidden view
    /// takes none. Input: whether the view gets it.
    pub fn focus(&self, view: bool) {
        if view {
            self.inner.take_keyboard();
        } else {
            self.inner.change(true, |seat| seat.give(false));
        }
    }

    /// Whether the view has its window's keyboard, whoever has the window's. Output: the answer.
    pub fn keyboard(&self) -> bool {
        self.inner.seat.borrow().keyboard()
    }

    /// Drops what waits for a paste, that paste and what is composed, as the program they are for
    /// has ended.
    pub fn forget(&self) {
        self.inner.change(true, |seat| {
            seat.forget();
            None
        });
        self.inner.drop_marked();
    }

    /// What the input method composes, which a frame shows at the cursor. Output: the marked text,
    /// or none while nothing is composed.
    pub fn marked(&self) -> Option<String> {
        self.inner.composer.borrow().marked().map(str::to_owned)
    }

    /// Notes where a frame drew the cursor or the marked text, which the input method's window
    /// follows. Inputs: the frame and the size of a cell in logical pixels. Output: the cell
    /// either begins in, by its row and column, or none for a frame with neither.
    pub fn drawn(&self, frame: &Frame, cell: (f64, f64)) -> Option<(usize, usize)> {
        let first = self.inner.composer.borrow_mut().drawn(frame, cell);
        self.inner.follow_marked();
        first
    }

    /// Notes where the menu key opens the menu. Input: a point of the view, under its cursor.
    pub fn cursor(&self, point: (f64, f64)) {
        self.inner.cursor.set(point);
    }

    /// Notes whether the program reads the mouse, as the pane says after each output. Input:
    /// whether a click with no Shift held goes to it.
    pub fn mouse(&self, reads: bool) {
        self.inner.seat.borrow_mut().reads(reads);
    }

    /// Types the clipboard's text for the page's own Paste command, which the owner clicks and
    /// which comes with no event of GTK's. It lands as a pasted key's text does.
    pub fn paste_command(&self) {
        self.inner.ask(|take| {
            self.inner.clip.read_command(take);
            true
        });
    }
}

impl Drop for Signals {
    /// Disconnects every handler, then gives the page the keyboard the view had.
    fn drop(&mut self) {
        self.held.clear();
        self.inner.close();
        let gone = Rc::downgrade(&self.inner);
        VIEWS.with(|views| views.borrow_mut().retain(|view| !view.ptr_eq(&gone)));
    }
}

/// Connects a view to its window's keys and focus, to its input method, to its page's pointer
/// events, and to the end of both. Inputs: the window, the page and what the handlers share. Output: the handlers.
fn connect(toplevel: &gtk::Window, page: &gtk::Widget, inner: &Rc<Inner>) -> Vec<Signal> {
    let view = || Rc::downgrade(inner);
    let (pressed, released, focused, blurred) = (view(), view(), view(), view());
    let (moved, pointed, unmapped) = (view(), view(), view());
    let (committed, composed) = (view(), view());
    let (window_gone, page_gone) = (view(), view());
    vec![
        Signal::new(
            toplevel,
            toplevel.connect_key_press_event(move |_, event| {
                with(&pressed, Propagation::Proceed, |view| view.key_down(event))
            }),
        ),
        Signal::new(
            toplevel,
            toplevel.connect_key_release_event(move |_, event| {
                with(&released, Propagation::Proceed, |view| view.key_up(event))
            }),
        ),
        Signal::new(
            &inner.method,
            inner.method.connect_commit(move |_, text| {
                with(&committed, (), |view| view.committed(text));
            }),
        ),
        Signal::new(
            &inner.method,
            inner.method.connect_preedit_changed(move |_| {
                with(&composed, (), |view| view.composed());
            }),
        ),
        Signal::new(
            toplevel,
            toplevel.connect_focus_in_event(move |_, _| {
                #[cfg(test)]
                trace("focus in");
                with(&focused, (), |view| {
                    view.change(true, |seat| seat.window(true));
                });
                Propagation::Proceed
            }),
        ),
        Signal::new(
            toplevel,
            toplevel.connect_focus_out_event(move |_, _| {
                #[cfg(test)]
                trace("focus out");
                with(&blurred, (), |view| {
                    view.change(true, |seat| seat.window(false));
                });
                Propagation::Proceed
            }),
        ),
        Signal::new(
            toplevel,
            toplevel.connect_set_focus(move |_, widget| {
                if widget.is_some() {
                    with(&moved, (), |view| {
                        view.change(false, |seat| seat.give(false));
                    });
                }
            }),
        ),
        Signal::new(
            page,
            page.connect_event(move |_, event| {
                with(&pointed, Propagation::Proceed, |view| view.pointer(event))
            }),
        ),
        Signal::new(
            page,
            page.connect_unmap(move |_| {
                with(&unmapped, (), |view| {
                    view.change(true, |seat| seat.give(false));
                });
            }),
        ),
        Signal::new(
            toplevel,
            toplevel.connect_destroy(move |_| with(&window_gone, (), |view| view.close())),
        ),
        Signal::new(
            page,
            page.connect_destroy(move |_| with(&page_gone, (), |view| view.close())),
        ),
    ]
}

#[cfg(test)]
#[path = "signal_tests.rs"]
pub mod tests;
