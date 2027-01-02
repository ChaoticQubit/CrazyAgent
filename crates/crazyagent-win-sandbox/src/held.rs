//! The order one helper takes its locks in, and the place of a file's own lock.
use crate::plan::within;
use std::cell::Cell;
use std::rc::Rc;

/// What a helper holds of the locks all helpers of a user share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holds {
    Nothing,
    /// The turn: no other helper changes a list.
    Turn,
    /// One file or folder: no other helper changes its list, and none has the turn.
    File,
}

/// What one helper holds now. It takes the turn or one file's lock only when it holds neither, so no
/// two helpers ever wait for each other.
#[derive(Debug, Clone)]
pub struct Held(Rc<Cell<Holds>>);

impl Default for Held {
    fn default() -> Self {
        Self(Rc::new(Cell::new(Holds::Nothing)))
    }
}

impl Held {
    /// Notes that the turn or a file is about to be taken. Input: which. Output: the note, which
    /// ends when it is dropped.
    ///
    /// # Panics
    ///
    /// When the helper holds one of them already.
    pub fn takes(&self, what: Holds) -> Taken {
        assert_ne!(what, Holds::Nothing);
        assert_eq!(
            self.0.get(),
            Holds::Nothing,
            "a helper holds the turn or one file"
        );
        self.0.set(what);
        Taken(self.clone())
    }
}

/// The note that a helper holds the turn or a file, for as long as it is kept.
#[derive(Debug)]
pub struct Taken(Held);

impl Drop for Taken {
    fn drop(&mut self) {
        self.0.0.set(Holds::Nothing);
    }
}

impl Taken {
    /// Leave to write lists while the turn is held.
    ///
    /// # Panics
    ///
    /// When the turn is not what is held.
    pub fn in_turn(&self) -> Leave {
        self.leave(Holds::Turn)
    }

    /// Leave to write the list of the one file that is held, in a walk through what the helper's record names.
    /// Input: what the record names.
    ///
    /// # Panics
    ///
    /// When no file is held, or when the record names something and no walk was looked at
    /// ([`Declared::covers`]).
    pub fn as_declared(&self, declared: &Declared) -> Leave {
        assert!(
            declared.paths.is_empty() || declared.walked.get(),
            "a walk is looked at before a file in it is changed"
        );
        self.leave(Holds::File)
    }

    fn leave(&self, by: Holds) -> Leave {
        let leave = Leave(Some((self.0.clone(), by)));
        leave.stands();
        leave
    }
}

/// Leave to write access lists, which every write of one asks for. A helper has it while it holds the turn, in
/// which it notes what it writes on a guarded path, or one file below a path its record names as one that it
/// changes, so that others know the change for its own.
#[derive(Debug, Clone)]
pub struct Leave(Option<(Held, Holds)>);

impl Leave {
    /// Leave for a list that no start and no release compares with another one: of the places an administrator
    /// opens for every agent, and of the host's own files, which are in no other helper's hands yet.
    pub const fn apart() -> Self {
        Self(None)
    }

    /// Looks right before a write whether it may come.
    ///
    /// # Panics
    ///
    /// When the turn or the file this leave came with is given back.
    pub fn stands(&self) {
        if let Some((held, by)) = &self.0 {
            assert_eq!(held.0.get(), *by, "a list is written while it is held");
        }
    }
}

/// Paths below which a helper may change lists while another one has the turn: its record, as it is saved, names
/// each of them as one it clears or whose list what is below follows ([`crate::grants::Record::declares`]).
#[derive(Debug, Clone)]
pub struct Declared {
    paths: Vec<String>,
    /// Whether a walk was looked at ([`Self::covers`]).
    walked: Cell<bool>,
}

impl Declared {
    pub(crate) const fn new(paths: Vec<String>) -> Self {
        Self {
            paths,
            walked: Cell::new(false),
        }
    }

    /// Looks whether the record names a folder a helper is about to go through. Input: the folder.
    ///
    /// # Panics
    ///
    /// When the record does not name the folder nor one around it.
    pub fn names(&self, path: &str) {
        let named = self.paths.iter().any(|named| within(path, named));
        assert!(named, "the record names what is changed without the turn");
    }

