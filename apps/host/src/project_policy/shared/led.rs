use std::collections::{HashSet, VecDeque};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use kernel_common::names::CRAZYAGENT_DIRECTORY;
use kernel_sandbox::paths;

use super::listing;
#[cfg(unix)]
use crate::plain_file::linked;

/// The most entries the search for repositories reads.
const ENTRIES_MAX: usize = 2_000_000;

/// The most repositories and config files one search reads.
const REPOSITORIES_MAX: usize = 512;
const CONFIGS_MAX: usize = 1024;

/// The most links one path passes through.
const LINKS_MAX: usize = 40;

const BARE_NAMES: [&str; 3] = ["head", "objects", "refs"];

/// The most words of commands git runs that one search follows, each from every worktree.
const WORDS_MAX: usize = 8192;

/// The values of `core.fsmonitor` that name no program.
const SWITCHES: [&str; 9] = ["", "true", "false", "yes", "no", "on", "off", "1", "0"];

/// What one search has passed through and may still read.
struct Search<'a> {
    root: &'a Path,
    passed: HashSet<PathBuf>,
    folders: Vec<PathBuf>,
    modules: HashSet<PathBuf>,
    entries: usize,
    repositories: usize,
    configs: usize,
    words: usize,
    over: bool,
}

/// The settings of one repository that name a path.
#[derive(Default)]
struct Named {
    hooks: Vec<String>,
    worktrees: Vec<String>,
    commands: Vec<String>,
}

/// Every path the linked parts, hooks paths and configured commands of the repositories in
/// `root` pass through: the project's own, submodules and every other checkout or bare
/// repository below it. A command is read as words, never run. Input: the project folder,
/// canonical. Output: the paths, or `None` when the search cannot finish: a folder, link,
/// repository file or config cannot be read, a command or path cannot be followed, a hook
/// file has a second hard link or the search passes its bounds.
pub(crate) fn led_to(root: &Path) -> Option<Vec<PathBuf>> {
    let mut search = Search {
        root,
        passed: HashSet::new(),
        folders: vec![root.to_path_buf()],
        modules: HashSet::new(),
        entries: ENTRIES_MAX,
        repositories: REPOSITORIES_MAX,
        configs: CONFIGS_MAX,
        words: WORDS_MAX,
        over: false,
    };
    while let Some(folder) = search.folders.pop() {
        search.folder(&folder)?;
        if search.over {
            return None;
        }
    }
    Some(search.passed.into_iter().collect())
}

