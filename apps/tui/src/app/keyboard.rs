//! What each key does: moving the focus, editing a field, pressing a control.

use std::time::Instant;

use ::ui::Component;
use host_client::session::Phase;

use super::route::{DEFAULT_AREA, Route};
use super::switched::APP_PLUGINS;
use super::terminal_area::{TERMINAL_AREA, TERMINAL_TITLE};
use super::view::{Activation, Stop};
use super::{App, Effect, Instance, Item};
use crate::keys::{Global, Key};

const PAGE_LINES: usize = 10;

impl App {
    /// The controls in reading order: the app's links, the tabs or areas, then the pages.
    /// Output: the items. An open overlay holds the focus alone.
    pub fn items(&self) -> Vec<Item> {
        let stops = |page: &Instance| {
            let serial = page.serial;
            let found = page.values.stops(page.shown.page());
            found
                .into_iter()
                .map(move |stop| Item::Page { page: serial, stop })
        };
        if self.overlay {
            let top = self.pages.iter().filter(|page| page.slot == "overlay");
            return top.flat_map(stops).collect();
        }
        let mut items = vec![Item::Home, Item::Settings];
        items.extend(self.sections().into_iter().map(|(item, ..)| item));
        items.extend(self.own_items());
        if self.switched.away(&self.route).is_some() {
            items.push(Item::AppPlugins);
        }
        for slot in ["main", "nav"] {
            let placed = self.pages.iter().filter(|page| page.slot == slot);
            items.extend(placed.flat_map(stops));
        }
        items
    }

    /// The tabs of the open project or the areas of Settings. Output: each one's item, label
    /// and whether it is open.
    pub(crate) fn sections(&self) -> Vec<(Item, String, bool)> {
        match &self.route {
            Route::Home | Route::Clone | Route::Metrics => Vec::new(),
            Route::Project { tab: open, .. } => self.project_sections(open),
            Route::Settings { area: open } => {
                let areas = self.places.groups.iter().flat_map(|group| &group.areas);
                let later = (
                    super::places::LATER_AREA.to_owned(),
                    super::places::LATER_TITLE.to_owned(),
                );
                let terminal = (TERMINAL_AREA.to_owned(), TERMINAL_TITLE.to_owned());
                areas
                    .map(|area| (area.id.clone(), area.label.clone()))
                    .chain([terminal, later])
                    .map(|(id, label)| {
                        let current = id == *open;
                        (Item::Area(id), label, current)
                    })
                    .collect()
            }
        }
    }

    /// The project tabs that have a page, each with whether it is the open one: every section
    /// of a project's Settings has the Settings tab open. Input: the open tab.
    pub(super) fn project_sections(&self, open: &str) -> Vec<(Item, String, bool)> {
        let mut found: Vec<(Item, String, bool)> = Vec::new();
        for row in self.places.rows.iter().filter(|row| row.slot == "tabs") {
            let Some(tab) = row.route.strip_prefix("project/") else {
                continue;
            };
            let placed =
                |other: &super::places::Place| other.slot == "main" && other.route == row.route;
            let item = Item::Tab(tab.to_owned());
            if self.places.rows.iter().any(placed) && found.iter().all(|(other, ..)| *other != item)
            {
                let open = tab == open || (tab == "settings" && open.starts_with("settings-"));
                found.push((item, row.label.clone(), open));
            }
        }
        found
    }

    /// The focused item, or the one focus starts on: the first control of a page.
    pub(crate) fn focused(&self) -> Option<Item> {
        let items = self.items();
        let held = self.focus.as_ref().filter(|&item| items.contains(item));
        held.cloned().or_else(|| {
            let own = |item: &&Item| {
                matches!(item, Item::Page { .. } | Item::Choice(_) | Item::AppPlugins)
            };
            let page = items.iter().find(own);
            page.or(items.first()).cloned()
        })
    }

    fn step(&mut self, step: isize) {
        let items = self.items();
        if items.is_empty() {
            return;
        }
        let at = self
            .focused()
            .and_then(|held| items.iter().position(|item| *item == held))
            .unwrap_or(0);
        let next = (at as isize + step).rem_euclid(items.len() as isize) as usize;
        self.focus = items.get(next).cloned();
        self.follow = true;
    }

    /// Moves the cursor of the focused radio group. Inputs: the step and whether it goes
    /// round at the ends. Output: whether it moved.
    fn rove(&mut self, step: isize, round: bool) -> bool {
        let Some(Item::Page { page: serial, stop }) = self.focused() else {
            return false;
        };
        let Some(at) = self.page_of(serial) else {
            return false;
        };
        let page = &mut self.pages[at];
        let moved = page.values.rove(page.shown.page(), stop, step, round);
        if moved {
            self.focus = Some(Item::Page { page: serial, stop });
            self.follow = true;
        }
        moved
    }

