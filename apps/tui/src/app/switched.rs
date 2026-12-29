//! The plugins the owner switched off, and what the client lists and draws without them. A
//! page belongs to the plugin of its tab, else of its first part; Home belongs to none. The
//! rules of the desktop shell's `switched.js`.

use std::collections::BTreeMap;
use std::time::Instant;

use serde_json::Value;

use super::places::{Place, Places};
use super::route::Route;
use super::{App, Effect};

/// The Settings area that switches plugins.
pub(super) const APP_PLUGINS: &str = "app-plugins";
/// The plugin whose page makes a project.
const NEW_PROJECT: &str = "projects-ui";
const PAGE_SLOTS: [&str; 2] = ["tabs", "main"];

/// The whole placement table and the plugins that are off, each by id and name.
pub(super) struct Switched {
    all: Places,
    off: BTreeMap<String, String>,
}

fn owner(rows: &[Place], same: impl Fn(&Place) -> bool) -> Option<&str> {
    let of = |slot: &str| rows.iter().find(|row| row.slot == slot && same(row));
    of("tabs")
        .or_else(|| of("main"))
        .map(|row| row.plugin.as_str())
}

impl Switched {
    pub(super) fn new(all: Places) -> Self {
        Self {
            all,
            off: BTreeMap::new(),
        }
    }

    pub(super) fn all(&self) -> &Places {
        &self.all
    }

    /// The name of the switched-off plugin a route's page belongs to.
    pub(super) fn away(&self, route: &Route) -> Option<&str> {
        if *route == Route::Home {
            return None;
        }
        let plugin = owner(&self.all.rows, |row| route.matches(&row.route))?;
        self.off.get(plugin).map(String::as_str)
    }

    /// Whether Go to may list a route, or New project for none.
    pub(super) fn lists(&self, route: Option<&Route>) -> bool {
        route.map_or(!self.off.contains_key(NEW_PROJECT), |route| {
            self.away(route).is_none()
        })
    }

    fn kept(&self, row: &Place) -> bool {
        let page_off = || {
            owner(&self.all.rows, |other| other.route == row.route)
                .is_some_and(|plugin| self.off.contains_key(plugin))
        };
        !self.off.contains_key(&row.plugin)
            && !(PAGE_SLOTS.contains(&row.slot.as_str()) && row.route != "home" && page_off())
    }

    /// The table without what is off.
    fn places(&self) -> Places {
        let mut places = self.all.clone();
        places.rows.retain(|row| self.kept(row));
        for group in &mut places.groups {
            group.areas.retain(|area| {
                let route = format!("settings/{}", area.id);
                places.rows.iter().any(|row| row.route == route)
            });
        }
        places.groups.retain(|group| !group.areas.is_empty());
        places
    }
}

impl App {
    /// Asks for the plugins' states, once however often it is wanted before the next take.
    pub(super) fn read_switches(&mut self) {
        if !self.effects.contains(&Effect::ReadSwitches) {
            self.effects.push(Effect::ReadSwitches);
        }
    }

    /// Takes the plugins' states as the host listed them: what is off leaves the tabs, the
    /// areas, Go to and the placed pages, and what is on again comes back. Inputs: the list,
    /// each with `id`, `name` and `state`, and the time. Anything else changes nothing.
    pub fn switched(&mut self, plugins: &Value, now: Instant) {
        let Some(listed) = plugins.as_array() else {
            return;
        };
        let off: BTreeMap<String, String> = listed
            .iter()
            .filter(|plugin| plugin["state"] == "off")
            .filter_map(|plugin| {
                let id = plugin["id"].as_str()?;
                let name = plugin["name"].as_str().unwrap_or(id);
                Some((id.to_owned(), name.to_owned()))
            })
            .collect();
        if off == self.switched.off {
            return;
        }
        self.switched.off = off;
        self.places = self.switched.places();
        self.sync(now);
    }

    /// Whether the whole table places a page on this route, switched off or not.
    pub(super) fn placed_anywhere(&self) -> bool {
        let rows = self.switched.all().rows.iter();
        rows.filter(|row| row.slot == "main" || row.slot == "head")
            .any(|row| self.route.matches(&row.route))
    }

    /// The Settings area the Settings link opens: the asked one, or the first listed while
    /// the asked one is left out as switched off.
    pub(super) fn settings_area(&self, asked: &str) -> String {
        let listed = |places: &Places| {
            let mut areas = places.groups.iter().flat_map(|group| &group.areas);
            areas.any(|area| area.id == asked)
        };
        if listed(&self.places) || !listed(self.switched.all()) {
            return asked.into();
        }
        let first = self.places.groups.iter().flat_map(|group| &group.areas);
        first
            .map(|area| area.id.clone())
            .next()
            .unwrap_or_else(|| asked.into())
    }
}