fn absent(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// A small file git reads for a path, such as `commondir`. Input: the file. Output: the text
/// after `prefix` without its line end, empty when there is no file, or `None` when it cannot
/// be read or does not start so.
fn pointer(file: &Path, prefix: &str) -> Option<Option<String>> {
    const POINTER_BYTES_MAX: u64 = 4096;
    let mut text = String::new();
    match linked(file) {
        Err(error) if absent(&error) => return Some(None),
        held => held.ok()?.take(POINTER_BYTES_MAX + 1),
    }
    .read_to_string(&mut text)
    .ok()
    .filter(|read| *read as u64 <= POINTER_BYTES_MAX)?;
    let path = text.strip_prefix(prefix)?.trim_end_matches(['\r', '\n']);
    Some(Some(path.to_owned()))
}

impl Search<'_> {
    /// Reads one folder for repositories and the folders below it. A folder removed since it
    /// was seen holds nothing.
    fn folder(&mut self, folder: &Path) -> Option<()> {
        let entries = match fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(error) if absent(&error) => return Some(()),
            Err(_) => return None,
        };
        let mut bare = [false; BARE_NAMES.len()];
        let mut git = None;
        for entry in entries {
            let entry = entry.ok()?;
            let Some(left) = self.entries.checked_sub(1) else {
                self.over = true;
                return Some(());
            };
            self.entries = left;
            let name = entry.file_name();
            let folded = name.to_str().map(paths::folded);
            for (seen, part) in bare.iter_mut().zip(BARE_NAMES) {
                *seen |= folded.as_deref() == Some(part);
            }
            if folded.as_deref() == Some(".git") {
                git = Some(name);
                continue;
            }
            let own = folder == self.root && folded.as_deref() == Some(CRAZYAGENT_DIRECTORY);
            match entry.file_type() {
                Ok(kind) if kind.is_dir() && !own => self.folders.push(entry.path()),
                Ok(_) => {}
                Err(error) if absent(&error) => {}
                Err(_) => return None,
            }
        }
        if let Some(name) = git {
            self.checkout(folder, &name)?;
        }
        if bare == [true; BARE_NAMES.len()] {
            self.repository(folder, folder)?;
        }
        Some(())
    }

    /// Follows the `.git` of a checkout to its repository.
    fn checkout(&mut self, worktree: &Path, name: &OsString) -> Option<()> {
        let mut git = self.resolve(worktree, Path::new(name))?;
        if fs::metadata(&git).is_ok_and(|found| found.is_file()) {
            let target = pointer(&git, "gitdir: ")??;
            git = self.resolve(worktree, Path::new(&target))?;
        }
        self.repository(&git, worktree)
    }

    /// Follows the linked parts and the hooks paths of the repository in `git`, checked out
    /// at `worktree`.
    fn repository(&mut self, git: &Path, worktree: &Path) -> Option<()> {
        let Some(left) = self.repositories.checked_sub(1) else {
            self.over = true;
            return Some(());
        };
        self.repositories = left;
        let common = match pointer(&git.join("commondir"), "")? {
            Some(path) => self.resolve(git, Path::new(&path))?,
            None => git.to_path_buf(),
        };
        for folder in [git, &common] {
            self.links(folder)?;
            let hooks = self.resolve(folder, Path::new("hooks"))?;
            self.hooks(&hooks)?;
            let info = self.resolve(folder, Path::new("info"))?;
            self.links(&info)?;
        }
        let modules = self.resolve(&common, Path::new("modules"))?;
        if self.modules.insert(modules.clone()) {
            self.folders.push(modules);
        }
        let mut named = Named::default();
        self.settings(&common.join("config"), &mut named)?;
        self.settings(&git.join("config.worktree"), &mut named)?;
        let records = records(&common)?;
        for record in &records {
            self.settings(&record.join("config.worktree"), &mut named)?;
        }
        if named.hooks.is_empty() && named.commands.is_empty() {
            return Some(());
        }
        let mut worktrees = vec![worktree.to_path_buf()];
        for path in &named.worktrees {
            worktrees.push(self.resolve(git, Path::new(path))?);
        }
        worktrees.extend(self.linked_worktrees(&records)?);
        for path in &named.hooks {
            let path = expanded(path)?;
            for worktree in &worktrees {
                let hooks = self.resolve(worktree, &path)?;
                self.hooks(&hooks)?;
            }
        }
        for command in &named.commands {
            self.command(command, &worktrees)?;
        }
        Some(())
    }

    /// Follows every word of a command git would hand to a shell, from each worktree. Only
    /// plain words are followed; quoting, variables and operators end the search.
    fn command(&mut self, command: &str, worktrees: &[PathBuf]) -> Option<()> {
        let plain = |c: char| c.is_alphanumeric() || " \t\n_./@%+=:,~-".contains(c);
        if !command.chars().all(plain) {
            return None;
        }
        for word in command.split_whitespace() {
            let parts = word.split(['=', ':', ',']).filter(|part| *part != word);
            let joined = word
                .strip_prefix('-')
                .and_then(|flag| flag.get(1..))
                .filter(|_| !word.starts_with("--"));
            for part in std::iter::once(word).chain(parts).chain(joined) {
                if part.is_empty() {
                    continue;
                }
                let path = expanded(part)?;
                for worktree in worktrees {
                    let Some(left) = self.words.checked_sub(1) else {
                        self.over = true;
                        return Some(());
                    };
                    self.words = left;
                    let end = self.resolve(worktree, &path)?;
                    if end.starts_with(self.root) || end.starts_with(worktree) {
                        single(&end)?;
                    }
                }
            }
        }
        Some(())
    }

    /// The folders of the linked worktrees a repository's records name.
    fn linked_worktrees(&mut self, records: &[PathBuf]) -> Option<Vec<PathBuf>> {
        let mut found = Vec::new();
        for record in records {
            if let Some(path) = pointer(&record.join("gitdir"), "")? {
                let file = record.join(path);
                found.push(self.resolve(Path::new("/"), file.parent()?)?);
            }
        }
        Some(found)
    }

    /// Reads a config and every file it includes, whatever the include's condition.
    fn settings(&mut self, config: &Path, named: &mut Named) -> Option<()> {
        let mut files = VecDeque::from([config.to_path_buf()]);
        while let Some(file) = files.pop_front() {
            let read = self.resolve(Path::new("/"), &file)?;
            match fs::metadata(&read) {
                Ok(found) if found.is_file() => {}
                Err(error) if absent(&error) => continue,
                _ => return None,
            }
            let Some(left) = self.configs.checked_sub(1) else {
                self.over = true;
                return Some(());
            };
            self.configs = left;
            let arguments = [
                "config",
                "--file",
                read.to_str()?,
                "--no-includes",
                "-z",
                "--list",
            ];
            for setting in listing(self.root, &arguments, 0, |entry| Some(entry))? {
                let Some((key, value)) = setting.split_once('\n') else {
                    continue;
                };
                let included = key == "include.path"
                    || (key.starts_with("includeif.") && key.ends_with(".path"));
                if key == "core.hookspath" && !value.is_empty() {
                    named.hooks.push(value.to_owned());
                } else if key == "core.worktree" {
                    named.worktrees.push(value.to_owned());
                } else if (key == "core.fsmonitor"
                    && !SWITCHES.contains(&value.to_ascii_lowercase().as_str()))
                    || (key.starts_with("hook.") && key.ends_with(".command"))
                {
                    named.commands.push(value.to_owned());
                } else if included {
                    files.push_back(file.parent()?.join(expanded(value)?));
                }
            }
        }
        Some(())
    }

    /// Follows every link in a hooks folder, and ends the search at a hook file with a
    /// second hard link, which another path could write.
    fn hooks(&mut self, folder: &Path) -> Option<()> {
        let entries = match fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(error) if absent(&error) => return Some(()),
            Err(_) => return None,
        };
        for entry in entries {
            let entry = entry.ok()?;
            let mut file = entry.path();
            if entry.file_type().ok()?.is_symlink() {
                file = self.resolve(folder, Path::new(&entry.file_name()))?;
            }
            single(&file)?;
        }
        Some(())
    }

    /// Follows every link directly in `folder`.
    fn links(&mut self, folder: &Path) -> Option<()> {
        let entries = match fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(error) if absent(&error) => return Some(()),
            Err(_) => return None,
        };
        for entry in entries {
            let entry = entry.ok()?;
            if entry.file_type().ok()?.is_symlink() {
                self.resolve(folder, Path::new(&entry.file_name()))?;
            }
        }
        Some(())
    }

    /// Walks `path` from `base` as the system does, following every link, and keeps each path
    /// stepped on. A part that is not there is kept as written. Inputs: a folder reached
    /// through no link, or any folder with an absolute path, and the path. Output: where it ends, or `None` when a part cannot be
    /// read or the links run past [`LINKS_MAX`].
    fn resolve(&mut self, base: &Path, path: &Path) -> Option<PathBuf> {
        let owned = |path: &Path| -> VecDeque<OsString> {
            path.components()
                .map(|part| part.as_os_str().to_os_string())
                .collect()
        };
        let mut parts = owned(path);
        let mut at = base.to_path_buf();
        let mut links = 0;
        while let Some(part) = parts.pop_front() {
            match Path::new(&part).components().next()? {
                Component::Prefix(_) | Component::RootDir => at.push(&part),
                Component::CurDir => {}
                Component::ParentDir => {
                    at.pop();
                }
                Component::Normal(_) => {
                    let next = at.join(&part);
                    self.passed.insert(next.clone());
                    match fs::symlink_metadata(&next) {
                        Ok(found) if found.file_type().is_symlink() => {
                            links += 1;
                            if links > LINKS_MAX {
                                return None;
                            }
                            let mut target = owned(&fs::read_link(&next).ok()?);
                            target.append(&mut parts);
                            parts = target;
                        }
                        Ok(_) => at = next,
                        Err(error) if absent(&error) => at = next,
                        Err(_) => return None,
                    }
                }
            }
        }
        Some(at)
    }
}

