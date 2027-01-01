use std::collections::VecDeque;

use super::super::event::{MouseKind, ViewEvent};
use super::super::host::WIRE_MAX;
use super::super::pane::Input;
use super::super::table::OUTBOX_MAX;

/// The most keys, mouse reports and pastes that wait for a paste at a time. They go out at once
/// when its text comes, so they fit both what the host holds while it is busy and a view's wire.
const WAITS_MAX: usize = 48;

const _: () = assert!(WAITS_MAX < OUTBOX_MAX && WAITS_MAX < WIRE_MAX);

/// One thing in the line: an event for the program, or the place of a paste whose board has
/// not answered yet.
#[derive(Debug, PartialEq)]
enum Waiting {
    Event(ViewEvent),
    Asked(u64),
}

/// What the owner does for the program, in the order they did it. A paste holds its place from
/// the key or click that asked for it, and what came after it waits until its text is there.
/// When it fails, what came after it is dropped, since the owner did that for a text the program
/// never got.
#[derive(Debug, Default)]
pub struct Line {
    waiting: VecDeque<Waiting>,
    asked: u64,
    failed: bool,
}

impl Line {
    /// How much is in the line. Output: the events and the places of pastes.
    #[cfg(all(test, target_os = "linux"))]
    pub fn length(&self) -> usize {
        self.waiting.len()
    }

    /// How many pastes are in the line, answered or not. Output: the number.
    pub fn pastes(&self) -> usize {
        let paste = |waiting: &&Waiting| {
            matches!(
                waiting,
                Waiting::Asked(_) | Waiting::Event(ViewEvent::Key(Input::Paste { .. }))
            )
        };
        self.waiting.iter().filter(paste).count()
    }

    /// Takes a place for a paste at the end of the line. Output: the place's number, which no
    /// other paste gets.
    pub fn ask(&mut self) -> u64 {
        self.asked += 1;
        self.put(Waiting::Asked(self.asked));
        self.asked
    }

    /// Puts an event at the end of the line. Input: the event. Output: whether there was room for
    /// it, or a paste that waits for its board failed and took it along.
    pub fn add(&mut self, event: ViewEvent) -> bool {
        self.put(Waiting::Event(event))
    }

    /// Puts one thing at the end of the line. The first paste that waits for its board fails once
    /// there is no room, and takes this along. Output: whether there was room.
    fn put(&mut self, last: Waiting) -> bool {
        self.waiting.push_back(last);
        let asked = |waiting: &Waiting| matches!(waiting, Waiting::Asked(_));
        if self.waiting.len() > WAITS_MAX
            && let Some(first) = self.waiting.iter().position(asked)
        {
            self.fail_from(first);
            return false;
        }
        true
    }

    fn fail_from(&mut self, at: usize) {
        self.drop_from(at);
        self.failed = true;
    }

    /// Notes a paste that failed before it had a place.
    pub fn refuse(&mut self) {
        self.failed = true;
    }

    /// Whether a paste failed since the last call, so that the owner is told once. Output: the
    /// answer.
    pub fn failed(&mut self) -> bool {
        std::mem::take(&mut self.failed)
    }

    /// Whether a paste still waits for its board. Input: its place. Output: the answer.
    pub fn waits_for(&self, place: u64) -> bool {
        self.waiting.contains(&Waiting::Asked(place))
    }

    fn at(&self, place: u64) -> Option<usize> {
        let asked = Waiting::Asked(place);
        self.waiting.iter().position(|waiting| *waiting == asked)
    }

    /// Fills a paste's place, or fails the paste. A place that is gone takes nothing. Inputs: the
    /// place and what goes out there, or none.
    pub fn fill(&mut self, place: u64, event: Option<ViewEvent>) {
        let Some(at) = self.at(place) else {
            return;
        };
        match event {
            Some(event) => self.waiting[at] = Waiting::Event(event),
            None => self.fail_from(at),
        }
    }

    /// Takes back the place of a paste no board was asked for; what came after it stays. Input:
    /// the place.
    pub fn withdraw(&mut self, place: u64) {
        if let Some(at) = self.at(place) {
            self.waiting.remove(at);
        }
    }

    /// Takes the first event of the line. Output: it, or none while a paste before it waits for
    /// its board.
    pub fn ready(&mut self) -> Option<ViewEvent> {
        match self.waiting.pop_front()? {
            Waiting::Event(event) => Some(event),
            asked => {
                self.waiting.push_front(asked);
                None
            }
        }
    }

    /// Drops what waits, as `drop_from` does from the start.
    pub fn forget(&mut self) {
        self.drop_from(0);
        assert!(self.pastes() == 0, "no paste outlives its view's keyboard");
    }

