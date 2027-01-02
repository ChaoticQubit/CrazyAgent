use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use kernel_storage::private_files;
use serde::{Deserialize, Serialize};

use super::began::Was;
use crate::confined::Programs;
use crate::project_policy::LaunchPaths;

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
pub(super) type Left = (String, Programs);

/// The file, in the folder of the agents' records, that says where one may still run.
const FILE: &str = "terminals.unended";

/// Where a sandboxed project terminal, or something it started, may still run: the project,
/// none for any of them, the boot of this computer, empty when that could not be told, and what the
/// terminal was given, none when that was not kept.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct Place {
    project: Option<String>,
    boot: String,
    #[serde(default)]
    was: Option<Was>,
}

/// The sandboxed project terminals not known to have ended with everything they started, on
/// disk from before each starts until that is known, so that a host that starts again has
/// them too.
pub(super) struct Unended {
    folder: PathBuf,
    boot: String,
    /// The open terminals by id, each with the project's choices it was opened under.
    open: BTreeMap<String, (Place, LaunchPaths)>,
    /// Where one that is no longer open may still run.
    lost: Vec<Place>,
    /// The choices of each project whose [`Self::lost`] was asked of under them, for as long as
    /// they are its saved ones and nothing is lost that was opened under others.
    asked: BTreeMap<String, LaunchPaths>,
}

impl Unended {
    /// Reads what an earlier host left, all of which may still run in the boot it names. One
    /// that names none, or a file that cannot be read, which stands for every project, counts
    /// as of this boot, so the next start of the computer settles it. Inputs: the folder of
    /// the agents' records and this boot, none when it cannot be told.
    pub(super) fn read(folder: &Path, boot: Option<&str>) -> Self {
        let boot = boot.unwrap_or_default().to_owned();
        let found = match private_files::read(&folder.join(FILE)) {
            Ok(bytes) => serde_json::from_slice::<Vec<Place>>(&bytes).map_err(io::Error::from),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        };
        let found = found.unwrap_or_else(|error| {
            eprintln!("terminals_unended_unreadable {error}");
            vec![Place {
                project: None,
                boot: String::new(),
                was: None,
            }]
        });
        let lost = found
            .iter()
            .filter(|place| place.boot.is_empty() || boot.is_empty() || place.boot == boot)
            .map(|place| Place {
                boot: match place.boot.as_str() {
                    "" => boot.clone(),
                    named => named.to_owned(),
                },
                ..place.clone()
            })
            .collect();
        let unended = Self {
            folder: folder.to_path_buf(),
            boot,
            open: BTreeMap::new(),
            lost,
            asked: BTreeMap::new(),
        };
        if unended.lost != found {
            unended.saved_or_told();
        }
        unended
    }

    /// Keeps that a terminal of a project is about to start, on disk before it answers. Inputs: its
    /// id, the project, what it is given and the project's choices it is opened under. Output: done,
    /// or the disk error, with nothing kept.
    pub(super) fn begun(
        &mut self,
        id: &str,
        project: &str,
        was: Option<Was>,
        under: LaunchPaths,
    ) -> io::Result<()> {
        let place = Place {
            project: Some(project.to_owned()),
            boot: self.boot.clone(),
            was,
        };
        let before = self.open.insert(id.to_owned(), (place, under));
        assert!(before.is_none(), "a terminal's id is given once");
        self.save().inspect_err(|_| {
            self.open.remove(id);
        })
    }

