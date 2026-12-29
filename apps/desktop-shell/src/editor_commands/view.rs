//! The one editor view the shell keeps, and the app menu while it is shown.

use kernel_processes::host_root::host_data_root_from;
use serde_json::{Value, json};
use tauri::menu::{Menu, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Runtime, Wry};

use host_client::session::Phase;

use super::{Editor, START_PAUSE, START_WAIT, locked, started, workbench};
use crate::editor_view::{self, EditorView};

/// The one kept view and the project the owner last asked for.
#[derive(Default)]
pub struct Views {
    wanted: Option<String>,
    held: Option<Held>,
}

/// An open editor view.
struct Held {
    project: String,
    view: EditorView<Wry>,
    shown: bool,
}

/// The app menu while the editor is shown: the default one without the items whose keys the
/// editor uses, which would otherwise take them before any page.
fn editor_menu<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    type Item<R> = fn(&AppHandle<R>) -> tauri::Result<PredefinedMenuItem<R>>;
    let name = app.package_info().name.clone();
    let groups: [(&str, &[Item<R>]); 3] = [
        (
            &name,
            &[
                |app| PredefinedMenuItem::about(app, None, None),
                |app| PredefinedMenuItem::hide(app, None),
                |app| PredefinedMenuItem::hide_others(app, None),
                |app| PredefinedMenuItem::quit(app, None),
            ],
        ),
        (
            "Edit",
            &[
                |app| PredefinedMenuItem::cut(app, None),
                |app| PredefinedMenuItem::copy(app, None),
                |app| PredefinedMenuItem::paste(app, None),
                |app| PredefinedMenuItem::select_all(app, None),
            ],
        ),
        (
            "Window",
            &[
                |app| PredefinedMenuItem::minimize(app, None),
                |app| PredefinedMenuItem::maximize(app, None),
            ],
        ),
    ];
    let menu = Menu::new(app)?;
    for (title, items) in groups {
        let group = Submenu::new(app, title, true)?;
        for item in items {
            group.append(&item(app)?)?;
        }
        menu.append(&group)?;
    }
    Ok(menu)
}

/// Sets the editor's menu, or the default one. A menu that cannot be set leaves the one in
/// place, which costs the editor some keys and no more.
fn set_menu(app: &AppHandle, editor: bool) {
    let menu = if editor {
        editor_menu(app)
    } else {
        Menu::default(app)
    };
    if let Err(error) = menu.and_then(|menu| app.set_menu(menu).map(drop)) {
        eprintln!("editor_menu_unset {error}");
    }
}

/// Takes a view out of the window, giving the menu back if it was shown.
fn close(app: &AppHandle, held: Held) {
    if held.shown {
        set_menu(app, false);
    }
    if let Err(code) = held.view.close() {
        eprintln!("{code}");
    }
}

impl Editor {
    pub(super) async fn open(&self, app: &AppHandle, project: &str) -> Result<(), String> {
        let kept = {
            let mut views = locked(&self.views);
            views.wanted = Some(project.to_owned());
            if let Some(other) = views.held.take_if(|held| held.project != project) {
                close(app, other);
            }
            views.held.is_some()
        };
        if kept {
            let touched = self
                .ask(Phase::Render, json!({ "do": "touch", "project": project }))
                .await
                .map_err(|lost| lost.code().to_owned())?;
            if touched["running"] == true {
                return Ok(());
            }
            self.drop_view(app, project);
        }
        let ask = |phase, action| self.ask(phase, action);
        let reply: Value = started(ask, project, START_WAIT, START_PAUSE).await?;
        let root =
            host_data_root_from(|name| std::env::var_os(name)).ok_or("editor_state_unavailable")?;
        let found = workbench(&reply, &root)?;
        let mut views = locked(&self.views);
        if views.wanted.as_deref() != Some(project) {
            return Err("editor_open_left".to_owned());
        }
        if views.held.is_none() {
            let view = editor_view::open(app, found.address, found.webview_port)?;
            views.held = Some(Held {
                project: project.to_owned(),
                view,
                shown: false,
            });
        }
        Ok(())
    }

    pub(super) fn place(
        &self,
        app: &AppHandle,
        project: &str,
        rect: [f64; 4],
        viewport: f64,
        covered: bool,
    ) -> Result<(), String> {
        let mut views = locked(&self.views);
        let held = views
            .held
            .as_mut()
            .filter(|held| held.project == project)
            .ok_or("editor_view_missing")?;
        held.view.place(rect, viewport, covered)?;
        if held.shown == covered {
            held.shown = !covered;
            set_menu(app, held.shown);
            if held.shown {
                held.view.focus()?;
            }
        }
        Ok(())
    }

    pub(super) fn hide(&self, app: &AppHandle) {
        let mut views = locked(&self.views);
        views.wanted = None;
        let Some(held) = views.held.as_mut() else {
            return;
        };
        if held.shown {
            held.shown = false;
            if let Err(code) = held.view.place([0.0; 4], 1.0, true) {
                eprintln!("{code}");
            }
            set_menu(app, false);
        }
    }

    pub(super) fn drop_view(&self, app: &AppHandle, project: &str) {
        let taken = locked(&self.views)
            .held
            .take_if(|held| held.project == project);
        if let Some(held) = taken {
            close(app, held);
        }
    }
}
