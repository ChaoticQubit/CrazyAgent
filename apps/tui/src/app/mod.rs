//! The terminal client's state: the route, the placed pages and their plugins, the focus
//! and the effects asked of the host. It does no input or output of its own; the loop in
//! [`run`] carries its effects and draws it through [`screen`].

pub mod confirm;
pub mod go_to;
mod go_to_live;
mod keep;
mod keyboard;
pub mod owner_entry;
mod paint;
pub mod places;
pub mod route;
pub mod run;
pub mod screen;
mod sheet;
mod switched;
pub mod terminal_area;
pub mod view;

use std::time::{Duration, Instant};

use ::ui::{Arrows, CheckedPage, Component, KeyHint, PageId, Target};
use host_client::session::Phase;
use serde_json::{Value, json};

use crate::js_host::{HostCall, JsPlugin, Limits, Pump, loading_page, plugin_title, stopped_page};
use crate::prefs::Prefs;
use places::{Place, Places};
use route::Route;
use view::{Stop, Values};

/// How long a page ignores input after an act redrew it, so one press is one action.
pub const ACT_DWELL_MS: u64 = 300;

/// The module source of a plugin by its name.
pub type Bundles = fn(&str) -> Option<&'static str>;

/// The page that lists the keys.
const KEYS_HELP: &str = "keys-help";

/// One thing the app asks of the outside.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Carry one call of a page to the host and hand [`App::reply`] what came back.
    Call {
        page: u64,
        plugin: String,
        phase: Phase,
        call: HostCall,
    },
    /// Mint the owner's token for this call, make it, and hand [`App::reply`] what came
    /// back. Asked for only after the owner's key press.
    Confirmed {
        page: u64,
        plugin: String,
        call: HostCall,
    },
    /// The plugin's session stops; `release` when no page of it is shown any more.
    Close { plugin: String, release: bool },
    /// Answer the session's ask `ticket` for one call, with the owner's choice and the
    /// folder path typed for it. A typed key is taken from the app by [`App::take_key`].
    Settle {
        page: u64,
        call: u64,
        ticket: u64,
        approve: bool,
        folder: Option<String>,
    },
    /// Keep the terminal app's choices.
    Keep(Prefs),
    /// Read the plugins' states and hand [`App::switched`] the list.
    ReadSwitches,
    /// Leave the app.
    Quit,
}

/// The link to the host, as the session reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub state: String,
    pub failure: Option<String>,
}

impl Default for Link {
    fn default() -> Self {
        Self {
            state: "starting".into(),
            failure: None,
        }
    }
}

/// One control the focus can rest on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Home,
    Settings,
    Tab(String),
    Area(String),
    Choice(terminal_area::Choice),
    /// The link a switched-off page leaves to the plugins' switches.
    AppPlugins,
    Page {
        page: u64,
        stop: Stop,
    },
}

pub(crate) struct Instance {
    pub(crate) serial: u64,
    pub(crate) plugin: String,
    pub(crate) page: String,
    pub(crate) target: Option<String>,
    pub(crate) slot: String,
    pub(crate) label: String,
    pub(crate) js: Option<JsPlugin>,
    pub(crate) shown: CheckedPage,
    pub(crate) values: Values,
    kinds: Vec<String>,
    running: Option<Phase>,
    dirty: bool,
    acted: bool,
    pub(crate) frozen: bool,
    pub(crate) uncertain: bool,
    stale: bool,
    quiet_until: Option<Instant>,
    pressed: Option<Route>,
}

/// What a fresh draw asks of the client once every page is back in place.
#[derive(Default)]
struct Asked {
    focus: Vec<Item>,
    go: Option<Route>,
    switches: bool,
    /// The focused control of a page before this draw, and what it stands for.
    held: Option<(u64, Stop, String)>,
    /// Where that control is now.
    moved: Option<Item>,
}

