//! The page's commands for the native terminals. The page names what to open and where its
//! box is; typing and output never come through here.

use std::sync::Arc;

use native_terminal::host::{self, Command, NativeEvent, Open, WIRE_MAX};
use serde_json::{Value, json};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State, Webview};
use tokio::sync::mpsc;

use crate::terminal_look::Look;
use crate::terminals::{self, Listed, Target, Terminals};
use host_client::session::Session;

/// The largest page coordinate a rect or a viewport may carry, in CSS pixels.
const PLACE_MAX: f64 = 100_000.0;

/// A page box as x, y, width and height, with the page's viewport height.
///
/// # Errors
///
/// `native_terminal_rect_invalid` for a value that is not finite or is out of bounds.
pub(crate) fn placed(rect: [f64; 4], viewport: f64) -> Result<(), &'static str> {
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
    window: Webview,
    terminals: State<'_, Arc<Terminals>>,
    session: State<'_, Session>,
    look: State<'_, Look>,
    target: Target,
    title: String,
    rect: [f64; 4],
    viewport: f64,
    events: Channel<NativeEvent>,
) -> Result<Value, String> {
    placed(rect, viewport)?;
    let mut replayed = target.action(1, 1)?.is_none();
    if !replayed && terminals.full(&target) {
        return Err("terminal_limit".to_owned());
    }
    let title = terminals::title_of(&title);
    let (wire, asked) = mpsc::channel(WIRE_MAX);
    let opening = Open {
        window: window.label().to_owned(),
        label: title.clone(),
        rect,
        viewport,
        style: look.style()?,
        typing: look.typing(),
        covered: true,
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
            Target::Open { terminal } => {
                let (rows, cols) = (opened.rows, opened.cols);
                if let Err(code) = terminals::reach_host(&session, &terminal, rows, cols).await {
                    let _ = apply(&app, window.label(), opened.view, vec![Command::Close]).await;
                    return Err(code);
                }
                terminal
            }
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
        let feeder = host::Feeder::default();
        let tell = |fed| async {
            feeder.feed(fed).await;
        };
        terminals::pump(&session, &shown, opened.view, replayed, asked, tell).await;
        listed.view_gone(opened.view);
    });
    Ok(json!({ "view": opened.view, "terminal": terminal }))
}

/// Puts a view over the page's box, or hides it while something of the page covers it.
#[tauri::command]
pub async fn terminal_place(
    window: Webview,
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
pub async fn terminal_ask(window: Webview, view: u64, ask: String) -> Result<(), String> {
    let calls = calls_for(&ask).ok_or("terminal_ask_unknown")?;
    apply(window.app_handle(), window.label(), view, calls).await
}

/// The longest message the box beside a terminal sends, in bytes.
const MESSAGE_BYTES_MAX: usize = 64 * 1024;

/// The view call one sent message makes.
///
/// # Errors
///
/// `terminal_message_invalid` for no words or too many bytes.
fn message(text: String) -> Result<Command, &'static str> {
    let sendable = text.len() <= MESSAGE_BYTES_MAX && !text.trim().is_empty();
    sendable
        .then_some(Command::Send(text))
        .ok_or("terminal_message_invalid")
}

/// Which terminal's host types a message sent beside a view, none for a shell, which the view
/// types into itself. Input: what [`Terminals::behind`] says of the view.
///
/// # Errors
///
/// `native_terminal_view_unknown` for a view that shows no terminal.
fn typed_by_host(behind: Option<(String, bool)>) -> Result<Option<String>, &'static str> {
    let (terminal, shell) = behind.ok_or("native_terminal_view_unknown")?;
    Ok((!shell).then_some(terminal))
}

/// Types the message the owner sent from the box into the view's program, then Enter. Into
/// an agent's terminal the host types it, and only where no question can be hidden.
///
/// # Errors
///
/// `terminal_message_invalid`, the view's own code, or a code of
/// [`terminals::message_host`].
#[tauri::command]
pub async fn terminal_send(
    window: Webview,
    terminals: State<'_, Arc<Terminals>>,
    session: State<'_, Session>,
    view: u64,
    text: String,
) -> Result<(), String> {
    let call = message(text)?;
    let app = window.app_handle();
    match (typed_by_host(terminals.behind(view))?, call) {
        (Some(terminal), Command::Send(text)) => {
            apply(app, window.label(), view, vec![Command::Ready]).await?;
            terminals::message_host(&session, &terminal, &text).await
        }
        (_, call) => apply(app, window.label(), view, vec![call]).await,
    }
}

/// Ends what runs in a terminal the shell opened and takes its view away. A shell whose end the
/// host could not confirm stays listed, to be closed again.
///
/// # Errors
///
/// `terminal_unknown` for a terminal that is not listed, or a code of [`terminals::close_host`].
#[tauri::command]
pub async fn terminal_close(
    window: Webview,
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
    let closed = terminals::close_host(&session, &terminal).await;
    if closed.is_err() {
        terminals.put_back(listed);
    }
    closed.map_err(str::to_owned)
}

/// The terminals the shell has open, with the shells the host kept from before the app was
/// opened again.
///
/// # Errors
///
/// None. The signature is what a command that waits takes.
#[tauri::command]
pub async fn terminal_list(
    terminals: State<'_, Arc<Terminals>>,
    session: State<'_, Session>,
) -> Result<Vec<Listed>, String> {
    terminals::restore_host(&session, &terminals).await;
    Ok(terminals.list())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_has_words_and_a_bounded_length() {
        assert!(matches!(message("go".into()), Ok(Command::Send(_))));
        let longest = "a".repeat(MESSAGE_BYTES_MAX);
        let kept = message(format!(" {}", &longest[1..]));
        assert!(matches!(kept, Ok(Command::Send(text)) if text.starts_with(' ')));
        for wrong in [
            String::new(),
            " \n".into(),
            "a".repeat(MESSAGE_BYTES_MAX + 1),
        ] {
            assert_eq!(message(wrong).err(), Some("terminal_message_invalid"));
        }
        assert!(calls_for("send").is_none());
    }

    #[test]
    fn the_host_types_into_an_agents_terminal_and_the_view_into_a_shell() {
        let behind = |shell| Some(("t1".to_owned(), shell));
        assert_eq!(typed_by_host(behind(false)), Ok(Some("t1".to_owned())));
        assert_eq!(typed_by_host(behind(true)), Ok(None));
        assert_eq!(typed_by_host(None), Err("native_terminal_view_unknown"));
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