    fn section(&mut self, step: isize, now: Instant) {
        let sections = self.sections();
        if sections.is_empty() {
            return;
        }
        let at = sections.iter().position(|(.., open)| *open).unwrap_or(0);
        let next = (at as isize + step).rem_euclid(sections.len() as isize) as usize;
        if let Some((item, ..)) = sections.get(next) {
            self.open_section(item.clone(), now);
        }
    }

    fn open_section(&mut self, item: Item, now: Instant) {
        let route = match (&item, &self.route) {
            (Item::Tab(tab), Route::Project { id, .. }) => Route::Project {
                id: id.clone(),
                tab: tab.clone(),
            },
            (Item::Area(area), _) => Route::Settings { area: area.clone() },
            (Item::Home, _) => Route::Home,
            (Item::Settings, _) => Route::Settings {
                area: self.settings_area(DEFAULT_AREA),
            },
            (Item::AppPlugins, _) => Route::Settings {
                area: APP_PLUGINS.into(),
            },
            _ => return,
        };
        self.go(route, now);
        self.focus = (item != Item::AppPlugins).then_some(item);
    }

    fn page_of(&self, serial: u64) -> Option<usize> {
        self.pages.iter().position(|page| page.serial == serial)
    }

    fn component(&self, serial: u64, stop: Stop) -> Option<&Component> {
        let page = &self.pages[self.page_of(serial)?];
        let node = page.shown.page().nodes.get(usize::from(stop.node))?;
        Some(&node.component)
    }

    /// Sends a page's action: a `go:` id moves the client, any other goes to the plugin.
    /// Output: whether it was taken.
    pub(super) fn act(&mut self, at: usize, action: Activation, now: Instant) -> bool {
        let page = &mut self.pages[at];
        if page.quiet_until.is_some_and(|until| now < until) {
            return false;
        }
        if let Some(route) = Route::of_action(&action.id) {
            self.go(route, now);
            return true;
        }
        if page.running.is_some() {
            return false;
        }
        let Some(js) = page.js.as_mut() else {
            return false;
        };
        match js.start_act(&action.id, &action.inputs, now) {
            Ok(()) => {
                page.running = Some(Phase::Act);
                page.pressed = Some(self.route.clone());
                true
            }
            Err(stop) => {
                page.shown = crate::js_host::stopped_page(&page.label, stop);
                page.js = None;
                false
            }
        }
    }

    /// Sends every pick not yet sent. One the page cannot take goes back.
    fn commit(&mut self, now: Instant) {
        while let Some(at) = self.pages.iter().position(|page| page.values.has_pick()) {
            let Some(pick) = self.pages[at].values.take_pick() else {
                continue;
            };
            let serial = self.pages[at].serial;
            if !self.act(at, pick.action, now)
                && let Some(at) = self.page_of(serial)
            {
                self.pages[at].values.revert(&pick.id, &pick.was);
            }
        }
    }

    fn activate(&mut self, item: Item, now: Instant) {
        if let Item::Choice(choice) = item {
            self.turn_choice(choice, 1);
            return;
        }
        let Item::Page { page: serial, stop } = item else {
            self.open_section(item, now);
            return;
        };
        let Some(at) = self.page_of(serial) else {
            return;
        };
        let page = &mut self.pages[at];
        let turns = matches!(
            page.shown.page().nodes[usize::from(stop.node)].component,
            Component::Switch { .. }
                | Component::Select { .. }
                | Component::Segmented { .. }
                | Component::Tabs { .. }
        );
        if turns {
            let saves = page.values.saves(page.shown.page(), stop);
            if !(saves && page.values.picking(page.shown.page(), stop)) {
                page.values.turn(page.shown.page(), stop, 1);
            }
            self.commit(now);
            return;
        }
        if page.values.toggle(stop) || page.values.pick(page.shown.page(), stop) {
            return;
        }
        let action = page.values.press(page.shown.page(), stop);
        if let Some(menu) = page.values.close_menu(page.shown.page(), stop.node) {
            self.focus = Some(Item::Page {
                page: serial,
                stop: menu,
            });
        }
        self.commit(now);
        if let (Some(action), Some(at)) = (action, self.page_of(serial)) {
            self.act(at, action, now);
        }
    }

    /// Closes every menu the focus has left.
    fn leave_menus(&mut self) {
        let focused = self.focused();
        for page in &mut self.pages {
            let node = match &focused {
                Some(Item::Page { page: serial, stop }) if *serial == page.serial => {
                    Some(stop.node)
                }
                _ => None,
            };
            page.values.leave_menus(page.shown.page(), node);
        }
    }