/// The whole client.
pub struct App {
    pub(crate) places: Places,
    switched: switched::Switched,
    pub(crate) route: Route,
    pub(crate) pages: Vec<Instance>,
    leaving: Vec<Instance>,
    bundles: Bundles,
    kept: keep::Kept,
    pub(crate) overlay: bool,
    pub(crate) go_to: Option<go_to::GoTo>,
    wants_new_project: bool,
    chosen: Option<go_to_live::Chosen>,
    pub(crate) focus: Option<Item>,
    pub(crate) link: Link,
    pub(crate) scroll: usize,
    pub(crate) follow: bool,
    arrows: Arrows,
    keys: Vec<KeyHint>,
    prefs: Prefs,
    unsaved: bool,
    effects: Vec<Effect>,
    pub(crate) asks: confirm::Asks,
    owner: owner_entry::Owner,
    next: u64,
}

fn hints() -> Vec<KeyHint> {
    [
        ("Tab", "Next control"),
        ("Enter", "Press"),
        ("Ctrl-K", "Go to anything"),
        ("\u{2190}\u{2192}", "Change a choice"),
        ("[ ]", "Change section"),
        ("PgUp", "Scroll up"),
        ("PgDn", "Scroll down"),
        ("Esc", "Close"),
        ("?", "Keys"),
        ("Ctrl-Q", "Quit"),
    ]
    .into_iter()
    .map(|(keys, meaning)| KeyHint {
        keys: keys.into(),
        meaning: meaning.into(),
    })
    .collect()
}

impl App {
    /// The client at home. Inputs: the placement table, the arrow glyphs and the time.
    /// Output: the client, its home pages starting.
    pub fn new(places: Places, arrows: Arrows, now: Instant) -> Self {
        Self::with_bundles(places, places::bundle, arrows, now)
    }

    /// [`App::new`] with its pages' modules from another source. Inputs: the placement table,
    /// the module source of a plugin by name, the arrow glyphs and the time.
    pub fn with_bundles(places: Places, bundles: Bundles, arrows: Arrows, now: Instant) -> Self {
        let mut app = Self {
            switched: switched::Switched::new(places.clone()),
            places,
            leaving: Vec::new(),
            bundles,
            kept: keep::Kept::default(),
            route: Route::Home,
            pages: Vec::new(),
            overlay: false,
            go_to: None,
            wants_new_project: false,
            chosen: None,
            focus: None,
            link: Link::default(),
            scroll: 0,
            follow: true,
            arrows,
            keys: hints(),
            prefs: Prefs::default(),
            unsaved: false,
            effects: Vec::new(),
            asks: confirm::Asks::default(),
            owner: owner_entry::Owner::default(),
            next: 0,
        };
        app.go(Route::Home, now);
        app
    }

    /// Where the client is. Output: the route.
    pub fn route(&self) -> &Route {
        &self.route
    }

    /// The control under the focus. Output: the item, none on a page with no control.
    pub fn focus(&self) -> Option<&Item> {
        self.focus.as_ref()
    }

    /// The effects asked for since the last take, in order. Output: the effects.
    pub fn effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    /// Moves to a route: pages the route no longer places are dropped and the new ones
    /// started. Inputs: the route and the time.
    pub fn go(&mut self, route: Route, now: Instant) {
        self.route = match route {
            Route::Settings { area } => Route::Settings {
                area: self.switched.all().open_area(&area),
            },
            other => other,
        };
        self.overlay = false;
        self.scroll = 0;
        self.follow = true;
        self.focus = None;
        self.sync(now);
        self.read_switches();
    }

    fn wanted(&self) -> Vec<(Place, Option<String>)> {
        let target = |place: &Place| match (&place.target, &self.route) {
            (Some(kind), Route::Project { id, .. }) if kind == "id" => Some(id.clone()),
            _ => None,
        };
        let slots = ["nav", "head", "main", "overlay", "goto"];
        let placed = |slot: &&str| match *slot {
            "overlay" => self.overlay,
            "goto" => self.go_to.is_some(),
            _ => true,
        };
        let rows = slots
            .iter()
            .filter(|slot| placed(slot))
            .flat_map(|slot| self.places.rows.iter().filter(move |row| row.slot == *slot));
        let every_tab = matches!(self.route, Route::Project { .. });
        rows.filter(|row| row.slot != "overlay" || row.plugin == KEYS_HELP)
            .filter(|row| self.route.matches(&row.route) || (every_tab && row.route == "project/*"))
            .map(|row| {
                let mut placed = row.clone();
                if placed.slot == "head" {
                    "main".clone_into(&mut placed.slot);
                }
                (placed, target(row))
            })
            .collect()
    }

