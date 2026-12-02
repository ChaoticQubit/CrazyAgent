pub mod app;
mod brand;
mod client;
pub(crate) mod clock;
mod ctx;
mod dispatch;
mod frame;
use crazyagent_tui::glyphs;
use crazyagent_tui::js_host;
#[cfg(any(test, feature = "test-support"))]
pub use crazyagent_tui::keys;
#[cfg(not(any(test, feature = "test-support")))]
use crazyagent_tui::keys;
mod master_session;
mod prefs;
use crazyagent_tui::render;
mod run;
mod screens;
mod seam;
mod shell;
mod terminal_pane;
mod text;
use crazyagent_tui::theme;
#[cfg(any(test, feature = "test-support"))]
pub use crazyagent_tui::widgets;
#[cfg(not(any(test, feature = "test-support")))]
use crazyagent_tui::widgets;
pub use master_session::default_master_open;
pub use screens::settings::restore::plain as restore_words;
mod model_access;
mod native_auth;
pub mod views;

#[cfg(all(test, unix))]
mod key_tests;

#[cfg(all(test, unix))]
mod project_creation_tests;

#[cfg(test)]
mod keys_tests;

#[cfg(test)]
mod plugin_view_tests;

#[cfg(test)]
pub(in crate::tui) mod render_tests;

#[cfg(all(test, unix))]
pub(in crate::tui) mod test_home;

use crate::engine::Client;
use app::{App, Focus, UiEvent};
use client::Connection;
use crossterm::cursor::{Hide, Show};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::{Terminal, TerminalOptions, Viewport};
use std::io::{IsTerminal, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct TuiError(pub String);

impl std::fmt::Display for TuiError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for TuiError {}

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> Result<Self, TuiError> {
        enable_raw_mode().map_err(|e| TuiError(e.to_string()))?;
        let guard = Self;
        execute!(std::io::stdout(), EnterAlternateScreen, Hide)
            .map_err(|e| TuiError(e.to_string()))?;
        Ok(guard)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(std::io::stdout(), Show, LeaveAlternateScreen);
        let _ = std::io::stdout().flush();
    }
}

/// Registers the requests that end the TUI: SIGTERM, SIGHUP and SIGINT, except a SIGINT
/// that arrives while the owner's editor runs, which is the terminal's Ctrl-C to that
/// editor. Must run inside the Tokio runtime. Takes the editor-running flag. Returns a
/// future that completes on the first stop request, or the registration error.
#[cfg(unix)]
fn stop_requested(
    editor_running: Arc<AtomicBool>,
) -> Result<impl std::future::Future<Output = ()> + Send + 'static, TuiError> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate()).map_err(|e| TuiError(e.to_string()))?;
    let mut interrupt = signal(SignalKind::interrupt()).map_err(|e| TuiError(e.to_string()))?;
    let mut hangup = signal(SignalKind::hangup()).map_err(|e| TuiError(e.to_string()))?;
    Ok(async move {
        loop {
            tokio::select! {
                _ = terminate.recv() => return,
                _ = hangup.recv() => return,
                received = interrupt.recv() => {
                    if received.is_none() || !editor_running.load(Ordering::Relaxed) {
                        return;
                    }
                }
            }
        }
    })
}

/// Registers the requests that end the TUI: Ctrl-Break, console close and Ctrl-C, except
/// a Ctrl-C that arrives while the owner's editor runs, which the console sent to that
/// editor. Must run inside the Tokio runtime. Takes the editor-running flag. Returns a
/// future that completes on the first stop request, or the registration error.
#[cfg(windows)]
fn stop_requested(
    editor_running: Arc<AtomicBool>,
) -> Result<impl std::future::Future<Output = ()> + Send + 'static, TuiError> {
    use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close};
    let mut interrupt = ctrl_c().map_err(|e| TuiError(e.to_string()))?;
    let mut brk = ctrl_break().map_err(|e| TuiError(e.to_string()))?;
    let mut close = ctrl_close().map_err(|e| TuiError(e.to_string()))?;
    Ok(async move {
        loop {
            tokio::select! {
                _ = brk.recv() => return,
                _ = close.recv() => return,
                received = interrupt.recv() => {
                    if received.is_none() || !editor_running.load(Ordering::Relaxed) {
                        return;
                    }
                }
            }
        }
    })
}

const STOP_GRACE: Duration = Duration::from_secs(2);

/// Ends a TUI whose main loop did not stop within `STOP_GRACE` of a stop request, as
/// when its terminal hung up and the terminal read never returns.
/// Input: none. Output: never returns; restores the terminal mode and exits with failure.
fn force_exit() -> ! {
    let _ = disable_raw_mode();
    let _ = run::restore(&mut std::io::stdout());
    let _ = writeln!(
        std::io::stderr(),
        "TUI did not stop within {STOP_GRACE:?} of a stop request; exiting"
    );
    std::process::exit(1)
}

