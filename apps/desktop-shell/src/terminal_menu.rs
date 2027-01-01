//! The system menu a right-click on a native terminal opens, and what a pick in it does. A
//! drawn menu would cover the view and hide it.

use std::sync::Mutex;

use native_terminal::host::{Command, in_window};
use tauri::menu::{ContextMenu, Menu, MenuEvent, MenuItem};
use tauri::{AppHandle, LogicalPosition, Manager, Runtime, State, Webview};

use crate::terminal_commands::{apply, calls_for};
use crate::terminal_look::Look;

/// The menu's entries in order, as id, words and the ask a pick makes.
const ENTRIES: [(&str, &str, &str); 4] = [
    ("terminal-menu-copy", "Copy", "copy"),
    ("terminal-menu-output", "Copy output", "output"),
    ("terminal-menu-paste", "Paste", "paste"),
    ("terminal-menu-jump", "Jump to latest", "jump"),
];

/// The menu's entries, Paste left out while typing does not reach the program.
fn entries(typing: bool) -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    ENTRIES
        .into_iter()
        .filter(move |(_, _, ask)| typing || *ask != "paste")
}

/// The largest page coordinate the menu opens at, in CSS pixels.
const POINT_MAX: f64 = 100_000.0;

/// The window and view the last menu was opened for.
#[derive(Default)]
pub struct MenuTarget(Mutex<Option<(String, u64)>>);

impl MenuTarget {
    /// Remembers what the next pick acts on. Inputs: the window's label and the view.
    fn keep(&self, window: &str, view: u64) {
        *self.0.lock().expect("the menu target is not poisoned") = Some((window.to_owned(), view));
    }

    /// Takes what one menu pick does, once. Input: the picked id. Output: the window, the view
    /// and the view's calls, the keyboard first; nothing for another menu's id or with no menu
    /// opened.
    fn pick(&self, id: &str) -> Option<(String, u64, Vec<Command>)> {
        let (_, _, ask) = ENTRIES.iter().find(|entry| entry.0 == id)?;
        let (window, view) = self
            .0
            .lock()
            .expect("the menu target is not poisoned")
            .take()?;
        let mut calls = vec![Command::Focus];
        calls.extend(calls_for(ask)?);
        Some((window, view, calls))
    }
}

/// A point of the page the menu may open at.
///
/// # Errors
///
/// `terminal_menu_point_invalid` for a value that is not finite, negative or out of bounds.
fn point(x: f64, y: f64) -> Result<LogicalPosition<f64>, &'static str> {
    let inside = |side: f64| (0.0..=POINT_MAX).contains(&side);
    if inside(x) && inside(y) {
        Ok(LogicalPosition::new(x, y))
    } else {
        Err("terminal_menu_point_invalid")
    }
}

/// Opens the system menu of one of the calling window's views at a point of the page.
///
/// # Errors
///
/// `terminal_menu_point_invalid`, `terminal_menu_failed` when the system refuses a menu, or
/// `native_terminal_webview_missing` for a page that is gone.
#[tauri::command]
pub async fn terminal_menu<R: Runtime>(
    window: Webview<R>,
    target: State<'_, MenuTarget>,
    view: u64,
    x: f64,
    y: f64,
) -> Result<(), String> {
    let at = point(x, y)?;
    let failed = |_| "terminal_menu_failed".to_owned();
    let menu = Menu::new(&window).map_err(failed)?;
    let typing = window.try_state::<Look>().is_none_or(|look| look.typing());
    for (id, words, _) in entries(typing) {
        let item = MenuItem::with_id(&window, id, words, true, None::<&str>).map_err(failed)?;
        menu.append(&item).map_err(failed)?;
    }
    let (x, y) = in_window(&window, (at.x, at.y)).await?;
    target.keep(window.label(), view);
    let at = LogicalPosition::new(x, y);
    menu.popup_at(window.window(), at).map_err(failed)
}

/// Does what was picked in a terminal's menu. Inputs: the app and the menu event.
pub fn chosen(app: &AppHandle, event: MenuEvent) {
    let target = app.try_state::<MenuTarget>();
    let Some((window, view, calls)) = target.and_then(|t| t.pick(event.id().as_ref())) else {
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = apply(&app, &window, view, calls).await;
    });
}

#[cfg(test)]
#[path = "terminal_menu_tests.rs"]
mod tests;
