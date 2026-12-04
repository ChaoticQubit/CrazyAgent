//! A projects home move: each planned folder moved from the held old home into the held new
//! home, then the pending move settled from what is on disk.

use super::held::Held;
use super::refused;
use crate::StorageError;
use rusqlite::Connection;
use std::path::{Path, PathBuf};

#[cfg(test)]
type SettleStep = std::cell::RefCell<Option<Box<dyn FnOnce()>>>;

#[cfg(all(test, unix))]
thread_local! {
    static FORCE_COPY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
thread_local! {
    static BETWEEN_SETTLE_TXS: SettleStep = const { std::cell::RefCell::new(None) };
}

/// How a pending home move settled: its exchange and new home, the planned folders that
/// arrived there, and the refusal that kept the new home from being recorded, if any.
#[derive(Debug)]
pub struct Settled {
    pub exchange: u64,
    pub target: PathBuf,
    pub arrived: Vec<String>,
    pub refused: Option<StorageError>,
}

/// Refuses every home move for now, touching no folder. Inputs: both held homes, the
/// planned folder names and the move's exchange. Output: `home_move_failed`.
pub fn move_folders(
    from: &Held,
    to: &Held,
    folders: &[String],
    exchange: u64,
) -> Result<(), StorageError> {
    #[cfg(unix)]
    {
        let _ = home_staging(exchange);
        let _ = sweep_target(to, exchange);
        #[cfg(test)]
        let _ = FORCE_COPY.with(std::cell::Cell::get);
        let _ = (from, folders);
    }
    #[cfg(windows)]
    let _ = (from, to, folders, exchange);
    Err(refused("home_move_failed"))
}

/// Refuses every settle for now, reading and changing nothing. Inputs: the store, the state
/// root, the exchange the move must belong to, whether its disk work ran and the held homes.
/// Output: `home_move_failed`.
pub fn settle(
    db: &mut Connection,
    state_root: &Path,
    exchange: Option<u64>,
    ran: bool,
    held: Option<(&Held, &Held)>,
) -> Result<Option<Settled>, StorageError> {
    #[cfg(test)]
    BETWEEN_SETTLE_TXS.with(|_| ());
    let _ = (db, state_root, exchange, ran, held);
    Err(refused("home_move_failed"))
}

/// The name prefix of a home move's copy staging folders, unique to its exchange: the add
/// staging prefix, `h`, the exchange as 16 hex digits and `-`. Input: the exchange. Output:
/// the prefix.
#[cfg(unix)]
pub(crate) fn home_staging(exchange: u64) -> String {
    let staging = format!("{}h{exchange:016x}-", super::copy::ADD_STAGING);
    assert_eq!(staging.len(), super::copy::ADD_STAGING.len() + 18);
    staging
}

/// Removes nothing for now. Inputs: the held home and the move's exchange. Output: 0.
#[cfg(unix)]
pub(crate) fn sweep_target(home: &Held, exchange: u64) -> usize {
    let _ = (home, exchange);
    0
}

#[cfg(test)]
mod tests;
