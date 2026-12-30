#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::fs::{self, HomeFolders};
use sdk::generated::project_rows::{self, RowsPage};
use sdk::generated::projects::{
    self, CardPage, CommandList, CommandMode, FoundPage, HomePick, HomeStatus, Overview,
    OverviewTabId, ProjectCard, ProjectMoved, ProjectPage, ProjectView, ProjectsChanged,
    ProjectsHomeMoved, RefreshSettings, Roadmap, RoadmapStatus, Serve, SetupFields,
};

mod commands;
mod edit;
mod name;
mod overview;
mod page;
mod plan;
mod record;
mod roadmap_status;

pub use crate::commands::{commands, save_command_mode};
pub use crate::edit::{adopt, home, remove, save_setup, setup};
pub use crate::name::rename;
pub use crate::overview::overview_propose;
pub use crate::overview::{
    overview, overview_accept, overview_reject, overview_save, save_refresh,
};
pub use crate::page::{HEADS_MAX, folder_name, head_id, head_key, page};
pub use crate::plan::{
    landing_settled, landing_wished, overview_refresh, refresh_started, refreshes_wanted, report,
    report_save, research_wish_dropped, roadmap, roadmap_accept, roadmap_propose, roadmap_reject,
};
pub use crate::roadmap_status::{
    roadmap_status, roadmap_status_finish, roadmap_status_landed, roadmap_status_refresh,
    roadmap_status_started, roadmap_statuses_running, roadmap_statuses_wanted,
};

/// The page sizes the list takes, the engine's owner page bound.
const LIMITS: core::ops::RangeInclusive<u16> = 1..=32;

/// Lists one page of projects in id order through the SDK. Inputs: the host the kernel
/// bound to this plugin, the id the page starts after (none for the first page) and the
/// page size, 1 to 32. Output: the page, `owner_page_limit` for another size, or the bus
/// refusal.
pub fn list(host: &dyn sdk::Host, after: Option<String>, limit: u16) -> Result<RowsPage, Refusal> {
    if !LIMITS.contains(&limit) {
        return Err(Refusal::Rejected {
            code: "owner_page_limit".into(),
        });
    }
    let page = project_rows::page(host, after, limit)?;
    assert!(page.rows.len() <= usize::from(limit));
    Ok(page)
}

/// The folder names one `fs.watch_home` page asks for, the SDK's bound on one list.
const FOLDERS_PAGE: u16 = 64;

/// The most pages one pass reads: the kernel watch lists at most 512 names.
const PAGES_MAX: usize = 8;

/// The passes one read takes: a pass whose pages see another generation starts over once.
const PASSES: usize = 2;

/// Reads every top-level folder of the owner's projects home through `fs.watch_home`, page
/// by page while more follow, all from one generation of the kernel's list; a pass that
/// sees the generation move starts over once. The kernel holds the home, so the plugin
/// names no path. Input: the host the kernel bound to this plugin. Output: the folders in
/// name order, `fs_home_unset` with no saved home, `fs_watch_moved` when the list moved
/// in both passes, `fs_watch_pages` past `PAGES_MAX` pages, or the bus refusal.
pub fn found_folders(host: &dyn sdk::Host) -> Result<HomeFolders, Refusal> {
    for _ in 0..PASSES {
        let first = fs::watch_home(host, None, FOLDERS_PAGE)?;
        let mut folders: Vec<String> = first.folders;
        let mut repositories: Vec<String> = first.repositories;
        let mut more = first.more;
        let mut pages = 1;
        let mut moved = false;
        while more {
            if pages == PAGES_MAX {
                return Err(Refusal::Failed {
                    code: "fs_watch_pages".into(),
                });
            }
            let next = fs::watch_home(host, folders.last().cloned(), FOLDERS_PAGE)?;
            pages += 1;
            if next.generation != first.generation {
                moved = true;
                break;
            }
            folders.extend(next.folders);
            repositories.extend(next.repositories);
            more = next.more;
        }
        if !moved {
            return Ok(HomeFolders {
                path: first.path,
                generation: first.generation,
                folders,
                more: false,
                readable: first.readable,
                repositories,
                unfinished: first.unfinished,
            });
        }
    }
    Err(Refusal::Failed {
        code: "fs_watch_moved".into(),
    })
}

