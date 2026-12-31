//! What the shell does with the editor views it keeps: one for each project opened. At most the
//! wanted project's is shown in the main window; the owner may give any a window of its own.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::io::ErrorKind;
use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use host_client::session::{Lost, Phase};
use kernel_processes::spawn_gate::connect_tcp;
use serde_json::{Value, json};
use tauri::Url;
use tokio::io::AsyncReadExt;

use super::Placed;
use super::view::{Workbench, started, workbench};

#[cfg(test)]
mod tests;

/// A connection that ends sooner than this was not ended by the server's own limit on silence.
const SILENCE_MIN: Duration = Duration::from_secs(4);
/// A connection still silent after this is not to the editor's server, which ends it before.
const SILENCE_MAX: Duration = Duration::from_secs(6);
/// The pause after a connection that ended early.
const FOLLOW_PAUSE: Duration = Duration::from_millis(200);
const MISSING: &str = "editor_view_missing";

/// One editor view of the window.
pub(super) trait Pane {
    /// The name the window knows it by.
    fn label(&self) -> String;
    /// Puts it over a box of the page, or hides it. Inputs as [`Keeper::place`].
    fn place(&self, rect: [f64; 4], viewport: f64, covered: bool) -> Result<(), &'static str>;
    /// Gives it the keyboard.
    fn focus(&self) -> Result<(), &'static str>;
    /// Loads an address anew.
    fn load(&self, address: &Url) -> Result<(), &'static str>;
    /// Takes it out of the window.
    fn close(self) -> Result<(), &'static str>;
}

/// The main window, which the views are in, and the windows of their own it gives them.
pub(super) trait Window {
    type View: Pane;
    /// A window of its own.
    type Apart;
    /// Adds a hidden view on an editor.
    fn open(&self, found: &Workbench) -> Result<Self::View, &'static str>;
    /// Sets the editor's app menu, or the default one.
    fn menu(&self, editor: bool);
    /// Moves a view, as it is, into a window of its own and shows it there with the keys.
    /// Inputs: the project, the window's title and the view.
    fn move_out(
        &self,
        project: &str,
        title: &str,
        view: &Self::View,
    ) -> Result<Self::Apart, &'static str>;
    /// Brings a window of its own forward. Inputs: the window and its title now.
    fn forward(&self, apart: &Self::Apart, title: &str) -> Result<(), &'static str>;
    /// Whether the keys are in a window of its own, or with none named in the main window.
    fn keyed(&self, apart: Option<&Self::Apart>) -> bool;
    /// Moves a view back into the main window, hidden.
    fn move_home(&self, view: &Self::View) -> Result<(), &'static str>;
    /// Keeps where a window of its own is for the next time. It never waits.
    fn remember(&self, apart: &Self::Apart);
    /// Ends a window of its own, which holds no view any more.
    fn shut(&self, apart: Self::Apart);
}

/// How often a view's web process has ended: the first time it is loaded again.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ended {
    Never,
    Once,
    Again,
}

type Place = ([f64; 4], f64, bool);

struct Room<W: Window> {
    view: W::View,
    address: Url,
    /// Where the view was last put, or would be if it had no window of its own; none while
    /// nobody looks at its tab.
    at: Option<Place>,
    /// Whether it is shown in the main window.
    shown: bool,
    /// The window of its own the view is in, none while it is in the main one.
    apart: Option<W::Apart>,
    ended: Ended,
}

struct Rooms<W: Window> {
    /// The project whose IDE tab the owner stands in.
    wanted: Option<String>,
    held: BTreeMap<String, Room<W>>,
    /// The projects whose editor ended by itself since they were last told so.
    lost: BTreeSet<String>,
    /// Whether the app menu is the editor's.
    menu: bool,
}

/// The editor views of one window. They stay loaded, with their servers kept from idling, until
/// the owner closes them or their server ends.
pub(super) struct Keeper<W: Window> {
    window: W,
    rooms: Mutex<Rooms<W>>,
    /// The project whose own window has the keys, none while the main window does. It is held
    /// for a moment only, so the main thread may take it.
    front: Mutex<Option<String>>,
}

