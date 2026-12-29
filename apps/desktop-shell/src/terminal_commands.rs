//! The page's commands for the native terminals. The page names what to open and where its
//! box is; typing and output never come through here.

use std::sync::Arc;

use native_terminal::host::{self, Command, NativeEvent, Open, WIRE_MAX};
use native_terminal::style::{Style, Theme, font_for};
use serde_json::{Value, json};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tokio::sync::mpsc;

use crate::terminals::{self, Listed, Target, Terminals};
use host_client::session::Session;

/// The largest page coordinate a rect or a viewport may carry, in CSS pixels.
const PLACE_MAX: f64 = 100_000.0;

/// The font a terminal is drawn with and its size in CSS pixels.
const FONT: &str = "JetBrains Mono";
const FONT_PX: f64 = 13.0;

/// The renderer's own colours, which are the values of the page's `--terminal-*` tokens.
fn style() -> Result<Style, &'static str> {
    let (family, source) = font_for(FONT)?;
    let theme = Theme::default();
    Ok(Style {
        family,
        source,
        font_px: FONT_PX,
        blink: true,
        theme,
    })
}

/// A page box as x, y, width and height, with the page's viewport height.
///
/// # Errors
///
/// `native_terminal_rect_invalid` for a value that is not finite or is out of bounds.
fn placed(rect: [f64; 4], viewport: f64) -> Result<(), &'static str> {
    let bounded = rect
        .iter()
        .all(|side| side.is_finite() && side.abs() <= PLACE_MAX);
    if bounded && rect[2] >= 0.0 && rect[3] >= 0.0 && (1.0..=PLACE_MAX).contains(&viewport) {
        Ok(())
    } else {
        Err("native_terminal_rect_invalid")
    }
}

/// What the owner is shown of one command of a project before it runs, read by the host from
/// the saved tab. The page names the command by the list's version and its place there.
///
/// # Errors
///
/// As [`terminals::plan_host`].
#[tauri::command]
pub async fn terminal_plan(
    session: State<'_, Session>,
    project: String,
    version: u64,
    line: u32,
) -> Result<terminals::Plan, String> {
    terminals::plan_host(&session, &project, version, line).await
}

/// Applies calls to one of the calling window's views on the main thread.
pub(crate) async fn apply(
    app: &AppHandle,
    window: &str,
    view: u64,
    calls: Vec<Command>,
) -> Result<(), String> {
    let window = window.to_owned();
    host::on_main(app, move |_| {
        calls
            .into_iter()
            .try_for_each(|call| host::command(&window, view, call))
    })
    .await
    .and_then(|done| done)
    .map_err(str::to_owned)
}

/// Opens a terminal, or shows one already open, in a native view over the page's box. The
/// view opens first, so the host starts the program at the grid the box holds.
///
/// Output: `view`, the id the other commands take, and `terminal`, the id in the shell's
/// list.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn terminal_open(
    window: WebviewWindow,
    terminals: State<'_, Arc<Terminals>>,
    session: State<'_, Session>,
    target: Target,
    title: String,
    rect: [f64; 4],
    viewport: f64,
    events: Channel<NativeEvent>,
) -> Result<Value, String> {
    placed(rect, viewport)?;
    let mut replayed = target.action(1, 1)?.is_none();
    if !replayed && terminals.full() {
        return Err("terminal_limit".to_owned());
    }
    let title = terminals::title_of(&title);
    let (wire, asked) = mpsc::channel(WIRE_MAX);
    let opening = Open {
        window: window.label().to_owned(),
        label: title.clone(),
        rect,
        viewport,
        style: style()?,
        covered: false,
        events,
        wire,
    };
    let opened = host::open_over(&window, opening).await?;
    let app = window.app_handle().clone();
    let terminal = match target.action(opened.rows, opened.cols)? {
        Some(action) => match terminals::open_host(&session, &action).await {
            Ok(terminals::Opening { terminal, running }) => {
                replayed = running;
                terminals.keep(&terminal, title, &target);
                terminal
            }
            Err(code) => {
                let _ = apply(&app, window.label(), opened.view, vec![Command::Close]).await;
                return Err(code);
            }
        },
        None => match target {
            Target::Open { terminal } => terminal,
            _ => unreachable!("only an open terminal has no opening action"),
        },
    };
    match terminals.shown(&terminal, opened.view) {
        Ok(Some(old)) => {
            let _ = apply(&app, window.label(), old, vec![Command::Close]).await;
        }
        Ok(None) => {}
        Err(code) => {
            let _ = apply(&app, window.label(), opened.view, vec![Command::Close]).await;
            return Err(code.to_owned());
        }
    }
    let shown = terminal.clone();
    let listed = Arc::clone(&terminals);
    tauri::async_runtime::spawn(async move {
        let session = app.state::<Session>();
        let tell = |fed| async {
            host::feed(fed).await;
        };
        terminals::pump(&session, &shown, opened.view, replayed, asked, tell).await;
        listed.view_gone(opened.view);
    });
    Ok(json!({ "view": opened.view, "terminal": terminal }))
}

