#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::fs::{self, HomeFolders};
use sdk::generated::project_rows::{self, RowsPage};
use sdk::generated::projects::{CardPage, ProjectCard, ProjectPage, ProjectView, Serve};

mod page;

pub use crate::page::{HEADS_MAX, page};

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
            more = next.more;
        }
        if !moved {
            return Ok(HomeFolders {
                generation: first.generation,
                folders,
                more: false,
                readable: first.readable,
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

/// Whether `name` is one plain folder name: not empty, at most 255 bytes, no separator,
/// NUL or drive colon, and not hidden or a dot entry. Input: the name. Output: the answer.
fn plain(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0', ':'])
}

/// The projects plugin's server for `projects.*`: it holds no state; every call goes
/// through the host the gateway bound to the projects plugin.
pub struct Projects;

/// The served provider the engine's generated `served()` names for the `projects` stem.
pub static PROJECTS: Projects = Projects;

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
        let items: alloc::vec::Vec<ProjectView> = page
            .rows
            .into_iter()
            .map(|row| ProjectView {
                id: row.id,
                name: row.name,
                repository_count: row.repository_count,
            })
            .collect();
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
        let cards: Vec<ProjectCard> = page
            .rows
            .into_iter()
            .map(|row| ProjectCard {
                id: row.id,
                name: row.name,
            })
            .collect();
        assert!(cards.len() <= usize::from(limit));
        Ok(CardPage {
            cards,
            more: page.more,
        })
    }
}
