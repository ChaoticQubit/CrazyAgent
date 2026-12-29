use kernel_storage::fs_home::add;
use kernel_storage::fs_home::held::{self, Held};
use kernel_storage::fs_home::home::{self, MoveMode};
use kernel_storage::fs_home::move_dir::{MoveRefusal, move_into};
use kernel_storage::fs_home::move_home::{self, Ran, Settled, Way};
use kernel_storage::fs_home::pick::{PickKind, Picks};
use kernel_storage::fs_home::{ticket::Tickets, watch};
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::fs::{self, HomeFolders};
use std::path::{Path, PathBuf};

/// The most folder names one page carries, the SDK's bound on one list.
const PAGE_MAX: usize = sdk::LIST_ITEMS_MAX;

/// The most folder names one snapshot holds, the kernel watch's own cap.
const FOLDERS_MAX: usize = watch::FOLDERS_MAX;

/// The `fs` provider of one read over the 2.5 state: `fs.watch_home` serves the saved home
/// it reads at call time, from the host's live watch when that watch covers the saved home,
/// else from a scan; `fs.move_project` carries out only the pending project move whose
/// ticket is held; `fs.move_home` carries out only the pending home move whose pick is
/// held, when the host serves home moves. It never waits.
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

    fn saved_home(&self) -> Result<PathBuf, Refusal> {
        home::home(self.state)
            .map_err(|_| Refusal::Failed {
                code: "fs_home_failed".to_owned(),
            })?
            .ok_or_else(|| Refusal::Failed {
                code: "fs_home_unset".to_owned(),
            })
    }

    /// The saved home's folders as this call sees them. Input: whether to rescan a live
    /// watch first. Output: the generation, the sorted names and readability, with
    /// generation 0 for a scan, or `fs_home_failed` / `fs_home_unset`.
    fn snapshot(&self, fresh: bool) -> Result<(u64, Vec<String>, bool), Refusal> {
        let saved = self.saved_home()?;
        let kept = add::places(self.state).map_err(|_| Refusal::Failed {
            code: "fs_home_failed".to_owned(),
        })?;
        let (generation, mut folders, readable) =
            match self.watch.filter(|live| live.home() == saved) {
                Some(live) => {
                    if fresh {
                        live.refresh();
                    }
                    let (generation, folders) = live.folders();
                    (generation, folders, live.watching())
                }
                None => match watch::scan(&saved) {
                    Ok(folders) => (0, folders, true),
                    Err(_) => (0, Vec::new(), false),
                },
            };
        folders.extend(kept);
        folders.sort();
        folders.dedup();
        folders.truncate(FOLDERS_MAX);
        Ok((generation, folders, readable))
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
        let saved = self.saved_home()?;
        let repositories = folders
            .iter()
            .filter(|name| {
                let folder = add::place(self.state, name)
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| saved.join(name));
                folder.join(".git").symlink_metadata().is_ok()
            })
            .cloned()
            .collect();
        let unfinished = move_home::unfinished(self.state)
            .map_err(|_| move_refusal(false, "fs_watch_failed"))?;
        Ok(HomeFolders {
            path: saved.to_str().map(str::to_owned),
            unfinished,
            repositories,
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

    /// Ends the unfinished home move the way the owner chose, on a connection with no
    /// transaction open. Inputs: the caller and whether to finish it. Output: Ok, also with
    /// no move on record, or the refusal, with the move still on record.
    fn end_home_move(&self, _: &'static str, finish: bool) -> Result<(), Refusal> {
        let Some((_, state_root)) = self.home_move else {
            return Err(move_refusal(true, "fs_scope"));
        };
        let way = if finish { Way::Finish } else { Way::Undo };
        move_home::finish_or_undo(self.state, state_root, way)
            .map_err(|refusal| move_refusal(false, &refusal.0))
    }

    /// Moves the projects home by the pending home move the pick was minted for: holds both
    /// homes, checks the scope, moves every planned folder, then settles the move from the
    /// disk. A refusal before the pick is taken leaves the pending move. Inputs: the caller
    /// and the pick. Output: the folders moved, or the refusal, rejected before disk work.
    fn move_home(&self, caller: &'static str, target: fs::Pick) -> Result<fs::HomeMoved, Refusal> {
        let Some((picks, state_root)) = self.home_move else {
            return Err(move_refusal(true, "fs_scope"));
        };
        let pending = match home::pending(self.state) {
            Ok(Some(pending)) => pending,
            Ok(None) => return Err(move_refusal(true, "home_move_not_pending")),
            Err(_) => return Err(move_refusal(false, "fs_move_failed")),
        };
        let exchange = pending.exchange;
        let picked = picks
            .take(caller, target.kernel_id(), PickKind::HomeTarget, exchange)
            .map_err(|refusal| move_refusal(true, refusal.code()))?;
        if picked != pending.target {
            return Err(move_refusal(true, "fs_pick_refused"));
        }
        let (from, to) = match hold_both(&pending.origin, &pending.target, state_root) {
            Ok(both) => both,
            Err(refusal) => {
                settle_logged(self.state, state_root, exchange, Ran::Not, None);
                return Err(move_refusal(true, &refusal.0));
            }
        };
        let moved = move_home::move_folders(&from, &to, &pending.folders, exchange);
        let ran = match &moved {
            Err(failure) if failure.0 != "home_move_partial" => Ran::RolledBack,
            _ => Ran::Through,
        };
        let settled = settle_logged(self.state, state_root, exchange, ran, Some((&from, &to)));
        if let Err(refusal) = moved {
            return Err(move_refusal(false, &refusal.0));
        }
        match settled {
            Some(Settled {
                refused: None,
                arrived,
                ..
            }) => u32::try_from(arrived.len())
                .map(|folders| fs::HomeMoved { folders })
                .map_err(|_| move_refusal(false, "fs_move_failed")),
            Some(Settled {
                refused: Some(refusal),
                ..
            }) => Err(move_refusal(false, &refusal.0)),
            None => Err(move_refusal(false, "fs_move_failed")),
        }
    }
}

/// Holds the old and the new home and checks the new home's scope. Inputs: both homes and
/// the state root. Output: both held homes, or the kernel's refusal.
fn hold_both(
    origin: &Path,
    target: &Path,
    state_root: &Path,
) -> Result<(Held, Held), kernel_storage::StorageError> {
    let from = held::hold(origin)?;
    let to = held::hold(target)?;
    held::check_scope(&from, &to, state_root)?;
    Ok((from, to))
}

/// Settles the pending home move of `exchange`: with how its disk work ended and the held
/// homes once it ran, or without them to forget a move refused before its disk work. A settle that fails logs
/// one line with no path and leaves the pending move for the next start. Inputs: the store,
/// the state root, the exchange, how the work ended and the held homes. Output: how it settled, if it did.
fn settle_logged(
    state: &Connection,
    state_root: &Path,
    exchange: u64,
    ran: Ran,
    held: Option<(&Held, &Held)>,
) -> Option<Settled> {
    match move_home::settle(state, state_root, Some(exchange), ran, held) {
        Ok(settled) => settled,
        Err(_) => {
            eprintln!("home_move_settle_failed exchange={exchange}");
            None
        }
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