/// Puts a view over the page's box, or hides it while something of the page covers it.
#[tauri::command]
pub async fn terminal_place(
    window: WebviewWindow,
    view: u64,
    rect: [f64; 4],
    viewport: f64,
    covered: bool,
) -> Result<(), String> {
    placed(rect, viewport)?;
    let calls = vec![Command::Cover(covered), Command::Place(rect, viewport)];
    apply(window.app_handle(), window.label(), view, calls).await
}

/// The view calls one ask makes, or nothing for a word that is not an ask: `focus`, `copy`
/// (the selection), `output` (all of it), `paste` (the owner's clipboard, typed as their own
/// paste is), `jump` (to the latest output) or `leave` (take the view away and leave the
/// program running; nothing reads it until it is opened again). No ask carries text.
pub(crate) fn calls_for(ask: &str) -> Option<Vec<Command>> {
    Some(match ask {
        "focus" => vec![Command::Focus],
        "copy" => vec![Command::Copy(false)],
        "output" => vec![Command::Copy(true)],
        "paste" => vec![Command::PasteClipboard, Command::Focus],
        "jump" => vec![Command::Jump],
        "leave" => vec![Command::Close],
        _ => return None,
    })
}

/// Runs one thing the page asks of a view, as [`calls_for`] names them.
///
/// # Errors
///
/// `terminal_ask_unknown` for another word, else the view's own code.
#[tauri::command]
pub async fn terminal_ask(window: WebviewWindow, view: u64, ask: String) -> Result<(), String> {
    let calls = calls_for(&ask).ok_or("terminal_ask_unknown")?;
    apply(window.app_handle(), window.label(), view, calls).await
}

/// Ends what runs in a terminal the shell opened and takes its view away.
#[tauri::command]
pub async fn terminal_close(
    window: WebviewWindow,
    terminals: State<'_, Arc<Terminals>>,
    session: State<'_, Session>,
    terminal: String,
) -> Result<(), String> {
    let Some(listed) = terminals.take(&terminal) else {
        return Err("terminal_unknown".to_owned());
    };
    if let Some(view) = listed.view {
        let _ = apply(
            window.app_handle(),
            window.label(),
            view,
            vec![Command::Close],
        )
        .await;
    }
    terminals::close_host(&session, &terminal).await;
    Ok(())
}

/// The terminals the shell has open.
#[tauri::command]
pub fn terminal_list(terminals: State<'_, Arc<Terminals>>) -> Vec<Listed> {
    terminals.list()
}

#[cfg(test)]
mod tests {
    use super::*;
    use native_terminal::style::css_color;

    #[test]
    fn the_style_is_one_the_renderer_takes() {
        let style = style().expect("a style");
        assert_eq!(style.family, font_for(FONT).expect("font").0);
    }