    /// Looks whether all a walk goes through is named, which the files in it may be changed after
    /// ([`Taken::as_declared`]). Input: the folder it begins at.
    ///
    /// # Panics
    ///
    /// As [`Self::names`].
    pub fn covers(&self, path: &str) {
        self.names(path);
        self.walked.set(true);
    }
}

/// The place everybody passes on the way to the gate, so that one who wants it alone gets it next.
pub const DOOR: u64 = 0;
/// The place whoever has the turn holds alone and everybody who changes one file holds with others.
pub const GATE: u64 = 1;
const FIRST_FILE: u64 = 2;
const FILES: u64 = 1 << 62;

/// The place of one file's lock, the same for each of its names. Two files may share a place, which
/// makes one wait for the other and nothing else. Inputs: the file's volume and id. Output: a place
/// that is neither the door nor the gate.
pub fn place_of(volume: u64, id: [u8; 16]) -> u64 {
    const BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    let bytes = volume.to_le_bytes().into_iter().chain(id);
    let mixed = bytes.fold(BASIS, |mixed, byte| {
        (mixed ^ u64::from(byte)).wrapping_mul(PRIME)
    });
    let place = FIRST_FILE + mixed % FILES;
    assert!(place > GATE && GATE > DOOR);
    place
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// The lines of each source file before its rows, by the file's path below `src`.
    fn sources(folder: &Path, below: &str, all: &mut Vec<(String, String)>) {
        for item in std::fs::read_dir(folder).unwrap() {
            let item = item.unwrap();
            let name = format!("{below}{}", item.file_name().to_str().unwrap());
            if item.file_type().unwrap().is_dir() {
                sources(&item.path(), &format!("{name}/"), all);
            } else if name.ends_with(".rs") {
                let text = std::fs::read_to_string(item.path()).unwrap();
                let text = text.replace("\r\n", "\n");
                let code = text.split("\n#[cfg(test)]\nmod tests {").next().unwrap();
                all.push((name, code.to_owned()));
            }
        }
    }

    #[test]
    fn one_function_writes_access_lists() {
        let mut all = Vec::new();
        sources(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            "",
            &mut all,
        );
        all.sort();
        let having = |words: &str| -> Vec<(&str, usize)> {
            let times = all
                .iter()
                .map(|(name, code)| (name.as_str(), code.matches(words).count()));
            times.filter(|(_, times)| *times > 0).collect()
        };
        let list = ("win/list.rs", 1);
        assert_eq!(
            having("SetKernelObjectSecurity("),
            [("win/below.rs", 1), list]
        );
        assert_eq!(having("SetSecurityInfo("), [("win/private.rs", 1)]);
        assert_eq!(having("DACL_SECURITY_INFORMATION, to)"), [list]);
        for other in [
            "SetNamedSecurityInfo",
            "SetFileSecurity",
            "SetUserObjectSecurity",
        ] {
            assert_eq!(having(other), []);
        }
        let apart = ["win/below.rs", "win/places.rs", "win/private.rs"].map(|name| (name, 1));
        assert_eq!(having("Leave::apart()"), apart);
    }

    /// Whatever a row may ask of a helper, to fail or to wait, is built with `test-watch` only, and a release with
    /// that feature is no program: it does not build.
    #[test]
    fn what_rows_ask_of_a_helper_is_in_no_release() {
        const ASKED: &str = "CRAZYAGENT_TEST_";
        const ONLY: &str = "\n#[cfg(feature = \"test-watch\")]\n";
        const REFUSED: &str =
            "#[cfg(all(feature = \"test-watch\", not(debug_assertions)))]\ncompile_error!(";
        let crate_folder = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut all = Vec::new();
        sources(&crate_folder.join("src"), "", &mut all);
        let mut asked = 0;
        for (name, code) in &all {
            for (at, _) in code.match_indices(ASKED) {
                let before = &code[..at];
                let item = before.rfind(ONLY).map(|from| &before[from..]);
                let only = item.is_some_and(|item| !item.contains("\n}\n"));
                assert!(only, "{name}: {}", code[at..].lines().next().unwrap());
                asked += 1;
            }
        }
        assert!(asked >= 3, "{asked}");
        let root = all.iter().find(|(name, _)| name == "lib.rs").unwrap();
        assert!(root.1.contains(REFUSED));
        let workspace = crate_folder.join("../../Cargo.toml");
        let workspace = std::fs::read_to_string(workspace).unwrap();
        assert!(!workspace.contains("debug-assertions"));
    }

    #[test]
    fn the_turn_and_a_file_come_one_after_the_other() {
        let held = Held::default();
        for what in [Holds::Turn, Holds::File, Holds::File, Holds::Turn] {
            drop(held.takes(what));
        }
    }

    #[test]
    #[should_panic(expected = "a helper holds the turn or one file")]
    fn the_turn_is_never_taken_with_a_file_held() {
        let held = Held::default();
        let _file = held.takes(Holds::File);
        held.takes(Holds::Turn);
    }

    #[test]
    #[should_panic(expected = "a helper holds the turn or one file")]
    fn a_file_is_never_taken_with_the_turn_held() {
        let held = Held::default();
        let _turn = held.takes(Holds::Turn);
        held.takes(Holds::File);
    }

    #[test]
    fn leave_lasts_as_long_as_what_it_came_with() {
        let held = Held::default();
        let turn = held.takes(Holds::Turn);
        turn.in_turn().stands();
        drop(turn);
        let file = held.takes(Holds::File);
        file.as_declared(&Declared::new(Vec::new())).stands();
        Leave::apart().stands();
    }

    #[test]
    #[should_panic(expected = "a list is written while it is held")]
    fn nothing_is_written_after_the_turn() {
        let held = Held::default();
        let turn = held.takes(Holds::Turn);
        let leave = turn.in_turn();
        drop(turn);
        leave.stands();
    }

    #[test]
    #[should_panic(expected = "a list is written while it is held")]
    fn the_leave_of_a_turn_is_none_for_a_file() {
        let held = Held::default();
        let turn = held.takes(Holds::Turn);
        let leave = turn.in_turn();
        drop(turn);
        let _file = held.takes(Holds::File);
        leave.stands();
    }

    #[test]
    #[should_panic(expected = "a list is written while it is held")]
    fn one_file_is_not_the_turn() {
        Held::default().takes(Holds::File).in_turn();
    }

    #[test]
    #[should_panic(expected = "the record names what is changed without the turn")]
    fn a_walk_goes_only_where_the_record_says() {
        let declared = Declared::new(vec![r"C:\mira\shop\keys".into()]);
        declared.covers(r"C:\mira\shop\keys\old");
        declared.covers(r"C:\mira\shop");
    }

    #[test]
    #[should_panic(expected = "a walk is looked at before a file in it is changed")]
    fn no_file_is_changed_before_its_walk_is_looked_at() {
        let declared = Declared::new(vec![r"C:\mira\shop\keys".into()]);
        Held::default().takes(Holds::File).as_declared(&declared);
    }

    #[test]
    fn a_file_is_changed_in_a_walk_the_record_names() {
        let declared = Declared::new(vec![r"C:\mira\shop\keys".into()]);
        declared.covers(r"C:\mira\shop\keys\old");
        let held = Held::default();
        held.takes(Holds::File).as_declared(&declared);
        held.takes(Holds::File).as_declared(&declared);
    }

    /// What a helper declares is what its record says on the disk: nothing else is asked for it, and only the
    /// function that replaces the record sets it.
    #[test]
    fn only_a_saved_record_declares() {
        let code = include_str!("win/record.rs")
            .split("\n#[cfg(test)]\nmod tests {")
            .next();
        let code = code.unwrap();
        let times = |words: &str| code.matches(words).count();
        assert!(times(".declares(") > 0);
        assert_eq!(times(".declares("), times("self.saved.declares("));
        assert_eq!(times("self.saved = "), 1);
        let saves = code
            .split("fn save(")
            .nth(1)
            .unwrap()
            .split("\n    }\n")
            .next();
        assert!(saves.unwrap().contains("self.saved = "));
    }

    #[test]
    fn files_one_after_another_have_places_of_their_own() {
        let mut places: Vec<u64> = (0..20_000_u64)
            .map(|number| {
                let mut id = [0; 16];
                id[..8].copy_from_slice(&number.to_le_bytes());
                place_of(7, id)
            })
            .collect();
        assert_eq!(place_of(7, [0; 16]), places[0]);
        assert_ne!(place_of(8, [0; 16]), places[0]);
        places.sort_unstable();
        places.dedup();
        assert_eq!(places.len(), 20_000);
        assert!(places[0] > GATE);
    }
}
