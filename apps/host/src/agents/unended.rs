use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use kernel_storage::private_files;
use serde::{Deserialize, Serialize};

#[cfg(target_os = "macos")]
const ASK_TIME: std::time::Duration = std::time::Duration::from_secs(2);

/// Ends what still runs in the sandbox of a project's terminals, none of which may be open. Inputs:
/// the host's state folder and the project.
///
/// # Errors
///
/// The name and number of each program that still runs, or none when it cannot be told at this
/// moment whether one does.
#[cfg(target_os = "macos")]
pub(super) fn end_left(state_root: &Path, project: &str) -> Result<(), Vec<String>> {
    let home =
        kernel_sandbox::ide_shell::confined_home(state_root, project).ok_or_else(Vec::new)?;
    private_files::make_folder(&home).map_err(|_| Vec::new())?;
    crazyagent_macos_fs::end_boxed(&home, ASK_TIME)
}

/// Where no project has a terminal, nothing tells of one that ended.
#[cfg(not(target_os = "macos"))]
pub(super) fn end_left(_: &Path, _: &str) -> Result<(), Vec<String>> {
    Err(Vec::new())
}

/// Every project that may have had a sandboxed terminal. Input: the host's state folder. Output:
/// them, or the error of a folder that cannot be read.
fn projects(state_root: &Path) -> io::Result<Vec<String>> {
    #[cfg(target_os = "macos")]
    return kernel_sandbox::ide_shell::projects(state_root);
    #[cfg(not(target_os = "macos"))]
    Err(io::Error::other(state_root.display().to_string()))
}

