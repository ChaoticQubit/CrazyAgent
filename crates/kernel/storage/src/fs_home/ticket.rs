//! The move tickets the kernel holds while a project move runs: a move is let through only
//! while a ticket for its project and target is held.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The most tickets held at once. Every ticket belongs to a guard, so a full table means
/// guards that were never dropped.
pub const TICKETS_MAX: usize = 64;

/// One held ticket: the project moved and the folder it moves to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ticket {
    project: String,
    target: PathBuf,
}

/// The table of held move tickets.
#[derive(Debug)]
pub struct Tickets(Mutex<Vec<Ticket>>);

/// The kernel's process-wide move tickets.
pub static TICKETS: Tickets = Tickets::new();

impl Default for Tickets {
    fn default() -> Self {
        Self::new()
    }
}

impl Tickets {
    /// An empty table. Output: the table.
    pub const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    /// The table's tickets, still usable after a holder panicked with it locked, since
    /// each change is one push or one remove. Output: the locked tickets.
    fn lock(&self) -> MutexGuard<'_, Vec<Ticket>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Holds a ticket for a project moving to a target until the guard drops. Inputs: the
    /// project and the target. Output: the guard.
    pub fn hold(&self, project: &str, target: &Path) -> TicketHeld<'_> {
        let ticket = Ticket {
            project: project.to_owned(),
            target: target.to_path_buf(),
        };
        let mut held = self.lock();
        assert!(held.len() < TICKETS_MAX, "move tickets were never dropped");
        held.push(ticket.clone());
        TicketHeld {
            tickets: self,
            ticket,
        }
    }

    /// Whether a ticket is held for a project moving to a target. Inputs: the project and
    /// the target. Output: the answer.
    pub fn held(&self, project: &str, target: &Path) -> bool {
        self.lock()
            .iter()
            .any(|ticket| ticket.project == project && ticket.target == target)
    }
}

/// A held move ticket, released when dropped, a panic's unwind included.
#[derive(Debug)]
pub struct TicketHeld<'t> {
    tickets: &'t Tickets,
    ticket: Ticket,
}

impl Drop for TicketHeld<'_> {
    fn drop(&mut self) {
        let mut held = self.tickets.lock();
        let at = held.iter().position(|ticket| *ticket == self.ticket);
        assert!(at.is_some(), "a held ticket was lost");
        if let Some(at) = at {
            held.swap_remove(at);
        }
    }
}

#[cfg(test)]
mod tests;