/// The folders in a repository that record its linked worktrees.
fn records(common: &Path) -> Option<Vec<PathBuf>> {
    let records = match fs::read_dir(common.join("worktrees")) {
        Ok(records) => records,
        Err(error) if absent(&error) => return Some(Vec::new()),
        Err(_) => return None,
    };
    records.map(|record| Some(record.ok()?.path())).collect()
}

/// Passes a path that is no file with a second hard link. Output: `None` for such a file, or
/// when the path cannot be read.
fn single(path: &Path) -> Option<()> {
    match fs::metadata(path) {
        Ok(found) => (!found.is_file() || links_of(&found) == 1).then_some(()),
        Err(error) if absent(&error) => Some(()),
        Err(_) => None,
    }
}

/// Off unix no launch writes a shared folder.
#[cfg(not(unix))]
fn linked(file: &Path) -> io::Result<fs::File> {
    fs::File::open(file)
}

#[cfg(unix)]
fn links_of(found: &fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::nlink(found)
}

/// Off unix no launch writes a shared folder.
#[cfg(not(unix))]
fn links_of(_: &fs::Metadata) -> u64 {
    1
}

/// A path as git's config names it, `~/` standing for the home folder. Input: the value.
/// Output: the path, or `None` for another user's home or git's own prefix, which this does
/// not place.
fn expanded(value: &str) -> Option<PathBuf> {
    if let Some(below) = value.strip_prefix("~/") {
        return Some(PathBuf::from(std::env::var_os("HOME")?).join(below));
    }
    let unplaced = value.starts_with('~') || value.starts_with("%(");
    (!unplaced).then(|| PathBuf::from(value))
}
