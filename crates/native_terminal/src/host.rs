#[cfg(target_os = "macos")]
use super::a11y;
use super::codec;
use super::event::{MouseKind, ViewEvent};
#[cfg(any(test, not(target_os = "linux")))]
use super::pane::Pane;
use super::pane::{Action, GRID_MAX, Input};
use super::render::{GPU_FAULT, Shared};
use super::screen;
use super::screen::Geometry;
use super::style::Style;
use super::table::{Entry, Outbox, Table, Told, VIEWS_MAX, changes};
use super::turn::{Arrived, Asked, VIEW_FEDS_MAX, Waiting};
use crate::pane::Replies;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::Term;
use std::cell::{Cell, RefCell};
use std::collections::hash_map::Entry as Slot;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager};
use tokio::sync::{Semaphore, mpsc};

/// The macOS halves of the host: the AppKit view, its place, focus and drawing hand-off.
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
use mac as platform;
/// The Windows halves of the host: the child window over the webview, its place, focus
/// and the frames it posts its render thread.
#[cfg(windows)]
pub(super) mod windows;
#[cfg(windows)]
use self::windows as platform;
#[cfg(windows)]
pub use self::windows::{main, mark_main};
/// The Linux halves of the host: the view over the GTK page, its place, focus and drawing, and the
/// host's turns on GTK's loop.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;

use platform::View;
#[cfg(all(test, target_os = "linux"))]
pub(crate) use platform::in_window as in_window_of;
#[cfg(all(test, target_os = "linux"))]
pub(crate) use platform::main;
#[cfg(all(target_os = "macos", feature = "native-webdriver"))]
pub use platform::{Look, look, trial_scale};

/// The most messages on their way to the main thread, enough for all that views may wait for.
const INBOX_MAX: usize = VIEWS_MAX * VIEW_FEDS_MAX;

/// The most bytes of output one [`Fed::Output`] carries.
pub const OUTPUT_BYTES_MAX: usize = 64 * 1024;

/// The most messages a view's [`Wire`] holds before the view ends as overflowed.
pub const WIRE_MAX: usize = 256;

/// The end code of a view whose typing outran its program.
pub const INPUT_OVERFLOW: &str = "native_terminal_input_overflow";

/// The most rounds the outermost host call spends on events AppKit sent meanwhile.
const SETTLE_ROUNDS: usize = 8;

/// The most host calls parked while a host call further up the main thread's stack holds
/// the state; that call's settle runs them.
const PARKED_MAX: usize = 64;

/// The most times work for the main loop is queued again while the park is full.
const LATER_TRIES: u8 = 8;

/// The cursor blink half period, as the xterm panel blinks.
pub(crate) const BLINK: Duration = Duration::from_millis(600);

/// The code a host's `paint` gives for a frame it did not draw and that leaves the view
/// dirty for the next pass: no surface yet, or a draw the GPU skipped without a fault.
pub(crate) const SKIPPED: &str = "native_terminal_frame_skipped";

/// Host work parked until the call holding the state settles.
type Parked = Box<dyn FnOnce(&mut Native)>;

thread_local! {
    static NATIVE: RefCell<Option<Native>> = const { RefCell::new(None) };
    static OUTBOX: RefCell<Outbox<ViewEvent>> = RefCell::new(Outbox::default());
    static PENDING: Cell<bool> = const { Cell::new(false) };
    static PARKED: RefCell<VecDeque<Parked>> = const { RefCell::new(VecDeque::new()) };
}

static APP: OnceLock<AppHandle> = OnceLock::new();
static INBOX: OnceLock<mpsc::Sender<Arrived>> = OnceLock::new();
static SCHEDULED: AtomicBool = AtomicBool::new(false);
#[cfg(not(target_os = "linux"))]
static BLINKING: AtomicBool = AtomicBool::new(false);
static WAKING: AtomicBool = AtomicBool::new(false);

/// What a native view asks of the program behind it. The view's sender drops when the view
/// is gone.
#[derive(Debug, PartialEq, Eq)]
pub enum Wire {
    /// Bytes to type: what the owner typed or pasted.
    Input(Vec<u8>),
    /// One message: its paste, and the Enter to type once the program has read the paste.
    Message { paste: Vec<u8>, enter: Vec<u8> },
    /// Bytes to type by which the terminal answers a query of the program.
    Reply(Vec<u8>),
    /// The grid the view now draws.
    Resize { cols: u16, rows: u16 },
}

/// Why a view's program no longer answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ending {
    /// The program ended, with its exit code when it has one.
    Exited(Option<i32>),
    /// The connection to the host was lost.
    Lost,
    /// The host refused, with its fixed code.
    Refused(String),
}

/// What a view is told about its program.
#[derive(Debug)]
pub enum Fed {
    /// Output, after `dropped` bytes the bounded buffer no longer held. `quiet` output was
    /// printed before this view, so its queries are not answered again.
    Output {
        view: u64,
        bytes: Vec<u8>,
        dropped: u64,
        quiet: bool,
    },
    /// The program no longer answers; the view keeps what it shows and types nothing more.
    Ended { view: u64, ending: Ending },
}

/// Hands one view what its program did, from any thread and in order.
pub struct Feeder(Arc<Semaphore>);

impl Default for Feeder {
    fn default() -> Self {
        Feeder(Arc::new(Semaphore::new(VIEW_FEDS_MAX)))
    }
}

impl Feeder {
    /// Hands the message over. It waits while the view has [`VIEW_FEDS_MAX`] others to read,
    /// so a program that prints faster than its view reads is slowed down and no other view
    /// is. Input: the message. Output: whether a host takes messages at all.
    pub async fn feed(&self, fed: Fed) -> bool {
        let Some(inbox) = INBOX.get() else {
            return false;
        };
        if inbox.send(self.roomed(fed).await).await.is_err() {
            return false;
        }
        schedule();
        true
    }

