use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::ControlFlow;

use kernel_storage::folder::{Below, folders_of};

/// The most lines the owner reads of what a discard does not keep, what one answer holds.
const LINES_MAX: usize = sdk::LIST_ITEMS_MAX;

/// The most entries of a copy that are looked at for repositories.
const LOOKED_AT_MAX: usize = 1_000_000;

const OF_A_LINK: &str = "a submodule's folder, whose files Git does not look at";
const OF_ITS_OWN: &str = "a Git repository of its own, with its commits and files";
const UNSEEN: &str = "too many files or folders too deep to look through for Git repositories";
const CLOSED: &str = "it could not be looked through for Git repositories";

/// The most bytes of a path a line shows, so that every line fits one answer.
const PATH_BYTES_MAX: usize = 1024;

/// A path as a line shows it. One that is too long ends in dots.
fn named(path: &[u8]) -> String {
    match path.get(..PATH_BYTES_MAX) {
        Some(start) if path.len() > PATH_BYTES_MAX => {
            format!("{}...", String::from_utf8_lossy(start))
        }
        _ => String::from_utf8_lossy(path).into_owned(),
    }
}

/// What is lost, that which stands for the most first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Of {
    Everything,
    Repository,
    Folder,
    File,
}

impl Of {
    fn many(self) -> &'static str {
        match self {
            Of::Everything => "kinds of files",
            Of::Repository => "Git repositories",
            Of::Folder => "folders",
            Of::File => "files",
        }
    }
}

/// One thing a discard does not keep, with why. The order is the one the owner reads them in.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in super::super) struct Loss {
    of: Of,
    path: Vec<u8>,
    why: &'static str,
}

/// Everything a discard does not keep.
pub(in super::super) type Lost = BTreeSet<Loss>;

impl Loss {
    fn new(of: Of, path: &[u8], why: &'static str) -> Self {
        let path = path.to_vec();
        Self { of, path, why }
    }

    /// All files of a kind. Inputs: the kind, in words, and why.
    pub(super) fn everything(what: &str, why: &'static str) -> Self {
        Self::new(Of::Everything, what.as_bytes(), why)
    }

    /// What is in a folder, or an unknown part of it. Inputs: its path and why.
    pub(super) fn folder(path: &[u8], why: &'static str) -> Self {
        Self::new(Of::Folder, &[path, b"/"].concat(), why)
    }

    /// The files in the folder of a link to another repository. Input: its path.
    pub(super) fn of_link(path: &[u8]) -> Self {
        Self::folder(path, OF_A_LINK)
    }

    /// What was not looked through for repositories.
    pub(super) fn unseen() -> Self {
        Self::everything("Other files in the agent's copy", UNSEEN)
    }

    /// One file. Inputs: its path and why.
    pub(super) fn file(path: &[u8], why: &'static str) -> Self {
        Self::new(Of::File, path, why)
    }

    fn line(&self) -> String {
        format!("{} ({})", named(&self.path), self.why)
    }

    /// The folder this is in, a slash at its end, empty at the top of the copy.
    fn parent(&self) -> &[u8] {
        let path = self.path.strip_suffix(b"/").unwrap_or(&self.path);
        let end = path.iter().rposition(|byte| *byte == b'/');
        end.map_or(&[], |at| &path[..=at])
    }

    /// The outermost folder this is in, as [`Loss::parent`] gives one.
    fn top(&self) -> &[u8] {
        let parent = self.parent();
        let end = parent.iter().position(|byte| *byte == b'/');
        end.map_or(&[], |at| &parent[..=at])
    }
}

/// How far apart things may be that one line counts together.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Within {
    Folder,
    TopFolder,
    Copy,
}

/// The lines of what is lost, with things of one kind lost for one reason counted together.
fn counted(lost: &Lost, within: Within) -> Vec<String> {
    let mut groups: BTreeMap<_, (usize, &Loss)> = BTreeMap::new();
    for loss in lost {
        let place = match (loss.of, within) {
            (Of::Everything, _) => &loss.path[..],
            (_, Within::Folder) => loss.parent(),
            (_, Within::TopFolder) => loss.top(),
            (_, Within::Copy) => &[],
        };
        let group = groups
            .entry((loss.of, place, loss.why))
            .or_insert((0, loss));
        group.0 += 1;
    }
    let mut lines = Vec::new();
    for ((of, place, why), (count, first)) in groups {
        let what = of.many();
        lines.push(match (count, within, place) {
            (1, ..) => first.line(),
            (_, Within::Copy, _) => format!("{count} {what} ({why})"),
            (_, _, b"") => format!("{count} {what} at the top of the agent's copy ({why})"),
            _ => {
                let place = named(place);
                format!("{count} {what} in {place} ({why})")
            }
        });
    }
    lines
}

/// The lines the owner reads of what is lost, what stands for the most first. Each thing has a
/// line of its own while one answer holds them. Else those of one folder, then of one outermost
/// folder, then of the whole copy are counted in one line for each reason, so none is left out.
pub(in super::super) fn told(lost: &Lost) -> Vec<String> {
    if lost.len() <= LINES_MAX {
        return lost.iter().map(Loss::line).collect();
    }
    let mut lines = Vec::new();
    for within in [Within::Folder, Within::TopFolder, Within::Copy] {
        lines = counted(lost, within);
        if lines.len() <= LINES_MAX {
            break;
        }
    }
    assert!(lines.len() <= LINES_MAX, "there are few kinds and reasons");
    lines
}