    fn sync(&mut self, now: Instant) {
        let wanted = self.wanted();
        let mut old = std::mem::take(&mut self.pages);
        let mut kept = Vec::with_capacity(wanted.len());
        for (place, target) in wanted {
            let same = |page: &Instance| {
                page.plugin == place.plugin
                    && page.page == place.page
                    && page.target == target
                    && page.slot == place.slot
            };
            match old.iter().position(same) {
                Some(at) => kept.push(old.remove(at)),
                None => kept.push(self.open(&place, target, now)),
            }
        }
        self.pages = kept;
        for gone in old {
            if gone.running == Some(Phase::Act) {
                self.leaving.push(gone);
            } else {
                self.release(&gone.plugin);
            }
        }
        let (pages, leaving) = (&self.pages, &self.leaving);
        self.asks.keep(|serial| {
            pages
                .iter()
                .chain(leaving)
                .any(|page| page.serial == serial)
        });
    }

    /// Releases a plugin's session when no page of it is left.
    fn release(&mut self, plugin: &str) {
        let mut pages = self.pages.iter().chain(&self.leaving);
        let close = Effect::Close {
            plugin: plugin.to_owned(),
            release: true,
        };
        if pages.all(|page| page.plugin != plugin) && !self.effects.contains(&close) {
            self.effects.push(close);
        }
    }

    fn open(&mut self, place: &Place, target: Option<String>, now: Instant) -> Instance {
        self.next += 1;
        let label = plugin_title(&place.label).to_owned();
        let mut page = Instance {
            serial: self.next,
            plugin: place.plugin.clone(),
            page: place.page.clone(),
            target,
            slot: place.slot.clone(),
            shown: loading_page(&label),
            label,
            js: None,
            values: Values::default(),
            kinds: Vec::new(),
            running: None,
            dirty: true,
            acted: false,
            frozen: false,
            uncertain: false,
            stale: false,
            quiet_until: None,
            pressed: None,
        };
        let opened = match (self.bundles)(&page.plugin) {
            Some(source) => JsPlugin::open(&page.plugin, source, Limits::standard()),
            None => Err(crate::js_host::Stop::Refused("ui_plugin_missing")),
        };
        match opened {
            Ok(js) => page.js = Some(js),
            Err(stop) => page.shown = stopped_page(&page.label, stop),
        }
        self.render(&mut page, now);
        page
    }

    /// Starts a render when the page waits for one and runs nothing.
    fn render(&self, page: &mut Instance, now: Instant) {
        if !page.dirty || page.running.is_some() {
            return;
        }
        let Some(js) = page.js.as_mut() else {
            return;
        };
        let id = PageId::parse(&page.page).ok();
        let target = match &page.target {
            Some(id) => {
                serde_json::from_value::<Target>(json!({ "kind": "project", "id": id })).ok()
            }
            None => Some(Target::None),
        };
        let keep = self
            .kept
            .read(&page.plugin, &page.page, page.target.as_deref());
        let started = match (id, target) {
            (Some(id), Some(target)) => js
                .start_render_at(
                    id,
                    target,
                    self.keys.clone(),
                    self.arrows.clone(),
                    keep,
                    now,
                )
                .map(|()| true),
            _ => Err(crate::js_host::Stop::Refused("ui_page_invalid")),
        };
        page.dirty = false;
        match started {
            Ok(_) => page.running = Some(Phase::Render),
            Err(stop) => {
                page.shown = stopped_page(&page.label, stop);
                page.js = None;
            }
        }
    }

    /// Runs every page's plugin as far as it can go. Input: the time.
    pub fn pump(&mut self, now: Instant) {
        self.expire_asks(now);
        let mut asked = Asked {
            held: self.held(),
            ..Asked::default()
        };
        let mut pages = std::mem::take(&mut self.pages);
        let mut stopped = Vec::new();
        for page in &mut pages {
            self.pump_page(page, now, &mut stopped, &mut asked);
            self.render(page, now);
        }
        for plugin in stopped {
            if pages
                .iter()
                .all(|page| page.plugin != plugin || page.js.is_none())
            {
                self.effects.push(Effect::Close {
                    plugin,
                    release: false,
                });
            }
        }
        self.pages = pages;
        self.pump_leaving(now);
        self.obey(asked, now);
        self.start_new_project(now);
        self.ask_go_to(now);
        self.hand_over(now);
    }

