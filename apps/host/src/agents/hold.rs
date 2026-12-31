//! The hold on all agents, which every call that starts, stops or decides on one takes.

use std::ops::{Deref, DerefMut};
use std::sync::MutexGuard;

use super::Held;
use super::land::steps::Mark;

/// What the provider holds between calls, while no other call has it. A row counts the file work
/// that is done meanwhile.
pub(super) struct Hold<'a> {
    held: MutexGuard<'a, Held>,
    _mark: Mark,
}

impl<'a> Hold<'a> {
    pub(super) fn new(held: MutexGuard<'a, Held>) -> Self {
        let _mark = Mark::new();
        Self { held, _mark }
    }
}

impl Deref for Hold<'_> {
    type Target = Held;

    fn deref(&self) -> &Held {
        &self.held
    }
}

impl DerefMut for Hold<'_> {
    fn deref_mut(&mut self) -> &mut Held {
        &mut self.held
    }
}