/// Runs the terminal app on an engine until the owner quits or a signal arrives.
/// Inputs: the unbound engine client and the default engine's layout and login service,
/// which `r` on the engine-down screen starts or repairs, none for an explicit socket.
/// Output: Ok after a clean exit, or the terminal or connection error.
pub fn run_tui(
    client: Client,
    engine: Option<(crate::paths::Layout, kernel_processes::service::Service)>,
) -> Result<(), TuiError> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err(TuiError("TUI requires terminal stdin and stdout".into()));
    }
    let signals = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| TuiError(e.to_string()))?;
    let _enter = signals.enter();
    let editor_running = Arc::new(AtomicBool::new(false));
    let requested = stop_requested(editor_running.clone())?;
    drop(_enter);
    let stopped = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let stop = stopped.clone();
    let done = finished.clone();
    let signal_thread = std::thread::spawn(move || {
        signals.block_on(async {
            let mut requested = std::pin::pin!(requested);
            loop {
                tokio::select! {
                    _ = &mut requested => { stop.store(true, Ordering::Relaxed); break; }
                    _ = tokio::time::sleep(Duration::from_millis(50)) => {
                        if stop.load(Ordering::Relaxed) { return; }
                    }
                }
            }
            let deadline = Instant::now() + STOP_GRACE;
            while !done.load(Ordering::Relaxed) && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            if !done.load(Ordering::Relaxed) {
                force_exit();
            }
        });
    });
    let result = (|| {
        if !std::env::var("CRAZYAGENT_TUI").is_ok_and(|value| value == "classic") {
            return run::run(client, &stopped, editor_running, engine);
        }
        let mut connection = Connection::connect_paired(client).map_err(TuiError)?;
        let _guard = TerminalGuard::enter()?;
        let _ = event::poll(Duration::ZERO).map_err(|e| TuiError(e.to_string()))?;
        let (width, height) = crossterm::terminal::size().map_err(|e| TuiError(e.to_string()))?;
        let area = bounded_area(width, height);
        let mut terminal = Terminal::with_options(
            CrosstermBackend::new(std::io::stdout()),
            TerminalOptions {
                viewport: Viewport::Fixed(area),
            },
        )
        .map_err(|e| TuiError(e.to_string()))?;
        let mut app = App::new();
        app.reduce(UiEvent::Resize(width, height))
            .map_err(TuiError)?;
        event_loop(&mut terminal, &mut app, &mut connection, &stopped)
    })();
    finished.store(true, Ordering::Relaxed);
    stopped.store(true, Ordering::Relaxed);
    signal_thread
        .join()
        .map_err(|_| TuiError("TUI signal worker stopped unexpectedly".into()))?;
    result
}

fn bounded_area(width: u16, height: u16) -> Rect {
    Rect::new(0, 0, width.min(300), height.min(120))
}

/// Answers Ctrl-R: retries an uncertain request, queues the original owner recovery while
/// a conversation, master, model access or creation is unresolved, does nothing while a
/// reconnect runs, queues one reconnect while another job runs, else reconnects now.
/// Inputs: the app, the connection and the loop's queued recovery flag.
/// Output: none; a refusal or a queued press becomes the app's notice.
fn reconnect_key(app: &mut App, connection: &mut Connection, queued: &mut bool) {
    let result = if connection.uncertain() {
        connection.retry()
    } else if app.has_unresolved_conversation()
        || app.master.has_pending()
        || app.model_access.has_pending()
        || app.model_access.signing_in()
        || app.has_unresolved_creation()
    {
        *queued = true;
        app.notice("Original owner recovery queued until the native worker is idle");
        Ok(())
    } else if connection.reconnecting() {
        app.notice("A reconnect is already running");
        Ok(())
    } else if connection.busy() {
        *queued = true;
        app.notice("Reconnect queued until the native worker is idle");
        Ok(())
    } else {
        connection.reconnect().and_then(|()| app.reconnect_owner())
    };
    if let Err(error) = result {
        app.notice(&error);
    }
}

