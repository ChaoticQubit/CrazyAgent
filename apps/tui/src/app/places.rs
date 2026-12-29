//! The desktop shell's placement table and Settings list, read by running its own modules,
//! so both clients place the same pages on the same routes.

use rquickjs::{Context, Function, Module, Runtime, Value};
use serde::Deserialize;

use super::terminal_area::TERMINAL_AREA;

const PLACES_JS: &str = include_str!("../../../desktop-shell/frontend/places.js");
const SETTINGS_JS: &str = include_str!("../../../desktop-shell/frontend/settings.js");

/// One row of the table: a plugin's page in a slot on a route.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Place {
    pub route: String,
    pub slot: String,
    pub plugin: String,
    pub page: String,
    pub label: String,
    pub target: Option<String>,
}

/// One area of the Settings list.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Area {
    pub id: String,
    pub label: String,
}

/// One titled group of Settings areas.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Group {
    pub title: String,
    pub areas: Vec<Area>,
}

/// The table and what the Settings screen derives from it.
#[derive(Clone, Debug, Default)]
pub struct Places {
    pub rows: Vec<Place>,
    /// The groups holding only areas a page is placed on.
    pub groups: Vec<Group>,
    /// The areas and project tabs no page is placed on.
    pub later: Vec<String>,
}

#[derive(Deserialize)]
struct Read {
    rows: Vec<Place>,
    groups: Vec<Group>,
    later: Vec<String>,
}

impl Places {
    /// Reads the shipped table. Output: the table.
    ///
    /// # Panics
    ///
    /// When the shipped modules do not evaluate, which the tests of this crate rule out.
    pub fn shipped() -> Self {
        Self::read(PLACES_JS, SETTINGS_JS).expect("the shipped placement table reads")
    }

    fn read(places: &str, settings: &str) -> Option<Self> {
        let runtime = Runtime::new().ok()?;
        let context = Context::full(&runtime).ok()?;
        let text = context.with(|ctx| -> rquickjs::Result<String> {
            let (places, done) = Module::declare(ctx.clone(), "places", places)?.eval()?;
            done.finish::<()>()?;
            let (settings, done) = Module::declare(ctx.clone(), "settings", settings)?.eval()?;
            done.finish::<()>()?;
            let rows: Value = places.get("PLACES")?;
            let groups: Function = settings.get("shownGroups")?;
            let later: Function = settings.get("laterNames")?;
            let read = rquickjs::Object::new(ctx.clone())?;
            read.set("groups", groups.call::<_, Value>((rows.clone(),))?)?;
            read.set("later", later.call::<_, Value>((rows.clone(),))?)?;
            read.set("rows", rows)?;
            ctx.json_stringify(read)?
                .map(|text| text.to_string())
                .unwrap_or_else(|| Ok(String::new()))
        });
        let read: Read = serde_json::from_str(&text.ok()?).ok()?;
        Some(Self {
            rows: read.rows,
            groups: read.groups,
            later: read.later,
        })
    }

    /// The area Settings opens for an asked one. Input: the asked area. Output: that one
    /// when a page is placed on it, else the first placed one, else the later list.
    pub fn open_area(&self, asked: &str) -> String {
        let shown = self.groups.iter().flat_map(|group| &group.areas);
        let own = [LATER_AREA, TERMINAL_AREA];
        if own.contains(&asked) || shown.clone().any(|area| area.id == asked) {
            return asked.into();
        }
        let first = shown.map(|area| area.id.clone()).next();
        first.unwrap_or_else(|| LATER_AREA.into())
    }
}

/// The Settings area that lists what has no page yet.
pub const LATER_AREA: &str = "later";

/// The title of that list.
pub const LATER_TITLE: &str = "Coming in later builds";

/// Every built UI plugin bundle: its name and module source.
pub const BUNDLES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/bundles.rs"));

/// The module source of a plugin. Input: its name. Output: the source, or none.
pub fn bundle(plugin: &str) -> Option<&'static str> {
    BUNDLES
        .iter()
        .find_map(|&(name, source)| (name == plugin).then_some(source))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_placed_page_of_the_shipped_table_has_its_bundle() {
        let places = Places::shipped();
        assert!(places.rows.iter().any(|row| row.route == "home"));
        for row in &places.rows {
            assert!(
                bundle(&row.plugin).is_some(),
                "{} has no bundle",
                row.plugin
            );
        }
    }

    #[test]
    fn a_plugin_that_is_not_built_has_no_bundle() {
        assert!(bundle("no-such-plugin").is_none());
        assert!(bundle("").is_none());
    }

    #[test]
    fn settings_opens_a_placed_area_and_else_the_later_list() {
        let places = Places::shipped();
        assert_eq!(places.open_area(LATER_AREA), LATER_AREA);
        let asked = places.open_area("no-such-area");
        let placed = |area: &str| {
            places
                .rows
                .iter()
                .any(|row| row.route == format!("settings/{area}"))
        };
        assert!(asked == LATER_AREA || placed(&asked), "{asked}");
    }
}