    /// Keeps that a terminal is no longer open. Inputs: its id, one never kept changing
    /// nothing, and whether everything it started is known to have ended.
    pub(super) fn ended(&mut self, id: &str, whole: bool) {
        let Some((place, under)) = self.open.remove(id) else {
            return;
        };
        if !whole {
            self.asked.retain(|project, asked| {
                place.project.as_ref() != Some(project) || *asked == under
            });
            if !self.lost.contains(&place) {
                self.lost.push(place);
            }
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
        self.open.values().any(|(place, _)| of(place))
    }

    /// Keeps the choices a project has as what its closed terminals left is asked of. Inputs: the
    /// project and the choices, none when they cannot be told.
    pub(super) fn asks(&mut self, project: &str, now: Option<LaunchPaths>) {
        match now {
            Some(now) => self.asked.insert(project.to_owned(), now),
            None => self.asked.remove(project),
        };
    }

    /// The projects of which all that may remain was asked of under the choices they have now, and
    /// forgets when the others were. Input: what tells a project's choices, none when they cannot be
    /// told.
    pub(super) fn asked_under(
        &mut self,
        now: impl Fn(&str) -> Option<LaunchPaths>,
    ) -> BTreeSet<String> {
        self.asked
            .retain(|project, asked| now(project).as_ref() == Some(asked));
        self.asked.keys().cloned().collect()
    }

    /// Whether something a terminal of a project, or of any for none, started, and that no closing can
    /// reach any more, is not known to have ended.
    pub(super) fn may_remain(&self, project: Option<&str>) -> bool {
        self.lost.iter().any(|place| {
            project.is_none() || place.project.is_none() || place.project.as_deref() == project
        })
    }

    /// The projects where something that may remain can have more than a terminal gets now. Inputs:
    /// the host's state folder and what tells that of a project and of what its terminal was given.
    pub(super) fn wider(
        &self,
        state_root: &Path,
        more: impl Fn(&str, Option<&Was>) -> bool,
    ) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        for place in &self.lost {
            match &place.project {
                Some(project) if more(project, place.was.as_ref()) => {
                    found.insert(project.clone());
                }
                Some(_) => {}
                None => {
                    let listed = projects(state_root).unwrap_or_default();
                    let open = self.open.values();
                    let open = open.filter_map(|(place, _)| place.project.clone());
                    found.extend(listed.into_iter().chain(open));
                }
            }
        }
        found
    }

    /// The projects to ask of: those with something that may remain and no open terminal, which an
    /// ask would end. Inputs: the host's state folder and the project, none for every one. Output:
    /// them, or the error of projects that cannot be told.
    pub(super) fn unsettled(
        &self,
        state_root: &Path,
        project: Option<&str>,
    ) -> io::Result<Vec<String>> {
        let mut asked: BTreeSet<String> = match project {
            Some(project) => {
                let remains = self.may_remain(Some(project));
                remains.then(|| project.to_owned()).into_iter().collect()
            }
            None => {
                let named = self.lost.iter().filter_map(|place| place.project.clone());
                let mut asked: BTreeSet<String> = named.collect();
                if self.lost.iter().any(|place| place.project.is_none()) {
                    asked.extend(projects(state_root)?);
                }
                asked
            }
        };
        asked.retain(|project| !self.open(project));
        Ok(asked.into_iter().collect())
    }

    /// Keeps what was told of the projects [`Self::unsettled`] gave, with no terminal opened since.
    /// Inputs: the project it was asked for and the answer for each.
    ///
    /// # Errors
    ///
    /// Each project of which something still runs or cannot be told.
    pub(super) fn told(
        &mut self,
        project: Option<&str>,
        answers: impl IntoIterator<Item = (String, Result<(), Programs>)>,
    ) -> Result<(), Vec<Left>> {
        let before = self.lost.len();
        let mut left = Vec::new();
        for (asked, answer) in answers {
            assert!(!self.open(&asked), "an open terminal would be ended");
            match answer {
                Ok(()) => self
                    .lost
                    .retain(|place| place.project.as_deref() != Some(&asked)),
                Err(programs) => left.push((asked, programs)),
            }
        }
        if project.is_none() && left.is_empty() && self.open.is_empty() {
            self.lost.clear();
        }
        if self.lost.len() != before {
            self.saved_or_told();
        }
        left.is_empty().then_some(()).ok_or(left)
    }

    /// Saves everything held, and on a disk error leaves the last file, which holds more.
    fn saved_or_told(&self) {
        if let Err(error) = self.save() {
            eprintln!("terminals_unended_unwritten {error}");
        }
    }