    /// Esc on an open menu or one of its items closes it and rests on its title. Output:
    /// whether there was one.
    fn close_menu(&mut self) -> bool {
        let Some(Item::Page { page: serial, stop }) = self.focused() else {
            return false;
        };
        let Some(at) = self.page_of(serial) else {
            return false;
        };
        let page = &mut self.pages[at];
        let Some(menu) = page.values.close_menu(page.shown.page(), stop.node) else {
            return false;
        };
        self.focus = Some(Item::Page {
            page: serial,
            stop: menu,
        });
        true
    }

    /// A key while a text field has the focus.
    fn typing(&mut self, serial: u64, stop: Stop, key: &Key, now: Instant) {
        let Some(at) = self.page_of(serial) else {
            return;
        };
        let page = &mut self.pages[at];
        match key {
            Key::Enter => match page.values.submit(page.shown.page(), stop) {
                Some(action) => {
                    self.act(at, action, now);
                }
                None => self.step(1),
            },
            Key::Esc => self.step(1),
            other => {
                page.values.edit(page.shown.page(), stop, other);
            }
        }
    }

    /// Takes one key press. Inputs: the key and when it was typed.
    pub fn key(&mut self, key: &Key, now: Instant) {
        if matches!(key, Key::Ctrl('q' | 'c')) {
            self.effects.push(Effect::Quit);
            return;
        }
        if self.asking() {
            return self.owner_key(key, now);
        }
        if self.prompt().is_some() {
            return self.confirm_key(key, now);
        }
        if self.go_to.is_some() {
            return self.go_to_key(key, now);
        }
        if !matches!(
            key,
            Key::Left
                | Key::Right
                | Key::PageUp
                | Key::PageDown
                | Key::Enter
                | Key::Char(' ')
                | Key::Esc
        ) {
            self.commit(now);
        }
        self.press_key(key, now);
        self.leave_menus();
    }

    fn press_key(&mut self, key: &Key, now: Instant) {
        if crate::keys::global(key, false) == Some(Global::GoTo) {
            self.open_go_to(now);
            return;
        }
        match key {
            Key::Down if self.rove(1, false) => return,
            Key::Up if self.rove(-1, false) => return,
            Key::Tab | Key::Down => return self.step(1),
            Key::BackTab | Key::Up => return self.step(-1),
            Key::PageUp => {
                self.follow = false;
                self.scroll = self.scroll.saturating_sub(PAGE_LINES);
                return;
            }
            Key::PageDown => {
                self.follow = false;
                self.scroll = self.scroll.saturating_add(PAGE_LINES);
                return;
            }
            Key::ShiftLeft => return self.section(-1, now),
            Key::ShiftRight => return self.section(1, now),
            _ => {}
        }
        let focused = self.focused();
        if let Some(Item::Page { page, stop }) = focused
            && matches!(self.component(page, stop), Some(Component::Field { .. }))
        {
            self.focus = Some(Item::Page { page, stop });
            return self.typing(page, stop, key, now);
        }
        match key {
            Key::Esc => self.escape(now),
            Key::Char('?') if !self.overlay => {
                self.overlay = true;
                self.focus = None;
                self.sync(now);
            }
            Key::Char('[') => self.section(-1, now),
            Key::Char(']') => self.section(1, now),
            Key::Left | Key::Right => {
                let step = if *key == Key::Left { -1 } else { 1 };
                if self.rove(step, true) {
                    return;
                }
                if let Some(Item::Choice(choice)) = focused {
                    self.turn_choice(choice, step);
                } else if let Some(Item::Page { page, stop }) = focused
                    && let Some(at) = self.page_of(page)
                {
                    let page = &mut self.pages[at];
                    page.values.turn(page.shown.page(), stop, step);
                }
            }
            Key::Enter | Key::Char(' ') => {
                if let Some(item) = focused {
                    self.focus = Some(item.clone());
                    self.activate(item, now);
                }
            }
            Key::Char(letter) => {
                let found = self.pages.iter().enumerate().find_map(|(at, page)| {
                    let action = page.values.shortcut(page.shown.page(), *letter);
                    action.map(|action| (at, action))
                });
                if let Some((at, action)) = found {
                    self.act(at, action, now);
                }
            }
            _ => {}
        }
    }

    fn escape(&mut self, now: Instant) {
        if self.pages.iter().any(|page| page.values.has_pick()) {
            for page in &mut self.pages {
                page.values.drop_picks();
            }
            return;
        }
        if self.close_menu() {
            return;
        }
        if self.overlay {
            self.overlay = false;
            self.focus = None;
            self.sync(now);
            return;
        }
        for page in &mut self.pages {
            page.uncertain = false;
        }
    }
}
