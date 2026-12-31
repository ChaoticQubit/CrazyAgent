//! Who changes the agents and who only looks. A change has the turn for as long as it takes,
//! so changes never overlap, and lets go of what is held while it waits for a program. Calls
//! that only look, and an owner's keys, need no turn.

use std::ops::{Deref, DerefMut};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Duration;

use super::Held;
use crate::sdk_install::lock_within;

fn lock<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the provider holds, behind the turn to change it.
pub(super) struct Table {
    turn: Mutex<()>,
    held: Mutex<Held>,
}

/// The turn to change the agents, with what is held.
pub(super) struct Turn<'a> {
    table: &'a Table,
    held: Option<MutexGuard<'a, Held>>,
    _turn: MutexGuard<'a, ()>,
}

impl Table {
    pub(super) fn new(held: Held) -> Self {
        Self {
            turn: Mutex::new(()),
            held: Mutex::new(held),
        }
    }

    /// Waits for the turn. Output: it, with what is held.
    pub(super) fn turn(&self) -> Turn<'_> {
        self.taken(lock(&self.turn))
    }

    /// The turn, or none when another change still has it after a time. Input: the time.
    pub(super) fn turn_within(&self, wait: Duration) -> Option<Turn<'_>> {
        lock_within(&self.turn, wait).map(|turn| self.taken(turn))
    }

    /// The turn alone, for a change that needs nothing of what is held.
    pub(super) fn alone(&self) -> MutexGuard<'_, ()> {
        lock(&self.turn)
    }

    /// What is held, without the turn, for a call that changes no agent.
    pub(super) fn look(&self) -> MutexGuard<'_, Held> {
        lock(&self.held)
    }

    /// What is held, brought up to date first unless a change has the turn, which a look does
    /// not wait for. Input: what brings it up to date. Output: what is held, or its refusal.
    pub(super) fn look_settled<E>(
        &self,
        settle: impl FnOnce(&mut Held) -> Result<(), E>,
    ) -> Result<MutexGuard<'_, Held>, E> {
        let turn = match self.turn.try_lock() {
            Ok(turn) => Some(turn),
            Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        };
        let mut held = self.look();
        if turn.is_some() {
            settle(&mut held)?;
        }
        Ok(held)
    }

    fn taken<'a>(&'a self, turn: MutexGuard<'a, ()>) -> Turn<'a> {
        Turn {
            table: self,
            held: Some(self.look()),
            _turn: turn,
        }
    }
}

impl Turn<'_> {
    /// Runs work that needs nothing of what is held, such as a wait for a program, and lets
    /// others look meanwhile. The turn stays taken. Input: the work. Output: what it returned.
    pub(super) fn apart<T>(&mut self, work: impl FnOnce() -> T) -> T {
        self.held = None;
        let done = work();
        self.held = Some(self.table.look());
        done
    }
}

impl Deref for Turn<'_> {
    type Target = Held;

    fn deref(&self) -> &Held {
        self.held.as_ref().expect("held outside of work apart")
    }
}

impl DerefMut for Turn<'_> {
    fn deref_mut(&mut self) -> &mut Held {
        self.held.as_mut().expect("held outside of work apart")
    }
}
