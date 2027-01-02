use crate::held::{Held, Spelled};
use crate::later;
use crate::rules::{IGNORED, SPELLED, folded, folded_parts};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Component, Path, PathBuf};

/// The reference for [`folded`]: every name read letter by letter.
fn folded_before(name: &OsStr) -> String {
    let text = String::from_utf8_lossy(name.as_encoded_bytes());
    let ignored = |point: &char| {
        let point = u32::from(*point);
        IGNORED
            .iter()
            .any(|(first, last)| (*first..=*last).contains(&point))
    };
    let mut kept = String::with_capacity(text.len());
    for point in text.chars().filter(|point| !ignored(point)) {
        match SPELLED.iter().find(|(letter, _)| *letter == point) {
            Some((_, read)) => kept.push_str(read),
            None => kept.push(point.to_ascii_lowercase()),
        }
    }
    kept.truncate(kept.trim_end_matches(['.', ' ']).len());
    kept
}

/// The reference for [`folded_parts`].
fn parts_before(path: &Path) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    for (at, part) in path.components().enumerate() {
        match part {
            Component::RootDir if at == 0 => {}
            Component::Normal(name) if at > 0 => parts.push(folded_before(name)),
            _ => return None,
        }
    }
    path.is_absolute().then_some(parts)
}

/// The reference for [`later::below`].
fn below_before<'a>(folder: &Path, real: &'a Path) -> Option<Vec<&'a OsStr>> {
    let (above, parts) = (parts_before(folder)?, parts_before(real)?);
    let names = real.components().skip(1 + above.len());
    parts
        .starts_with(&above)
        .then(|| names.map(|name| name.as_os_str()).collect())
}

/// The reference for [`Held::holds`]: each held path spelled at each question.
fn holds_before(held: &Held, real: &Path) -> bool {
    let Some(path) = parts_before(real) else {
        return true;
    };
    let entry = |held: &PathBuf| parts_before(held).is_none_or(|held| held == path);
    let opened = |tree: &Path| {
        let mut openings = held.openings.iter();
        openings.any(|free| free.parent() == Some(tree) && real.starts_with(free))
    };
    let tree = |held: &PathBuf| {
        parts_before(held).is_none_or(|parts| path.starts_with(&parts)) && !opened(held)
    };
    let begun = || {
        held.begun.iter().any(|held| parts_before(held).is_none())
            || later::begun(held, |folder| below_before(folder, real))
    };
    held.entries.iter().any(entry) || held.trees.iter().any(tree) || begun()
}

/// The reference for [`Held::pins`].
fn pins_before(held: &Held, real: &Path) -> bool {
    let Some(path) = parts_before(real) else {
        return true;
    };
    let below = |held: &PathBuf| parts_before(held).is_none_or(|held| held.starts_with(&path));
    let above = |held: &PathBuf| below(held) && parts_before(held).as_ref() != Some(&path);
    holds_before(held, real)
        || held.entries.iter().chain(&held.trees).any(below)
        || later::shapes(held).any(above)
}

/// The reference for [`Held::stored`].
fn stored_before(held: &Held, real: &Path) -> bool {
    if held.stores.is_empty() {
        return false;
    }
    let Some(path) = parts_before(real) else {
        return true;
    };
    let store = |held: &PathBuf| parts_before(held).is_none_or(|held| path.starts_with(&held));
    held.stores.iter().any(store)
}

/// What names are put together from: letters in both cases, accents composed and decomposed, other
/// scripts, letters read as ASCII text, points a folder ignores, dots, spaces and bytes that are no
/// UTF-8.
const PIECES: [&[u8]; 30] = [
    b"a",
    b"A",
    b"git",
    b".GIT",
    b"Config",
    b"config",
    b"ss",
    b"K",
    b".",
    b"..",
    b" ",
    b"-_~\t\x01\x7f",
    "\u{e9}".as_bytes(),
    "e\u{301}".as_bytes(),
    "\u{c9}".as_bytes(),
    "\u{df}".as_bytes(),
    "\u{17f}".as_bytes(),
    "\u{212a}".as_bytes(),
    "\u{fb01}".as_bytes(),
    "\u{131}".as_bytes(),
    "\u{130}".as_bytes(),
    "\u{65e5}\u{672c}".as_bytes(),
    "\u{41f}\u{43f}".as_bytes(),
    "\u{200d}".as_bytes(),
    "\u{feff}".as_bytes(),
    "\u{1f600}".as_bytes(),
    b"\xff",
    b"\xc3",
    b"\xed\xa0\x80",
    &[b'X'; 300],
];

