//! The terminal loop: keys in, effects to the host, the screen out.

use std::io;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event};
use host_client::feed::Feed;
use host_client::session::Session;
use ratatui::DefaultTerminal;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::task::LocalSet;

use super::places::Places;
use super::{App, Effect, screen};
use crate::glyphs::Glyphs;
use crate::keys::Key;
use crate::theme::{self, Colors, Depth, Theme};

const TICK: Duration = Duration::from_millis(30);
const PULL: Duration = Duration::from_millis(500);
const EVENTS_MAX: usize = 1_024;

enum Done {
    Call { page: u64, call: u64, answer: Value },
    Pulled(Option<Value>),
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
        }
    }

    /// One turn: takes in what came back, runs the pages and starts what they ask for. Runs
    /// inside a [`LocalSet`]. Input: the time. Output: whether the client asked to leave.
    pub fn turn(&mut self, now: Instant) -> bool {
        while let Ok(done) = self.answers.try_recv() {
            match done {
                Done::Call { page, call, answer } => {
                    let uncertain = answer["uncertain"] == true;
                    self.app.reply(page, call, &answer["reply"], uncertain);
                }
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
    terminal: &mut DefaultTerminal,
    mut driver: Driver,
    theme: &Theme,
    glyphs: &Glyphs,
) -> io::Result<()> {
    let mut events = keyboard();
    let mut tick = tokio::time::interval(TICK);
    loop {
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
        terminal.draw(|frame| {
            let area = frame.area();
            screen::draw(&mut driver.app, frame.buffer_mut(), area, theme, glyphs);
        })?;
    }
}

/// Runs the client on this terminal until the user leaves, then restores the terminal.
/// Input: the session.
///
/// # Errors
///
/// When the terminal cannot be set up or drawn to, or the runtime cannot start.
pub fn run(session: Session) -> io::Result<()> {
    let env = |name: &str| std::env::var(name).ok();
    let depth = theme::depth(env).unwrap_or(Depth::Ansi16);
    let theme = Theme::new(depth, Colors::FollowSystem, theme::system_appearance());
    let glyphs = Glyphs::detect(env);
    let arrows = ::ui::Arrows {
        left: glyphs.left.into(),
        right: glyphs.right.into(),
        up: glyphs.up.into(),
        down: glyphs.down.into(),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut terminal = ratatui::try_init()?;
    let _ = crossterm::execute!(io::stdout(), event::EnableBracketedPaste);
    let served = LocalSet::new().block_on(&runtime, async {
        let app = App::new(Places::shipped(), arrows, Instant::now());
        serve(&mut terminal, Driver::new(app, session), &theme, glyphs).await
    });
    let _ = crossterm::execute!(io::stdout(), event::DisableBracketedPaste);
    ratatui::restore();
    served
}
