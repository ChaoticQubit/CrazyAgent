use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use kernel_storage::private_files;
use serde::{Deserialize, Serialize};

/// The file, in the folder of the agents' records, that says where one may still run.
const FILE: &str = "terminals.unended";

/// Where a sandboxed project terminal, or something it started, may still run: the project,
/// none for any of them, and the boot of this computer, empty when that could not be told.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
struct Place {
    project: Option<String>,
    boot: String,
}

/// The sandboxed project terminals not known to have ended with everything they started, on
/// disk from before each starts until that is known, so that a host that starts again has
/// them too.
pub(super) struct Unended {
    folder: PathBuf,
    boot: String,
    /// The open terminals by id.
    open: BTreeMap<String, Place>,
    /// Where one that is no longer open may still run.
    lost: BTreeSet<Place>,
    /// Those of them that an earlier host left, whose terminals no list names any more.
    earlier: BTreeSet<Place>,
}

/// Whether one of some places is of a project, or of any for none. A place that names no project
/// is of every one.
fn names(places: &BTreeSet<Place>, project: Option<&str>) -> bool {
    let of = |place: &Place| {
        let both = place.project.as_deref().zip(project);
        both.is_none_or(|(named, asked)| named == asked)
    };
    places.iter().any(of)
}

impl Unended {
    /// Reads what an earlier host left, all of which may still run in the boot it names. One
    /// that names none, or a file that cannot be read, which stands for every project, counts
    /// as of this boot, so the next start of the computer settles it. Inputs: the folder of
    /// the agents' records and this boot, none when it cannot be told.
    pub(super) fn read(folder: &Path, boot: Option<&str>) -> Self {
        let boot = boot.unwrap_or_default().to_owned();
        let found = match private_files::read(&folder.join(FILE)) {
            Ok(bytes) => serde_json::from_slice::<BTreeSet<Place>>(&bytes).map_err(io::Error::from),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(BTreeSet::new()),
            Err(error) => Err(error),
        };
        let found = found.unwrap_or_else(|error| {
            eprintln!("terminals_unended_unreadable {error}");
            BTreeSet::from([Place {
                project: None,
                boot: String::new(),
            }])
        });
        let lost: BTreeSet<Place> = found
            .iter()
            .filter(|place| place.boot.is_empty() || boot.is_empty() || place.boot == boot)
            .map(|place| Place {
                project: place.project.clone(),
                boot: match place.boot.as_str() {
                    "" => boot.clone(),
                    named => named.to_owned(),
                },
            })
            .collect();
        let unended = Self {
            folder: folder.to_path_buf(),
            boot,
            open: BTreeMap::new(),
            earlier: lost.clone(),
            lost,
        };
        if unended.lost != found {
            unended.saved_or_told();
        }
        unended
    }

    /// Keeps that a terminal of a project is about to start, on disk before it answers.
    /// Output: done, or the disk error, with nothing kept.
    pub(super) fn begun(&mut self, id: &str, project: &str) -> io::Result<()> {
        let place = Place {
            project: Some(project.to_owned()),
            boot: self.boot.clone(),
        };
        let before = self.open.insert(id.to_owned(), place);
        assert!(before.is_none(), "a terminal's id is given once");
        self.save().inspect_err(|_| {
            self.open.remove(id);
        })
    }

    /// Keeps that a terminal is no longer open. Inputs: its id, one never kept changing
    /// nothing, and whether everything it started is known to have ended.
    pub(super) fn ended(&mut self, id: &str, whole: bool) {
        let Some(place) = self.open.remove(id) else {
            return;
        };
        if !whole {
            self.lost.insert(place);
        }
        self.saved_or_told();
    }

    /// Whether a terminal of a project is open and not seen to end.
    pub(super) fn open(&self, project: &str) -> bool {
        self.open
            .values()
            .any(|place| place.project.as_deref() == Some(project))
    }