    #[test]
    fn the_terminal_colours_are_the_page_tokens() {
        let css = include_str!("../frontend/page.css");
        let token = |name: &str| {
            let from = css.find(&format!("--terminal-{name}:")).expect("the token");
            let value = css[from..]
                .split([':', ';'])
                .nth(1)
                .expect("a value")
                .trim();
            css_color(value).expect("a colour").0
        };
        let theme = style().expect("a style").theme;
        assert_eq!(theme.background, token("bg"));
        assert_eq!(theme.foreground, token("fg"));
        assert_eq!(theme.cursor, token("cursor"));
        assert_eq!(theme.background, css_color("#161513").expect("a colour").0);
        assert_eq!(theme.cursor, css_color("#ff6a45").expect("a colour").0);
    }

    #[test]
    fn leaving_only_closes_the_view() {
        let calls = calls_for("leave").expect("an ask");
        assert!(matches!(calls.as_slice(), [Command::Close]));
    }

    #[test]
    fn a_box_out_of_bounds_places_nothing() {
        assert!(placed([0.0, 0.0, 10.0, 10.0], 800.0).is_ok());
        for (rect, viewport) in [
            ([f64::NAN, 0.0, 1.0, 1.0], 800.0),
            ([0.0, 0.0, -1.0, 1.0], 800.0),
            ([0.0, 0.0, 1e9, 1.0], 800.0),
            ([0.0, 0.0, 1.0, 1.0], 0.0),
        ] {
            assert_eq!(placed(rect, viewport), Err("native_terminal_rect_invalid"));
        }
    }

    fn command(digest: &str) -> Target {
        serde_json::from_value(json!({
            "kind": "command", "project": "p1", "version": 3, "line": 0, "digest": digest,
        }))
        .expect("a command target")
    }

    #[test]
    fn a_command_opens_by_its_ids_and_digest_and_takes_no_text() {
        let digest = "ab".repeat(32);
        let action = command(&digest).action(24, 80).expect("valid");
        assert_eq!(
            action,
            Some(json!({
                "do": "command", "project": "p1", "version": 3, "line": 0,
                "digest": digest, "rows": 24, "cols": 80,
            }))
        );
        assert_eq!(command(&digest).project(), Some("p1"));
        for wrong in [
            "",
            "AB",
            &"AB".repeat(32),
            &"ab".repeat(33),
            &"g".repeat(64),
        ] {
            assert_eq!(
                command(wrong).action(24, 80),
                Err("terminal_target_invalid")
            );
        }
        let texted = json!({
            "kind": "command", "project": "p1", "version": 3, "line": 0,
            "digest": digest, "text": "make",
        });
        assert!(serde_json::from_value::<Target>(texted).is_err());
    }

    #[test]
    fn a_plan_is_taken_only_when_the_sheet_can_say_all_of_it() {
        let whole = json!({
            "line": "make build", "folder": "/projects/shop", "access": "sandboxed",
            "network": "open", "mode": "type_and_run", "digest": "ab".repeat(32),
        });
        let taken = terminals::plan_of(&json!({ "plan": whole })).expect("a plan");
        assert_eq!(taken.line, "make build");
        for (field, value) in [
            ("line", json!("")),
            ("line", json!("a\nb")),
            ("line", json!("\u{202e}")),
            ("line", json!("a".repeat(513))),
            ("folder", json!("")),
            ("access", json!("root")),
            ("access", json!("own_branch")),
            ("network", json!("lan")),
            ("mode", json!("off")),
            ("digest", json!("ab")),
        ] {
            let mut plan = whole.clone();
            plan[field] = value;
            assert_eq!(
                terminals::plan_of(&json!({ "plan": plan })),
                Err("host_reply_malformed".to_owned()),
                "{field}"
            );
        }
        assert_eq!(
            terminals::plan_of(&json!({ "refused": "terminal_command_changed" })),
            Err("terminal_command_changed".to_owned())
        );
    }
}
