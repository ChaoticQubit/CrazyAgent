//! Who changes the agents and who only looks. A change has the turn for as long as it takes,
//! so changes never overlap, and lets go of what is held while it waits for a program or looks
//! through a copy. Calls that only look, and an owner's keys, need no turn.
//!
//! What is taken comes in one order: the turn, then the leave to change a copy
//! ([`super::reads::Reads::changing`]), then what is held. Who waits for one has none after it.

use std::ops::{Deref, DerefMut};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Duration;

use super::Held;
use super::hold::Hold;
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
    held: Option<Hold<'a>>,
    /// Whether this turn has an agent's copy to itself.
    decides: bool,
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
    pub(super) fn look(&self) -> Hold<'_> {
        Hold::new(lock(&self.held))
    }

    /// What is held, brought up to date first unless a change has the turn, which a look does
    /// not wait for. Input: what brings it up to date. Output: what is held, or its refusal.
    pub(super) fn look_settled<E>(
        &self,
        settle: impl FnOnce(&mut Turn<'_>) -> Result<(), E>,
    ) -> Result<Hold<'_>, E> {
        let turn = match self.turn.try_lock() {
            Ok(turn) => turn,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return Ok(self.look()),
        };
        let mut turn = self.taken(turn);
        settle(&mut turn)?;
        Ok(turn.over())
    }

    fn taken<'a>(&'a self, turn: MutexGuard<'a, ()>) -> Turn<'a> {
        Turn {
            table: self,
            held: Some(self.look()),
            decides: false,
            _turn: turn,
        }
    }
}

impl<'a> Turn<'a> {
    /// Runs work that needs nothing of what is held, such as a wait for a program or a look
    /// through a copy, and lets others look meanwhile. The turn stays taken, so no agent is
    /// changed by another call, but a copy's files may be. Input: the work. Output: what it
    /// returned.
    pub(super) fn apart<T>(&mut self, work: impl FnOnce() -> T) -> T {
        self.held = None;
        let done = work();
        self.held = Some(self.table.look());
        done
    }

    /// Has no read look at the copy of an agent that is decided on until this turn is over.
    /// Input: its id.
    pub(super) fn decides_on(&mut self, id: &str) {
        assert!(!self.decides, "a turn decides on one agent");
        self.deciding = Some(id.to_owned());
        self.decides = true;
    }

    /// [`Turn::decides_on`] for a decision that opens a closed agent again, whose changes as they
    /// were when it was closed are not read meanwhile either. Input: its id.
    pub(super) fn reopens(&mut self, id: &str) {
        self.decides_on(id);
        self.reopens = true;
    }

    /// Ends the turn and goes on holding what is held.
    fn over(mut self) -> Hold<'a> {
        assert!(!self.decides, "a look decides on no agent");
        self.held.take().expect("held outside of work apart")
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        if !self.decides {
            return;
        }
        let over = |held: &mut Held| {
            held.deciding = None;
            held.reopens = false;
        };
        match &mut self.held {
            Some(held) => over(held),
            None => over(&mut self.table.look()),
        }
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
