use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

/// How soon a view that owes a frame is looked at, so that what comes at once costs one frame.
const SOON: Duration = Duration::from_millis(1);

/// How long after a draw that failed the next one is tried.
const RETRY: Duration = Duration::from_millis(16);

/// The draws in a row that may fail before a view waits for something new to draw.
const MISSES_MAX: u32 = 3;

/// What a view waits for before its host looks at it again: a time in whole milliseconds, or the
/// system's word that it took the view's last frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    For(Duration),
    Taken,
}

/// When a view's host looks at it again. The view waits for one thing at a time, and for nothing
/// once its newest frame is drawn. What the page does is none of its waits, as the frame clock of
/// a page stands still while the system holds the page back, also under a view that is seen.
#[derive(Debug, Default)]
pub struct Pace {
    wait: Option<Wait>,
    misses: u32,
}

impl Pace {
    /// What the view waits for now. Output: it, or none at rest.
    pub fn wait(&self) -> Option<Wait> {
        self.wait
    }

    /// Notes that a frame is owed and the system has not taken the last one. A view that waits
    /// already goes on so. Input: how long the system still has for the last one, or none when
    /// the system says itself that it took it.
    pub fn held(&mut self, left: Option<Duration>) {
        if self.wait.is_none() {
            self.wait = Some(left.map_or(Wait::Taken, |left| Wait::For(whole(left))));
        }
    }

    /// Notes that the view came to owe a frame on its own, or came back on screen: its host looks
    /// at it soon, whatever it waited for before.
    pub fn owed(&mut self) {
        *self = Pace {
            wait: Some(Wait::For(SOON)),
            ..Pace::default()
        };
    }

    /// Notes a draw that failed with its frame still owed. It is tried again a little later, and the last of too many in a row leaves it until there is something new to draw.
    pub fn missed(&mut self) {
        self.misses += 1;
        if self.misses < MISSES_MAX {
            self.wait = Some(Wait::For(RETRY));
        } else {
            self.rest();
        }
    }

    /// Notes that what the view waited for came.
    pub fn came(&mut self) {
        self.wait = None;
    }

    /// Notes that nothing is owed: the newest frame is drawn, or the view shows none.
    pub fn rest(&mut self) {
        *self = Pace::default();
    }
}

/// A wait the main loop can keep and that does not end early. Input: the time. Output: it in whole
/// milliseconds, at least one.
fn whole(time: Duration) -> Duration {
    let millis = time.as_micros().div_ceil(1_000).max(1);
    Duration::from_millis(u64::try_from(millis).unwrap_or(u64::MAX))
}

/// Whether the cursor of a view blinks, and which half of the blink it is in. It blinks while the
/// style asks for that and the view is on screen with the keyboard, and is lit at any other time.
#[derive(Debug, Default)]
pub struct Blink {
    styled: bool,
    shown: bool,
    keyed: bool,
    dark: bool,
}

impl Blink {
    /// Notes whether the style has the cursor blink. Input: the answer.
    pub fn style(&mut self, blinks: bool) {
        self.styled = blinks;
        self.stop();
    }

    /// Notes whether the view is on screen. Input: the answer.
    pub fn show(&mut self, shown: bool) {
        self.shown = shown;
        self.stop();
    }

    /// Notes whether keys go to the view. Input: the answer.
    pub fn key(&mut self, keyed: bool) {
        self.keyed = keyed;
        self.stop();
    }

    /// Whether the cursor blinks now. Output: the answer.
    pub fn runs(&self) -> bool {
        self.styled && self.shown && self.keyed
    }

    /// Lights a cursor that does not blink.
    fn stop(&mut self) {
        self.dark &= self.runs();
    }

    /// Goes on to the other half of the blink.
    pub fn beat(&mut self) {
        self.dark = !self.dark;
        self.stop();
    }

    /// Whether the cursor shows now. Output: the answer.
    pub fn lit(&self) -> bool {
        !self.dark
    }
}

/// Which view of a window waits to take its keyboard once it shows. The views over one window
/// share it, so it holds for the latest of them that asked, and only until its owner acts
/// elsewhere in that window.
#[derive(Default)]
pub struct Wish(Cell<Option<usize>>);

impl Wish {
    /// Notes that a view waits for the keyboard, in the place of any other. Input: the view.
    pub fn ask(&self, view: usize) {
        self.0.set(Some(view));
    }

    /// Notes that the owner pressed a key or a button in the window, or that a view takes the
    /// keyboard now: no view waits for it any more.
    pub fn acted(&self) {
        self.0.set(None);
    }

    /// Ends a view's own wait and leaves another's. Input: the view.
    pub fn withdraw(&self, view: usize) {
        if self.held_by(view) {
            self.0.set(None);
        }
    }

    /// Whether a view waits for the keyboard. Input: the view. Output: the answer.
    pub fn held_by(&self, view: usize) -> bool {
        self.0.get() == Some(view)
    }

    /// Whether a view that shows now takes the keyboard it waited for, which ends its wait.
    /// Input: the view. Output: the answer.
    pub fn take(&self, view: usize) -> bool {
        let waited = self.held_by(view);
        self.withdraw(view);
        waited
    }
}

/// The request that waits to be done, of a kind that is done once however often it is asked for.
#[derive(Default)]
pub struct Request(Rc<Cell<bool>>);