    /// The message with the room it takes, once there is some.
    pub(super) async fn roomed(&self, fed: Fed) -> Arrived {
        match self.0.clone().acquire_owned().await {
            Ok(_room) => Arrived { fed, _room },
            Err(_) => unreachable!("the room of a feeder is never closed"),
        }
    }
}

/// What a native view tells its page.
#[derive(serde::Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum NativeEvent {
    Menu {
        x: f64,
        y: f64,
    },
    Mouse {
        on: bool,
    },
    Behind {
        behind: bool,
    },
    /// The view's program no longer answers (`closed` false), or the view itself is gone
    /// (`closed` true).
    Ended {
        code: String,
        closed: bool,
    },
}

/// The longest label a screen reader says for a view, in bytes; a page's open past it is
/// refused.
pub const LABEL_BYTES_MAX: usize = 256;

/// One open checked off the main thread: the calling window, the screen reader label, the
/// page place and the page's viewport height, the style, whether it opens covered, the events
/// channel and where the view's typing goes.
pub struct Open {
    pub window: String,
    pub label: String,
    pub rect: [f64; 4],
    pub viewport: f64,
    pub style: Style,
    pub covered: bool,
    pub typing: bool,
    pub events: Channel<NativeEvent>,
    pub wire: mpsc::Sender<Wire>,
}

/// A view's id and the grid it opened with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opened {
    pub view: u64,
    pub cols: u16,
    pub rows: u16,
}

/// One page call on an open view.
pub enum Command {
    Place([f64; 4], f64),
    Cover(bool),
    Focus,
    Copy(bool),
    Paste(String),
    PasteClipboard,
    Send(String),
    /// Refuses as [`Command::Send`] would, typing nothing, and shows the latest output.
    Ready,
    Jump,
    Close,
}

/// Why host work did not run: no view was ever opened, or a host call further up the main
/// thread's stack holds the state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    Missing,
    Busy,
}

/// Everything the native terminals hold on the main thread.
pub struct Native {
    inbox: mpsc::Receiver<Arrived>,
    table: Table<View>,
    shared: HashMap<u32, Shared>,
    style: Option<Style>,
    shown: bool,
    clip: platform::Clip,
}

fn scale_key(scale: f64) -> u32 {
    let key = (scale.clamp(1.0, 4.0) * 100.0).round() as u32;
    assert!((100..=400).contains(&key));
    key
}

/// Asks the main loop for one drain, coalesced: a burst of events costs one wake. Runs on
/// any thread and never touches the native state itself.
fn schedule() {
    if !SCHEDULED.swap(true, Ordering::AcqRel) {
        #[cfg(target_os = "linux")]
        platform::on_loop(drain);
        #[cfg(not(target_os = "linux"))]
        wake();
    }
}

/// Queues a drain on the app's main loop; on the main thread it goes through the async runtime,
/// as tauri runs a main-thread task inline there.
#[cfg(not(target_os = "linux"))]
fn wake() {
    let Some(app) = APP.get().cloned() else {
        SCHEDULED.store(false, Ordering::Release);
        return;
    };
    if platform::main().is_some() {
        tauri::async_runtime::spawn(async move {
            if app.run_on_main_thread(drain).is_err() {
                SCHEDULED.store(false, Ordering::Release);
            }
        });
        return;
    }
    if app.run_on_main_thread(drain).is_err() {
        SCHEDULED.store(false, Ordering::Release);
    }
}

fn drain() {
    SCHEDULED.store(false, Ordering::Release);
    if let Err((Held::Busy, _)) = with_native(Native::drain) {
        PENDING.with(|pending| pending.set(true));
    }
}

/// Runs work on the native state when it exists and nothing further up this thread holds
/// it, then applies what AppKit sent meanwhile. Input: the work. Output: its result, or why
/// it did not run with the work given back.
fn with_native<T, W: FnOnce(&mut Native) -> T>(work: W) -> Result<T, (Held, W)> {
    assert!(
        platform::main().is_some(),
        "native state is main-thread only"
    );
    NATIVE.with(|cell| {
        let Ok(mut held) = cell.try_borrow_mut() else {
            return Err((Held::Busy, work));
        };
        let Some(native) = held.as_mut() else {
            return Err((Held::Missing, work));
        };
        let out = work(native);
        native.settle();
        Ok(out)
    })
}

/// Runs work on the native state from the main loop after the tasks queued before it. Off Linux
/// it goes through the async runtime, as tauri runs a main-thread task inline on the main
/// thread. Work that finds the state held is parked for the holder's settle, or with the park
/// full queued again, at most `tries` more times. Inputs: the app, the tries left, the work.
fn later(app: &AppHandle, tries: u8, work: impl FnOnce(&mut Native) + Send + 'static) {
    assert!(tries <= LATER_TRIES);
    let again = app.clone();
    let turn = move || {
        let Err((Held::Busy, work)) = with_native(work) else {
            return;
        };
        let room = PARKED.with(|parked| parked.borrow().len() < PARKED_MAX);
        if room {
            PARKED.with(|parked| parked.borrow_mut().push_back(Box::new(work)));
        } else if tries > 0 {
            later(&again, tries - 1, work);
        }
    };
    #[cfg(target_os = "linux")]
    platform::on_loop(turn);
    #[cfg(not(target_os = "linux"))]
    {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let _ = app.run_on_main_thread(turn);
        });
    }
}

/// The sink every view sends its events to: kept in order, applied by the outermost
/// host call, so an event the system sends from inside a host call never re-enters the state. On
/// Linux a panic in that work ends here, as the work may be another view's than the one that tells.
fn sink(page: u64, event: ViewEvent) {
    assert!(page > 0);
    OUTBOX.with(|outbox| outbox.borrow_mut().push(page, event));
    let applied = || {
        let _ = with_native(|_| ());
    };
    #[cfg(target_os = "linux")]
    crate::linux::caught((), applied);
    #[cfg(not(target_os = "linux"))]
    applied();
}

/// The visible grid VoiceOver reads, or none while the state is in use.
#[cfg(target_os = "macos")]
fn screen(page: u64) -> Option<a11y::Grid> {
    NATIVE.with(|cell| {
        let held = cell.try_borrow().ok()?;
        let entry = held.as_ref()?.table.get(page)?;
        entry.pane.term().map(a11y::visible)
    })
}