/// Moves one registered project's folder into the owner's projects home as `name`
/// through `fs.move_project`. The kernel holds the home and the project's folder, so the
/// plugin names no path; a name that is not one plain path part is refused here before any
/// host call. Inputs: the host the kernel bound to this plugin, the project id and the
/// folder name in the home. Output: the moved name, `fs_scope` for a bad name, or the
/// kernel's refusal.
pub fn move_project(
    host: &dyn sdk::Host,
    project: String,
    name: String,
) -> Result<fs::Moved, Refusal> {
    if !plain(&name) {
        return Err(Refusal::Rejected {
            code: "fs_scope".into(),
        });
    }
    fs::move_project(host, project, name)
}

/// Moves every project folder of the owner's projects home to the new home the owner
/// picked, through `fs.move_home`. The kernel holds both folders, so the plugin holds only
/// the pick's id and names no path. Inputs: the host the kernel bound to this plugin and
/// the pick. Output: the folders moved, or the kernel's refusal.
pub fn move_home(host: &dyn sdk::Host, target: fs::Pick) -> Result<fs::HomeMoved, Refusal> {
    fs::move_home(host, target)
}

/// Finishes or undoes an unfinished move of the projects folder through `fs.end_home_move`.
/// Inputs: the host the kernel bound to this plugin and whether to finish it. Output: Ok,
/// or the kernel's refusal, with the move still on record.
pub fn end_move(host: &dyn sdk::Host, finish: bool) -> Result<(), Refusal> {
    fs::end_home_move(host, finish)
}

/// Whether `name` is one plain folder name: not empty, at most 255 bytes, no separator,
/// NUL or drive colon, and not hidden or a dot entry. Input: the name. Output: the answer.
fn plain(name: &str) -> bool {
    let visible = !matches!(name.chars().next(), None | Some('.'));
    visible && name.len() <= 255 && name.find(['/', '\\', '\0', ':']).is_none()
}

/// The projects plugin's server for `projects.*`: it holds no state; every call goes
/// through the host the gateway bound to the projects plugin.
pub struct Projects;

/// The served provider the engine's generated `served()` names for the `projects` stem.
pub static PROJECTS: Projects = Projects;

/// Tells watchers of projects that something changed once a write lands. Inputs: the host and
/// the write's outcome. Output: that outcome. A refused event costs only a redraw, so it never
/// fails a write that landed.
fn told<T>(host: &dyn sdk::Host, done: Result<T, Refusal>) -> Result<T, Refusal> {
    let done = done?;
    let _ = projects::emit_projects_changed(host, &ProjectsChanged { changed: true });
    Ok(done)
}

impl Serve for Projects {
    /// Serves one page of projects to a calling plugin, read from the projects plugin's
    /// namespace with the host the gateway bound to it. Inputs: that host, the calling plugin's
    /// id, the id the page starts after and the page size, 1 to 32. Output: the page, or the refusal.
    fn list(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        after: Option<String>,
        limit: u16,
    ) -> Result<ProjectPage, Refusal> {
        let page = page(host, after, limit)?;
        let mut items = Vec::with_capacity(page.rows.len());
        for row in page.rows {
            items.push(ProjectView {
                name: name::shown(host, &row.id, &row.name)?,
                id: row.id,
                repository_count: row.repository_count,
            });
        }
        assert!(items.len() <= usize::from(limit));
        Ok(ProjectPage {
            items,
            more: page.more,
        })
    }

    /// Serves one page of the cards Home shows, the id and name of each project. Inputs and
    /// refusals as `list`. Output: the page.
    fn cards(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        after: Option<String>,
        limit: u16,
    ) -> Result<CardPage, Refusal> {
        let page = page(host, after, limit)?;
        let mut cards = Vec::with_capacity(page.rows.len());
        for row in page.rows {
            cards.push(ProjectCard {
                name: name::shown(host, &row.id, &row.name)?,
                folder: row.name,
                id: row.id,
            });
        }
        assert!(cards.len() <= usize::from(limit));
        Ok(CardPage {
            cards,
            more: page.more,
        })
    }

    /// Serves one page of the projects home's folders, as `fs.watch_home` pages them.
    /// Inputs: the host, the caller, the name to start after and the size. Output: the
    /// page, or the kernel's refusal.
    fn found(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        after: Option<String>,
        limit: u16,
    ) -> Result<FoundPage, Refusal> {
        let page = fs::watch_home(host, after, limit)?;
        Ok(FoundPage {
            folders: page.folders,
            more: page.more,
            readable: page.readable,
        })
    }

