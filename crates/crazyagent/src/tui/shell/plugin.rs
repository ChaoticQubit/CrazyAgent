use std::time::Instant;

use ::ui::{CheckedPage, Component, KeyHint};

use super::super::js_host::{
    JsPlugin, Limits, Pump, Stop, loading_page, plugin_title, stopped_page,
};
use super::{Overlay, Shell};

/// A UI plugin's page in the shell's modal slot: the plugin's title, the plugin while it can
/// still run, and the checked page drawn now (loading, the plugin's own, or a load error).
pub(super) struct PluginView {
    pub(super) title: String,
    pub(super) plugin: Option<JsPlugin>,
    pub(super) page: CheckedPage,
}

impl Shell {
    /// Opens a UI plugin in the modal slot and starts its first render with the top screen's
    /// keys; a plugin that cannot open shows its load error. Inputs: the title, the bundled
    /// module source and the time now. Output: none.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the first UI plugin and its opening key land together"
        )
    )]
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
        let opened = JsPlugin::open(title, source, Limits::standard()).and_then(|mut plugin| {
            plugin.start_render(keys, now)?;
            Ok(plugin)
        });
        let view = match opened {
            Ok(plugin) => PluginView {
                title: title.to_owned(),
                plugin: Some(plugin),
                page: loading_page(title),
            },
            Err(stop) => PluginView {
                title: title.to_owned(),
                plugin: None,
                page: stopped_page(title, stop),
            },
        };
        self.overlay = Some(Overlay::Plugin(Box::new(view)));
        assert!(self.plugin_view().is_some());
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
                    view.page = reply.page;
                    return true;
                }
                Stop::Refused("ui_root_not_dialog")
            }
            Pump::Stopped(stop) => stop,
        };
        view.plugin = None;
        view.page = stopped_page(&view.title, stop);
        let root = &view.page.page().nodes[usize::from(view.page.page().root)];
        assert!(matches!(root.component, Component::Dialog { .. }));
        true
    }
}