    /// Drops what waits from a point of the line on, but for the release of a button whose press
    /// came before it, so that no program is left with a button held down. Input: the point.
    fn drop_from(&mut self, at: usize) {
        let mut pressed = false;
        let mut behind = self.waiting.split_off(at);
        behind.retain(|waiting| {
            let Waiting::Event(ViewEvent::Mouse { kind, .. } | ViewEvent::Middle { kind, .. }) =
                waiting
            else {
                return false;
            };
            match kind {
                MouseKind::Press => pressed = true,
                MouseKind::Release => return !std::mem::take(&mut pressed),
                MouseKind::Drag => {}
            }
            false
        });
        self.waiting.append(&mut behind);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(byte: u8) -> ViewEvent {
        ViewEvent::Key(Input::Text(vec![byte]))
    }

    fn paste(text: &str) -> ViewEvent {
        ViewEvent::Key(Input::Paste {
            text: text.to_owned(),
        })
    }

    fn mouse(kind: MouseKind) -> ViewEvent {
        ViewEvent::Mouse {
            kind,
            point: (1.0, 2.0),
            option: false,
            clicks: 1,
        }
    }

    fn all(line: &mut Line) -> Vec<ViewEvent> {
        std::iter::from_fn(|| line.ready()).collect()
    }

    #[test]
    fn what_follows_a_paste_waits_for_its_text_and_goes_out_after_it() {
        let mut line = Line::default();
        line.add(key(b'a'));
        assert_eq!(all(&mut line), [key(b'a')], "nothing to wait for");
        let first = line.ask();
        line.add(key(b'\r'));
        let second = line.ask();
        line.add(mouse(MouseKind::Press));
        assert_eq!(line.ready(), None);
        line.fill(second, Some(paste("two")));
        assert_eq!(line.ready(), None, "a later answer does not overtake");
        assert_eq!(line.pastes(), 2, "an answered one still counts");
        line.fill(first, Some(paste("one")));
        let order = [
            paste("one"),
            key(b'\r'),
            paste("two"),
            mouse(MouseKind::Press),
        ];
        assert_eq!(all(&mut line), order);
    }

    #[test]
    fn a_paste_that_fails_takes_what_came_after_it_along_and_nothing_before_it() {
        let mut line = Line::default();
        let first = line.ask();
        line.add(key(b'a'));
        let hung = line.ask();
        line.add(key(b'\r'));
        let behind = line.ask();
        line.add(key(b'b'));
        assert!(!line.failed());
        line.fill(hung, None);
        assert!(line.failed() && !line.failed(), "told once");
        assert!(!line.waits_for(hung) && !line.waits_for(behind));
        assert!(line.waits_for(first));
        line.fill(hung, Some(paste("late")));
        line.fill(behind, None);
        assert!(!line.failed(), "a paste that is gone fails no more");
        line.add(key(b'c'));
        line.fill(first, Some(paste("one")));
        assert_eq!(all(&mut line), [paste("one"), key(b'a'), key(b'c')]);
    }

    #[test]
    fn a_failed_paste_leaves_no_button_held_down() {
        use MouseKind::{Drag, Press, Release};
        let mut line = Line::default();
        let first = line.ask();
        line.add(mouse(Press));
        let hung = line.ask();
        for kind in [Drag, Release, Press, Drag, Release] {
            line.add(mouse(kind));
        }
        line.fill(hung, None);
        line.fill(first, Some(paste("one")));
        let out = [paste("one"), mouse(Press), mouse(Release)];
        assert_eq!(all(&mut line), out);
    }

    #[test]
    fn a_full_line_fails_its_paste_and_never_floods_the_host() {
        let mut line = Line::default();
        let hung = line.ask();
        for _ in 1..WAITS_MAX {
            assert!(line.add(key(b'a')));
        }
        assert!(line.waits_for(hung), "as many as fit wait");
        assert_eq!(line.ready(), None);
        assert!(!line.add(key(b'\r')), "the rest of a long text stays away");
        assert!(!line.waits_for(hung) && line.failed());
        assert_eq!(all(&mut line), [], "the key that did not fit is gone too");
        let hung = line.ask();
        for _ in 1..WAITS_MAX {
            line.add(key(b'a'));
        }
        let over = line.ask();
        assert!(!line.waits_for(hung) && !line.waits_for(over) && line.failed());
        assert_eq!(all(&mut line), []);
    }

    #[test]
    fn a_paste_no_board_was_asked_for_leaves_the_line_as_it_was() {
        let mut line = Line::default();
        let place = line.ask();
        line.add(key(b'a'));
        line.withdraw(place);
        line.withdraw(place);
        assert!(!line.failed());
        assert_eq!(all(&mut line), [key(b'a')]);
        line.refuse();
        assert!(line.failed());
    }

    #[test]
    fn a_line_forgotten_keeps_only_the_release_of_a_press_that_went_out() {
        use MouseKind::{Drag, Press, Release};
        for (kinds, kept) in [
            (&[Drag, Release][..], 1),
            (&[Press, Drag, Release], 0),
            (&[Release, Press, Release], 1),
            (&[Press], 0),
        ] {
            let mut line = Line::default();
            let place = line.ask();
            line.add(key(b'\r'));
            for kind in kinds {
                line.add(mouse(*kind));
            }
            line.forget();
            assert!(!line.failed(), "the owner went elsewhere");
            line.fill(place, Some(paste("late")));
            let out = all(&mut line);
            assert_eq!(out.len(), kept, "{kinds:?}");
            assert!(out.iter().all(|event| *event == mouse(Release)));
        }
    }
}