/// A project and the programs its closed terminals left running, by name and number, none where
/// that cannot be told.
pub(super) type Left = (String, Vec<String>);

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
        let lost = found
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
        self.opens(Some(project))
    }

    /// [`Self::open`] for a project, or for any of them for none.
    pub(super) fn opens(&self, project: Option<&str>) -> bool {
        let of = |place: &Place| project.is_none() || place.project.as_deref() == project;
        self.open.values().any(of)
    }

    /// Whether something a terminal of a project started, and that no closing can reach any
    /// more, is not known to have ended.
    fn may_remain(&self, project: &str) -> bool {
        self.lost.iter().any(|place| {
            place
                .project
                .as_deref()
                .is_none_or(|named| named == project)
        })
    }

    /// Asks whether something the closed terminals of a project started still runs, and ends it. It
    /// asks nothing of a project whose terminals are all known to have ended. Inputs: the project,
    /// which has no open terminal, since asking would end it, and what asks, as [`end_left`].
    ///
    /// # Errors
    ///
    /// What still runs or cannot be told of.
    pub(super) fn settled(
        &mut self,
        project: &str,
        ask: impl Fn(&str) -> Result<(), Vec<String>>,
    ) -> Result<(), Left> {
        if !self.may_remain(project) {
            return Ok(());
        }
        assert!(!self.open(project), "an open terminal would be ended");
        ask(project).map_err(|left| (project.to_owned(), left))?;
        let before = self.lost.len();
        self.lost
            .retain(|place| place.project.as_deref() != Some(project));
        if self.lost.len() != before {
            self.saved_or_told();
        }
        Ok(())
    }

    /// [`Self::settled`] for every project, none of which has an open terminal. Inputs: the host's
    /// state folder and what asks.
    ///
    /// # Errors
    ///
    /// Each project of which something still runs or cannot be told, none where the projects
    /// cannot be told.
    pub(super) fn all_settled(
        &mut self,
        state_root: &Path,
        ask: impl Fn(&str) -> Result<(), Vec<String>>,
    ) -> Result<(), Vec<Left>> {
        let named = self.lost.iter().filter_map(|place| place.project.clone());
        let mut asked: BTreeSet<String> = named.collect();
        let unnamed = self.lost.iter().any(|place| place.project.is_none());
        if unnamed {
            asked.extend(projects(state_root).map_err(|_| Vec::new())?);
        }
        let settled = asked.iter().map(|project| self.settled(project, &ask));
        let left: Vec<Left> = settled.filter_map(Result::err).collect();
        if !left.is_empty() {
            return Err(left);
        }
        if unnamed {
            self.lost.clear();
            self.saved_or_told();
        }
        assert!(self.lost.is_empty(), "every project was asked of");
        Ok(())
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
    fn what_a_terminal_left_is_asked_of_each_time_until_it_ended() {
        let held = folder();
        let mut now = Unended::read(held.path(), Some("a"));
        for project in ["p1", "p2"] {
            now.begun(project, project).expect("kept");
            now.ended(project, false);
        }
        let asked = std::cell::RefCell::new(Vec::new());
        let ask = |answer: Result<(), Vec<String>>| {
            let asked = &asked;
            move |project: &str| {
                asked.borrow_mut().push(project.to_owned());
                answer.clone()
            }
        };
        let left = |project: &str, names: &[&str]| {
            let names = names.iter().map(|name| (*name).to_owned()).collect();
            (project.to_owned(), names)
        };
        let runs = ask(Err(vec!["node (process 7)".into()]));
        assert_eq!(
            now.settled("p1", &runs),
            Err(left("p1", &["node (process 7)"]))
        );
        assert_eq!(
            now.settled("p1", ask(Err(Vec::new()))),
            Err(left("p1", &[]))
        );
        assert_eq!(now.settled("p3", &runs), Ok(()), "it had no terminal");
        assert_eq!(asked.take(), ["p1", "p1"]);
        let both = Err(vec![
            left("p1", &["node (process 7)"]),
            left("p2", &["node (process 7)"]),
        ]);
        assert_eq!(now.all_settled(held.path(), &runs), both);
        assert_eq!(now.settled("p1", ask(Ok(()))), Ok(()));
        asked.take();
        assert_eq!(now.settled("p1", &runs), Ok(()), "it is settled");
        assert!(!Unended::read(held.path(), Some("a")).may_remain("p1"));
        assert_eq!(asked.take(), Vec::<String>::new());
        assert_eq!(now.all_settled(held.path(), ask(Ok(()))), Ok(()));
        assert_eq!(asked.take(), ["p2"]);
        assert!(!Unended::read(held.path(), Some("a")).may_remain("p2"));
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
        assert!(Unended::read(held.path(), Some("b")).lost.is_empty());
        now.saved_or_told();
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
        assert!(!Unended::read(held.path(), Some("b")).may_remain("p1"));
        fs::write(held.path().join(FILE), "[{").expect("a file");
        let mut now = Unended::read(held.path(), Some("a"));
        assert_eq!(now.settled("p1", |_| Ok(())), Ok(()));
        assert!(now.may_remain("p2"), "one answer tells of one project");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_file_that_cannot_be_read_is_settled_once_every_project_with_a_shells_folder_is() {
        let held = folder();
        let unread = || {
            fs::write(held.path().join(FILE), "[{").expect("a file");
            Unended::read(held.path(), Some("a"))
        };
        assert_eq!(unread().all_settled(held.path(), |_| Ok(())), Ok(()));
        for project in ["p1", "p2"] {
            fs::create_dir_all(held.path().join("ide-shell").join(project)).expect("a folder");
        }
        let mut now = unread();
        let one = |project: &str| match project {
            "p1" => Ok(()),
            _ => Err(Vec::new()),
        };
        let left = vec![("p2".to_owned(), Vec::new())];
        assert_eq!(now.all_settled(held.path(), one), Err(left));
        assert!(now.may_remain("p1") && now.may_remain("p2"));
        assert_eq!(now.all_settled(held.path(), |_| Ok(())), Ok(()));
        assert!(!now.may_remain("p1") && !now.may_remain("p2"));
        assert!(Unended::read(held.path(), Some("a")).lost.is_empty());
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
