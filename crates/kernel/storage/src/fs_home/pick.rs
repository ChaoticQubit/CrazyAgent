use super::home;
use crate::StorageError;
use rusqlite::Connection;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The most picks held at once over every plugin.
pub const PICKS_MAX: usize = 16;

/// What an owner pick stands for, fixed by the engine entry that minted it and never by a
/// client field: the folder a projects home move goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickKind {
    HomeTarget,
}

/// Why a pick was not minted or taken: an id that is unknown, another plugin's, used, of
/// another kind or of an exchange that is not the one asked (`Refused`), or a full table
/// (`Full`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickRefusal {
    Refused,
    Full,
}

impl PickRefusal {
    /// The refusal code a plugin sees, which never names the path. Output: the code.
    pub fn code(self) -> &'static str {
        match self {
            Self::Refused => "fs_pick_refused",
            Self::Full => "fs_picks_full",
        }
    }
}

/// One held pick: the plugin it was minted for, its id, kind and exchange, the owner's
/// path, and whether a call has taken it.
#[derive(Debug)]
struct Entry {
    plugin: &'static str,
    id: u64,
    kind: PickKind,
    exchange: u64,
    path: PathBuf,
    used: bool,
}

/// The held picks.
#[derive(Debug)]
struct Table {
    entries: Vec<Entry>,
}

/// A pick id drawn from the OS, so no caller can guess another's. Output: the id, never 0, or
/// none when the OS gives no random bytes.
fn fresh_id() -> Option<u64> {
    let mut bytes = [0; 8];
    getrandom::fill(&mut bytes).ok()?;
    Some(u64::from_le_bytes(bytes).max(1))
}

/// The owner picks the kernel holds for plugins: a plugin gets only an id, and the path
/// stays here.
#[derive(Debug)]
pub struct Picks(Mutex<Table>);

/// The engine's one pick table.
pub static PICKS: Picks = Picks::new();

impl Default for Picks {
    fn default() -> Self {
        Self::new()
    }
}

impl Picks {
    /// An empty table. Output: the table.
    pub const fn new() -> Self {
        Self(Mutex::new(Table {
            entries: Vec::new(),
        }))
    }

    /// The table, also after a panic poisoned the lock, since each guard only adds or
    /// removes its own entry. Output: the locked table.
    fn lock(&self) -> MutexGuard<'_, Table> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Mints a pick of an owner path for one plugin and one exchange. Inputs: the plugin,
    /// the kind, the exchange and the path. Output: the guard that holds it, or `Full`.
    pub fn mint(
        &self,
        plugin: &'static str,
        kind: PickKind,
        exchange: u64,
        path: PathBuf,
    ) -> Result<PickHeld<'_>, PickRefusal> {
        let mut table = self.lock();
        if table.entries.len() >= PICKS_MAX {
            return Err(PickRefusal::Full);
        }
        let id = fresh_id().ok_or(PickRefusal::Refused)?;
        table.entries.push(Entry {
            plugin,
            id,
            kind,
            exchange,
            path,
            used: false,
        });
        assert!(table.entries.len() <= PICKS_MAX);
        Ok(PickHeld {
            picks: self,
            plugin,
            id,
        })
    }

    pub fn mint_home_target(
        &self,
        db: &Connection,
        exchange: u64,
    ) -> Result<PickHeld<'_>, StorageError> {
        let not_pending = || StorageError("home_move_not_pending".into());
        if !db.is_autocommit() {
            return Err(not_pending());
        }
        let pending = home::pending(db)?
            .filter(|pending| pending.exchange == exchange)
            .ok_or_else(not_pending)?;
        self.mint("projects", PickKind::HomeTarget, exchange, pending.target)
            .map_err(|refusal| StorageError(refusal.code().into()))
    }

    /// Takes a pick for one plugin call. Inputs: the calling plugin, the id, the kind and
    /// the exchange the call runs under. Output: the owner's path, or `Refused`.
    pub fn take(
        &self,
        plugin: &str,
        id: u64,
        kind: PickKind,
        exchange: u64,
    ) -> Result<PathBuf, PickRefusal> {
        let mut table = self.lock();
        let entry = table
            .entries
            .iter_mut()
            .find(|entry| entry.plugin == plugin && entry.id == id)
            .ok_or(PickRefusal::Refused)?;
        if entry.used || entry.kind != kind || entry.exchange != exchange {
            return Err(PickRefusal::Refused);
        }
        entry.used = true;
        Ok(entry.path.clone())
    }

    /// The picks held now. Output: the count.
    pub fn held(&self) -> usize {
        self.lock().entries.len()
    }
}

/// Holds one pick while it lives and removes it when dropped, on every return path and on
/// unwind.
#[derive(Debug)]
pub struct PickHeld<'p> {
    picks: &'p Picks,
    plugin: &'static str,
    id: u64,
}

impl PickHeld<'_> {
    /// The id the plugin is given. Output: the id.
    pub fn id(&self) -> u64 {
        self.id
    }
}

impl Drop for PickHeld<'_> {
    fn drop(&mut self) {
        let mut table = self.picks.lock();
        let before = table.entries.len();
        table
            .entries
            .retain(|entry| !(entry.plugin == self.plugin && entry.id == self.id));
        assert_eq!(
            table.entries.len() + 1,
            before,
            "a guard removes exactly its own pick"
        );
    }
}

#[cfg(test)]
mod tests;
