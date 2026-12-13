use std::cell::RefCell;
use std::time::Instant;

use ::ui::{Arrows, CheckedPage, Component, KeyHint};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::super::glyphs::Glyphs;
use super::super::js_host::{
    JsPlugin, Limits, Pump, Stop, loading_page, plugin_title, stopped_page,
};
use super::super::render;
use super::super::theme::Theme;
use super::{Overlay, Shell};
use crazyagent_tui::modal::Modal;

/// The keys help plugin's checked-in bundle, built from `plugins/t3/keys-help/src`.
pub(in crate::tui) const KEYS_HELP_SOURCE: &str =
    include_str!("../../../../../plugins/t3/keys-help/dist/plugin.js");
/// The keys help plugin's title, which its loading and load error pages show.
pub(in crate::tui) const KEYS_HELP_TITLE: &str = "Keys";

/// A UI plugin's page in the shell's modal slot: the plugin's title, the plugin while it can
/// still run, the checked page drawn now (loading, the plugin's own, or a load error), and
/// the modal last built from that page. The page changes only through `show`, which drops
/// the built modal.
pub(super) struct PluginView {
    pub(super) title: String,
    pub(super) keys_help: bool,
    pub(super) plugin: Option<JsPlugin>,
    page: CheckedPage,
    built: RefCell<Option<Built>>,
}

/// A plugin modal with every input it was built from other than the page: the screen width,
/// the theme and the glyph set. A Markdown page is parsed once per page and these inputs.
struct Built {
    width: u16,
    theme: Theme,
    glyphs: &'static Glyphs,
    modal: Modal,
}

impl PluginView {
    /// A view of a page. Inputs: the title, the plugin if it runs and the page. Output: the
    /// view, with no modal built yet.
    fn new(title: &str, plugin: Option<JsPlugin>, page: CheckedPage) -> Self {
        Self {
            title: title.to_owned(),
            keys_help: false,
            plugin,
            page,
            built: RefCell::new(None),
        }
    }

    /// Replaces the page and drops the modal built from the old one. Input: the page.
    /// Output: none.
    fn show(&mut self, page: CheckedPage) {
        self.page = page;
        *self.built.get_mut() = None;
    }

    /// Draws the page's modal, building it only when the page, the width, the theme or the
    /// glyph set changed since the last draw. Inputs: the buffer, the frame area, the theme
    /// and the glyphs. Output: none.
    pub(super) fn draw(
        &self,
        buffer: &mut Buffer,
        area: Rect,
        theme: &Theme,
        glyphs: &'static Glyphs,
    ) {
        let mut built = self.built.borrow_mut();
        let fresh = built.as_ref().is_some_and(|built| {
            built.width == area.width && built.theme == *theme && std::ptr::eq(built.glyphs, glyphs)
        });
        if !fresh {
            let modal = render::modal(&self.page, theme, glyphs, area.width)
                .expect("a plugin view only holds pages with a dialog root");
            *built = Some(Built {
                width: area.width,
                theme: theme.clone(),
                glyphs,
                modal,
            });
        }
        let built = built.as_ref().expect("the modal was built above");
        assert_eq!(built.width, area.width);
        built.modal.draw(buffer, area, theme, glyphs);
    }
}

impl Shell {
    /// Opens a UI plugin in the modal slot, starts its first render with the top screen's keys
    /// at a clock read after the module loads, so loading never spends the render's time, and
    /// pumps it once, so a render that settles at once draws in this frame; a plugin that
    /// cannot open shows its load error. Inputs: the title, the bundled module source and the
    /// time now. Output: none.
    pub(in crate::tui) fn open_plugin(&mut self, title: &str, source: &str, now: Instant) {
        let title = plugin_title(title);
        let keys: Vec<KeyHint> = self
            .top()
            .keys(&self.ctx)
            .into_iter()
            .map(|item| KeyHint {
                keys: item.key,
                meaning: item.label,
            })
            .collect();
        let arrows = arrows(self.ctx.glyphs);
        let opened = JsPlugin::open(title, source, Limits::standard());
        let started = Instant::now().max(now);
        let opened = opened.and_then(|mut plugin| {
            plugin.start_render(keys, arrows, started)?;
            Ok(plugin)
        });
        let view = match opened {
            Ok(plugin) => PluginView::new(title, Some(plugin), loading_page(title)),
            Err(stop) => PluginView::new(title, None, stopped_page(title, stop)),
        };
        self.overlay = Some(Overlay::Plugin(Box::new(view)));
        assert!(self.plugin_view().is_some());
        self.pump_plugin(started);
        assert!(self.plugin_view().is_some());
        assert!(started >= now);
    }