/// A request that waits. The next one is taken once it is dropped, done or not.
pub struct Waiting(Rc<Cell<bool>>);

impl Request {
    /// Asks. Output: what to keep until it is done, or none while one waits already.
    pub fn ask(&self) -> Option<Waiting> {
        let waits = self.0.replace(true);
        (!waits).then(|| Waiting(Rc::clone(&self.0)))
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(millis: u64) -> Wait {
        Wait::For(Duration::from_millis(millis))
    }

    /// What a view waits for each time it finds the system still holding its last frame.
    fn waits(pace: &mut Pace, left: Option<Duration>, times: usize) -> Vec<Wait> {
        (0..times)
            .map(|_| {
                pace.held(left);
                let wait = pace.wait().expect("a held view waits");
                pace.came();
                assert_eq!(pace.wait(), None, "what came is waited for no more");
                wait
            })
            .collect()
    }

    #[test]
    fn a_view_held_back_waits_for_the_word_that_its_frame_was_taken() {
        let mut pace = Pace::default();
        assert_eq!(pace.wait(), None, "a view at rest waits for nothing");
        pace.held(None);
        assert_eq!(pace.wait(), Some(Wait::Taken));
        pace.held(Some(Duration::ZERO));
        assert_eq!(pace.wait(), Some(Wait::Taken), "it waits for one thing");
        assert_eq!(waits(&mut pace, None, 100), vec![Wait::Taken; 100]);
        pace.held(None);
        pace.owed();
        assert_eq!(pace.wait(), Some(Wait::For(SOON)), "it is back on screen");
        pace.rest();
        assert_eq!(pace.wait(), None, "the newest frame is drawn");
    }

    #[test]
    fn a_frame_whose_time_is_known_is_waited_for_that_long() {
        let mut pace = Pace::default();
        let left = Some(Duration::from_micros(15_001));
        assert_eq!(waits(&mut pace, left, 10), vec![ms(16); 10]);
        assert_eq!(waits(&mut pace, Some(Duration::ZERO), 1), [ms(1)]);
        assert_eq!(whole(Duration::from_millis(7)), Duration::from_millis(7));
    }

    #[test]
    fn a_failed_draw_is_tried_again_a_bounded_number_of_times() {
        let mut pace = Pace::default();
        for _ in 0..2 {
            for _ in 1..MISSES_MAX {
                pace.missed();
                assert_eq!(pace.wait(), Some(Wait::For(RETRY)));
                pace.came();
            }
            pace.missed();
            assert_eq!(pace.wait(), None, "until there is something new to draw");
        }
        pace.missed();
        pace.rest();
        pace.missed();
        assert_eq!(pace.misses, 1, "a frame drawn starts the count again");
    }

    #[test]
    fn a_cursor_blinks_only_on_screen_with_the_keyboard_and_else_stays_lit() {
        let mut blink = Blink::default();
        assert!(!blink.runs() && blink.lit());
        let ways: [fn(&mut Blink, bool); 3] = [Blink::style, Blink::show, Blink::key];
        for (set, way) in ways.iter().enumerate() {
            assert!(!blink.runs(), "{set} of 3 are not enough");
            way(&mut blink, true);
        }
        assert!(blink.runs() && blink.lit());
        for way in ways {
            blink.beat();
            assert!(blink.runs() && !blink.lit());
            way(&mut blink, true);
            assert!(!blink.lit(), "the same news again changes nothing");
            way(&mut blink, false);
            assert!(!blink.runs() && blink.lit(), "it stops lit");
            way(&mut blink, true);
            assert!(blink.runs() && blink.lit(), "and starts lit");
        }
        blink.beat();
        blink.beat();
        assert!(blink.lit());
    }

    #[test]
    fn a_wish_for_the_keyboard_holds_until_its_view_shows() {
        let wish = Wish::default();
        assert!(!wish.take(1), "nothing was asked");
        wish.ask(1);
        assert!(!wish.take(2), "another view's wish");
        assert!(wish.take(1));
        assert!(!wish.take(1), "it is taken once");
        wish.ask(1);
        wish.withdraw(2);
        wish.ask(2);
        wish.withdraw(1);
        assert!(!wish.take(1), "the latest ask is the one that holds");
        assert!(wish.take(2), "only its own view ends it");
        wish.ask(1);
        wish.withdraw(1);
        assert!(!wish.take(1), "the page asked for the keyboard back");
    }

    #[test]
    fn a_wish_for_the_keyboard_ends_once_the_owner_acts_elsewhere() {
        let wish = Wish::default();
        wish.ask(1);
        wish.acted();
        assert!(!wish.take(1));
        wish.ask(1);
        assert!(wish.take(1), "an act before the ask is none after it");
    }

    #[test]
    fn a_request_is_taken_once_until_it_is_done_or_dropped() {
        let (request, other) = (Request::default(), Request::default());
        let mut queue: Vec<Waiting> = (0..100).filter_map(|_| request.ask()).collect();
        assert_eq!(queue.len(), 1, "a hundred requests are one");
        assert!(other.ask().is_some(), "another view has its own");
        queue.clear();
        let done = request.ask().map(|waiting| move || drop(waiting));
        assert!(request.ask().is_none(), "one waits inside its work");
        done.into_iter().for_each(|work| work());
        assert!(
            request.ask().is_some(),
            "work that ran lets the next one in"
        );
        assert!(request.ask().is_some(), "and so does work that never ran");
    }
}