/// Runs the owner recovery a Ctrl-R queued, once the native worker is idle: the original
/// model access, master, conversation or creation request first, else a reconnect.
/// Inputs: the app and the idle connection. Output: none; a refusal becomes the notice.
fn run_queued_reconnect(app: &mut App, connection: &mut Connection) {
    if !app.model_access.retry()
        && !app.master.retry()
        && !app.retry_conversation()
        && !app.retry_creation()
        && let Err(error) = connection.reconnect().and_then(|()| app.reconnect_owner())
    {
        app.notice(&error);
    }
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<std::io::Stdout>>,
    app: &mut App,
    connection: &mut Connection,
    stopped: &AtomicBool,
) -> Result<(), TuiError> {
    let mut refresh = Instant::now();
    let mut dirty = true;
    let mut snapshot = true;
    let mut owner_refresh = Instant::now();
    let mut dispatch_refresh = Instant::now();
    let mut owner_reconnect = false;
    loop {
        if stopped.load(Ordering::Relaxed) {
            break;
        }
        if let Some(event) = connection.poll_owner().map_err(TuiError)? {
            let master_event = matches!(&event, client::OwnerEvent::Master(_));
            app.apply_owner(event).map_err(TuiError)?;
            if !master_event {
                owner_refresh = if app.owner_continuation() {
                    Instant::now()
                } else {
                    Instant::now() + Duration::from_secs(1)
                };
            }
            snapshot = true;
            refresh = Instant::now();
            dirty = true;
        }
        if let Some(result) = connection.poll().map_err(TuiError)? {
            match result {
                Ok(reply) => app.apply_reply(reply).map_err(TuiError)?,
                Err(error) => {
                    app.connected = false;
                    app.notice(&format!(
                        "Disconnected: {error}{}",
                        if connection.uncertain() {
                            "; creation outcome unknown, Ctrl-R retries original request"
                        } else {
                            "; reconnecting to configured endpoint"
                        }
                    ));
                }
            }
            dirty = true;
        }
        if !connection.busy() {
            if owner_reconnect {
                owner_reconnect = false;
                run_queued_reconnect(app, connection);
                dirty = true;
            } else if let Some(command) = app.take_command() {
                let request_id = connection
                    .start(command, app.revision())
                    .map_err(TuiError)?;
                app.bind_project_request(request_id);
                snapshot = true;
                refresh = Instant::now();
            } else if let Some(job) = app.take_creation_job() {
                connection.creation(job).map_err(TuiError)?;
                dirty = true;
            } else if let Some(query) = app.take_setup_query() {
                connection.project_setup(query).map_err(TuiError)?;
                dirty = true;
            } else if let Some(job) = app.model_access_request().map_err(TuiError)? {
                connection.model_access(job).map_err(TuiError)?;
                dirty = true;
            } else if let Some(job) = app.take_conversation_job() {
                connection.conversation(job).map_err(TuiError)?;
                dirty = true;
            } else if let Some(job) = app.take_accounts_job() {
                connection.settings(job).map_err(TuiError)?;
                dirty = true;
            } else if let Some(job) = app.master_request().map_err(TuiError)? {
                connection.master(job).map_err(TuiError)?;
                dirty = true;
            } else if Instant::now() >= refresh {
                let command = if snapshot {
                    crate::protocol::Command::Snapshot
                } else {
                    app.refresh_command()
                };
                snapshot = !snapshot;
                connection
                    .start(command, app.revision())
                    .map_err(TuiError)?;
                refresh = Instant::now() + Duration::from_secs(1);
            } else if Instant::now() >= owner_refresh {
                if let Some(job) = app.conversation_request().map_err(TuiError)? {
                    connection.conversation(job).map_err(TuiError)?;
                    dirty = true;
                } else if Instant::now() >= dispatch_refresh
                    && let Some(query) = app.dispatch_request().map_err(TuiError)?
                {
                    connection.dispatch(query).map_err(TuiError)?;
                    dispatch_refresh = Instant::now() + Duration::from_secs(1);
                    dirty = true;
                } else if let Some((project, generation, first)) =
                    app.evidence_request().map_err(TuiError)?
                {
                    connection
                        .read_evidence(project, generation, first)
                        .map_err(TuiError)?;
                    dirty = true;
                }
                owner_refresh = Instant::now() + Duration::from_secs(1);
            }
        }
        if dirty {
            terminal
                .draw(|frame| views::draw(frame, app))
                .map_err(|e| TuiError(e.to_string()))?;
            dirty = false;
        }
        if !event::poll(Duration::from_millis(50)).map_err(|e| TuiError(e.to_string()))? {
            continue;
        }
        let event = event::read().map_err(|e| TuiError(e.to_string()))?;
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && matches!(key.code, KeyCode::Char('q' | 'c'))
                {
                    break;
                }
                if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('r') {
                    reconnect_key(app, connection, &mut owner_reconnect);
                } else {
                    for event in key_events(app, key).into_iter().flatten() {
                        let previous_focus = app.focus();
                        if matches!(event, UiEvent::Submit)
                            && app.is_creating_project()
                            && (connection.mutation_pending() || app.has_command())
                        {
                            app.notice(concat!(
                                "Request pending; wait, or Ctrl-R retry if ",
                                "creation outcome is unknown",
                            ));
                        } else if let Err(error) = app.reduce(event) {
                            app.notice(&error);
                        }
                        if previous_focus != app.focus()
                            && matches!(
                                app.focus(),
                                Focus::Evidence | Focus::Conversation | Focus::Settings
                            )
                        {
                            owner_refresh = Instant::now();
                        }
                        refresh = Instant::now();
                    }
                }
                dirty = true;
            }
            Event::Resize(width, height) => {
                app.reduce(UiEvent::Resize(width, height))
                    .map_err(TuiError)?;
                terminal
                    .resize(bounded_area(width, height))
                    .map_err(|e| TuiError(e.to_string()))?;
                dirty = true;
            }
            _ => {}
        }
    }
    Ok(())
}