    /// Whether something a terminal of a project started, and that no closing can reach any
    /// more, may still run.
    pub(super) fn may_remain(&self, project: &str) -> bool {
        names(&self.lost, Some(project))
    }

    /// [`Self::may_remain`] for what an earlier host's terminals started. Input: the project, none
    /// for any.
    pub(super) fn earlier_may_remain(&self, project: Option<&str>) -> bool {
        names(&self.earlier, project)
    }

    /// Saves everything held, and on a disk error leaves the last file, which holds more.
    fn saved_or_told(&self) {
        if let Err(error) = self.save() {
            eprintln!("terminals_unended_unwritten {error}");
        }
    }

    fn save(&self) -> io::Result<()> {
        let all: BTreeSet<&Place> = self.open.values().chain(&self.lost).collect();
        let next = self.folder.join(format!("{FILE}.next"));
        private_files::replace(&self.folder.join(FILE), &next, |file| {
            file.write_all(&serde_json::to_vec(&all)?)
        })?;
        private_files::sync_folder(&self.folder)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn folder() -> tempfile::TempDir {
        tempfile::tempdir().expect("a folder")
    }

    #[test]
    fn a_terminal_not_known_ended_remains_until_the_computer_starts_again() {
        let held = folder();
        let mut now = Unended::read(held.path(), Some("a"));
        now.begun("one", "p1").expect("kept");
        now.begun("two", "p1").expect("kept");
        assert!(!now.may_remain("p1"), "both can still be closed");
        assert!(now.open("p1") && !now.open("p2"));
        now.ended("one", true);
        assert!(!now.may_remain("p1"));
        assert!(Unended::read(held.path(), Some("a")).may_remain("p1"));
        now.ended("two", false);
        assert!(now.may_remain("p1") && !now.open("p1"));
        assert!(!now.earlier_may_remain(Some("p1")) && !now.earlier_may_remain(None));
        let again = Unended::read(held.path(), Some("a"));
        assert!(again.earlier_may_remain(Some("p1")) && again.earlier_may_remain(None));
        assert!(!again.earlier_may_remain(Some("p2")));
        assert!(!now.may_remain("p2"));
        now.begun("three", "p1").expect("kept");
        now.ended("three", true);
        assert!(now.may_remain("p1"), "a later terminal settles nothing");
        assert!(Unended::read(held.path(), None).may_remain("p1"));
        assert!(Unended::read(held.path(), Some("a")).may_remain("p1"));
        assert!(!Unended::read(held.path(), Some("b")).may_remain("p1"));
    }

    #[test]
    fn a_boot_that_could_not_be_told_is_settled_by_the_next_start_of_the_computer() {
        let held = folder();
        let mut now = Unended::read(held.path(), None);
        now.begun("one", "p1").expect("kept");
        assert!(Unended::read(held.path(), None).may_remain("p1"));
        assert!(Unended::read(held.path(), Some("a")).may_remain("p1"));
        assert!(!Unended::read(held.path(), Some("b")).may_remain("p1"));
    }

    #[test]
    fn a_file_that_cannot_be_read_holds_every_project_until_the_computer_starts_again() {
        let held = folder();
        fs::write(held.path().join(FILE), "[{").expect("a file");
        assert!(Unended::read(held.path(), Some("a")).may_remain("p1"));
        assert!(Unended::read(held.path(), Some("a")).may_remain("p2"));
        assert!(Unended::read(held.path(), Some("a")).earlier_may_remain(Some("p2")));
        assert!(!Unended::read(held.path(), Some("b")).may_remain("p1"));
    }

    #[test]
    fn a_terminal_that_cannot_be_kept_is_not_begun() {
        let held = folder();
        let mut now = Unended::read(&held.path().join("gone"), Some("a"));
        now.begun("one", "p1").expect_err("no folder");
        now.ended("one", false);
        assert!(!now.may_remain("p1"));
    }
}