/// Runs work on the main thread and waits for it without a deadline: a main loop that
/// is gone drops the work and answers `native_terminal_main_busy`. Inputs: the app and the
/// work. Output: its result.
pub async fn on_main<T: Send + 'static>(
    app: &AppHandle,
    work: impl FnOnce(platform::Main) -> T + Send + 'static,
) -> Result<T, &'static str> {
    let _ = APP.set(app.clone());
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let turn = move || {
        if let Some(mtm) = platform::main() {
            let _ = sender.send(work(mtm));
        }
    };
    #[cfg(target_os = "linux")]
    platform::on_loop(turn);
    #[cfg(not(target_os = "linux"))]
    app.run_on_main_thread(turn)
        .map_err(|_| "native_terminal_main_busy")?;
    receiver.await.map_err(|_| "native_terminal_main_busy")
}

/// Opens one view above the calling page's webview; on the main thread. Inputs: the app,
/// the marker, the webview pointer and the checked open. Output: the view and its grid.
///
/// # Errors
///
/// A plain code when no view can be made.
pub fn open(
    app: &AppHandle,
    mtm: platform::Main,
    pointer: platform::Webview,
    open: Open,
) -> Result<Opened, &'static str> {
    let _ = APP.set(app.clone());
    open_on(mtm, pointer, open)
}

/// Opens one view as `open` does, in a process that may have no app. Inputs: the marker, the
/// webview pointer and the checked open. Output: the view and its grid, or a plain code.
pub(crate) fn open_on(
    mtm: platform::Main,
    pointer: platform::Webview,
    open: Open,
) -> Result<Opened, &'static str> {
    NATIVE.with(|cell| {
        if let Ok(mut held) = cell.try_borrow_mut()
            && held.is_none()
        {
            *held = Some(Native::started());
        }
    });
    let opened = with_native(|native| native.open(mtm, pointer, open));
    let opened = opened.map_err(|_| "native_terminal_main_busy")??;
    assert!(opened.view > 0);
    Ok(opened)
}

/// Opens one view above a window's webview, from any thread. Inputs: the window and the
/// checked open. Output: the view and its grid.
///
/// # Errors
///
/// A plain code; `native_terminal_surface_unavailable` on a Linux computer that can draw none.
pub async fn open_over(window: &tauri::Webview, opening: Open) -> Result<Opened, &'static str> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let app = window.app_handle().clone();
    window
        .with_webview(move |webview| {
            let answer = move || {
                let _ = sender.send(open_here(&app, &webview, opening));
            };
            #[cfg(target_os = "linux")]
            platform::on_loop_here(answer);
            #[cfg(not(target_os = "linux"))]
            answer();
        })
        .map_err(|_| "native_terminal_webview_missing")?;
    receiver.await.map_err(|_| "native_terminal_main_busy")?
}

/// Where a point of a webview's page is in its window, as the system's own menus take it, from any
/// thread. Only on Linux may a title bar drawn by the program stand above the page in that window.
/// Inputs: the webview and the point in logical pixels. Output: the point in the window.
///
/// # Errors
///
/// `native_terminal_webview_missing` for a webview that is gone or in no window.
pub async fn in_window<R: tauri::Runtime>(
    webview: &tauri::Webview<R>,
    point: (f64, f64),
) -> Result<(f64, f64), &'static str> {
    #[cfg(target_os = "linux")]
    {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let asked = webview.with_webview(move |webview| {
            let _ = sender.send(platform::in_window(&webview.inner().into(), point));
        });
        asked.map_err(|_| "native_terminal_webview_missing")?;
        receiver
            .await
            .map_err(|_| "native_terminal_webview_missing")?
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = webview;
        Ok(point)
    }
}

#[cfg(target_os = "linux")]
fn open_here(
    app: &AppHandle,
    webview: &tauri::webview::PlatformWebview,
    opening: Open,
) -> Result<Opened, &'static str> {
    let mtm = platform::main().ok_or("native_terminal_main_busy")?;
    open(app, mtm, webview.inner().into(), opening)
}

#[cfg(target_os = "macos")]
fn open_here(
    app: &AppHandle,
    webview: &tauri::webview::PlatformWebview,
    opening: Open,
) -> Result<Opened, &'static str> {
    let mtm = platform::main().ok_or("native_terminal_main_busy")?;
    open(app, mtm, webview.inner(), opening)
}

#[cfg(windows)]
fn open_here(
    app: &AppHandle,
    webview: &tauri::webview::PlatformWebview,
    opening: Open,
) -> Result<Opened, &'static str> {
    let mtm = platform::main().ok_or("native_terminal_main_busy")?;
    let mut container = ::windows::Win32::Foundation::HWND::default();
    unsafe { webview.controller().ParentWindow(&mut container) }
        .map_err(|_| "native_terminal_webview_missing")?;
    if container.is_invalid() {
        return Err("native_terminal_webview_missing");
    }
    open(app, mtm, container.0 as isize, opening)
}

/// Applies one page call to a view the calling window opened; on the main thread. A
/// close of a view that is gone is fine. Inputs: the window label, the view id and the
/// call. Output: ok, or a plain code.
pub fn command(window: &str, page: u64, call: Command) -> Result<(), &'static str> {
    let closing = matches!(call, Command::Close);
    match with_native(|native| native.command(window, page, call)) {
        Ok(result) => result,
        Err((Held::Missing, _)) if closing => Ok(()),
        Err((Held::Missing, _)) => Err("native_terminal_view_unknown"),
        Err((Held::Busy, _)) => Err("native_terminal_main_busy"),
    }
}

/// Takes out every view a window opened, telling no page, as that window's page reloads
/// or the window closes; their wires drop with them. It runs on the main
/// thread after work queued before it, so a view the new page opens later stays. Inputs:
/// the app and the window label.
pub fn window_gone(app: &AppHandle, window: &str) {
    assert!(!window.is_empty());
    let window = window.to_owned();
    later(app, LATER_TRIES, move |native| {
        native.forget_window(&window)
    });
}

