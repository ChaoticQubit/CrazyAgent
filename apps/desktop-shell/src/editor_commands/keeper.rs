//! What the shell does with the editor views it keeps: one for each project opened, of which at
//! most the wanted project's is shown.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Duration;

use host_client::session::{Lost, Phase};
use serde_json::{Value, json};
use tauri::Url;

use super::view::{Workbench, started, workbench};

#[cfg(test)]
mod tests;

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

/// The window the views are in.
pub(super) trait Window {
    type View: Pane;
    /// Adds a hidden view on an editor.
    fn open(&self, found: &Workbench) -> Result<Self::View, &'static str>;
    /// Sets the editor's app menu, or the default one.
    fn menu(&self, editor: bool);
}

/// How often a view's web process has ended: the first time it is loaded again.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ended {
    Never,
    Once,
    Again,
}

type Place = ([f64; 4], f64, bool);

struct Room<V> {
    view: V,
    address: Url,
    /// Where the view was last put, none while it is hidden because nobody looks.
    at: Option<Place>,
    shown: bool,
    ended: Ended,
}

struct Rooms<V> {
    /// The project whose IDE tab the owner stands in.
    wanted: Option<String>,
    held: BTreeMap<String, Room<V>>,
    /// The projects whose editor ended by itself since they were last told so.
    lost: BTreeSet<String>,
}

/// The editor views of one window. They stay loaded, with their servers kept from idling, until
/// the owner closes them or their server ends.
pub(super) struct Keeper<W: Window> {
    window: W,
    rooms: Mutex<Rooms<W::View>>,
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
            }),
        }
    }

    fn rooms(&self) -> MutexGuard<'_, Rooms<W::View>> {
        self.rooms.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hides every shown view and gives the menu back.
    fn hide_all(&self, rooms: &mut Rooms<W::View>) {
        for room in rooms.held.values_mut() {
            room.at = None;
            if std::mem::take(&mut room.shown) {
                told(room.view.place([0.0; 4], 1.0, true));
                self.window.menu(false);
            }
        }
    }

    fn take_out(&self, room: Room<W::View>) {
        if room.shown {
            self.window.menu(false);
        }
        told(room.view.close());
    }

    /// Opens a project's editor in a hidden view, or keeps the one that shows it already. The
    /// host is asked either way, which adds the folders of agents started since. Inputs: how to
    /// ask the host, the project, the host's state root, how long to wait and the pause between
    /// questions.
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
        {
            let mut rooms = self.rooms();
            if rooms.wanted.as_deref() != Some(project) {
                self.hide_all(&mut rooms);
                rooms.wanted = Some(project.to_owned());
            }
        }
        let wanted = || self.rooms().wanted.as_deref() == Some(project);
        let reply = started(ask, project, wanted, within, pause).await?;
        let found = workbench(&reply, root)?;
        let mut rooms = self.rooms();
        if rooms.wanted.as_deref() != Some(project) {
            return Err("editor_open_left".to_owned());
        }
        let same =
            |room: &Room<W::View>| room.address == found.address && room.ended != Ended::Again;
        if rooms.held.get(project).is_some_and(same) {
            return Ok(());
        }
        if let Some(old) = rooms.held.remove(project) {
            self.take_out(old);
            rooms.lost.insert(project.to_owned());
        }
        let room = Room {
            view: self.window.open(&found)?,
            address: found.address,
            at: None,
            shown: false,
            ended: Ended::Never,
        };
        rooms.held.insert(project.to_owned(), room);
        Ok(())
    }

    /// Puts the wanted project's view over its box, or hides it while something of the page
    /// covers the box. Inputs: the project, the box in page pixels, the page's `innerHeight` and
    /// whether it is covered. Output: true once after the editor ended by itself.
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
    ) -> Result<bool, &'static str> {
        let mut rooms = self.rooms();
        if rooms.wanted.as_deref() != Some(project) {
            return Err(MISSING);
        }
        let room = rooms.held.get_mut(project).ok_or(MISSING)?;
        if room.ended == Ended::Again {
            return Err("editor_view_crashed");
        }
        let at = Some((rect, viewport, covered));
        if room.at != at {
            room.at = None;
            room.view.place(rect, viewport, covered)?;
            room.at = at;
            if room.shown == covered {
                room.shown = !covered;
                self.window.menu(room.shown);
                if room.shown {
                    room.view.focus()?;
                }
            }
        }
        Ok(rooms.lost.remove(project))
    }

    /// Hides the views because the owner left the tab. They stay loaded.
    pub(super) fn leave(&self) {
        let mut rooms = self.rooms();
        rooms.wanted = None;
        self.hide_all(&mut rooms);
    }

    /// Takes a project's view out because the owner closed it.
    pub(super) fn drop_view(&self, project: &str) {
        let taken = self.rooms().held.remove(project);
        if let Some(room) = taken {
            self.take_out(room);
        }
    }

    /// Notes that a view's web process ended: the first time the view is loaded again, the next
    /// time it is hidden and [`Self::place`] says so. Input: the view's label.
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
            told(room.view.load(&room.address));
        } else if std::mem::take(&mut room.shown) {
            told(room.view.place([0.0; 4], 1.0, true));
            self.window.menu(false);
        }
    }

    /// Keeps the server of every loaded view from idling, and takes out a view whose server is
    /// gone. A host that does not answer changes nothing. Input: how to ask the host.
    pub(super) async fn beat<F, Fut>(&self, ask: F)
    where
        F: Fn(Phase, Value) -> Fut,
        Fut: Future<Output = Result<Value, Lost>>,
    {
        let held: Vec<(String, Url)> = {
            let rooms = self.rooms();
            let each =
                |(project, room): (&String, &Room<_>)| (project.clone(), room.address.clone());
            rooms.held.iter().map(each).collect()
        };
        for (project, address) in held {
            let Ok(reply) = ask(Phase::Render, touch(&project)).await else {
                continue;
            };
            if reply["running"] == true {
                continue;
            }
            let mut rooms = self.rooms();
            let gone = rooms
                .held
                .get(&project)
                .is_some_and(|room| room.address == address);
            if gone && let Some(room) = rooms.held.remove(&project) {
                self.take_out(room);
                rooms.lost.insert(project);
            }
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
