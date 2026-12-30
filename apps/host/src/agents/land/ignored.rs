use std::io;
use std::path::PathBuf;

use landing::Verb;

use super::super::activity::{self, Told};
use super::super::git::Git;
use super::super::records::Record;
use super::super::{AgentCaps, Held, now_ms};
use super::below::{Below, Stood, folders_of};
use super::steps::at;

/// The refusal when a copy's ignored files could not be set aside.
const NOT_KEPT: &str = "agents_ignored_files_not_kept";

/// The folders that tools make again, which are not kept when git ignores them whole.
const MADE: [&[u8]; 20] = [
    b"node_modules",
    b"target",
    b"dist",
    b"build",
    b".next",
    b".nuxt",
    b".svelte-kit",
    b".turbo",
    b".cache",
    b".parcel-cache",
    b".venv",
    b"venv",
    b"__pycache__",
    b".pytest_cache",
    b".mypy_cache",
    b".ruff_cache",
    b".tox",
    b".gradle",
    b"DerivedData",
    b"Pods",
];

/// The most bytes and files of one copy that are kept, the smallest files first.
const BYTES_MAX: u64 = 64 * 1024 * 1024;
const FILES_MAX: usize = 4_096;

/// The most entries of a copy's ignored folders that are looked at.
const LOOKED_AT_MAX: usize = 20_000;

/// The folder of an agent's ignored files, from the project's git folder.
fn place(id: &str) -> String {
    format!("crazyagent-ignored-{id}")
}

/// Every file and link below a folder with its size, folders that `skips` names left out.
fn files_in(
    below: &Below,
    folder: &[u8],
    skips: impl Fn(&[u8]) -> bool,
    found: &mut Vec<(u64, Vec<u8>)>,
) -> io::Result<()> {
    let mut folders = vec![folder.to_vec()];
    while let Some(folder) = folders.pop() {
        for (name, _) in below.names(&folder)? {
            if found.len() + folders.len() >= LOOKED_AT_MAX {
                return Ok(());
            }
            let path = [&folder[..], b"/", &name].concat();
            match below.stood(&path)? {
                Stood::Folder(_) if skips(&name) => {}
                Stood::Folder(_) => folders.push(path),
                Stood::Thing(mark) => found.push((mark.size(), path)),
                Stood::Nothing => {}
            }
        }
    }
    Ok(())
}

/// Moves one file to the same path below another folder, whose folders are made.
fn moved(from: &Below, old: &[u8], to: &Below, new: &[u8]) -> io::Result<()> {
    if let Some(folder) = folders_of(new).last() {
        to.make(folder, |_| None)?;
    }
    from.rename(old, to, new)
}

