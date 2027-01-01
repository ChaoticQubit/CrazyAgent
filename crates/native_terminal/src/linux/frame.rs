use std::time::Duration;

/// The frames in a row the system may hold a view back before the view asks less often.
const HELD_FRAMES: u32 = 4;

/// The first and the longest wait of a view the system goes on holding back, as a Wayland
/// compositor does one on a workspace nobody looks at, of which it tells no window.
const SLOW_FIRST: Duration = Duration::from_millis(16);
const SLOW_MOST: Duration = Duration::from_millis(250);

/// The draws in a row that may fail before a view waits for something new to draw.
const MISSES_MAX: u32 = 3;

/// What a view waits for before its host looks at it again: the next frame of its window, or a
/// time in whole milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    Frame,
    For(Duration),
}

/// When a view's host looks at it again. The view waits for one thing at a time, and for nothing
/// once its newest frame is drawn.
#[derive(Debug, Default)]
pub struct Pace {
    wait: Option<Wait>,
    held: u32,
    misses: u32,
}

impl Pace {
    /// What the view waits for now. Output: it, or none at rest.
    pub fn wait(&self) -> Option<Wait> {
        self.wait
    }

    /// Notes that a frame is owed and the system has not taken the last one. A view that waits
    /// already goes on so. Input: how long the system still has for the last one, when that can
    /// be known.
    pub fn held(&mut self, left: Option<Duration>) {
        if self.wait.is_none() {
            self.wait = Some(match left {
                Some(left) => Wait::For(whole(left)),
                None => self.hold(),
            });
        }
    }

    /// The next wait for a system that says nothing of when it takes a frame: frames at first,
    /// then times twice as long each, up to the longest. Output: it.
    fn hold(&mut self) -> Wait {
        let slow = self.held.checked_sub(HELD_FRAMES);
        self.held = self.held.saturating_add(1);
        slow.map_or(Wait::Frame, |times| {
            let wait = SLOW_FIRST.saturating_mul(2_u32.saturating_pow(times));
            Wait::For(wait.min(SLOW_MOST))
        })
    }

    /// Notes that the view came to owe a frame on its own, or came back on screen: its host looks
    /// at it on the next frame, however long it waited before.
    pub fn owed(&mut self) {
        *self = Pace {
            wait: Some(Wait::Frame),
            ..Pace::default()
        };
    }

    /// Notes a draw that failed with its frame still owed. It is tried again on the next frame,
    /// and the last of too many in a row leaves it until there is something new to draw.
    pub fn missed(&mut self) {
        self.misses += 1;
        if self.misses < MISSES_MAX {
            self.wait = Some(Wait::Frame);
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
    fn a_view_held_back_by_its_frame_callback_arms_one_tick() {
        let mut pace = Pace::default();
        assert_eq!(pace.wait(), None, "a view at rest waits for nothing");
        pace.held(None);
        assert_eq!(pace.wait(), Some(Wait::Frame));
        for _ in 0..100 {
            pace.held(None);
        }
        assert_eq!(pace.wait(), Some(Wait::Frame), "a flood arms no second one");
        pace.came();
        pace.held(None);
        assert_eq!(pace.wait(), Some(Wait::Frame), "it asks again");
        pace.rest();
        assert_eq!(pace.wait(), None, "the newest frame is drawn");
    }

    #[test]
    fn a_view_the_system_goes_on_holding_back_asks_ever_less_often() {
        let mut pace = Pace::default();
        let frames = HELD_FRAMES as usize;
        assert_eq!(waits(&mut pace, None, frames), vec![Wait::Frame; frames]);
        let slow = [ms(16), ms(32), ms(64), ms(128), ms(250), ms(250)];
        assert_eq!(waits(&mut pace, None, slow.len()), slow);
        pace.held = u32::MAX;
        assert_eq!(waits(&mut pace, None, 2), [ms(250), ms(250)]);

        pace.held(None);
        pace.owed();
        assert_eq!(pace.wait(), Some(Wait::Frame), "it is back on screen");
        pace.came();
        assert_eq!(waits(&mut pace, None, 1), [Wait::Frame]);
        waits(&mut pace, None, frames);
        pace.rest();
        assert_eq!(waits(&mut pace, None, 1), [Wait::Frame], "it drew since");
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
                assert_eq!(pace.wait(), Some(Wait::Frame));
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
}