    /// The focused control of a page and what it stands for.
    fn held(&self) -> Option<(u64, Stop, String)> {
        let Some(Item::Page { page: serial, stop }) = self.focused() else {
            return None;
        };
        let page = self.pages.iter().find(|page| page.serial == serial)?;
        let name = page.values.stands_for(page.shown.page(), stop)?;
        Some((serial, stop, name))
    }

    /// Runs the acts of pages the owner has left, then releases them.
    fn pump_leaving(&mut self, now: Instant) {
        for mut page in std::mem::take(&mut self.leaving) {
            let mut asked = Asked::default();
            self.pump_page(&mut page, now, &mut Vec::new(), &mut asked);
            if asked.switches {
                self.read_switches();
            }
            if page.running == Some(Phase::Act) {
                self.leaving.push(page);
                continue;
            }
            for other in &mut self.pages {
                other.dirty |= other.plugin == page.plugin;
            }
            self.release(&page.plugin);
        }
    }

    /// Gives a new field the focus unless a field is in use, then follows a `go`.
    fn obey(&mut self, asked: Asked, now: Instant) {
        let in_use = match &self.focus {
            Some(Item::Page { page, stop }) => self.pages.iter().any(|held| {
                let node = held.shown.page().nodes.get(usize::from(stop.node));
                held.serial == *page
                    && node.is_some_and(|node| matches!(node.component, Component::Field { .. }))
            }),
            _ => false,
        };
        if let Some(item) = asked.moved {
            self.focus = Some(item);
        }
        let items = self.items();
        let asking = asked.focus.into_iter().find(|item| items.contains(item));
        if let Some(item) = asking.filter(|_| !in_use) {
            self.focus = Some(item);
            self.follow = true;
        }
        if asked.switches {
            self.read_switches();
        }
        if let Some(route) = asked.go {
            self.go(route, now);
        }
    }

    fn pump_page(
        &mut self,
        page: &mut Instance,
        now: Instant,
        stopped: &mut Vec<String>,
        asked: &mut Asked,
    ) {
        if self.asks.holds(page.serial) || self.owner.holds(page.serial) {
            return;
        }
        let (Some(js), Some(phase)) = (page.js.as_mut(), page.running) else {
            return;
        };
        match js.pump(now) {
            Pump::Idle | Pump::Pending => {}
            Pump::Calls(calls) => {
                for call in calls {
                    if phase == Phase::Act && confirm::needs_owner(&call.capability) {
                        self.asks.push(page.serial, &page.plugin, &page.label, call);
                        continue;
                    }
                    self.effects.push(Effect::Call {
                        page: page.serial,
                        plugin: page.plugin.clone(),
                        phase,
                        call,
                    });
                }
            }
            Pump::Drawn(reply) => {
                let before = page.values.ids();
                page.values.settle(reply.page.page());
                if let Some(stop) = page.values.asking(reply.page.page(), &before) {
                    let serial = page.serial;
                    asked.focus.push(Item::Page { page: serial, stop });
                }
                let target = page.target.as_deref();
                self.kept
                    .write(&page.plugin, &page.page, target, reply.keep);
                page.shown = reply.page;
                page.kinds = reply.kinds;
                page.running = None;
                follow(page, asked, now);
                if std::mem::take(&mut page.acted) {
                    let from = page.pressed.take();
                    if from.as_ref() == Some(&self.route) {
                        asked.go = reply.go.as_deref().and_then(Route::of_action);
                    }
                    page.quiet_until = Some(now + Duration::from_millis(ACT_DWELL_MS));
                }
            }
            Pump::Acted => {
                asked.switches = true;
                page.running = None;
                page.acted = true;
                page.dirty = true;
            }
            Pump::Stopped(stop) => {
                page.shown = stopped_page(&page.label, stop);
                page.values = Values::default();
                page.running = None;
                page.kinds.clear();
                page.js = None;
                stopped.push(page.plugin.clone());
            }
        }
    }