fn key_events(app: &App, mut key: KeyEvent) -> [Option<UiEvent>; 2] {
    if key.kind == KeyEventKind::Release {
        return [None, None];
    }
    if app.focus() == Focus::Conversation
        && app.is_editing_brief()
        && !app.is_creating_project()
        && !app.declaration.open
        && !app.master.is_open()
        && (key.modifiers == KeyModifiers::ALT
            || key.modifiers == (KeyModifiers::ALT | KeyModifiers::SHIFT))
        && matches!(key.code, KeyCode::Char(character) if !character.is_control())
    {
        key.modifiers.remove(KeyModifiers::ALT);
        return [Some(UiEvent::Cancel), key_event(key, app)];
    }
    [key_event(key, app), None]
}

fn key_event(key: KeyEvent, app: &App) -> Option<UiEvent> {
    if app.declaration.open
        && key.modifiers.contains(KeyModifiers::CONTROL)
        && !key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::SUPER)
    {
        return match key.code {
            KeyCode::Char('n') => Some(UiEvent::DeclarationAdd),
            KeyCode::Char('d') => Some(UiEvent::DeclarationRemove),
            _ => None,
        };
    }
    if app.focus() == Focus::Settings
        && key.modifiers.contains(KeyModifiers::CONTROL)
        && !key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::SUPER)
    {
        return match key.code {
            KeyCode::Char('n') => Some(UiEvent::HistoryNext),
            KeyCode::Char('p') => Some(UiEvent::HistoryFirst),
            _ => None,
        };
    }
    if key.modifiers.contains(KeyModifiers::CONTROL)
        && !key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::SUPER)
        && app.focus() == Focus::Conversation
        && !app.is_creating_project()
    {
        return match key.code {
            KeyCode::Char('b') => Some(UiEvent::ToggleBrief),
            KeyCode::Char('u') => Some(UiEvent::ToggleUnassigned),
            KeyCode::Char('n') => Some(UiEvent::HistoryNext),
            KeyCode::Char('p') => Some(UiEvent::HistoryFirst),
            _ => None,
        };
    }
    if key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
    {
        return None;
    }
    Some(match key.code {
        KeyCode::F(2)
            if matches!(app.focus(), Focus::Conversation | Focus::Settings)
                && !app.is_creating_project() =>
        {
            UiEvent::ConfigureMaster
        }
        KeyCode::F(3) if app.focus() == Focus::Conversation && !app.is_creating_project() => {
            UiEvent::CancelMaster
        }
        KeyCode::F(4) if app.focus() == Focus::Conversation && !app.is_creating_project() => {
            UiEvent::CloseMaster
        }
        KeyCode::Tab => UiEvent::FocusNext,
        KeyCode::BackTab => UiEvent::FocusPrevious,
        KeyCode::Up => UiEvent::SelectionPrevious,
        KeyCode::Down => UiEvent::SelectionNext,
        KeyCode::PageUp => UiEvent::Scroll(-5),
        KeyCode::PageDown => UiEvent::Scroll(5),
        KeyCode::Enter => UiEvent::Submit,
        KeyCode::Esc => UiEvent::Cancel,
        KeyCode::Backspace => UiEvent::Backspace,
        KeyCode::Char('N') if app.focus() == Focus::Projects && !app.is_creating_project() => {
            UiEvent::BeginDeclaration
        }
        KeyCode::Char('n') if app.focus() == Focus::Projects && !app.is_creating_project() => {
            UiEvent::BeginProject
        }
        KeyCode::Char(']') if !app.is_creating_project() && app.focus() != Focus::Conversation => {
            UiEvent::TaskNext
        }
        KeyCode::Char(character) => UiEvent::Character(character),
        _ => return None,
    })
}