/// Test builds only: loses every device the views draw with, as a GPU reset would.
#[cfg(all(test, target_os = "linux"))]
pub(crate) fn trial_lose() {
    let lost = with_native(|native| {
        let held = native.shared.values();
        let held = held.filter(|shared| shared.adapter().is_some());
        held.map(Shared::trial_lose).count()
    });
    assert!(matches!(lost, Ok(1..)), "a device to lose");
}

/// Test builds only: has the next host call panic, as a bug in the work on one view would.
#[cfg(all(test, target_os = "linux"))]
pub(crate) fn trial_panic() {
    let bug: Parked = Box::new(|_| panic!("a bug in another view's work"));
    PARKED.with(|parked| parked.borrow_mut().push_back(bug));
}

/// Test builds only: what the views draw with. Output: the adapters, one for each device.
#[cfg(all(test, target_os = "linux"))]
pub(crate) fn trial_adapter() -> String {
    let named = with_native(|native| {
        let held = native.shared.values();
        held.filter_map(Shared::adapter).collect::<Vec<_>>()
    });
    named.unwrap_or_default().join(", ")
}

/// Test builds only: closes every view as its page would and then leaves the state as the app's
/// exit does, so the end of a row's thread drops no device. A close that panics has the state left
/// all the same, and panics on unless the row panics already. It runs on GTK's thread.
#[cfg(all(test, target_os = "linux"))]
pub(crate) fn trial_end() {
    let closed = std::panic::catch_unwind(|| {
        let _ = with_native(|native| {
            for page in native.table.pages() {
                let _ = native.dismiss(page);
            }
        });
    });
    leave();
    if let Err(panic) = closed
        && !std::thread::panicking()
    {
        std::panic::resume_unwind(panic);
    }
}

/// Leaves every native view as it is for the ending process to reclaim: dropped later, while
/// the thread's locals are torn down, a view's release aborts the app. Runs on the main thread
/// as the app exits. Inputs and output: none.
pub fn leave() {
    NATIVE.with(|native| std::mem::forget(native.borrow_mut().take()));
}

/// Sets how every view draws and every view opened later; on the main thread. With no view
/// open yet the next open brings its own style. Input: the checked style. Output: ok, or a
/// plain code with the old style kept.
pub fn style(style: Style) -> Result<(), &'static str> {
    match with_native(|native| native.restyle(style)) {
        Ok(result) => result,
        Err((Held::Missing, _)) => Ok(()),
        Err((Held::Busy, _)) => Err("native_terminal_main_busy"),
    }
}

/// Asks for a drain after a wait, which draws a view whose program never ended its synchronized
/// update. One such wake is on its way at a time, the one for the view that is due first. Input:
/// the wait.
fn wake_later(wait: Duration) {
    if WAKING.swap(true, Ordering::AcqRel) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(wait).await;
        WAKING.store(false, Ordering::Release);
        schedule();
    });
}

#[cfg(not(target_os = "linux"))]
fn blink() {
    let more = with_native(|native| {
        native.shown = !native.shown;
        for (_, entry) in native.table.entries_mut() {
            entry.pane.dirty = true;
        }
        !native.table.is_empty() && native.style.as_ref().is_some_and(|s| s.blink)
    });
    if !matches!(more, Ok(true)) {
        BLINKING.store(false, Ordering::Release);
        let _ = with_native(|native| native.shown = true);
    }
}

#[cfg(not(target_os = "linux"))]
fn start_blink() {
    if BLINKING.swap(true, Ordering::AcqRel) {
        return;
    }
    let started = std::thread::Builder::new()
        .name("native-blink".into())
        .spawn(|| {
            while BLINKING.load(Ordering::Acquire) {
                std::thread::sleep(BLINK);
                let sent = APP
                    .get()
                    .is_some_and(|app| app.run_on_main_thread(blink).is_ok());
                if !sent {
                    BLINKING.store(false, Ordering::Release);
                }
            }
        });
    if started.is_err() {
        BLINKING.store(false, Ordering::Release);
    }
}

impl Native {
    fn started() -> Native {
        let (sender, inbox) = mpsc::channel(INBOX_MAX);
        let inbox = match INBOX.set(sender) {
            Ok(()) => inbox,
            Err(_) => unreachable!("the native state is made once"),
        };
        let native = Native {
            inbox,
            table: Table::default(),
            shared: HashMap::new(),
            style: None,
            shown: true,
            clip: platform::Clip::new(),
        };
        assert!(native.table.is_empty());
        native
    }

    /// Applies what AppKit sent while this call held the state: overflowed views end, the
    /// rest apply in order, then parked work and a drain that found the state busy run; then
    /// it draws.
    fn settle(&mut self) {
        for _ in 0..SETTLE_ROUNDS {
            let (events, over) = OUTBOX.with(|outbox| outbox.borrow_mut().take());
            let pending = PENDING.with(|pending| pending.replace(false));
            let parked: Vec<Parked> = PARKED.with(|parked| parked.borrow_mut().drain(..).collect());
            assert!(parked.len() <= PARKED_MAX);
            if events.is_empty() && over.is_empty() && parked.is_empty() && !pending {
                self.draw_dirty();
                return;
            }
            for page in over {
                self.end(page, INPUT_OVERFLOW);
            }
            for (page, event) in events {
                self.on_view(page, event);
            }
            for work in parked {
                work(self);
            }
            if pending {
                self.drain();
            }
        }
        self.draw_dirty();
        schedule();
        assert!(self.table.pages().len() <= VIEWS_MAX);
    }

