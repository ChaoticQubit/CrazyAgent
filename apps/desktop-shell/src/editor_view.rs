//! The editor view: a second web view of the main window, laid over a box of the page. It
//! shows the editor server's own pages and may call no command of the shell.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use tauri::webview::{NewWindowResponse, PermissionResponse, WebviewBuilder};
use tauri::{
    AppHandle, LogicalPosition, LogicalSize, Manager, Rect, Runtime, Url, Webview, WebviewUrl,
};

use crate::terminal_commands::placed;

/// Keeps control characters that a key may type out of the editor's fields.
const GUARD: &str = include_str!("editor_guard.js");

/// The label of the page's web view and of the window both views are in.
const PAGE: &str = "main";

/// The length of the label of the host name one of the editor's own web views is served on.
const WEBVIEW_HOST_CHARS: usize = 52;

/// The least time between two links sent to the browser.
const LINK_GAP: Duration = Duration::from_secs(1);

/// When the last link went to the browser.
static LINKS: Mutex<Option<Instant>> = Mutex::new(None);

/// How many views were opened, so that no label is used twice.
static OPENED: AtomicU64 = AtomicU64::new(0);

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
        let failed = |_| "editor_view_failed";
        if covered {
            return self.view.hide().map_err(failed);
        }
        let page = self
            .view
            .app_handle()
            .get_webview(PAGE)
            .ok_or("editor_view_failed")?;
        let scale = page.window().scale_factor().map_err(failed)?;
        let height = page.size().map_err(failed)?.to_logical::<f64>(scale).height;
        let [x, y, width, height] = bounds(rect, viewport, height)?;
        let at = Rect {
            position: LogicalPosition::new(x, y).into(),
            size: LogicalSize::new(width, height).into(),
        };
        self.view.set_bounds(at).map_err(failed)?;
        self.view.show().map_err(failed)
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

    /// Takes the view out of the window.
    ///
    /// # Errors
    ///
    /// `editor_view_failed`.
    pub fn close(self) -> Result<(), &'static str> {
        self.view.close().map_err(|_| "editor_view_failed")
    }
}

/// Adds a hidden editor view to the main window. Inputs: the app, the address to load, whose
/// origin is the editor server's, and the port its own web views are served on. Output: the
/// view, which [`EditorView::place`] shows.
///
/// # Errors
///
/// `editor_window_missing` or `editor_view_failed`.
pub fn open<R: Runtime>(
    app: &AppHandle<R>,
    address: Url,
    webview_port: u16,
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
    let guarded = view.with_webview(|native| {
        // SAFETY: Tauri runs this on the main thread with the web view it has just made.
        unsafe { native_terminal::webview::only_pressed_links(native.inner()) };
    });
    guarded.map_err(|_| "editor_view_failed")?;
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
        use std::io::Write;
        let opened = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(file);
        if let Ok(mut opened) = opened {
            let _ = writeln!(opened, "{link}");
        }
        return;
    }
    std::thread::spawn(move || {
        let _ = std::process::Command::new("/usr/bin/open")
            .arg(link)
            .status();
    });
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
