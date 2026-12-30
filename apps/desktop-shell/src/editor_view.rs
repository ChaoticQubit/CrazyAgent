//! The editor view: a second web view of the main window, laid over a box of the page, or the
//! only one of a window of its own. It shows the editor server's own pages and may call no
//! command of the shell.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use tauri::webview::{NewWindowResponse, PermissionResponse, WebviewBuilder};
use tauri::window::WindowBuilder;
use tauri::{
    AppHandle, LogicalPosition, LogicalSize, Manager, PhysicalPosition, PhysicalSize, Rect,
    Runtime, Url, Webview, WebviewUrl, Window, WindowEvent,
};

use crate::terminal_commands::placed;
use frame::Frame;

pub mod frame;

/// Keeps control characters that a key may type out of the editor's fields.
const GUARD: &str = include_str!("editor_guard.js");

/// The label of the page's web view and of the window both views are in.
const PAGE: &str = "main";

/// The length of the label of the host name one of the editor's own web views is served on.
const WEBVIEW_HOST_CHARS: usize = 52;

/// The smallest an editor's own window gets, in points.
const OWN_MIN: (f64, f64) = (640.0, 420.0);

/// The least time between two links sent to the browser.
const LINK_GAP: Duration = Duration::from_secs(1);

/// When the last link went to the browser.
static LINKS: Mutex<Option<Instant>> = Mutex::new(None);

/// How many views were opened, so that no label is used twice.
static OPENED: AtomicU64 = AtomicU64::new(0);

/// What an owner does to an editor's own window that the rest of the app follows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Heard {
    /// It has the keys now.
    Keys,
    /// They asked to close it. It stays until [`OwnWindow::shut`].
    Close,
}

/// A window that holds one editor view and nothing else.
pub struct OwnWindow<R: Runtime> {
    window: Window<R>,
    /// Where it was when it last changed, none before that.
    last: Arc<Mutex<Option<Frame>>>,
}

impl<R: Runtime> OwnWindow<R> {
    /// Brings the window forward, out of the Dock too. Input: its title now.
    ///
    /// # Errors
    ///
    /// `editor_apart_hidden`.
    pub fn forward(&self, title: &str) -> Result<(), &'static str> {
        let window = &self.window;
        window
            .set_title(title)
            .and_then(|()| window.unminimize())
            .and_then(|()| window.set_focus())
            .map_err(|_| "editor_apart_hidden")
    }

    /// Whether the window has the keys; no when it does not say.
    pub fn focused(&self) -> bool {
        self.window.is_focused().unwrap_or(false)
    }

    /// Where the window is, or was when that could last be read.
    pub fn frame(&self) -> Option<Frame> {
        note(&self.window, &self.last)
    }

    /// Ends the window.
    ///
    /// # Errors
    ///
    /// `editor_view_failed`.
    pub fn shut(self) -> Result<(), &'static str> {
        self.window.destroy().map_err(|_| "editor_view_failed")
    }
}

/// What a window's place is read from.
trait Measured {
    fn scale_factor(&self) -> tauri::Result<f64>;
    fn outer_position(&self) -> tauri::Result<PhysicalPosition<i32>>;
    fn inner_size(&self) -> tauri::Result<PhysicalSize<u32>>;
    fn is_fullscreen(&self) -> tauri::Result<bool>;
}

impl<R: Runtime> Measured for Window<R> {
    fn scale_factor(&self) -> tauri::Result<f64> {
        Window::scale_factor(self)
    }

    fn outer_position(&self) -> tauri::Result<PhysicalPosition<i32>> {
        Window::outer_position(self)
    }

    fn inner_size(&self) -> tauri::Result<PhysicalSize<u32>> {
        Window::inner_size(self)
    }

    fn is_fullscreen(&self) -> tauri::Result<bool> {
        Window::is_fullscreen(self)
    }
}