    /// Reads waiting output for one turn, and asks for another when more waits.
    fn drain(&mut self) {
        let mut taken = 0;
        while taken < INBOX_MAX
            && let Ok(arrived) = self.inbox.try_recv()
        {
            taken += 1;
            self.table.arrive(arrived);
        }
        let now = Instant::now();
        let turn = self.table.turn(now);
        for (view, asked) in turn.asked {
            match asked {
                Asked::Reply(bytes) => self.send(view, Wire::Reply(bytes)),
                Asked::Ended(code) => {
                    if let Some(entry) = self.table.get(view) {
                        #[cfg(target_os = "linux")]
                        platform::ended(&entry.platform);
                        let ended = NativeEvent::Ended {
                            code,
                            closed: false,
                        };
                        let _ = entry.platform.events.send(ended);
                    }
                }
            }
        }
        for view in turn.views {
            self.tell(view);
        }
        if taken == INBOX_MAX || self.table.any(|entry| !entry.waiting.is_empty()) {
            schedule();
        }
        if let Some(wait) = self.table.held_for(now) {
            wake_later(wait);
        }
    }

    fn open(
        &mut self,
        mtm: platform::Main,
        pointer: platform::Webview,
        open: Open,
    ) -> Result<Opened, &'static str> {
        if self.table.full() {
            return Err("native_terminal_views_full");
        }
        let parent = platform::parent(pointer)?;
        if self.style.is_none() || self.table.is_empty() {
            self.restyle(open.style.clone())?;
        }
        let key = scale_key(platform::parent_scale(&parent));
        let (cols, rows) = self.grid(key, open.rect)?;
        let style = self.style.as_ref().ok_or("native_terminal_style_invalid")?;
        let page = self.table.fresh();
        let platform = platform::open_view(
            mtm,
            parent,
            page,
            key,
            open.rect,
            &open.label,
            style,
            open.events,
            #[cfg(target_os = "linux")]
            &self.clip,
            #[cfg(target_os = "linux")]
            |key| shared_at(&mut self.shared, key, style),
        )?;
        let mut pane = super::pane::Pane::new(true);
        pane.set_typing(open.typing);
        if !pane.on_attached(cols, rows) {
            let _ = platform::dismiss_view(platform);
            return Err("terminal_size_bounds");
        }
        let entry = Entry {
            window: open.window,
            pane,
            waiting: Waiting::default(),
            asked: (cols, rows),
            rect: open.rect,
            viewport: open.viewport,
            covered: open.covered,
            told: Told::default(),
            carry: 0.0,
            wire: open.wire,
            platform,
        };
        self.table.insert(page, entry);
        #[cfg(not(target_os = "linux"))]
        if self.style.as_ref().is_some_and(|style| style.blink) {
            start_blink();
        }
        self.layout(page);
        Ok(Opened {
            view: page,
            cols,
            rows,
        })
    }

    fn grid(&mut self, key: u32, rect: [f64; 4]) -> Result<(u16, u16), &'static str> {
        let style = self.style.as_ref().ok_or("native_terminal_style_invalid")?;
        let shared = shared_at(&mut self.shared, key, style)?;
        let (columns, lines) = codec::grid_for(rect[2], rect[3], shared.cell_points(), GRID_MAX);
        let grid = (
            u16::try_from(columns).unwrap_or(u16::MAX),
            u16::try_from(lines).unwrap_or(u16::MAX),
        );
        assert!(grid.0 >= 2 && grid.1 >= 2);
        assert!(usize::from(grid.0) <= GRID_MAX && usize::from(grid.1) <= GRID_MAX);
        Ok(grid)
    }

    fn restyle(&mut self, style: Style) -> Result<(), &'static str> {
        let refused = self
            .shared
            .values_mut()
            .map(|shared| shared.set_style(&style))
            .find_map(Result::err);
        if let Some(code) = refused {
            if let Some(old) = self.style.as_ref() {
                for shared in self.shared.values_mut() {
                    let _ = shared.set_style(old);
                }
            }
            return Err(code);
        }
        #[cfg(windows)]
        platform::restyle(&style);
        let blink = style.blink;
        self.style = Some(style);
        for page in self.table.pages() {
            self.layout(page);
        }
        #[cfg(not(target_os = "linux"))]
        if blink && !self.table.is_empty() {
            start_blink();
        }
        #[cfg(target_os = "linux")]
        for (_, entry) in self.table.entries_mut() {
            platform::blink(&entry.platform, blink);
        }
        assert!(self.style.as_ref().is_some_and(|s| s.blink == blink));
        Ok(())
    }
}

fn shared_at<'a>(
    map: &'a mut HashMap<u32, Shared>,
    key: u32,
    style: &Style,
) -> Result<&'a mut Shared, &'static str> {
    assert!((100..=400).contains(&key));
    let shared = match map.entry(key) {
        Slot::Occupied(held) => held.into_mut(),
        Slot::Vacant(free) => free.insert(Shared::new(key as f32 / 100.0, style)?),
    };
    assert!(shared.cell_points().0 > 0.0);
    Ok(shared)
}

impl Native {
    fn command(&mut self, window: &str, page: u64, call: Command) -> Result<(), &'static str> {
        let closing = matches!(call, Command::Close);
        let entry = match self.table.owned(window, page) {
            Ok(entry) => entry,
            Err(_) if closing => return Ok(()),
            Err(code) => return Err(code),
        };
        let action = match call {
            Command::Place(rect, viewport) => {
                entry.rect = rect;
                entry.viewport = viewport;
                Action::Nothing
            }
            Command::Cover(covered) => {
                entry.covered = covered;
                if covered {
                    platform::blur_view(&entry.platform);
                }
                Action::Nothing
            }
            Command::Focus => {
                platform::focus_view(&entry.platform);
                return Ok(());
            }
            Command::Copy(output) => {
                let text = entry.pane.copy(output)?;
                if !self.clip.write_command(&text) {
                    return Err("native_terminal_copy_failed");
                }
                return Ok(());
            }
            Command::Paste(text) => entry.pane.seed(&text)?,
            Command::PasteClipboard if entry.covered => Action::Nothing,
            #[cfg(target_os = "linux")]
            Command::PasteClipboard => {
                platform::paste(&entry.platform);
                Action::Nothing
            }
            #[cfg(not(target_os = "linux"))]
            Command::PasteClipboard => owner_paste(&mut entry.pane, self.clip.read()),
            Command::Send(_) | Command::Ready if entry.covered => {
                return Err("native_terminal_view_covered");
            }
            Command::Ready => {
                entry.pane.take_text()?;
                Action::Local
            }
            Command::Send(text) => {
                let [paste, enter] = entry.pane.message(&text)?;
                self.send(page, Wire::Message { paste, enter });
                self.layout(page);
                self.tell(page);
                return Ok(());
            }
            Command::Jump => {
                entry.pane.jump();
                Action::Local
            }
            Command::Close => {
                self.dismiss(page);
                assert!(self.table.get(page).is_none());
                return Ok(());
            }
        };
        self.layout(page);
        self.act(page, action);
        self.tell(page);
        Ok(())
    }
}