/// The files git ignores in a copy that are kept, smallest first, within the bounds.
fn chosen(git: &Git<'_>, record: &Record, copy: &Below) -> Result<Vec<Vec<u8>>, &'static str> {
    let lease = AgentCaps::lease(record);
    let listed = git.output(&Verb::Ignored { lease })?;
    let made = |name: &[u8]| MADE.contains(&name);
    let mut found = Vec::new();
    for path in listed
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
    {
        let looked = match path.strip_suffix(b"/") {
            Some(folder) if made(folder.rsplit(|byte| *byte == b'/').next().unwrap_or(folder)) => {
                Ok(())
            }
            Some(folder) => files_in(copy, folder, made, &mut found),
            None => copy.stood(path).map(|stood| {
                if let Stood::Thing(mark) = stood {
                    found.push((mark.size(), path.to_vec()));
                }
            }),
        };
        looked.map_err(|_| NOT_KEPT)?;
    }
    found.sort();
    let mut bytes = 0;
    let within = found.into_iter().take(FILES_MAX).take_while(|(size, _)| {
        bytes += size;
        bytes <= BYTES_MAX
    });
    Ok(within.map(|(_, path)| path).collect())
}

impl AgentCaps {
    /// Moves the ignored files that a stopped discard or restore left aside into the copies
    /// again, of every agent that is still open. Activity names the folder of those that stay
    /// aside. Input: what is held.
    pub(super) fn ignored_back(&self, held: &Held) {
        for record in held
            .records
            .all()
            .filter(|record| super::open(record).is_ok())
        {
            let set = record.root.join(".git").join(place(&record.id));
            if matches!(set.try_exists(), Ok(false)) {
                continue;
            }
            match Ignored::open(record) {
                Ok(ignored) => self.back(&ignored, record),
                Err(code) => eprintln!("{code} id={}", record.id),
            }
        }
    }

    /// Moves an agent's ignored files into its copy again. Activity names the folder of those
    /// that stay aside.
    pub(super) fn back(&self, ignored: &Ignored, record: &Record) {
        if let Some(place) = ignored.put_back() {
            let told = Told::Left(std::slice::from_ref(&place));
            activity::tell(self.layout.state_root(), record, told, now_ms());
        }
    }
}

/// An agent's ignored files outside its copy.
pub(super) struct Ignored {
    git: Below,
    copy: Below,
    place: String,
}

impl Ignored {
    /// Opens the folders the files move between. Input: the agent's record.
    pub(super) fn open(record: &Record) -> Result<Self, &'static str> {
        let project = Below::open(&record.root).map_err(|_| NOT_KEPT)?;
        let git = project.below(b".git").ok().flatten().ok_or(NOT_KEPT)?;
        let copy = Below::open(&AgentCaps::worktree(record)).map_err(|_| NOT_KEPT)?;
        let place = place(&record.id);
        Ok(Self { git, copy, place })
    }

    /// Moves the files git ignores out of the copy to a folder of the agent's under the
    /// project's git folder, by renames, so they take no more room than before. What tools
    /// make again and the largest files past the bound stay in the copy. Output: done, or the
    /// refusal with every file in the copy again.
    pub(super) fn set_aside(&self, git: &Git<'_>, record: &Record) -> Result<(), &'static str> {
        let chosen = chosen(git, record, &self.copy)?;
        let numbered = (1..).map(|number| format!("{}/{number}", self.place));
        let mut taken = numbered.skip_while(|part| {
            let stood = self.git.stood(part.as_bytes());
            matches!(stood, Ok(Stood::Folder(_) | Stood::Thing(_)))
        });
        let part = taken.next().ok_or(NOT_KEPT)?;
        self.git.stood(part.as_bytes()).map_err(|_| NOT_KEPT)?;
        for path in &chosen {
            let to = [part.as_bytes(), b"/", path].concat();
            if let Err(error) = moved(&self.copy, path, &self.git, &to) {
                eprintln!("{NOT_KEPT} {}", error.kind());
                self.put_back();
                return Err(NOT_KEPT);
            }
            at("ignored file out");
        }
        Ok(())
    }

    /// Moves every file that was set aside into the copy again, replacing nothing. Output:
    /// the folder, from the project's, of those whose place is taken, none when all are back.
    pub(super) fn put_back(&self) -> Option<PathBuf> {
        let place = self.place.as_bytes();
        let mut parts = self.git.names(place).unwrap_or_else(|error| {
            eprintln!("agents_put_back_failed {}", error.kind());
            Vec::new()
        });
        parts.sort();
        for (part, _) in parts.iter().rev() {
            let part = [place, b"/", part].concat();
            let mut files = Vec::new();
            let read = files_in(&self.git, &part, |_| false, &mut files);
            for (_, path) in files {
                let to = &path[part.len() + 1..];
                match moved(&self.git, &path, &self.copy, to) {
                    Ok(()) => at("ignored file back"),
                    Err(error) => eprintln!("agents_put_back_failed {}", error.kind()),
                }
            }
            if let Err(error) = read {
                eprintln!("agents_put_back_failed {}", error.kind());
            }
        }
        self.git.remove_empty_all(place);
        let left = !matches!(self.git.stood(place), Ok(Stood::Nothing));
        left.then(|| PathBuf::from(".git").join(&self.place))
    }
}