    /// Opens the bundled keys help plugin, which `?` and Enter close as well as Esc. It reads
    /// nothing from the engine, so it draws with the engine down. Input: the time now.
    /// Output: none.
    pub(in crate::tui) fn open_keys_help(&mut self, now: Instant) {
        self.open_plugin(KEYS_HELP_TITLE, KEYS_HELP_SOURCE, now);
        let Some(Overlay::Plugin(view)) = &mut self.overlay else {
            unreachable!("open_plugin leaves a plugin view in the modal slot");
        };
        view.keys_help = true;
        assert_eq!(view.title, KEYS_HELP_TITLE);
    }

    /// The page the open plugin view draws now, for rows. Output: the page.
    #[cfg(test)]
    pub(in crate::tui) fn plugin_page(&self) -> Option<&CheckedPage> {
        self.plugin_view().map(|view| &view.page)
    }

    /// The open plugin view, if the modal slot holds one. Output: the view.
    fn plugin_view(&self) -> Option<&PluginView> {
        match &self.overlay {
            Some(Overlay::Plugin(view)) => Some(view),
            _ => None,
        }
    }

    /// Whether an open plugin has a render or act running, so the run loop keeps pumping.
    /// Output: the answer.
    pub fn plugin_running(&self) -> bool {
        self.plugin_view()
            .and_then(|view| view.plugin.as_ref())
            .is_some_and(JsPlugin::running)
    }

    /// Pumps the open plugin's promise jobs once, from the run loop. A drawn reply whose root
    /// is not a dialog, or any stop, shows the load error and ends the plugin. Input: the
    /// time now. Output: true when the page changed and the frame needs drawing.
    pub fn pump_plugin(&mut self, now: Instant) -> bool {
        let Some(Overlay::Plugin(view)) = &mut self.overlay else {
            return false;
        };
        let Some(plugin) = view.plugin.as_mut() else {
            return false;
        };
        let stop = match plugin.pump(now) {
            Pump::Idle | Pump::Pending | Pump::Acted => return false,
            Pump::Drawn(reply) => {
                let page = reply.page.page();
                let root = &page.nodes[usize::from(page.root)].component;
                if matches!(root, Component::Dialog { .. }) {
                    view.show(reply.page);
                    return true;
                }
                Stop::Refused("ui_root_not_dialog")
            }
            Pump::Stopped(stop) => stop,
        };
        view.plugin = None;
        let stopped = stopped_page(&view.title, stop);
        view.show(stopped);
        let root = &view.page.page().nodes[usize::from(view.page.page().root)];
        assert!(matches!(root.component, Component::Dialog { .. }));
        true
    }
}

/// The TUI's arrow glyphs as a plugin's render input carries them: the glyph set the
/// terminal draws, Unicode or ASCII. Input: the glyph set. Output: the arrows.
fn arrows(glyphs: &Glyphs) -> Arrows {
    let arrows = Arrows {
        left: glyphs.left.to_owned(),
        right: glyphs.right.to_owned(),
        up: glyphs.up.to_owned(),
        down: glyphs.down.to_owned(),
    };
    assert!(!arrows.left.is_empty() && !arrows.right.is_empty());
    assert!(!arrows.up.is_empty() && !arrows.down.is_empty());
    arrows
}
