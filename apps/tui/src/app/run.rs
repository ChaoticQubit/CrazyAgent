//! The terminal loop: keys in, effects to the host, the screen out.

use std::io;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event};
use crossterm::terminal::{EnableLineWrap, supports_keyboard_enhancement};
use host_client::feed::Feed;
use host_client::session::{Phase, Session};
use ratatui::Terminal;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::task::LocalSet;

use super::paint::{Painter, ask_draws, drop_waiting};
use super::places::Places;
use super::{App, Effect, screen};
use crate::glyphs::{self, Glyphs};
use crate::keys::Key;
use crate::prefs::{self, ShiftEnter};
use crate::text::draws_as;
use crate::theme::{self, Appearance, Colors, Depth, Theme};

const TICK: Duration = Duration::from_millis(30);
const PULL: Duration = Duration::from_millis(500);
const EVENTS_MAX: usize = 1_024;

enum Done {
    Call {
        page: u64,
        call: u64,
        answer: Value,
    },
    /// The answer to a call the owner was asked about, after however long that took.
    Settled {
        page: u64,
        call: u64,
        answer: Value,
    },
    Pulled(Option<Value>),
    Switches(Value),
}

/// The client bound to one session: it starts the effects the client asks for and feeds
/// back what they return.
pub struct Driver {
    pub app: App,
    session: Rc<Session>,
    feed: Rc<Feed>,
    done: mpsc::Sender<Done>,
    answers: mpsc::Receiver<Done>,
    pulling: bool,
    pulled_at: Option<Instant>,
    kept_in: Option<PathBuf>,
}

impl Driver {
    /// A driver for a client over a session. Inputs: the client and the session.
    pub fn new(app: App, session: Session) -> Self {
        let (done, answers) = mpsc::channel(EVENTS_MAX);
        Self {
            app,
            session: Rc::new(session),
            feed: Rc::default(),
            done,
            answers,
            pulling: false,
            pulled_at: None,
            kept_in: None,
        }
    }

    /// The same client taking its terminal choices from `file` and keeping them there.
    /// Input: the file.
    pub fn keeping(mut self, file: PathBuf) -> Self {
        self.app.kept_prefs(prefs::load(&file));
        self.kept_in = Some(file);
        self
    }

    /// One turn: takes in what came back, runs the pages and starts what they ask for. Runs
    /// inside a [`LocalSet`]. Input: the time. Output: whether the client asked to leave.
    pub fn turn(&mut self, now: Instant) -> bool {
        while let Ok(done) = self.answers.try_recv() {
            match done {
                Done::Call { page, call, answer } => {
                    if self.asked(page, call, &answer, now) {
                        continue;
                    }
                    let uncertain = answer["uncertain"] == true;
                    self.app.reply(page, call, &answer["reply"], uncertain);
                }
                Done::Settled { page, call, answer } => {
                    if self.asked(page, call, &answer, now) {
                        continue;
                    }
                    self.app.resume(page, now);
                    let uncertain = answer["uncertain"] == true;
                    self.app.reply(page, call, &answer["reply"], uncertain);
                }
                Done::Switches(plugins) => self.app.switched(&plugins, now),
                Done::Pulled(pulled) => {
                    self.pulling = false;
                    if let Some(pulled) = pulled {
                        self.app.feed(&pulled);
                    }
                }
            }
        }
        self.app.set_link(&self.session.link());
        self.app.pump(now);
        let mut quit = false;
        for effect in self.app.effects() {
            quit |= self.start(effect);
        }
        let due = self.pulled_at.is_none_or(|at| now >= at + PULL);
        if due && !self.pulling {
            self.pulling = true;
            self.pulled_at = Some(now);
            let (session, feed, done) =
                (self.session.clone(), self.feed.clone(), self.done.clone());
            let watches = self.app.watches();
            tokio::task::spawn_local(async move {
                let pulled = feed.pull(&session, &watches).await.ok();
                let _ = done.send(Done::Pulled(pulled)).await;
            });
        }
        quit
    }

    /// Puts the session's ask before the owner, and declines one the client cannot show.
    /// Inputs: the call, its answer and the time. Output: whether the call now waits.
    fn asked(&mut self, page: u64, call: u64, answer: &Value, now: Instant) -> bool {
        let ask = &answer["ask"];
        let Some(ticket) = ask["ticket"].as_u64() else {
            return false;
        };
        let held = self.app.ask(page, call, ask, now);
        if !held {
            let session = self.session.clone();
            tokio::task::spawn_local(async move { session.settle(ticket, false, None).await });
        }
        held
    }

