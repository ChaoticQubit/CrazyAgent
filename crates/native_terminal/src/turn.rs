use super::host::{Fed, OUTPUT_BYTES_MAX};
use super::pane::Pane;
use super::table::{Table, VIEWS_MAX};
use std::collections::VecDeque;
use std::time::Instant;
use tokio::sync::OwnedSemaphorePermit;

/// The work one turn does before the main loop runs again, in the units of
/// [`Step::work`](super::pane::Step): 1 to 5 ms on an idle M-series Mac. The last sequences
/// read may pass it by the 4 ms the costliest eight take.
pub const TURN_WORK: usize = 1 << 19;

/// The work done for one view before the next one that waits has its share.
const SHARE_WORK: usize = TURN_WORK / 8;

/// The work after which a view that never catches up shows a frame anyway: about one frame of
/// a 60 Hz display.
const FRAME_WORK: usize = 4 * TURN_WORK;

/// The most messages of one view that wait to be read, 1 MiB of output; its feeder waits past
/// them. Drawing waits for the display, and what arrives meanwhile is read before the next
/// frame, so a smaller number slows a program that prints a lot.
pub const VIEW_FEDS_MAX: usize = 16;

/// One message for a view, and the room it takes until it is read or its view is gone.
pub struct Arrived {
    pub fed: Fed,
    pub _room: OwnedSemaphorePermit,
}

/// What a view was told and has not read yet, oldest first: how far into the first message it
/// has read, the work done since it last asked to be drawn, and its place in the line of the
/// waiting views, which moves back by the work it does.
#[derive(Default)]
pub struct Waiting {
    feds: VecDeque<Arrived>,
    read: usize,
    undrawn: usize,
    place: u64,
}

impl Waiting {
    /// Whether the view has read everything it was told.
    pub fn is_empty(&self) -> bool {
        self.feds.is_empty()
    }

    /// The view's place in the line, the lowest being served first.
    pub fn place(&self) -> u64 {
        self.place
    }
}

/// What a message that was read asks of the host.
#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    /// These answers go to the view's program.
    Reply(Vec<u8>),
    /// The view's page is told that the program no longer answers, with this code.
    Ended(String),
}

/// What one turn did: the work, the views that read something, and what their messages ask.
#[derive(Debug, Default)]
pub struct Turn {
    pub work: usize,
    pub views: Vec<u64>,
    pub asked: Vec<(u64, Asked)>,
}

impl<P> Table<P> {
    /// Queues a message behind the others of its view. A view that had read everything goes
    /// before the views that kept waiting. A message for a view that is gone is dropped.
    pub fn arrive(&mut self, arrived: Arrived) {
        let view = match &arrived.fed {
            Fed::Output { view, bytes, .. } => {
                assert!(bytes.len() <= OUTPUT_BYTES_MAX);
                *view
            }
            Fed::Ended { view, .. } => *view,
        };
        let place = self.place;
        if let Some(entry) = self.get_mut(view) {
            if entry.waiting.is_empty() {
                let front = place.saturating_sub(SHARE_WORK as u64);
                entry.waiting.place = entry.waiting.place.max(front);
            }
            entry.waiting.feds.push_back(arrived);
        }
    }

    /// Reads what waits, a share at a time and first the view that comes first in the line, until
    /// [`TURN_WORK`] is done or nothing waits. A view that read all of it, or [`FRAME_WORK`]
    /// since its last frame, is marked to be drawn; the latter reads on in the next turn.
    /// Input: the time. Output: what was done.
    pub fn turn(&mut self, now: Instant) -> Turn {
        let mut turn = Turn::default();
        let mut rested = Vec::new();
        while turn.work < TURN_WORK {
            let Some(view) = self.next_waiting(&rested) else {
                break;
            };
            let Some(entry) = self.get_mut(view) else {
                unreachable!("a waiting view is open");
            };
            let served = entry.waiting.place;
            let share = SHARE_WORK.min(TURN_WORK - turn.work);
            let waiting = &mut entry.waiting;
            let work = waiting.read_on(&mut entry.pane, share, now, |asked| {
                turn.asked.push((view, asked));
            });
            turn.work += work;
            waiting.undrawn += work;
            waiting.place += work as u64;
            let due = waiting.undrawn >= FRAME_WORK;
            if due || waiting.is_empty() {
                entry.pane.dirty = true;
                if !entry.pane.held(now) {
                    waiting.undrawn = 0;
                    rested.push(view);
                }
            }
            self.place = self.place.max(served);
            if !turn.views.contains(&view) {
                turn.views.push(view);
            }
        }
        assert!(turn.views.len() <= VIEWS_MAX);
        turn
    }
}

impl Waiting {
    /// Reads messages into the pane until the work is done, none is left or a frame is due and
    /// whole. Inputs: the pane, the work, the time and where what a message asks goes. Output:
    /// the work done.
    fn read_on(
        &mut self,
        pane: &mut Pane,
        most: usize,
        now: Instant,
        mut ask: impl FnMut(Asked),
    ) -> usize {
        let mut work = 0;
        while work < most && (self.undrawn + work < FRAME_WORK || pane.held(now)) {
            let Some(first) = self.feds.front() else {
                break;
            };
            match &first.fed {
                Fed::Output {
                    bytes,
                    dropped,
                    quiet,
                    ..
                } => {
                    if *dropped > 0 && self.read == 0 {
                        pane.on_dropped(*dropped);
                    }
                    let frame = FRAME_WORK.saturating_sub(self.undrawn + work);
                    let step = pane.read_some(&bytes[self.read..], most - work, frame, now);
                    work += step.work;
                    self.read += step.read;
                    assert!(self.read <= bytes.len());
                    if self.read < bytes.len() {
                        break;
                    }
                    let replies = pane.take_replies();
                    if !replies.is_empty() && !quiet {
                        ask(Asked::Reply(replies));
                    }
                }
                Fed::Ended { ending, .. } => ask(Asked::Ended(pane.on_ended(ending))),
            }
            self.feds.pop_front();
            self.read = 0;
        }
        work
    }
}

#[cfg(test)]
#[path = "turn_tests.rs"]
mod tests;
