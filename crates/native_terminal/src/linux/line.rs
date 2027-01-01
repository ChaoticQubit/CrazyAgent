use std::collections::VecDeque;

use super::super::event::{MouseKind, ViewEvent};
use super::super::pane::Input;

/// The most keys, mouse reports and pastes that wait for a paste at a time.
const WAITS_MAX: usize = 1024;

/// One thing in the line: an event for the program, or the place of a paste whose board has
/// not answered yet.
#[derive(Debug, PartialEq)]
enum Waiting {
    Event(ViewEvent),
    Asked(u64),
}

/// What the owner does for the program, in the order they did it. A paste holds its place from
/// the key or click that asked for it, and what came after it waits until its text is there or
/// it is given up.
#[derive(Debug, Default)]
pub struct Line {
    waiting: VecDeque<Waiting>,
    asked: u64,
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
        self.make_room();
        self.asked += 1;
        self.waiting.push_back(Waiting::Asked(self.asked));
        self.asked
    }

    /// Puts an event at the end of the line. Input: the event.
    pub fn add(&mut self, event: ViewEvent) {
        self.make_room();
        self.waiting.push_back(Waiting::Event(event));
    }

    /// Gives up every paste that waits for its board once the line is full, so that what came
    /// after them goes out and no key is lost.
    fn make_room(&mut self) {
        if self.waiting.len() >= WAITS_MAX {
            self.waiting
                .retain(|waiting| matches!(waiting, Waiting::Event(_)));
        }
    }

    /// Whether a paste still waits for its board. Input: its place. Output: the answer.
    pub fn waits_for(&self, place: u64) -> bool {
        self.waiting.contains(&Waiting::Asked(place))
    }

    /// Fills a paste's place, or empties it. A place given up or dropped before takes nothing.
    /// Inputs: the place and what goes out there, or none.
    pub fn fill(&mut self, place: u64, event: Option<ViewEvent>) {
        let asked = Waiting::Asked(place);
        let Some(at) = self.waiting.iter().position(|waiting| *waiting == asked) else {
            return;
        };
        match event {
            Some(event) => self.waiting[at] = Waiting::Event(event),
            None => drop(self.waiting.remove(at)),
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

    /// Drops what waits, but for the release of a button whose press went out already, so that
    /// no program is left with a button held down.
    pub fn forget(&mut self) {
        let mut pressed = false;
        self.waiting.retain(|waiting| {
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
        assert!(self.pastes() == 0, "no paste outlives its view's keyboard");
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
    fn a_paste_given_up_lets_the_rest_out_and_its_late_text_does_nothing() {
        let mut line = Line::default();
        let hung = line.ask();
        line.add(key(b'\r'));
        let next = line.ask();
        assert!(line.waits_for(hung) && line.waits_for(next));
        line.fill(hung, None);
        assert!(!line.waits_for(hung));
        assert_eq!(all(&mut line), [key(b'\r')]);
        line.fill(hung, Some(paste("late")));
        assert_eq!(line.ready(), None, "the next paste waits on");
        line.fill(next, Some(paste("two")));
        assert_eq!(all(&mut line), [paste("two")]);
    }

    #[test]
    fn a_full_line_gives_up_its_pastes_and_loses_no_key() {
        let mut line = Line::default();
        let hung = line.ask();
        for _ in 1..WAITS_MAX {
            line.add(key(b'a'));
        }
        assert!(line.waits_for(hung), "as many as fit wait");
        assert_eq!(line.ready(), None);
        line.add(key(b'b'));
        assert!(!line.waits_for(hung));
        let out = all(&mut line);
        assert_eq!(out.len(), WAITS_MAX);
        assert_eq!(out.last(), Some(&key(b'b')));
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
            kinds.iter().for_each(|kind| line.add(mouse(*kind)));
            line.forget();
            line.fill(place, Some(paste("late")));
            let out = all(&mut line);
            assert_eq!(out.len(), kept, "{kinds:?}");
            assert!(out.iter().all(|event| *event == mouse(Release)));
        }
    }
}