impl Native {
    /// Takes a view out: its wire dropped, marked text dropped, its surface before its
    /// NSView. Input: the page id. Output: its events channel, if it was open.
    fn dismiss(&mut self, page: u64) -> Option<Channel<NativeEvent>> {
        let entry = self.table.remove(page)?;
        let events = platform::dismiss_view(entry.platform);
        #[cfg(not(target_os = "linux"))]
        if self.table.is_empty() {
            BLINKING.store(false, Ordering::Release);
        }
        assert!(self.table.get(page).is_none());
        Some(events)
    }

    fn end(&mut self, page: u64, code: &str) {
        assert!(!code.is_empty());
        if let Some(events) = self.dismiss(page) {
            let _ = events.send(NativeEvent::Ended {
                code: code.to_owned(),
                closed: true,
            });
        }
        assert!(self.table.get(page).is_none());
    }

    /// Ends a view its GPU was lost to; on Linux the first loss has it made again in its place,
    /// with its program and its screen as they are. Inputs: the page id and the code.
    fn lost(&mut self, page: u64, code: &str) {
        #[cfg(target_os = "linux")]
        if self.renewed(page) {
            self.layout(page);
            self.tell(page);
            return schedule();
        }
        self.end(page, code);
    }

    #[cfg(target_os = "linux")]
    fn renewed(&mut self, page: u64) -> bool {
        let Native {
            table,
            shared,
            style,
            clip,
            ..
        } = self;
        let (Some(entry), Some(style)) = (table.get_mut(page), style.as_ref()) else {
            return false;
        };
        platform::renew(&mut entry.platform, page, clip, style, |key| {
            shared_at(shared, key, style)
        })
        .is_ok()
    }

    fn forget_window(&mut self, window: &str) {
        for page in self.table.pages_of(window) {
            let _ = self.dismiss(page);
        }
        assert!(self.table.pages_of(window).is_empty());
    }
}