    /// Serves `home`.
    fn home(&self, host: &dyn sdk::Host, caller: &'static str) -> Result<HomeStatus, Refusal> {
        home(host, caller)
    }

    /// Serves `setup`.
    fn setup(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<SetupFields, Refusal> {
        setup(host, project)
    }

    /// Serves `save_setup`.
    fn save_setup(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        fields: SetupFields,
    ) -> Result<(), Refusal> {
        told(host, save_setup(host, project, fields))
    }

    /// Serves `adopt`.
    fn adopt(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        folder: String,
    ) -> Result<ProjectView, Refusal> {
        told(host, adopt(host, folder))
    }

    /// Serves `remove`.
    fn remove(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<bool, Refusal> {
        told(host, remove(host, project))
    }

    /// Serves `rename`.
    fn rename(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        name: String,
    ) -> Result<(), Refusal> {
        told(host, rename(host, project, name))
    }

    /// Serves `move_project`: the kernel carries out only the move it holds as pending.
    fn move_project(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        name: String,
    ) -> Result<ProjectMoved, Refusal> {
        let moved = move_project(host, project, name)?;
        told(host, Ok(ProjectMoved { name: moved.name }))
    }

    /// Serves `end_move`.
    fn end_move(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        finish: bool,
    ) -> Result<(), Refusal> {
        told(host, end_move(host, finish))
    }

    /// Serves `move_home`: the target is the pick the kernel minted for this plugin, which
    /// it checks again against the pending home move before any disk work.
    fn move_home(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        target: HomePick,
    ) -> Result<ProjectsHomeMoved, Refusal> {
        let moved = move_home(host, fs::Pick::from_kernel(target.kernel_id()))?;
        told(
            host,
            Ok(ProjectsHomeMoved {
                folders: moved.folders,
            }),
        )
    }

    /// Serves `commands`.
    fn commands(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<CommandList, Refusal> {
        commands(host, project)
    }

    /// Serves `save_command_mode`.
    fn save_command_mode(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        mode: CommandMode,
    ) -> Result<(), Refusal> {
        told(host, save_command_mode(host, project, mode))
    }

    /// Serves `overview`.
    fn overview(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<Overview, Refusal> {
        overview(host, project)
    }

    /// Serves `overview_save`.
    fn overview_save(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        tab: OverviewTabId,
        text: Vec<u8>,
        version: u64,
    ) -> Result<u64, Refusal> {
        told(host, overview_save(host, project, tab, text, version))
    }

    /// Serves `overview_accept`.
    fn overview_accept(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        tab: OverviewTabId,
        version: u64,
        proposal_version: u64,
    ) -> Result<u64, Refusal> {
        told(
            host,
            overview_accept(host, project, tab, version, proposal_version),
        )
    }

    /// Serves `overview_reject`.
    fn overview_reject(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        tab: OverviewTabId,
    ) -> Result<(), Refusal> {
        told(host, overview_reject(host, project, tab))
    }

    /// Serves `roadmap`.
    fn roadmap(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<Roadmap, Refusal> {
        roadmap(host, project)
    }

    /// Serves `roadmap_accept`.
    fn roadmap_accept(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        version: u64,
        proposal_version: u64,
    ) -> Result<u64, Refusal> {
        roadmap_accept(host, project, version, proposal_version)
    }

    /// Serves `roadmap_reject`.
    fn roadmap_reject(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<(), Refusal> {
        roadmap_reject(host, project)
    }

    /// Serves `overview_refresh`.
    fn roadmap_status(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<RoadmapStatus, Refusal> {
        roadmap_status(host, project)
    }

    fn roadmap_status_refresh(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<(), Refusal> {
        roadmap_status_refresh(host, project)
    }

    fn overview_refresh(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<(), Refusal> {
        overview_refresh(host, project)
    }

    /// Serves `save_refresh`.
    fn save_refresh(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        settings: RefreshSettings,
    ) -> Result<(), Refusal> {
        told(host, save_refresh(host, project, settings))
    }
}

#[cfg(test)]
mod bounds_tests {
    use super::plain;

    #[test]
    fn a_folder_name_has_no_separator_drive_or_leading_dot() {
        assert!(plain("a b.c"));
        assert!(plain(&"a".repeat(255)));
        assert!(!plain(&"a".repeat(256)));
        for name in ["", ".", "..", ".a", "a/b", "a\\b", "a\0", "c:"] {
            assert!(!plain(name), "{name:?}");
        }
    }
}