/// Reads where a window is into `last`, which keeps the size it had before full screen. The
/// window is read before `last` is held, since the main thread, which answers, takes `last` too.
/// Output: what `last` then holds.
fn note(window: &impl Measured, last: &Mutex<Option<Frame>>) -> Option<Frame> {
    let read = || -> tauri::Result<Frame> {
        let scale = window.scale_factor()?;
        let at = window.outer_position()?.to_logical::<f64>(scale);
        let size = window.inner_size()?.to_logical::<f64>(scale);
        let full = window.is_fullscreen()?;
        Ok(Frame::new([at.x, at.y, size.width, size.height], full))
    };
    let now = read().ok().filter(|now| now.is_sound());
    let mut last = last.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(now) = now {
        *last = Some(now.after(*last));
    }
    *last
}

/// Lets a view fill the window it is in.
fn fill<R: Runtime>(view: &Webview<R>) -> tauri::Result<()> {
    view.with_webview(|native| {
        // SAFETY: Tauri runs this on the main thread with the live web view.
        unsafe { native_terminal::webview::fill_window(native.inner()) };
    })
}

/// One open editor view.
pub struct EditorView<R: Runtime> {
    view: Webview<R>,
}

impl<R: Runtime> EditorView<R> {
    /// Puts the view over a box of the page, or hides it while something of the page covers
    /// the box. Inputs: the box as x, y, width and height in page pixels, the page's
    /// `innerHeight`, and whether it is covered.
    ///
    /// # Errors
    ///
    /// `editor_rect_invalid`, or `editor_view_failed`.
    pub fn place(&self, rect: [f64; 4], viewport: f64, covered: bool) -> Result<(), &'static str> {
        self.at_once(move |view| {
            let failed = |_| "editor_view_failed";
            if covered {
                return view.hide().map_err(failed);
            }
            let page = view.app_handle().get_webview(PAGE);
            let page = page.ok_or("editor_view_failed")?;
            let scale = page.window().scale_factor().map_err(failed)?;
            let height = page.size().map_err(failed)?.to_logical::<f64>(scale).height;
            let [x, y, width, height] = bounds(rect, viewport, height)?;
            let at = Rect {
                position: LogicalPosition::new(x, y).into(),
                size: LogicalSize::new(width, height).into(),
            };
            view.set_bounds(at).map_err(failed)?;
            view.show().map_err(failed)
        })
    }

    /// Does several things to the view in one turn of the main thread, so that a busy computer
    /// makes it wait once and not for each. Input: what to do. Output: what that gave.
    fn at_once(
        &self,
        run: impl FnOnce(&Webview<R>) -> Result<(), &'static str> + Send + 'static,
    ) -> Result<(), &'static str> {
        let (told, done) = mpsc::channel();
        let view = self.view.clone();
        let sent = self.view.run_on_main_thread(move || {
            let _ = told.send(run(&view));
        });
        sent.map_err(|_| "editor_view_failed")?;
        done.recv().map_err(|_| "editor_view_failed")?
    }

    /// Gives the view the keyboard.
    ///
    /// # Errors
    ///
    /// `editor_view_failed`.
    pub fn focus(&self) -> Result<(), &'static str> {
        self.view.set_focus().map_err(|_| "editor_view_failed")
    }

    /// The name the window knows the view by.
    pub fn label(&self) -> &str {
        self.view.label()
    }

    /// Loads an address anew, in a new web process when the last one ended.
    ///
    /// # Errors
    ///
    /// `editor_view_failed`.
    pub fn load(&self, address: &Url) -> Result<(), &'static str> {
        self.view
            .navigate(address.clone())
            .map_err(|_| "editor_view_failed")
    }

    /// Moves the view, as it is, into a window of its own and shows it there with the keys.
    /// Inputs: the window's title, where such a window last was, and what is told of the
    /// window on the main thread. A window that was nowhere yet fills its screen.
    ///
    /// # Errors
    ///
    /// `editor_apart_failed`; the window is then gone and [`Self::move_home`] is due.
    pub fn move_out(
        &self,
        title: &str,
        last: Option<Frame>,
        heard: impl Fn(Heard) + Send + 'static,
    ) -> Result<OwnWindow<R>, &'static str> {
        let app = self.view.app_handle();
        let screens = app.get_window(PAGE).map(|main| screens(&main));
        let found = last.and_then(|last| last.within(&screens.unwrap_or_default()));
        let label = format!(
            "editor-window-{}",
            OPENED.fetch_add(1, Ordering::Relaxed) + 1
        );
        let builder = WindowBuilder::new(app, label)
            .title(title)
            .visible(false)
            .min_inner_size(OWN_MIN.0, OWN_MIN.1);
        let builder = match found.map(Frame::area) {
            Some([x, y, width, height]) => builder.position(x, y).inner_size(width, height),
            None => builder.maximized(true),
        };
        let window = builder.build().map_err(|_| "editor_apart_failed")?;
        let own = OwnWindow {
            window: window.clone(),
            last: Arc::new(Mutex::new(found)),
        };
        let shown = self.settle_in(&own, heard).and_then(|()| {
            window.show()?;
            window.set_focus()?;
            self.view.set_focus()?;
            window.set_fullscreen(found.is_some_and(Frame::full))
        });
        if shown.is_err() {
            let _ = self.move_home();
            let _ = own.shut();
            return Err("editor_apart_failed");
        }
        Ok(own)
    }

    /// Moves the view into a window that is not shown yet, where it stays as large as the
    /// window is.
    fn settle_in(
        &self,
        own: &OwnWindow<R>,
        heard: impl Fn(Heard) + Send + 'static,
    ) -> tauri::Result<()> {
        self.view.reparent(&own.window)?;
        fill(&self.view)?;
        self.view.show()?;
        let (view, window, last) = (self.view.clone(), own.window.clone(), own.last.clone());
        own.window.on_window_event(move |event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                heard(Heard::Close);
            }
            WindowEvent::Destroyed => {}
            _ => {
                if let WindowEvent::Focused(true) = event {
                    heard(Heard::Keys);
                }
                let _ = fill(&view);
                note(&window, &last);
            }
        });
        Ok(())
    }

    /// Moves the view back into the main window, hidden. One that is there is only hidden.
    ///
    /// # Errors
    ///
    /// `editor_window_missing` or `editor_view_failed`.
    pub fn move_home(&self) -> Result<(), &'static str> {
        let main = self.view.app_handle().get_window(PAGE);
        let main = main.ok_or("editor_window_missing")?;
        self.at_once(move |view| {
            view.hide()
                .and_then(|()| view.reparent(&main))
                .map_err(|_| "editor_view_failed")
        })
    }

    /// Takes the view out of the window.
    ///
    /// # Errors
    ///
    /// `editor_view_failed`.
    pub fn close(self) -> Result<(), &'static str> {
        self.view.close().map_err(|_| "editor_view_failed")
    }
}