impl Native {
    fn on_view(&mut self, page: u64, event: ViewEvent) {
        assert!(page > 0);
        let Native {
            table,
            shared,
            clip,
            ..
        } = self;
        let Some(entry) = table.get_mut(page) else {
            return;
        };
        if !heard(entry.covered, &event) {
            return;
        }
        let action = match event {
            ViewEvent::Key(input) => entry.pane.apply(input),
            ViewEvent::Wheel {
                point,
                delta,
                precise,
            } => wheel(shared, entry, point, delta, precise),
            ViewEvent::Mouse {
                kind,
                point,
                option,
                clicks,
            } => mouse(shared, entry, kind, point, option, clicks),
            #[cfg(any(test, target_os = "linux"))]
            ViewEvent::Middle { kind, point } => {
                let cell = cell_of(shared, entry, point);
                entry.pane.apply(Input::Middle { kind, cell })
            }
            ViewEvent::Menu { point } => {
                let (x, y) = (entry.rect[0] + point.0, entry.rect[1] + point.1);
                let _ = entry.platform.events.send(NativeEvent::Menu { x, y });
                Action::Nothing
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            ViewEvent::Copy => {
                if let Ok(text) = entry.pane.copy(false) {
                    let _ = clip.write(&text);
                }
                Action::Nothing
            }
            #[cfg(target_os = "linux")]
            ViewEvent::Selected => {
                if let Ok(text) = entry.pane.copy(false) {
                    let _ = clip.select(&text);
                }
                Action::Nothing
            }
            #[cfg(windows)]
            ViewEvent::CopyKey(input) => copy_key(&mut entry.pane, clip, input),
            #[cfg(windows)]
            ViewEvent::Faulted => {
                self.end(page, GPU_FAULT);
                return;
            }
            #[cfg(not(target_os = "linux"))]
            ViewEvent::Paste => owner_paste(&mut entry.pane, clip.read()),
            #[cfg(target_os = "macos")]
            ViewEvent::SelectAll => {
                entry.pane.select_all();
                Action::Local
            }
            ViewEvent::Focus(_) | ViewEvent::Marked => {
                entry.pane.dirty = true;
                Action::Nothing
            }
        };
        self.act(page, action);
        self.tell(page);
    }

    /// Sends what an input asks for down the view's wire. Inputs: the page id and the
    /// action.
    fn act(&mut self, page: u64, action: Action) {
        let Some(entry) = self.table.get(page) else {
            return;
        };
        let bytes = match action {
            Action::Input { bytes, .. } => bytes,
            Action::Paste { text } => entry.pane.paste_bytes(&text),
            Action::Local | Action::Nothing => return,
        };
        if !bytes.is_empty() {
            self.send(page, Wire::Input(bytes));
        }
    }

    /// Puts one message on a view's wire; a full wire ends the view, since dropping typed
    /// bytes would change what the program reads. Inputs: the page id and the message.
    fn send(&mut self, page: u64, wire: Wire) {
        let Some(entry) = self.table.get(page) else {
            return;
        };
        if let Err(mpsc::error::TrySendError::Full(_)) = entry.wire.try_send(wire) {
            self.end(page, INPUT_OVERFLOW);
        }
    }

    fn tell(&mut self, page: u64) {
        let Some(entry) = self.table.get_mut(page) else {
            return;
        };
        let now = Told {
            mouse: entry.pane.mouse_mode(),
            behind: entry.pane.behind(),
        };
        let (mouse, behind) = changes(entry.told, now);
        let events = &entry.platform.events;
        if let Some(on) = mouse {
            let _ = events.send(NativeEvent::Mouse { on });
        }
        if let Some(behind) = behind {
            let _ = events.send(NativeEvent::Behind { behind });
        }
        #[cfg(target_os = "linux")]
        platform::heed(&entry.platform, &entry.pane);
        entry.told = now;
        assert_eq!(entry.told, now);
    }
}

/// Whether a covered or uncovered view takes an event. A covered view is not the terminal
/// the owner sees, so nothing types into it or reads its board.
fn heard(covered: bool, event: &ViewEvent) -> bool {
    #[cfg(windows)]
    if matches!(event, ViewEvent::Faulted) {
        return true;
    }
    !covered || matches!(event, ViewEvent::Focus(_) | ViewEvent::Marked)
}

/// The owner's own paste, the same for the view's keys and the page's menu and button. Inputs:
/// the pane and the board's text, if it holds any. Output: what the pane asks for.
#[cfg(any(test, not(target_os = "linux")))]
fn owner_paste(pane: &mut Pane, text: Option<String>) -> Action {
    match text {
        Some(text) => pane.apply(Input::Paste { text }),
        None => Action::Nothing,
    }
}

/// The copy chord of a host without Cmd (Ctrl+C, Ctrl+Shift+C), as the panel off a Mac: a
/// selection, blank cells included, goes to the board and is dropped, so the next chord
/// interrupts; with none the chord's own input (^C) goes to the pane. Blank text or text
/// too large for the board is not put on it, and the chord still sends nothing. A selection no
/// frame showed yet is neither copied nor dropped, and the chord sends nothing. Inputs: the
/// pane, the board and the chord's input. Output: what the pane asks for.
#[cfg(windows)]
fn copy_key(pane: &mut Pane, clip: &platform::Clip, input: Input) -> Action {
    if !pane.has_selection() {
        return pane.apply(input);
    }
    if let Ok(text) = pane.copy(false) {
        let _ = clip.write(&text);
    }
    pane.clear_selection();
    Action::Local
}

fn cell_of(
    shared: &HashMap<u32, Shared>,
    entry: &Entry<View>,
    point: (f64, f64),
) -> (usize, usize) {
    let (Some(shared), Some(term)) = (shared.get(&entry.platform.scale), entry.pane.term()) else {
        return (0, 0);
    };
    let (columns, lines) = (term.columns(), term.screen_lines());
    let (top, rows) = view_rows(entry.rect, term, shared.cell_points());
    let cell = codec::cell_at(point.0, point.1, shared.cell_points(), columns, rows);
    let cell = (cell.0, cell.1 + top);
    assert!(cell.0 < columns && cell.1 < lines);
    cell
}

/// A press, drag or release at a view point, sent to the pane at the cell under it. Inputs:
/// the scale table, the view's entry, the kind, the point, whether Option or Shift is held,
/// and the click count. Output: what the pane asks for.
fn mouse(
    shared: &HashMap<u32, Shared>,
    entry: &mut Entry<View>,
    kind: MouseKind,
    point: (f64, f64),
    option: bool,
    clicks: u8,
) -> Action {
    let cell = cell_of(shared, entry, point);
    let input = match kind {
        MouseKind::Press => Input::Press {
            cell,
            option,
            clicks,
        },
        MouseKind::Drag => Input::Drag { cell, option },
        MouseKind::Release => Input::Release { cell, option },
    };
    entry.pane.apply(input)
}

/// The rows of its mirror a view draws, the first and how many: every row when the view
/// fits its pane, else as many as fit, ending at the cursor's row, as for a wall tile whose
/// window a sizer holds taller. Inputs: the view's page rect, its mirror and the cell size.
/// Output: the first row and the count.
fn view_rows(rect: [f64; 4], term: &Term<Replies>, cell: (f64, f64)) -> (usize, usize) {
    let lines = term.screen_lines();
    let fit = codec::grid_for(rect[2], rect[3], cell, GRID_MAX)
        .1
        .min(lines);
    let top = screen::top_row(term, fit);
    assert!(fit >= 1 && top + fit <= lines);
    (top, fit)
}

fn wheel(
    shared: &HashMap<u32, Shared>,
    entry: &mut Entry<View>,
    point: (f64, f64),
    delta: f64,
    precise: bool,
) -> Action {
    let cell = cell_of(shared, entry, point);
    let line = shared
        .get(&entry.platform.scale)
        .map_or(17.0, |s| s.cell_points().1);
    assert!(line > 0.0 && delta.is_finite());
    let lines = if precise {
        let (lines, carry) = codec::wheel_lines(delta, entry.carry, line);
        entry.carry = carry;
        lines
    } else {
        delta.round().clamp(-1000.0, 1000.0) as i32
    };
    if lines == 0 {
        return Action::Nothing;
    }
    entry.pane.apply(Input::Wheel { lines, cell })
}

/// Draws one view's frame and hands VoiceOver and the input method what it showed. Inputs:
/// the view, its shared renderer, the style and the blink phase. Output: whether the frame
/// was drawn, a skipped frame leaving the view dirty for the next pass, or
/// `native_terminal_gpu` when the GPU refused the frame and the view must end.
fn draw_view(
    entry: &mut Entry<View>,
    shared: &mut Shared,
    style: &Style,
    shown: bool,
) -> Result<bool, &'static str> {
    let rect = entry.rect;
    let view = &mut entry.platform;
    let marked = platform::marked(view);
    #[cfg(target_os = "linux")]
    let shown = shown && platform::lit(view);
    let Some(term) = entry.pane.term() else {
        return Ok(false);
    };
    let frame = screen::frame(term, &style.theme, shown, marked.as_deref());
    assert_eq!(frame.rows.len(), term.screen_lines());
    let (top, rows) = view_rows(rect, term, shared.cell_points());
    let frame = match rows < term.screen_lines() {
        true => screen::clipped(frame, top, rows),
        false => frame,
    };
    match platform::paint(view, shared, frame) {
        Ok(()) => {}
        Err(code) if code == GPU_FAULT => return Err(GPU_FAULT),
        Err(_) => return Ok(false),
    }
    let scale = f64::from(view.scale) / 100.0;
    let (width, height) = shared.cell_points();
    assert!(scale >= 1.0 && width > 0.0 && height > 0.0);
    let geometry = Geometry {
        cell: (width * scale, height * scale),
        pad: 0.0,
        scale,
        top,
    };
    platform::drawn(view, geometry, term);
    Ok(true)
}

