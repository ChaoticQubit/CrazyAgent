//! Where an editor's own window was, kept in a small file for the next time it opens.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// The longest file that is read.
const BYTES_MAX: u64 = 1024;
/// The least side of a window that is kept.
const SIDE_MIN: f64 = 100.0;
/// The farthest a side or a place may be from zero.
const FAR: f64 = 100_000.0;

/// The place and size of a window, in points from the main screen's top left corner, and
/// whether it is in full screen, in which case they are those it had before.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    area: [f64; 4],
    full: bool,
}

/// How much of one area lies in another.
fn shared(one: [f64; 4], other: [f64; 4]) -> f64 {
    let along = |at: usize| {
        let end = (one[at] + one[at + 2]).min(other[at] + other[at + 2]);
        (end - one[at].max(other[at])).max(0.0)
    };
    along(0) * along(1)
}

/// Whether an area is one a window can have.
fn sound(area: [f64; 4]) -> bool {
    area.iter()
        .all(|side| side.is_finite() && side.abs() <= FAR)
        && area[2] >= SIDE_MIN
        && area[3] >= SIDE_MIN
}

impl Frame {
    /// Inputs: x, y, width and height, and whether the window is in full screen.
    pub fn new(area: [f64; 4], full: bool) -> Self {
        Self { area, full }
    }

    /// x, y, width and height.
    pub fn area(self) -> [f64; 4] {
        self.area
    }

    /// Whether the window is in full screen.
    pub fn full(self) -> bool {
        self.full
    }

    /// Whether a window can have this frame.
    pub fn is_sound(self) -> bool {
        sound(self.area)
    }

    /// This frame with the area it leaves full screen for. Input: the frame before.
    pub fn after(self, before: Option<Self>) -> Self {
        let area = match before {
            Some(before) if self.full => before.area,
            _ => self.area,
        };
        Self { area, ..self }
    }

    /// The nearest frame that is wholly on one screen: the one it covers most, or the first
    /// when its own screen is gone. Input: the screens, the main one first. Output: none
    /// without a screen or for a frame no window can have.
    pub fn within(self, screens: &[[f64; 4]]) -> Option<Self> {
        let mut screens = screens.iter().copied().filter(|screen| sound(*screen));
        let first = screens.next().filter(|_| self.is_sound())?;
        let screen = screens.fold(first, |best, next| {
            let more = shared(self.area, next) > shared(self.area, best);
            if more { next } else { best }
        });
        let side = |at: usize| {
            let long = self.area[at + 2].min(screen[at + 2]);
            let last = screen[at] + screen[at + 2] - long;
            (self.area[at].clamp(screen[at], last), long)
        };
        let ((x, width), (y, height)) = (side(0), side(1));
        let area = [x, y, width, height];
        assert!(sound(area), "a sound frame on a sound screen is sound");
        Some(Self { area, ..self })
    }

    /// Reads a kept frame. Input: its file. Output: none for a file that is not there or holds
    /// anything else.
    pub fn read(file: &Path) -> Option<Self> {
        let plain = fs::symlink_metadata(file).ok()?.is_file();
        let mut text = String::new();
        let found = plain.then(|| fs::File::open(file))?.ok()?;
        found.take(BYTES_MAX).read_to_string(&mut text).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Keeps the frame in a file only the owner reads, in place of an earlier one. Input: the
    /// file, whose folder must exist.
    ///
    /// # Errors
    ///
    /// The refusal of the file system.
    pub fn write(self, file: &Path) -> std::io::Result<()> {
        let next = file.with_extension("new");
        let _ = fs::remove_file(&next);
        let mut made = OpenOptions::new();
        let mut made = made.write(true).create_new(true).mode(0o600).open(&next)?;
        made.write_all(serde_json::to_string(&self)?.as_bytes())?;
        fs::rename(&next, file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: [f64; 4] = [0.0, 30.0, 1440.0, 870.0];
    const BESIDE: [f64; 4] = [1440.0, 0.0, 1920.0, 1080.0];

    fn on(area: [f64; 4], screens: &[[f64; 4]]) -> Option<[f64; 4]> {
        Frame::new(area, false).within(screens).map(Frame::area)
    }

    #[test]
    fn a_window_returns_to_where_it_was() {
        for area in [[100.0, 100.0, 800.0, 600.0], [1500.0, 40.0, 1800.0, 1000.0]] {
            assert_eq!(on(area, &[MAIN, BESIDE]), Some(area));
        }
    }

    #[test]
    fn a_window_whose_screen_is_gone_or_smaller_opens_wholly_on_one_that_is_there() {
        let beside = [1500.0, 40.0, 1800.0, 1000.0];
        assert_eq!(on(beside, &[MAIN]), Some([0.0, 30.0, 1440.0, 870.0]));
        assert_eq!(
            on([-900.0, -500.0, 700.0, 500.0], &[MAIN, BESIDE]),
            Some([0.0, 30.0, 700.0, 500.0])
        );
        assert_eq!(
            on([1300.0, 100.0, 700.0, 500.0], &[MAIN, BESIDE]),
            Some([1440.0, 100.0, 700.0, 500.0]),
            "the screen that holds most of it"
        );
    }

    #[test]
    fn no_screen_or_a_frame_that_makes_no_sense_gives_no_place() {
        assert_eq!(on([0.0, 0.0, 800.0, 600.0], &[]), None);
        for area in [
            [f64::NAN, 0.0, 800.0, 600.0],
            [0.0, f64::INFINITY, 800.0, 600.0],
            [0.0, 0.0, -800.0, 600.0],
            [0.0, 0.0, 800.0, 0.0],
            [1e9, 0.0, 800.0, 600.0],
        ] {
            assert_eq!(on(area, &[MAIN]), None, "{area:?}");
        }
    }

    #[test]
    fn full_screen_keeps_the_size_the_window_had_before() {
        let small = Frame::new([10.0, 40.0, 800.0, 600.0], false);
        let full = Frame::new(MAIN, true).after(Some(small));
        assert_eq!((full.area(), full.full()), (small.area(), true));
        assert_eq!(small.after(Some(full)), small);
        assert_eq!(Frame::new(MAIN, true).after(None).area(), MAIN);
    }

    #[test]
    fn a_frame_is_kept_in_a_file_and_anything_else_there_is_no_frame() {
        let held = tempfile::tempdir().unwrap();
        let file = held.path().join("window.json");
        assert_eq!(Frame::read(&file), None);
        for full in [false, true] {
            let frame = Frame::new([10.5, 40.0, 800.0, 600.0], full);
            frame.write(&file).unwrap();
            assert_eq!(Frame::read(&file), Some(frame));
        }
        assert_eq!(fs::read_dir(held.path()).unwrap().count(), 1);
        let long = " ".repeat(2000);
        for text in ["", "{}", r#"{"area":[1,2,3],"full":false}"#, &long] {
            fs::write(&file, text).unwrap();
            assert_eq!(Frame::read(&file), None, "{text}");
        }
        fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink("/dev/zero", &file).unwrap();
        assert_eq!(Frame::read(&file), None, "a link is not followed");
        assert!(
            Frame::new(MAIN, false)
                .write(&held.path().join("gone/window.json"))
                .is_err()
        );
    }
}