/// The parts of the screens a window may cover, the main screen first, each as x, y, width and
/// height in points. While the screens sleep only the main one is known.
fn screens<R: Runtime>(window: &Window<R>) -> Vec<[f64; 4]> {
    let mut found = window.available_monitors().unwrap_or_default();
    if found.is_empty() {
        found.extend(window.primary_monitor().ok().flatten());
    }
    let area = |screen: &tauri::window::Monitor| {
        let (scale, area) = (screen.scale_factor(), screen.work_area());
        let at = area.position.to_logical::<f64>(scale);
        let size = area.size.to_logical::<f64>(scale);
        [at.x, at.y, size.width, size.height]
    };
    found.iter().map(area).collect()
}

/// Adds a hidden editor view to the main window, whose pages open no link by themselves.
/// Inputs: the app, the address to load, whose origin is the editor server's, the port its own
/// web views are served on, and whether its pages are held to a network that is not open, so
/// that they reach nothing past their content policy. Output: the view, which
/// [`EditorView::place`] shows.
///
/// # Errors
///
/// `editor_window_missing`, `editor_view_failed`, or `editor_network_unheld` when pages that
/// must be held cannot be on this macOS.
pub fn open<R: Runtime>(
    app: &AppHandle<R>,
    address: Url,
    webview_port: u16,
    held: bool,
) -> Result<EditorView<R>, &'static str> {
    let window = app.get_window(PAGE).ok_or("editor_window_missing")?;
    let label = format!("editor-{}", OPENED.fetch_add(1, Ordering::Relaxed) + 1);
    let server = address.clone();
    let builder = WebviewBuilder::new(label, WebviewUrl::External(address))
        .initialization_script_for_all_frames(GUARD)
        .on_navigation(move |next| may_load(next, &server, webview_port))
        .on_permission_request(|_, _| PermissionResponse::Deny)
        .on_new_window(|next, _| {
            if let Some(link) = link(&next, &LINKS, Instant::now()) {
                browse(link);
            }
            NewWindowResponse::Deny
        });
    let view = window
        .add_child(
            builder,
            LogicalPosition::new(0.0, 0.0),
            LogicalSize::new(1.0, 1.0),
        )
        .map_err(|_| "editor_view_failed")?;
    view.hide().map_err(|_| "editor_view_failed")?;
    let (told, done) = mpsc::channel();
    let guarded = view.with_webview(move |native| {
        // SAFETY: Tauri runs this on the main thread with the web view it has just made.
        let governed = unsafe {
            native_terminal::webview::only_pressed_links(native.inner());
            held && native_terminal::webview::only_governed_requests(native.inner())
        };
        let _ = told.send(governed);
    });
    guarded.map_err(|_| "editor_view_failed")?;
    if held && done.recv() != Ok(true) {
        let _ = view.close();
        return Err("editor_network_unheld");
    }
    Ok(EditorView { view })
}