fn told(outcome: Result<(), &'static str>) {
    if let Err(code) = outcome {
        eprintln!("{code}");
    }
}

impl<W: Window> Keeper<W> {
    pub(super) fn new(window: W) -> Self {
        Self {
            window,
            rooms: Mutex::new(Rooms {
                wanted: None,
                held: BTreeMap::new(),
                lost: BTreeSet::new(),
                menu: false,
            }),
            front: Mutex::default(),
        }
    }

    fn rooms(&self) -> MutexGuard<'_, Rooms<W>> {
        self.rooms.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn front(&self) -> MutexGuard<'_, Option<String>> {
        self.front.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sets the app menu for the window that has the keys: the editor's when that shows one.
    fn follow_keys(&self, rooms: &mut Rooms<W>) {
        let front = self.front().clone();
        let apart = |project| {
            rooms
                .held
                .get(&project)
                .is_some_and(|room| room.apart.is_some())
        };
        let editor = front.is_some_and(apart) || rooms.held.values().any(|room| room.shown);
        if rooms.menu != editor {
            rooms.menu = editor;
            self.window.menu(editor);
        }
    }

    /// Notes which window has the keys now: a project's own, or the main one. It never waits;
    /// [`Self::keys_moved`] then sets the menu.
    pub(super) fn has_keys(&self, project: Option<&str>) {
        *self.front() = project.map(str::to_owned);
    }

    /// Sets the app menu after [`Self::has_keys`]. Of several quick changes the last decides.
    pub(super) fn keys_moved(&self) {
        self.follow_keys(&mut self.rooms());
    }

    /// Hides every view the main window shows and gives the menu back.
    fn hide_all(&self, rooms: &mut Rooms<W>) {
        for room in rooms.held.values_mut() {
            room.at = None;
            if std::mem::take(&mut room.shown) {
                told(room.view.place([0.0; 4], 1.0, true));
            }
        }
        self.follow_keys(rooms);
    }

    /// Ends the view of a room already taken from `rooms`, and its own window.
    fn take_out(&self, rooms: &mut Rooms<W>, room: Room<W>) {
        self.follow_keys(rooms);
        told(room.view.close());
        if let Some(apart) = room.apart {
            self.window.remember(&apart);
            self.window.shut(apart);
        }
    }