    fn save(&self) -> io::Result<()> {
        let mut all: Vec<&Place> = Vec::new();
        let open = self.open.values().map(|(place, _)| place);
        for place in open.chain(&self.lost) {
            if !all.contains(&place) {
                all.push(place);
            }
        }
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

    /// Asks as the provider does, and answers each project with the given answer.
    fn settled(
        now: &mut Unended,
        root: &Path,
        project: Option<&str>,
        answer: impl Fn(&str) -> Result<(), Programs>,
    ) -> Result<Vec<String>, Vec<Left>> {
        let asked = now.unsettled(root, project).expect("the projects");
        let answers = asked.iter().map(|each| (each.clone(), answer(each)));
        now.told(project, answers).map(|()| asked.clone())
    }

    #[test]
    fn what_a_terminal_left_is_asked_of_each_time_until_it_ended() {
        let held = folder();
        let mut now = Unended::read(held.path(), Some("a"));
        for project in ["p1", "p2"] {
            now.begun(project, project, None, LaunchPaths::default())
                .expect("kept");
            now.ended(project, false);
        }
        let left = |project: &str, names: &[&str]| {
            let names = names.iter().map(|name| (*name).to_owned()).collect();
            (project.to_owned(), names)
        };
        let runs = |_: &str| Err(vec!["node (process 7)".to_owned()]);
        let (root, one) = (held.path(), Some("p1"));
        let node = ["node (process 7)"];
        assert_eq!(
            settled(&mut now, root, one, runs),
            Err(vec![left("p1", &node)])
        );
        let untold = settled(&mut now, root, one, |_| Err(Vec::new()));
        assert_eq!(untold, Err(vec![left("p1", &[])]));
        let none = settled(&mut now, root, Some("p3"), runs);
        assert_eq!(none, Ok(vec![]), "it had no terminal");
        let both = Err(vec![left("p1", &node), left("p2", &node)]);
        assert_eq!(settled(&mut now, root, None, runs), both);
        assert_eq!(
            settled(&mut now, root, one, |_| Ok(())),
            Ok(vec!["p1".into()])
        );
        assert_eq!(
            settled(&mut now, root, one, runs),
            Ok(vec![]),
            "it is settled"
        );
        assert!(!Unended::read(root, Some("a")).may_remain(Some("p1")));
        now.begun("open", "p2", None, LaunchPaths::default())
            .expect("kept");
        assert_eq!(
            settled(&mut now, root, None, runs),
            Ok(vec![]),
            "one is open"
        );
        assert!(now.may_remain(Some("p2")));
        now.ended("open", true);
        assert_eq!(
            settled(&mut now, root, None, |_| Ok(())),
            Ok(vec!["p2".into()])
        );
        assert!(!Unended::read(root, Some("a")).may_remain(None));
    }

    #[test]
    fn a_terminal_not_known_ended_remains_until_the_computer_starts_again() {
        let held = folder();
        let mut now = Unended::read(held.path(), Some("a"));
        now.begun("one", "p1", None, LaunchPaths::default())
            .expect("kept");
        now.begun("two", "p1", None, LaunchPaths::default())
            .expect("kept");
        assert!(!now.may_remain(Some("p1")), "both can still be closed");
        assert!(now.open("p1") && !now.open("p2"));
        now.ended("one", true);
        assert!(!now.may_remain(Some("p1")));
        assert!(Unended::read(held.path(), Some("a")).may_remain(Some("p1")));
        now.ended("two", false);
        assert!(now.may_remain(Some("p1")) && !now.open("p1"));
        assert!(Unended::read(held.path(), Some("b")).lost.is_empty());
        now.saved_or_told();
        assert!(!now.may_remain(Some("p2")));
        now.begun("three", "p1", None, LaunchPaths::default())
            .expect("kept");
        now.ended("three", true);
        assert!(
            now.may_remain(Some("p1")),
            "a later terminal settles nothing"
        );
        assert!(Unended::read(held.path(), None).may_remain(Some("p1")));
        assert!(Unended::read(held.path(), Some("a")).may_remain(Some("p1")));
        assert!(!Unended::read(held.path(), Some("b")).may_remain(Some("p1")));
    }

    #[test]
    fn a_boot_that_could_not_be_told_is_settled_by_the_next_start_of_the_computer() {
        let held = folder();
        let mut now = Unended::read(held.path(), None);
        now.begun("one", "p1", None, LaunchPaths::default())
            .expect("kept");
        assert!(Unended::read(held.path(), None).may_remain(Some("p1")));
        assert!(Unended::read(held.path(), Some("a")).may_remain(Some("p1")));
        assert!(!Unended::read(held.path(), Some("b")).may_remain(Some("p1")));
    }

    #[test]
    fn a_file_that_cannot_be_read_holds_every_project_until_the_computer_starts_again() {
        let held = folder();
        fs::write(held.path().join(FILE), "[{").expect("a file");
        assert!(Unended::read(held.path(), Some("a")).may_remain(Some("p1")));
        assert!(Unended::read(held.path(), Some("a")).may_remain(Some("p2")));
        assert!(!Unended::read(held.path(), Some("b")).may_remain(Some("p1")));
        fs::write(held.path().join(FILE), "[{").expect("a file");
        let mut now = Unended::read(held.path(), Some("a"));
        assert_eq!(
            settled(&mut now, held.path(), Some("p1"), |_| Ok(())),
            Ok(vec!["p1".into()])
        );
        assert!(
            now.may_remain(Some("p2")),
            "one answer tells of one project"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_file_that_cannot_be_read_is_settled_once_every_project_with_a_shells_folder_is() {
        let held = folder();
        let unread = || {
            fs::write(held.path().join(FILE), "[{").expect("a file");
            Unended::read(held.path(), Some("a"))
        };
        let root = held.path();
        assert_eq!(settled(&mut unread(), root, None, |_| Ok(())), Ok(vec![]));
        for project in ["p1", "p2"] {
            fs::create_dir_all(held.path().join("ide-shell").join(project)).expect("a folder");
        }
        let mut now = unread();
        let one = |project: &str| match project {
            "p1" => Ok(()),
            _ => Err(Vec::new()),
        };
        let left = vec![("p2".to_owned(), Vec::new())];
        assert_eq!(settled(&mut now, root, None, one), Err(left));
        assert!(now.may_remain(Some("p1")) && now.may_remain(Some("p2")));
        let all = Ok(vec!["p1".to_owned(), "p2".into()]);
        assert_eq!(settled(&mut now, root, None, |_| Ok(())), all);
        assert!(!now.may_remain(Some("p1")) && !now.may_remain(Some("p2")));
        assert!(Unended::read(held.path(), Some("a")).lost.is_empty());
    }

    #[test]
    fn what_a_terminal_was_given_is_kept_and_what_was_not_kept_counts_as_more() {
        let held = folder();
        let (wide, narrow) = (Was::shown(true), Was::shown(false));
        let mut now = Unended::read(held.path(), Some("a"));
        for (id, was) in [
            ("p1", Some(wide.clone())),
            ("p2", Some(narrow)),
            ("p3", None),
        ] {
            now.begun(id, id, was, LaunchPaths::default())
                .expect("kept");
            now.ended(id, false);
        }
        let again = Unended::read(held.path(), Some("a"));
        let more = again.wider(held.path(), |_, was| was.is_none_or(|was| *was == wide));
        assert_eq!(more, BTreeSet::from(["p1".into(), "p3".into()]));
    }

    #[test]
    fn what_was_asked_of_is_so_until_the_choices_change_or_more_is_lost_that_had_others() {
        let held = folder();
        let under = |access| {
            let policy = kernel_sandbox::policy::AgentPolicy {
                access,
                ..Default::default()
            };
            LaunchPaths::under(policy)
        };
        let less = under(kernel_sandbox::policy::AgentAccess::Sandboxed);
        let more = under(kernel_sandbox::policy::AgentAccess::OwnBranch);
        let mut now = Unended::read(held.path(), Some("a"));
        let one = BTreeSet::from(["p1".to_owned()]);
        let lose = |now: &mut Unended, whole: bool, under: &LaunchPaths| {
            now.begun("id", "p1", None, under.clone()).expect("kept");
            now.ended("id", whole);
        };
        lose(&mut now, false, &more);
        assert!(now.asked_under(|_| Some(less.clone())).is_empty());
        now.asks("p1", Some(less.clone()));
        lose(&mut now, false, &less);
        lose(&mut now, true, &more);
        assert_eq!(now.asked_under(|_| Some(less.clone())), one);
        lose(&mut now, false, &more);
        assert!(now.asked_under(|_| Some(less.clone())).is_empty());
        now.asks("p1", Some(less.clone()));
        assert!(now.asked_under(|_| Some(more.clone())).is_empty());
        assert!(now.asked_under(|_| Some(less.clone())).is_empty());
        for unread in [false, true] {
            now.asks("p1", Some(less.clone()));
            if unread {
                now.asks("p1", None);
            }
            assert!(now.asked_under(|_| None).is_empty());
        }
    }

    #[test]
    fn a_terminal_that_cannot_be_kept_is_not_begun() {
        let held = folder();
        let mut now = Unended::read(&held.path().join("gone"), Some("a"));
        now.begun("one", "p1", None, LaunchPaths::default())
            .expect_err("no folder");
        now.ended("one", false);
        assert!(!now.may_remain(Some("p1")));
    }
}