/// The Git repositories in a copy beside its own. Inputs: the copy, the paths git ignores in it,
/// sorted, a folder with a slash at its end, which are not looked into, and whether the time for
/// it is over. Output: each repository, and what could not be looked through.
pub(super) fn repositories(copy: &Below, ignored: &[Vec<u8>], over: impl Fn() -> bool) -> Lost {
    let mut lost = Lost::new();
    let mut left = LOOKED_AT_MAX;
    let walked = copy.walk::<()>(&mut left, &over, |folder, entries| {
        let Ok(entries) = entries else {
            lost.insert(Loss::folder(folder, CLOSED));
            return ControlFlow::Continue(Vec::new());
        };
        let own = |(name, _): &(Vec<u8>, bool)| name.eq_ignore_ascii_case(b".git");
        if !folder.is_empty() && entries.iter().any(own) {
            let path = [folder, b"/"].concat();
            lost.insert(Loss::new(Of::Repository, &path, OF_ITS_OWN));
            return ControlFlow::Continue(Vec::new());
        }
        let looked_into = |(name, is_folder): &&(Vec<u8>, bool)| {
            if !is_folder || (folder.is_empty() && name.eq_ignore_ascii_case(b".git")) {
                return false;
            }
            let listed = match folder.is_empty() {
                true => [&name[..], b"/"].concat(),
                false => [folder, b"/", name, b"/"].concat(),
            };
            ignored.binary_search(&listed).is_err()
        };
        let into = entries.iter().filter(looked_into);
        ControlFlow::Continue(into.map(|(name, _)| name.clone()).collect())
    });
    if walked != ControlFlow::Continue(true) {
        lost.insert(Loss::unseen());
    }
    lost
}

/// Whether all files of a kind are lost, for whatever reason. Inputs: what is lost and the kind, in
/// words.
pub(super) fn of_everything(lost: &Lost, what: &str) -> bool {
    lost.iter()
        .any(|loss| loss.of == Of::Everything && loss.path == what.as_bytes())
}

/// The files and folders that are lost, to be asked for many paths.
pub(super) struct Known<'a> {
    files: HashSet<&'a [u8]>,
    folders: HashSet<&'a [u8]>,
}

impl<'a> Known<'a> {
    pub(super) fn of(lost: &'a Lost) -> Self {
        let paths = |of: Of| lost.iter().filter(move |loss| loss.of == of);
        let folder = |loss: &'a Loss| loss.path.strip_suffix(b"/");
        Self {
            files: paths(Of::File).map(|loss| &loss.path[..]).collect(),
            folders: paths(Of::Folder).filter_map(folder).collect(),
        }
    }

    /// Whether a file is lost by itself or with a folder it is in. Input: its path.
    pub(super) fn holds(&self, path: &[u8]) -> bool {
        self.files.contains(path) || folders_of(path).any(|folder| self.folders.contains(folder))
    }
}

/// Adds what is lost, without what is in a folder that is lost already.
pub(super) fn add(lost: &mut Lost, more: impl Iterator<Item = Loss>) {
    let folders = lost.iter().filter(|loss| loss.of == Of::Folder);
    let folders: BTreeSet<Vec<u8>> = folders
        .filter_map(|loss| loss.path.strip_suffix(b"/").map(<[u8]>::to_vec))
        .collect();
    let covered = |loss: &Loss| folders_of(&loss.path).any(|folder| folders.contains(folder));
    lost.extend(more.filter(|loss| !covered(loss)));
}

#[cfg(test)]
mod tests {
    use super::*;

    const LARGE: &str = "larger than 512 MB";

    /// Files of numbered folders, each folder with some of them.
    fn files(folders: usize, each: usize, folder: impl Fn(usize) -> String) -> Lost {
        let paths = (0..folders).flat_map(|at| {
            let folder = folder(at);
            (0..each).map(move |file| format!("{folder}{file}.bin"))
        });
        paths
            .map(|path| Loss::file(path.as_bytes(), LARGE))
            .collect()
    }

    #[test]
    fn everything_lost_has_a_line_or_is_counted_in_one() {
        let one = files(1, 64, |_| String::new());
        assert_eq!(told(&one).len(), 64);
        assert_eq!(told(&one)[0], "0.bin (larger than 512 MB)");
        let top = files(1, 65, |_| String::new());
        let line = "65 files at the top of the agent's copy (larger than 512 MB)";
        assert_eq!(told(&top), [line]);
        let inside = files(100, 2, |at| format!("a/{at}/"));
        assert_eq!(told(&inside), ["200 files in a/ (larger than 512 MB)"]);
        let mut apart = files(100, 2, |at| format!("{at}/"));
        apart.insert(Loss::folder(b"logs", UNSEEN));
        apart.insert(Loss::everything("Every change", LARGE));
        assert_eq!(
            told(&apart),
            [
                "Every change (larger than 512 MB)",
                "logs/ (too many files or folders too deep to look through for Git repositories)",
                "200 files (larger than 512 MB)",
            ]
        );
    }

    #[test]
    fn a_path_of_any_length_fits_a_line() {
        let long = Loss::file(&[b'x'; 40_000], LARGE);
        let lines = told(&Lost::from([long]));
        assert!(lines[0].ends_with("x... (larger than 512 MB)"), "{lines:?}");
        assert!(lines[0].len() < 1_100);
    }

    #[test]
    fn a_file_in_a_folder_that_is_lost_is_not_told_apart() {
        let mut lost = Lost::from([Loss::folder(b"logs", LARGE)]);
        let more = [&b"logs/deep/one"[..], b"logs.txt"];
        add(
            &mut lost,
            more.map(|path| Loss::file(path, LARGE)).into_iter(),
        );
        let lines = [
            "logs/ (larger than 512 MB)",
            "logs.txt (larger than 512 MB)",
        ];
        assert_eq!(told(&lost), lines);
    }
}
