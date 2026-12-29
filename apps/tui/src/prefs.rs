//! The choices this terminal app keeps for itself: its colours and Shift-Enter.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crossterm::event::{
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use serde_json::{Value, json};

use crate::theme::Colors;

/// What the owner chose for the terminal app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prefs {
    pub colors: Colors,
    /// Whether the terminal is asked to report Shift-Enter as a key of its own.
    pub shift_enter: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            colors: Colors::FollowSystem,
            shift_enter: true,
        }
    }
}

/// The file that keeps the choices. Input: the host's state folder. Output: the path.
pub fn path(state_root: &Path) -> PathBuf {
    state_root.join("terminal.json")
}

/// The most bytes of the file that are read.
const FILE_BYTES_MAX: u64 = 1_024;

const COLOR_WORDS: [(Colors, &str); 4] = [
    (Colors::FollowSystem, "system"),
    (Colors::Dark, "dark"),
    (Colors::Light, "light"),
    (Colors::Terminal, "terminal"),
];

fn read(path: &Path) -> Option<Value> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > FILE_BYTES_MAX {
        return None;
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// The kept choices. Input: the file. Output: the choices, the default for each one the
/// file does not name and for a file that cannot be read.
pub fn load(path: &Path) -> Prefs {
    let kept = read(path).unwrap_or_default();
    let unset = Prefs::default();
    let colors = COLOR_WORDS
        .iter()
        .find(|(_, word)| kept["colors"] == *word)
        .map_or(unset.colors, |(colors, _)| *colors);
    Prefs {
        colors,
        shift_enter: kept["shift_enter"].as_bool().unwrap_or(unset.shift_enter),
    }
}

/// Keeps the choices in a file only this user can read, replaced in one step.
///
/// # Errors
///
/// The file system's refusal.
pub fn save(path: &Path, prefs: Prefs) -> io::Result<()> {
    let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut folders = std::fs::DirBuilder::new();
    folders.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut folders, 0o700);
    folders.create(folder)?;
    let word = COLOR_WORDS
        .iter()
        .find(|(colors, _)| *colors == prefs.colors)
        .map_or("system", |(_, word)| word);
    let text = json!({ "colors": word, "shift_enter": prefs.shift_enter }).to_string();
    let next = path.with_extension(format!("{}.new", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options
        .open(&next)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .and_then(|()| std::fs::rename(&next, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&next);
    }
    written
}

/// The terminal's report of Shift-Enter as a key of its own, asked for while it is wanted
/// and given back when this value is dropped.
pub struct ShiftEnter<W: Write> {
    out: W,
    asked: bool,
}

impl<W: Write> ShiftEnter<W> {
    /// Nothing asked yet. Input: the terminal.
    pub fn new(out: W) -> Self {
        Self { out, asked: false }
    }

    /// Asks the terminal for the report or gives it back. Input: whether it is wanted.
    pub fn want(&mut self, wanted: bool) {
        if wanted == self.asked {
            return;
        }
        let sent = if wanted {
            let flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES;
            crossterm::execute!(self.out, PushKeyboardEnhancementFlags(flags))
        } else {
            crossterm::execute!(self.out, PopKeyboardEnhancementFlags)
        };
        if sent.is_ok() {
            self.asked = wanted;
        }
    }
}

impl<W: Write> Drop for ShiftEnter<W> {
    fn drop(&mut self) {
        self.want(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_choices_come_back_from_a_file_of_this_user_alone() {
        let folder = tempfile::tempdir().unwrap();
        let file = path(&folder.path().join("host"));
        assert_eq!(load(&file), Prefs::default());
        let chosen = Prefs {
            colors: Colors::Light,
            shift_enter: false,
        };
        save(&file, chosen).unwrap();
        save(&file, chosen).unwrap();
        assert_eq!(load(&file), chosen);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let beside = std::fs::read_dir(file.parent().unwrap()).unwrap().count();
        assert_eq!(beside, 1);
    }

    #[test]
    fn a_file_that_cannot_be_read_means_the_default() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("terminal.json");
        for text in [
            "not json".to_owned(),
            "[1]".to_owned(),
            format!("{{\"colors\":\"light\"}}{}", " ".repeat(4_096)),
        ] {
            std::fs::write(&file, &text).unwrap();
            assert_eq!(load(&file), Prefs::default(), "{text}");
        }
        std::fs::write(&file, r#"{"colors":"sideways","shift_enter":false}"#).unwrap();
        let kept = load(&file);
        assert_eq!(kept.colors, Colors::FollowSystem);
        assert!(!kept.shift_enter);
    }

    #[cfg(unix)]
    #[test]
    fn shift_enter_is_asked_for_once_and_given_back_at_the_end() {
        let mut sent = Vec::new();
        {
            let mut report = ShiftEnter::new(&mut sent);
            report.want(false);
            report.want(true);
            report.want(true);
        }
        assert_eq!(String::from_utf8(sent).unwrap(), "\u{1b}[>1u\u{1b}[<1u");
    }
}