    fn start(&mut self, effect: Effect) -> bool {
        let session = self.session.clone();
        match effect {
            Effect::Call {
                page,
                plugin,
                phase,
                call,
            } => {
                let done = self.done.clone();
                tokio::task::spawn_local(async move {
                    let answer = session
                        .call(&plugin, phase, &call.capability, &call.input)
                        .await;
                    let call = call.id;
                    let _ = done.send(Done::Call { page, call, answer }).await;
                });
            }
            Effect::Confirmed { page, plugin, call } => {
                let done = self.done.clone();
                tokio::task::spawn_local(async move {
                    let answer = session
                        .confirmed_call(&plugin, &call.capability, &call.input)
                        .await;
                    let call = call.id;
                    let _ = done.send(Done::Call { page, call, answer }).await;
                });
            }
            Effect::Close { plugin, release } => {
                tokio::task::spawn_local(async move { session.close(&plugin, release).await });
            }
            Effect::Settle {
                page,
                call,
                ticket,
                approve,
                folder,
            } => {
                let key = self.app.take_key(ticket);
                let done = self.done.clone();
                tokio::task::spawn_local(async move {
                    let refused = folder.and_then(|path| {
                        let typed = session.type_folder(ticket, &path);
                        typed["failed"].as_str().map(str::to_owned)
                    });
                    let approve = approve && refused.is_none();
                    let mut answer = session.settle(ticket, approve, key).await;
                    if let Some(code) = refused {
                        answer["reply"] = json!({ "refused": { "kind": "failed", "code": code } });
                    }
                    let _ = done.send(Done::Settled { page, call, answer }).await;
                });
            }
            Effect::Keep(chosen) => {
                if let Some(file) = &self.kept_in {
                    let saved = prefs::save(file, chosen);
                    self.app.prefs_unsaved(saved.is_err());
                }
            }
            Effect::ReadSwitches => {
                let done = self.done.clone();
                tokio::task::spawn_local(async move {
                    let (capability, input) = ("settings.plugins", json!({ "after": null }));
                    let answer = session
                        .call("settings-ui", Phase::Render, capability, &input)
                        .await;
                    let plugins = answer["reply"]["ok"]["plugins"].clone();
                    let _ = done.send(Done::Switches(plugins)).await;
                });
            }
            Effect::Quit => return true,
        }
        false
    }
}

/// Reads terminal events on a thread of their own until the client stops listening, each
/// with the time it was typed.
fn keyboard() -> mpsc::Receiver<(Instant, Event)> {
    let (send, receive) = mpsc::channel(EVENTS_MAX);
    std::thread::spawn(move || {
        while let Ok(event) = event::read() {
            if send.blocking_send((Instant::now(), event)).is_err() {
                return;
            }
        }
    });
    receive
}

fn key_of(event: Event) -> Option<Key> {
    match event {
        Event::Key(key) => Key::from_event(key),
        Event::Paste(text) => Some(Key::paste(text)),
        _ => None,
    }
}

async fn serve(
    terminal: &mut Terminal<Painter<io::Stdout>>,
    mut driver: Driver,
    look: Look,
    glyphs: &Glyphs,
) -> io::Result<()> {
    let mut events = keyboard();
    let mut tick = tokio::time::interval(TICK);
    let mut report = ShiftEnter::new(io::stdout());
    let mut chosen = driver.app.prefs();
    let mut theme = look.theme(chosen.colors);
    loop {
        report.want(chosen.shift_enter && look.reports);
        tokio::select! {
            _ = tick.tick() => {}
            event = events.recv() => {
                let Some((typed, event)) = event else { return Ok(()) };
                if let Some(key) = key_of(event) {
                    driver.app.key(&key, typed);
                }
            }
        }
        if driver.turn(Instant::now()) {
            return Ok(());
        }
        if driver.app.prefs() != chosen {
            chosen = driver.app.prefs();
            theme = look.theme(chosen.colors);
            terminal.clear()?;
        }
        terminal.draw(|frame| {
            let area = frame.area();
            screen::draw(&mut driver.app, frame.buffer_mut(), area, &theme, glyphs);
        })?;
    }
}

/// What a theme is made from, apart from the owner's choice, and whether this terminal can
/// report Shift-Enter.
#[derive(Clone, Copy)]
struct Look {
    depth: Depth,
    system: Appearance,
    reports: bool,
}

impl Look {
    fn theme(self, colors: Colors) -> Theme {
        Theme::new(self.depth, colors, self.system)
    }
}

/// Runs the client on this terminal until the user leaves, then restores the terminal.
/// Input: the session and the file that keeps the terminal app's choices, if it has one.
///
/// # Errors
///
/// When the terminal cannot be set up or drawn to, or the runtime cannot start.
pub fn run(session: Session, kept_in: Option<PathBuf>) -> io::Result<()> {
    let env = |name: &str| std::env::var(name).ok();
    let depth = theme::depth(env).unwrap_or(Depth::Ansi16);
    let system = theme::system_appearance();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    drop(ratatui::try_init()?);
    let draws = ask_draws(&mut io::stdout(), drop_waiting, crossterm::cursor::position)
        .inspect_err(|_| ratatui::restore())?;
    draws_as(draws);
    let glyphs = if draws.narrow {
        Glyphs::detect(env)
    } else {
        &glyphs::ASCII
    };
    let arrows = ::ui::Arrows {
        left: glyphs.left.into(),
        right: glyphs.right.into(),
        up: glyphs.up.into(),
        down: glyphs.down.into(),
    };
    let mut terminal =
        Terminal::new(Painter::new(io::stdout())).inspect_err(|_| ratatui::restore())?;
    let _ = crossterm::execute!(io::stdout(), event::EnableBracketedPaste);
    let reports = matches!(supports_keyboard_enhancement(), Ok(true));
    let look = Look {
        depth,
        system,
        reports,
    };
    let served = LocalSet::new().block_on(&runtime, async {
        let app = App::new(Places::shipped(), arrows, Instant::now());
        let mut driver = Driver::new(app, session);
        if let Some(file) = kept_in {
            driver = driver.keeping(file);
        }
        serve(&mut terminal, driver, look, glyphs).await
    });
    let _ = crossterm::execute!(io::stdout(), event::DisableBracketedPaste, EnableLineWrap);
    ratatui::restore();
    served
}