    /// The host's answer to one call. Inputs: the page and call of the effect, the reply for
    /// the plugin and whether a write may have happened unseen.
    pub fn reply(&mut self, serial: u64, call: u64, reply: &Value, uncertain: bool) {
        let mut pages = self.pages.iter_mut().chain(&mut self.leaving);
        let Some(page) = pages.find(|page| page.serial == serial) else {
            return;
        };
        if uncertain {
            page.pressed = None;
            page.uncertain = true;
            page.stale = true;
        }
        if let Some(js) = page.js.as_mut() {
            js.answer(call, reply);
        }
    }

    /// The event kinds the drawn pages watch. Output: the list the feed is asked with.
    pub fn watches(&self) -> Value {
        let watches: Vec<Value> = self
            .pages
            .iter()
            .filter(|page| !page.kinds.is_empty())
            .map(|page| json!({ "plugin": page.plugin, "kinds": page.kinds }))
            .collect();
        Value::from(watches)
    }

    /// Takes in one pull of the feed: the link, the kinds that changed and the plugins the
    /// host refused to watch for. Input: what [`host_client::feed::Feed::pull`] returned.
    pub fn feed(&mut self, pulled: &Value) {
        let link = &pulled["link"];
        self.set_link(link);
        let text = |value: &Value| value.as_str().map(str::to_owned);
        let changed: Vec<String> = pulled["kinds"]
            .as_array()
            .map(|kinds| kinds.iter().filter_map(text).collect())
            .unwrap_or_default();
        let refused: Vec<String> = pulled["refused"]
            .as_array()
            .map(|list| list.iter().filter_map(|one| text(&one["plugin"])).collect())
            .unwrap_or_default();
        let connected = self.link.state == "connected";
        for page in &mut self.pages {
            page.frozen = refused.contains(&page.plugin);
            let stale = connected && std::mem::take(&mut page.stale);
            if stale || page.kinds.iter().any(|kind| changed.contains(kind)) {
                page.dirty = true;
            }
        }
    }

    /// Takes in the link state alone. Input: what the session's `link` returned.
    pub fn set_link(&mut self, link: &Value) {
        if let Some(state) = link["state"].as_str() {
            self.link = Link {
                state: state.to_owned(),
                failure: link["failure"].as_str().map(str::to_owned),
            };
        }
    }

    /// Whether any page's plugin is still running. Output: the answer.
    pub fn busy(&self) -> bool {
        let working = |page: &Instance| page.running.is_some() || (page.dirty && page.js.is_some());
        !self.leaving.is_empty() || self.pages.iter().any(working)
    }
}

/// Keeps the focus on the control it was on when a draw moved it, and when the control is
/// gone holds back presses for a dwell, so one typed for it never reaches what took its place.
fn follow(page: &mut Instance, asked: &mut Asked, now: Instant) {
    let Some((serial, stop, name)) = &asked.held else {
        return;
    };
    if *serial != page.serial {
        return;
    }
    let drawn = page.shown.page();
    let same = |at: &Stop| page.values.stands_for(drawn, *at).as_ref() == Some(name);
    if same(stop) {
        return;
    }
    match page.values.stops(drawn).into_iter().find(same) {
        Some(stop) => {
            asked.moved = Some(Item::Page {
                page: *serial,
                stop,
            });
        }
        None => page.quiet_until = Some(now + Duration::from_millis(ACT_DWELL_MS)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_tab_opens_the_head_above_the_page_and_keeps_it_on_the_next_tab() {
        let arrows = Arrows {
            left: "<".into(),
            right: ">".into(),
            up: "^".into(),
            down: "v".into(),
        };
        let mut app = App::new(Places::shipped(), arrows, Instant::now());
        let head = |app: &App| {
            let mut main = app.pages.iter().filter(|page| page.slot == "main");
            main.next()
                .map(|page| (page.page.clone(), page.target.clone(), page.serial))
        };
        let tab = |tab: &str| Route::Project {
            id: "p1".into(),
            tab: tab.into(),
        };
        app.go(tab("overview"), Instant::now());
        let first = head(&app).expect("a head is placed");
        assert_eq!((first.0.as_str(), first.1.as_deref()), ("head", Some("p1")));
        app.go(tab("changes"), Instant::now());
        assert_eq!(head(&app), Some(first));
        app.go(Route::Home, Instant::now());
        assert!(app.pages.iter().all(|page| page.page != "head"));
    }
}