/// Whether the editor view may load an address. Allowed are the editor server's own origin and
/// the hosts its web views are served on, `<52 characters of 0-9 and a-v>.localhost` at the web
/// view port, over plain http and without a user name or password.
fn may_load(next: &Url, server: &Url, webview_port: u16) -> bool {
    let named = !next.username().is_empty() || next.password().is_some();
    if named || next.scheme() != "http" {
        return false;
    }
    if next.origin() == server.origin() {
        return true;
    }
    let host = next.host_str().unwrap_or_default();
    let Some((label, "localhost")) = host.split_once('.') else {
        return false;
    };
    next.port() == Some(webview_port)
        && label.len() == WEBVIEW_HOST_CHARS
        && label
            .chars()
            .all(|each| matches!(each, '0'..='9' | 'a'..='v'))
}

/// The link to hand to the browser, if it is `http` or `https` and none went within
/// [`LINK_GAP`]. Inputs: the address a new window asked for, the time of the last link sent
/// and now.
fn link(next: &Url, last: &Mutex<Option<Instant>>, now: Instant) -> Option<String> {
    if !["http", "https"].contains(&next.scheme()) {
        return None;
    }
    let mut last = last.lock().unwrap_or_else(PoisonError::into_inner);
    match last.map(|sent| now.saturating_duration_since(sent)) {
        Some(waited) if waited < LINK_GAP => None,
        _ => {
            *last = Some(now);
            Some(next.to_string())
        }
    }
}

/// Opens a link in the owner's browser. A debug build whose environment names a file in
/// `CRAZYAGENT_TEST_LINKS` writes the link there instead.
fn browse(link: String) {
    #[cfg(debug_assertions)]
    if let Some(file) = std::env::var_os("CRAZYAGENT_TEST_LINKS") {
        return crate::updates::dialog::note(&file, &link);
    }
    let mut open = std::process::Command::new("/usr/bin/open");
    open.arg(link);
    std::thread::spawn(move || open.status());
}

/// Where the view goes in the window, counted from the top of the window's content, title bar
/// included, which is as much higher than the page's viewport as the bar is tall. Inputs: the
/// box in page pixels, the page's `innerHeight` and the page web view's height.
///
/// # Errors
///
/// `editor_rect_invalid` for a value that is not finite or is out of bounds.
fn bounds(rect: [f64; 4], viewport: f64, page: f64) -> Result<[f64; 4], &'static str> {
    placed(rect, viewport).map_err(|_| "editor_rect_invalid")?;
    let [x, y, width, height] = rect;
    Ok([x, y + (page - viewport).max(0.0), width, height])
}

#[cfg(test)]
mod tests;
