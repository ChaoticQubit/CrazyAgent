use kernel_storage::fs_home::home::{self, MoveMode};
use kernel_storage::fs_home::move_dir::{MoveRefusal, move_into};
use kernel_storage::fs_home::{pick::Picks, ticket::Tickets, watch};
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::fs::{self, HomeFolders};
use std::path::Path;

/// The most folder names one page carries, the SDK's bound on one list.
const PAGE_MAX: usize = sdk::LIST_ITEMS_MAX;

/// The most folder names one snapshot holds, the kernel watch's own cap.
const FOLDERS_MAX: usize = watch::FOLDERS_MAX;

/// The `fs` provider of one read over the 2.5 state: `fs.watch_home` serves the saved home
/// it reads at call time, from the host's live watch when that watch covers the saved home,
/// else from a scan; `fs.move_project` carries out only the pending project move whose
/// ticket is held. It never waits and refuses every home move.
pub struct FsCaps<'a> {
    state: &'a Connection,
    watch: Option<&'a watch::HomeWatch>,
    tickets: &'a Tickets,
    home_move: Option<(&'a Picks, &'a Path)>,
}

impl<'a> FsCaps<'a> {
    /// A provider over one state connection, the host's watch slot and the move tickets.
    /// Inputs: the connection that holds the saved home, the host's live watch, if any, of
    /// any folder, and the table of held move tickets. Output: the provider.
    pub fn new(
        state: &'a Connection,
        watch: Option<&'a watch::HomeWatch>,
        tickets: &'a Tickets,
    ) -> Self {
        Self {
            state,
            watch,
            tickets,
            home_move: None,
        }
    }

    /// The provider with home moves served over a pick table and a state root. Inputs: the
    /// table that holds the minted picks and the state root a new home must stay out of.
    /// Output: the provider.
    pub fn with_home_move(self, picks: &'a Picks, state_root: &'a Path) -> Self {
        Self {
            home_move: Some((picks, state_root)),
            ..self
        }
    }

    /// The saved home's folders as this call sees them. Input: whether to rescan a live
    /// watch first. Output: the generation, the sorted names and readability, with
    /// generation 0 for a scan, or `fs_home_failed` / `fs_home_unset`.
    fn snapshot(&self, fresh: bool) -> Result<(u64, Vec<String>, bool), Refusal> {
        let saved = home::home(self.state)
            .map_err(|_| Refusal::Failed {
                code: "fs_home_failed".to_owned(),
            })?
            .ok_or_else(|| Refusal::Failed {
                code: "fs_home_unset".to_owned(),
            })?;
        match self.watch.filter(|live| live.home() == saved) {
            Some(live) => {
                if fresh {
                    live.refresh();
                }
                let (generation, folders) = live.folders();
                Ok((generation, folders, live.watching()))
            }
            None => match watch::scan(&saved) {
                Ok(folders) => Ok((0, folders, true)),
                Err(_) => Ok((0, Vec::new(), false)),
            },
        }
    }
}

/// The refusal an `fs.move_project` call gets for a code. Inputs: whether the call was
/// refused before any disk work and the code. Output: the refusal.
fn move_refusal(rejected: bool, code: &str) -> Refusal {
    let code = code.to_owned();
    if rejected {
        Refusal::Rejected { code }
    } else {
        Refusal::Failed { code }
    }
}

impl fs::Provide for FsCaps<'_> {
    /// Serves one page of the saved home's top-level folders in name order: from one live-watch
    /// snapshot rescanned only for the first page; without a live watch each page scans the
    /// saved home again at generation 0, so pages may show two folder states. Inputs: the
    /// caller, the name the page starts after (none for the first page) and the page size, 1
    /// to `PAGE_MAX`. Output: the page, `fs_watch_invalid` for another size, or the refusal.
    fn watch_home(
        &self,
        _: &'static str,
        after: Option<String>,
        limit: u16,
    ) -> Result<HomeFolders, Refusal> {
        if !(1..=PAGE_MAX).contains(&usize::from(limit)) {
            return Err(Refusal::Rejected {
                code: "fs_watch_invalid".to_owned(),
            });
        }
        let (generation, all, readable) = self.snapshot(after.is_none())?;
        assert!(all.len() <= FOLDERS_MAX);
        let start = after.map_or(0, |after| all.partition_point(|name| *name <= after));
        let end = all.len().min(start + usize::from(limit));
        let folders = all[start..end].to_vec();
        assert!(folders.len() <= PAGE_MAX);
        Ok(HomeFolders {
            generation,
            folders,
            more: end < all.len(),
            readable,
        })
    }

    /// Moves the project's folder into the saved home as `name` when the pending project
    /// move is a move of that project into that folder and its ticket is held. Inputs: the
    /// caller, the project id and the folder name. Output: the name, or `fs_scope`,
    /// `fs_link`, `fs_owner`, `fs_exists`, `fs_cross_volume`, `fs_home_unset` or
    /// `fs_move_failed`.
    fn move_project(
        &self,
        _: &'static str,
        project: String,
        name: String,
    ) -> Result<fs::Moved, Refusal> {
        let home = match home::home(self.state) {
            Ok(Some(home)) => home,
            Ok(None) => return Err(move_refusal(false, "fs_home_unset")),
            Err(_) => return Err(move_refusal(false, "fs_move_failed")),
        };
        if !watch::plain_name(&name) {
            return Err(move_refusal(true, "fs_scope"));
        }
        let target = home.join(&name);
        let pending = match home::project_pending(self.state) {
            Ok(Some(pending)) => pending,
            Ok(None) => return Err(move_refusal(true, "fs_scope")),
            Err(_) => return Err(move_refusal(false, "fs_move_failed")),
        };
        if pending.project != project
            || pending.target != target
            || pending.mode != MoveMode::Move
            || !self.tickets.held(&project, &target)
        {
            return Err(move_refusal(true, "fs_scope"));
        }
        match move_into(&home, &pending.origin, &name) {
            Ok(()) => Ok(fs::Moved { name }),
            Err(MoveRefusal::Scope) => Err(move_refusal(true, "fs_scope")),
            Err(MoveRefusal::Link) => Err(move_refusal(true, "fs_link")),
            Err(MoveRefusal::Owner) => Err(move_refusal(true, "fs_owner")),
            Err(MoveRefusal::Exists) => Err(move_refusal(true, "fs_exists")),
            Err(MoveRefusal::CrossVolume) => Err(move_refusal(false, "fs_cross_volume")),
            Err(MoveRefusal::Failed(step)) => {
                eprintln!("fs_move_failed step={step}");
                Err(move_refusal(false, "fs_move_failed"))
            }
        }
    }

    /// Refuses every home move: this provider does not move the home. Inputs: the caller and
    /// the pick, both unused. Output: `fs_scope`.
    fn move_home(&self, _: &'static str, _: fs::Pick) -> Result<fs::HomeMoved, Refusal> {
        let Some((_picks, _state_root)) = self.home_move else {
            return Err(move_refusal(true, "fs_scope"));
        };
        Err(move_refusal(true, "fs_scope"))
    }
}

#[cfg(test)]
mod home_tests;
#[cfg(test)]
mod move_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod watch_home_tests;