/// The same numbers in every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        let next = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d);
        self.0 = next.wrapping_add(0x1405_7b7e_f767_814f);
        usize::try_from(self.0 >> 33).unwrap() % sides
    }

    fn name(&mut self) -> Vec<u8> {
        let pieces = (0..1 + self.roll(3)).map(|_| PIECES[self.roll(PIECES.len())]);
        pieces.collect::<Vec<_>>().concat()
    }

    /// A path of up to four names, now and then a relative one, with an empty part or very deep.
    fn path(&mut self) -> PathBuf {
        let depth = if self.roll(200) == 0 {
            400
        } else {
            1 + self.roll(4)
        };
        let mut path = Vec::new();
        for at in 0..depth {
            match self.roll(40) {
                0 if at == 0 => {}
                1 => path.extend(b"//"),
                _ => path.push(b'/'),
            }
            path.extend(self.name());
        }
        PathBuf::from(OsString::from_vec(path))
    }

    /// A path near another one: itself, one above or below it, or spelled otherwise.
    fn near(&mut self, path: &Path) -> PathBuf {
        let mut bytes = path.as_os_str().as_bytes().to_vec();
        match self.roll(8) {
            0 => {}
            1 => return path.parent().unwrap_or(path).to_path_buf(),
            2 => bytes.extend([b"/".as_slice(), &self.name()].concat()),
            3 => bytes.make_ascii_uppercase(),
            4 => bytes.make_ascii_lowercase(),
            5 => bytes.extend(b". ."),
            6 => bytes.extend("\u{200b}".as_bytes()),
            _ => {
                let at = self.roll(bytes.len() + 1);
                let piece = PIECES[self.roll(PIECES.len())];
                bytes.splice(at..at, piece.iter().copied());
            }
        }
        PathBuf::from(OsString::from_vec(bytes))
    }

    fn paths(&mut self, most: usize) -> Vec<PathBuf> {
        (0..self.roll(most + 1)).map(|_| self.path()).collect()
    }

    /// Held places of every kind, an opening in some of the trees and a freed name under some of the
    /// beginnings.
    fn held(&mut self) -> Held {
        let (trees, begun) = (self.paths(2), self.paths(1));
        let mut within = |paths: &[PathBuf]| -> Vec<PathBuf> {
            let one = |path: &PathBuf| path.join(OsStr::from_bytes(&self.name()));
            paths.iter().map(one).collect()
        };
        Held {
            openings: within(&trees),
            freed: within(&begun),
            entries: self.paths(3),
            stores: self.paths(2),
            fixed: self.paths(1),
            fixed_in: self.paths(1),
            trees,
            begun,
        }
    }
}

/// Each name reads as the reference reads it, whether it is ASCII alone or not.
#[test]
fn a_name_is_spelled_as_it_was_letter_by_letter() {
    let mut dice = Dice(1);
    let mut ascii = 0;
    for _ in 0..50_000 {
        let name = OsString::from_vec(dice.name());
        assert_eq!(folded(&name), folded_before(&name), "{name:?}");
        ascii += usize::from(name.is_ascii());
    }
    assert!((5_000..45_000).contains(&ascii), "{ascii}");
    for byte in 0..=u8::MAX {
        for name in [vec![byte], vec![b'a', byte], vec![byte, b'a', b'.']] {
            let name = OsString::from_vec(name);
            assert_eq!(folded(&name), folded_before(&name), "{name:?}");
        }
    }
    assert_eq!(folded(OsStr::new("")), "");
}

/// Held paths spelled once answer every question as held paths spelled at each question do.
#[test]
fn held_paths_spelled_once_answer_as_when_spelled_at_each_question() {
    let mut dice = Dice(2);
    let mut said = [[0usize; 2]; 3];
    for _ in 0..3_000 {
        let held = dice.held();
        let spelled = Spelled::of(&held);
        let all = [&held.entries, &held.trees, &held.stores, &held.openings];
        let shapes = [&held.begun, &held.freed, &held.fixed, &held.fixed_in];
        let known: Vec<&PathBuf> = all.into_iter().chain(shapes).flatten().collect();
        for at in 0..12 {
            let path = match known.get(at % known.len().max(1)) {
                Some(known) if at < 11 => dice.near(known),
                _ => dice.path(),
            };
            assert_eq!(folded_parts(&path), parts_before(&path), "{path:?}");
            let now = [
                held.holds_as(&path, &spelled),
                held.pins_as(&path, &spelled),
                held.stored_as(&path, &spelled),
            ];
            let before = [
                holds_before(&held, &path),
                pins_before(&held, &path),
                stored_before(&held, &path),
            ];
            assert_eq!(now, before, "{path:?} in {held:?}");
            for (told, now) in said.iter_mut().zip(now) {
                told[usize::from(now)] += 1;
            }
        }
    }
    let often = said.iter().flatten().all(|times| *times > 1_000);
    assert!(often, "{said:?}");
}

/// The spelling of other held places answers no question, so no held path is passed over.
#[test]
fn a_spelling_that_lacks_a_held_path_answers_nothing() {
    let one = || vec![PathBuf::from("/h/one")];
    let none = Held::default;
    for held in [
        Held {
            entries: one(),
            ..none()
        },
        Held {
            trees: one(),
            ..none()
        },
        Held {
            stores: one(),
            ..none()
        },
        Held {
            begun: one(),
            ..none()
        },
        Held {
            fixed: one(),
            ..none()
        },
        Held {
            fixed_in: one(),
            ..none()
        },
    ] {
        let (path, other) = (Path::new("/h/two"), Spelled::of(&none()));
        for ask in [Held::holds_as, Held::pins_as, Held::stored_as] {
            let asked = catch_unwind(AssertUnwindSafe(|| ask(&held, path, &other)));
            assert!(asked.is_err(), "{held:?}");
            ask(&held, path, &Spelled::of(&held));
        }
    }
}