    /// Puts a view of the main window over its box or hides it, and gives it the keys when it
    /// comes into sight.
    fn put(&self, rooms: &mut Rooms<W>, project: &str, at: Place) -> Result<(), &'static str> {
        let (rect, viewport, covered) = at;
        let room = rooms.held.get_mut(project).ok_or(MISSING)?;
        room.at = None;
        room.view.place(rect, viewport, covered)?;
        room.at = Some(at);
        if room.shown != covered {
            return Ok(());
        }
        room.shown = !covered;
        self.follow_keys(rooms);
        match rooms.held.get(project) {
            Some(room) if room.shown => room.view.focus(),
            _ => Ok(()),
        }
    }

    /// Notes that the owner stands in a project's IDE tab now, which hides the editor of any
    /// other. Output: whether the project's editor is loaded, so that [`Self::place`] can show
    /// it at once.
    pub(super) fn enter(&self, project: &str) -> bool {
        let mut rooms = self.rooms();
        if rooms.wanted.as_deref() != Some(project) {
            self.hide_all(&mut rooms);
            rooms.wanted = Some(project.to_owned());
        }
        let room = rooms.held.get(project);
        room.is_some_and(|room| room.ended != Ended::Again)
    }

    /// Opens the editor of the project whose tab the owner entered in a hidden view, or keeps
    /// the one that shows it already. The host is asked either way, which adds the folders of
    /// agents started since. Inputs: how to ask the host, the project, the host's state root,
    /// how long to wait and the pause between questions.
    ///
    /// # Errors
    ///
    /// The codes of [`started`] and [`workbench`], `editor_open_left` once the owner stands
    /// elsewhere, or the window's.
    pub(super) async fn open<F, Fut>(
        &self,
        ask: F,
        project: &str,
        root: &Path,
        within: Duration,
        pause: Duration,
    ) -> Result<(), String>
    where
        F: Fn(Phase, Value) -> Fut,
        Fut: Future<Output = Result<Value, Lost>>,
    {
        let wanted = || self.rooms().wanted.as_deref() == Some(project);
        let reply = started(ask, project, wanted, within, pause).await?;
        let found = workbench(&reply, root)?;
        let mut rooms = self.rooms();
        if rooms.wanted.as_deref() != Some(project) {
            return Err("editor_open_left".to_owned());
        }
        let same = |room: &Room<W>| room.address == found.address && room.ended != Ended::Again;
        if rooms.held.get(project).is_some_and(same) {
            return Ok(());
        }
        if let Some(old) = rooms.held.remove(project) {
            self.take_out(&mut rooms, old);
            rooms.lost.insert(project.to_owned());
        }
        let room = Room {
            view: self.window.open(&found)?,
            address: found.address,
            at: None,
            shown: false,
            apart: None,
            ended: Ended::Never,
        };
        rooms.held.insert(project.to_owned(), room);
        Ok(())
    }

    /// Puts the wanted project's view over its box, or hides it while something of the page
    /// covers the box. For a view in a window of its own the box is only noted, so that the view
    /// can return to it at once. Inputs: the project, the box in page pixels, the page's
    /// `innerHeight` and whether it is covered.
    ///
    /// # Errors
    ///
    /// `editor_view_missing` when the owner stands elsewhere or no view of the project is
    /// there, `editor_view_crashed` when its web process ended twice, or the view's.
    pub(super) fn place(
        &self,
        project: &str,
        rect: [f64; 4],
        viewport: f64,
        covered: bool,
    ) -> Result<Placed, &'static str> {
        let mut rooms = self.rooms();
        if rooms.wanted.as_deref() != Some(project) {
            return Err(MISSING);
        }
        let room = rooms.held.get_mut(project).ok_or(MISSING)?;
        if room.ended == Ended::Again {
            return Err("editor_view_crashed");
        }
        let (at, apart) = ((rect, viewport, covered), room.apart.is_some());
        if apart {
            room.at = Some(at);
        } else if room.at != Some(at) {
            self.put(&mut rooms, project, at)?;
        }
        let lost = rooms.lost.remove(project);
        Ok(Placed { lost, apart })
    }

    /// Gives a project's view a window of its own, or brings that window forward. The view is
    /// not loaded again. Inputs: the project and the window's title.
    ///
    /// # Errors
    ///
    /// `editor_view_missing` when no view of the project is there, `editor_view_crashed` when
    /// its web process ended twice, or the window's; the view then stays in the tab.
    pub(super) fn move_out(&self, project: &str, title: &str) -> Result<(), &'static str> {
        let mut rooms = self.rooms();
        let room = rooms.held.get_mut(project).ok_or(MISSING)?;
        if room.ended == Ended::Again {
            return Err("editor_view_crashed");
        }
        if let Some(apart) = &room.apart {
            return self.window.forward(apart, title);
        }
        match self.window.move_out(project, title, &room.view) {
            Ok(apart) => {
                room.shown = false;
                room.apart = Some(apart);
                self.has_keys(Some(project));
                self.follow_keys(&mut rooms);
                Ok(())
            }
            Err(code) => {
                self.settle_home(&mut rooms, project);
                Err(code)
            }
        }
    }

    /// Takes a project's view back from its own window, as it is, and ends that window. The view
    /// is shown at once when the owner stands in its tab. Without such a window nothing happens.
    pub(super) fn come_home(&self, project: &str) {
        self.bring_home(&mut self.rooms(), project);
    }

    fn bring_home(&self, rooms: &mut Rooms<W>, project: &str) {
        let room = rooms.held.get_mut(project);
        let Some(apart) = room.and_then(|room| room.apart.take()) else {
            return;
        };
        self.settle_home(rooms, project);
        self.window.remember(&apart);
        self.window.shut(apart);
        self.follow_keys(rooms);
    }

    /// Moves a view into the main window and to its box. A view that cannot be moved is taken
    /// out, and the tab opens the editor anew.
    fn settle_home(&self, rooms: &mut Rooms<W>, project: &str) {
        let Some(room) = rooms.held.get_mut(project) else {
            return;
        };
        room.shown = false;
        let at = room.at.take();
        if let Err(code) = self.window.move_home(&room.view) {
            eprintln!("{code}");
            let room = rooms.held.remove(project).expect("the room just found");
            self.take_out(rooms, room);
            rooms.lost.insert(project.to_owned());
        } else if let Some(at) = at {
            told(self.put(rooms, project, at));
        }
    }

    /// Whether a project's editor is in a window of its own, and whether the owner is using
    /// it: that window has the keys, or the main window has them and shows the editor.
    /// Input: the project. Output: the two answers, both no without an editor.
    pub(super) fn used(&self, project: &str) -> (bool, bool) {
        let rooms = self.rooms();
        let Some(room) = rooms.held.get(project) else {
            return (false, false);
        };
        let apart = room.apart.as_ref();
        let seen = apart.is_some() || room.shown;
        (apart.is_some(), seen && self.window.keyed(apart))
    }

    /// Keeps where every window of its own is, before the app ends. It never waits.
    pub(super) fn remember(&self) {
        let rooms = match self.rooms.try_lock() {
            Ok(rooms) => rooms,
            Err(TryLockError::Poisoned(rooms)) => rooms.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        for apart in rooms.held.values().filter_map(|room| room.apart.as_ref()) {
            self.window.remember(apart);
        }
    }

    /// Whether a project's view is loaded.
    pub(super) fn holds(&self, project: &str) -> bool {
        self.rooms().held.contains_key(project)
    }

    /// Hides the views of the main window because the owner left the tab. They stay loaded.
    pub(super) fn leave(&self) {
        let mut rooms = self.rooms();
        rooms.wanted = None;
        self.hide_all(&mut rooms);
    }

    /// Takes a project's view out because the owner closed it.
    pub(super) fn drop_view(&self, project: &str) {
        let mut rooms = self.rooms();
        if let Some(room) = rooms.held.remove(project) {
            self.take_out(&mut rooms, room);
        }
    }

    /// Notes that a view's web process ended: the first time the view is loaded again, the next
    /// time it is hidden, its own window ends and [`Self::place`] says so. Input: the view's
    /// label.
    pub(super) fn ended(&self, label: &str) {
        let mut rooms = self.rooms();
        let Some(project) = rooms
            .held
            .iter()
            .find(|(_, room)| room.view.label() == label)
            .map(|(project, _)| project.clone())
        else {
            return;
        };
        rooms.lost.insert(project.clone());
        let room = rooms.held.get_mut(&project).expect("the room just found");
        room.ended = match room.ended {
            Ended::Never => Ended::Once,
            Ended::Once | Ended::Again => Ended::Again,
        };
        if room.ended == Ended::Once {
            return told(room.view.load(&room.address));
        }
        room.at = None;
        if std::mem::take(&mut room.shown) {
            told(room.view.place([0.0; 4], 1.0, true));
        }
        self.bring_home(&mut rooms, &project);
        self.follow_keys(&mut rooms);
    }

    /// Keeps the servers of loaded views from idling, and takes out a view whose server the
    /// host says does not run or is reached at another address. A host that does not answer, or refuses, changes nothing. Inputs:
    /// how to ask the host, and the one project it is about or none for every one.
    pub(super) async fn beat<F, Fut>(&self, ask: F, only: Option<&str>)
    where
        F: Fn(Phase, Value) -> Fut,
        Fut: Future<Output = Result<Value, Lost>>,
    {
        let held: Vec<(String, Url)> = {
            let rooms = self.rooms();
            let each =
                |(project, room): (&String, &Room<_>)| (project.clone(), room.address.clone());
            let about =
                |(project, _): &(&String, &Room<W>)| only.is_none_or(|only| only == *project);
            rooms.held.iter().filter(about).map(each).collect()
        };
        for (project, address) in held {
            let Ok(reply) = ask(Phase::Render, touch(&project)).await else {
                continue;
            };
            let now = reply["address"].as_str().and_then(|at| Url::parse(at).ok());
            let elsewhere = now.is_some_and(|now| now.origin() != address.origin());
            if reply["running"] != false && !elsewhere {
                continue;
            }
            let mut rooms = self.rooms();
            let gone = rooms
                .held
                .get(&project)
                .is_some_and(|room| room.address == address);
            if gone && let Some(room) = rooms.held.remove(&project) {
                self.take_out(&mut rooms, room);
                rooms.lost.insert(project);
            }
        }
    }

    /// Whether a loaded view shows this address.
    fn shows(&self, address: &Url) -> bool {
        let rooms = self.rooms();
        rooms.held.values().any(|room| room.address == *address)
    }

    /// Takes out the view that shows this address, if one is loaded, as one that ended by
    /// itself.
    fn gone(&self, address: &Url) {
        let mut rooms = self.rooms();
        let shown = rooms
            .held
            .iter()
            .find(|(_, room)| room.address == *address)
            .map(|(project, _)| project.clone());
        if let Some(project) = shown
            && let Some(room) = rooms.held.remove(&project)
        {
            self.take_out(&mut rooms, room);
            rooms.lost.insert(project);
        }
    }

    /// Takes a view out as soon as nothing serves its port. It keeps one silent connection to
    /// the port, which a server ends after a while and a stopped one at once. Inputs: the
    /// view's address, and what looks at the host when connections keep ending early or one
    /// stays silent for longer than a server lets it. It returns once the view is gone.
    pub(super) async fn follow<F, Fut>(&self, address: &Url, look: F)
    where
        F: Fn() -> Fut,
        Fut: Future<Output = ()>,
    {
        let port = address.port().expect("an editor's address names its port");
        let mut hasty = false;
        while self.shows(address) {
            let began = Instant::now();
            match connect_tcp((Ipv4Addr::LOCALHOST, port)).await {
                Ok(mut silent) => {
                    let ended = tokio::time::timeout(SILENCE_MAX, silent.read(&mut [0])).await;
                    if ended.is_err() {
                        look().await;
                    }
                }
                Err(error) if error.kind() == ErrorKind::ConnectionRefused => {
                    return self.gone(address);
                }
                Err(_) => {}
            }
            let early = began.elapsed() < SILENCE_MIN;
            if early && hasty {
                look().await;
            }
            if early {
                tokio::time::sleep(FOLLOW_PAUSE).await;
            }
            hasty = early;
        }
    }

    /// The projects with a loaded view, or none while another thread changes them, so that the
    /// main thread, which that thread may wait for, never waits for it.
    pub(super) fn loaded(&self) -> Option<Vec<String>> {
        let rooms = match self.rooms.try_lock() {
            Ok(rooms) => rooms,
            Err(TryLockError::Poisoned(rooms)) => rooms.into_inner(),
            Err(TryLockError::WouldBlock) => return None,
        };
        Some(rooms.held.keys().cloned().collect())
    }
}

/// The question that keeps a project's server and says whether it runs and holds unsaved files.
fn touch(project: &str) -> Value {
    json!({ "do": "touch", "project": project })
}

/// Whether the editors of these projects are known to hold no unsaved file. One that has not
/// said so counts as holding some. Inputs: how to ask the host and the projects.
pub(super) async fn all_saved<F, Fut>(ask: F, projects: &[String]) -> bool
where
    F: Fn(Phase, Value) -> Fut,
    Fut: Future<Output = Result<Value, Lost>>,
{
    for project in projects {
        let reply = ask(Phase::Render, touch(project)).await;
        if !reply.is_ok_and(|reply| reply["running"] == true && reply["unsaved"] == false) {
            return false;
        }
    }
    true
}