impl Native {
    /// Puts a view over its page place, sizes its surface and the agent's window to the
    /// grid that fits, and shows it once its mirror is ready and nothing covers it; a
    /// surface that cannot be made ends the view. Input: the page id.
    fn layout(&mut self, page: u64) {
        let Native {
            table,
            shared,
            style,
            ..
        } = self;
        let (Some(entry), Some(style)) = (table.get_mut(page), style.as_ref()) else {
            return;
        };
        assert!(entry.rect.iter().all(|side| side.is_finite()));
        let [_, _, width, height] = entry.rect;
        let shown = entry.pane.ready() && !entry.covered && width >= 1.0 && height >= 1.0;
        let view = &mut entry.platform;
        let Some(scale) = platform::place_view(view, entry.rect, entry.viewport, shown) else {
            return;
        };
        let key = scale_key(scale);
        if view.scale != key {
            platform::rescale(view, key);
        }
        let pixels = (
            (width * scale).round() as u32,
            (height * scale).round() as u32,
        );
        let Ok(shared) = shared_at(shared, key, style) else {
            return;
        };
        let made = platform::fit(view, shared, pixels);
        let grid = codec::grid_for(width, height, shared.cell_points(), GRID_MAX);
        let _ = entry.pane.resize(grid);
        let size = (
            u16::try_from(grid.0).unwrap_or(u16::MAX),
            u16::try_from(grid.1).unwrap_or(u16::MAX),
        );
        let resize = Wire::Resize {
            cols: size.0,
            rows: size.1,
        };
        if size != entry.asked && entry.wire.try_send(resize).is_ok() {
            entry.asked = size;
        }
        entry.pane.dirty = true;
        if !made {
            self.lost(page, GPU_FAULT);
        }
        assert!(
            self.table
                .get(page)
                .is_none_or(|e| platform::shown(&e.platform))
        );
    }

    /// Draws every shown view whose screen changed and is whole, refits one whose backing scale changed,
    /// and hands VoiceOver and the input method what the frame showed.
    fn draw_dirty(&mut self) {
        let moved: Vec<u64> = self
            .table
            .pages()
            .into_iter()
            .filter(|page| {
                self.table.get(*page).is_some_and(|e| {
                    platform::shown(&e.platform)
                        && scale_key(platform::scale(&e.platform)) != e.platform.scale
                })
            })
            .collect();
        for page in moved {
            self.layout(page);
        }
        let Native {
            table,
            shared,
            style,
            shown,
            ..
        } = self;
        let Some(style) = style.as_ref() else {
            return;
        };
        let now = Instant::now();
        let mut drawn = 0;
        let mut refused = Vec::new();
        for (page, entry) in table.entries_mut() {
            if !entry.pane.dirty
                || entry.pane.held(now)
                || !platform::shown(&entry.platform)
                || !platform::ready(&mut entry.platform)
            {
                continue;
            }
            let Some(shared) = shared.get_mut(&entry.platform.scale) else {
                continue;
            };
            match draw_view(entry, shared, style, *shown) {
                Ok(true) => {
                    entry.pane.drew();
                    drawn += 1;
                }
                Ok(false) => {}
                Err(code) => refused.push((*page, code)),
            }
        }
        assert!(drawn + refused.len() <= self.table.pages().len());
        for (page, code) in refused {
            self.lost(page, code);
        }
    }
}

#[cfg(test)]
mod heard_tests {
    use super::{Input, ViewEvent, heard};

    #[test]
    fn a_covered_view_takes_no_typing_and_no_paste() {
        let key = ViewEvent::Key(Input::Text(b"a".to_vec()));
        assert!(heard(false, &key) && !heard(true, &key));
        #[cfg(not(target_os = "linux"))]
        assert!(heard(false, &ViewEvent::Paste) && !heard(true, &ViewEvent::Paste));
        assert!(heard(true, &ViewEvent::Marked));
    }
}

#[cfg(test)]
mod paste_tests {
    use super::{Action, Pane, owner_paste};

    const HOSTILE: &str = "a\nb\r\nc\x1b[201~\x03\x00\u{9b}d";

    fn typed(mode: &[u8]) -> Vec<u8> {
        let mut pane = Pane::new(true);
        assert!(pane.on_attached(20, 4));
        assert!(pane.on_output(mode));
        match owner_paste(&mut pane, Some(HOSTILE.to_owned())) {
            Action::Paste { text } => pane.paste_bytes(&text),
            other => panic!("not a paste: {other:?}"),
        }
    }

    #[test]
    fn the_owners_paste_drops_control_characters_and_types_line_breaks_as_enter() {
        assert_eq!(typed(b"$ "), b"a\rb\rc[201~d");
        assert_eq!(typed(b"\x1b[?2004h"), b"\x1b[200~a\rb\rc[201~d\x1b[201~");
    }

    #[test]
    fn nothing_is_pasted_from_an_empty_board_or_into_a_view_with_keys_off() {
        let mut off = Pane::new(false);
        assert!(off.on_attached(20, 4));
        assert_eq!(owner_paste(&mut off, Some("y".to_owned())), Action::Nothing);
        let mut on = Pane::new(true);
        assert!(on.on_attached(20, 4));
        assert_eq!(owner_paste(&mut on, None), Action::Nothing);
    }
}

#[cfg(all(windows, test))]
#[path = "host/chord_tests.rs"]
mod tests;
