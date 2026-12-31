use std::collections::HashMap;
#[cfg(target_os = "macos")]
use std::collections::HashSet;
#[cfg(target_os = "macos")]
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use kernel_sandbox::access::AccessHooks;
use kernel_sandbox::error::{SandboxError, invalid};
use kernel_sandbox::paths;
use kernel_sandbox::policy::AgentAccess;
use kernel_sandbox::profile::ProjectSandbox;
use kernel_sandbox::profile::readable::UNREAD;
use kernel_sandbox::shared_folders::{
    NEEDS_MACOS, REFUSED, SharedFolders, SharedScope, TOO_MANY, UNLISTED, plan,
};

use super::{LaunchPaths, tracked_git};

mod led;

pub(crate) use self::led::led_to;

/// The refusal of a chosen folder that is no folder or is spelled another way.
const MISSING: &str = "shared_folders_missing";

/// The refusal of a chosen folder that is a link.
const LINKED: &str = "shared_folders_link";

/// The most bytes of names one git listing keeps.
const LISTING_BYTES_MAX: u64 = 4 * 1024 * 1024;

/// The most bytes of one record of a git listing.
const RECORD_BYTES_MAX: u64 = 8 * 1024;

/// The longest git may take to answer one listing.
const LISTING_TIME: Duration = Duration::from_secs(20);

const LISTING_POLL: Duration = Duration::from_millis(5);

/// Who a sandbox is built for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reader {
    /// An agent, which works in a checkout of its own.
    Agent,
    /// The owner's shell confined to the project, which writes the whole project folder.
    ProjectShell,
}

/// The shared or hidden folders refusal code a sandbox error carries. Input: the error. Output: the
/// code, or none for another error.
pub(crate) fn refusal(error: &SandboxError) -> Option<&'static str> {
    let SandboxError::Invalid(reason) = error else {
        return None;
    };
    [
        MISSING,
        LINKED,
        UNLISTED,
        TOO_MANY,
        REFUSED,
        NEEDS_MACOS,
        UNREAD,
        "hidden_path_missing",
        "hidden_path_name_unchecked",
        "hidden_path_not_absolute",
        "hidden_path_not_folder",
        "hidden_path_not_plain",
        "hidden_path_outside_project",
        "hidden_path_tracked",
        "hidden_path_unchecked",
        "hidden_paths_too_many",
    ]
    .into_iter()
    .find(|code| reason == code)
}

/// Every path below `root` git does not track, ignored or not, a wholly untracked folder
/// once with a closing `/`, and each submodule's folder, which git lists nothing inside,
/// without one, each as [`on_disk`] spells it. Input: the project folder. Output: the paths,
/// or `None` when the folder holds no repository, has commits but no index, git fails, runs
/// over its bounds or names a path that is not UTF-8, so no unanswered listing reads as
/// nothing to keep out or nothing tracked.
pub(crate) fn untracked(root: &Path) -> Option<Vec<String>> {
    let index = fs::symlink_metadata(root.join(".git/index"));
    if index.is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
        let commits = ["rev-list", "-n", "1", "--all"];
        if !listing(root, &commits, b'\n', |entry| Some(entry))?.is_empty() {
            return None;
        }
    }
    let others = ["ls-files", "-z", "--others", "--directory"];
    let mut listed = listing(root, &others, 0, |entry| Some(entry))?;
    let mut modules = listing(root, &["ls-files", "-z", "--stage"], 0, |entry| {
        let tab = entry.iter().position(|byte| *byte == b'\t')?;
        entry.starts_with(b"160000 ").then(|| &entry[tab + 1..])
    })?;
    listed.append(&mut modules);
    let mut spelled = Vec::with_capacity(listed.len());
    let mut folders = HashMap::new();
    for path in &listed {
        spelled.append(&mut on_disk(root, path, &mut folders)?);
    }
    Some(spelled)
}

/// The top-level names of the project folder git tracks something in, each once, as
/// [`on_disk`] spells them. Input: the project folder. Output: the names, or `None` when git
/// cannot list them.
pub(crate) fn tracked(root: &Path) -> Option<Vec<String>> {
    let tops = listing(root, &["ls-files", "-z", "--stage"], 0, |entry| {
        let tab = entry.iter().position(|byte| *byte == b'\t')?;
        entry[tab + 1..].split(|byte| *byte == b'/').next()
    })?;
    let mut spelled = Vec::with_capacity(tops.len());
    let mut folders = HashMap::new();
    for top in &tops {
        spelled.append(&mut on_disk(root, top, &mut folders)?);
    }
    Some(spelled)
}

/// The paths a listed path names as the disk spells them: git lists a submodule in its
/// index's letter case, and a name the disk holds decomposed as composed, neither of which a
/// sandbox rule would match. Inputs: the project folder, the listed path and the folders
/// already read. Output: every spelling, the listed one for a part that is gone, or `None`
/// when a part is there and its spelling cannot be read.
fn on_disk(root: &Path, listed: &str, folders: &mut Folders) -> Option<Vec<String>> {
    let path = listed.trim_end_matches('/');
    let mut found = vec![String::new()];
    for part in path.split('/') {
        let mut next = Vec::new();
        for above in &found {
            for name in spellings(&root.join(above), part, folders)? {
                let slash = if above.is_empty() { "" } else { "/" };
                next.push(format!("{above}{slash}{name}"));
            }
        }
        found = next;
    }
    let closing = &listed[path.len()..];
    Some(
        found
            .into_iter()
            .map(|path| format!("{path}{closing}"))
            .collect(),
    )
}

/// The folders read for [`spellings`], each once; `None` for one that cannot be read.
type Folders = HashMap<PathBuf, Option<Entries>>;

/// One folder's entries: every name, and the names of each file number.
#[cfg(target_os = "macos")]
#[derive(Default)]
struct Entries {
    names: HashSet<OsString>,
    numbered: HashMap<u64, Vec<OsString>>,
}

#[cfg(not(target_os = "macos"))]
type Entries = ();

#[cfg(target_os = "macos")]
fn entries(folder: &Path) -> Option<Entries> {
    use std::os::unix::fs::DirEntryExt;

    let mut found = Entries::default();
    for entry in fs::read_dir(folder).ok()? {
        let entry = entry.ok()?;
        let numbered = found.numbered.entry(entry.ino()).or_default();
        numbered.push(entry.file_name());
        found.names.insert(entry.file_name());
    }
    Some(found)
}

/// The names under which `folder` holds the entry `name` opens. Inputs: the folder, the name
/// and the folders already read. Output: the name itself when it is stored so or opens
/// nothing, else every name of the same file, or `None` when the folder or the entry cannot
/// be read.
#[cfg(target_os = "macos")]
fn spellings(folder: &Path, name: &str, folders: &mut Folders) -> Option<Vec<String>> {
    use std::os::unix::fs::MetadataExt;

    if !folders.contains_key(folder) {
        folders.insert(folder.to_path_buf(), entries(folder));
    }
    let read = folders.get(folder)?.as_ref();
    if read.is_some_and(|read| read.names.contains(OsStr::new(name))) {
        return Some(vec![name.to_owned()]);
    }
    let opened = match fs::symlink_metadata(folder.join(name)) {
        Ok(opened) => opened,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Some(vec![name.to_owned()]);
        }
        Err(_) => return None,
    };
    read?
        .numbered
        .get(&opened.ino())?
        .iter()
        .map(|other| other.clone().into_string().ok())
        .collect()
}

#[cfg(not(target_os = "macos"))]
fn spellings(_folder: &Path, name: &str, _folders: &mut Folders) -> Option<Vec<String>> {
    Some(vec![name.to_owned()])
}

/// Runs one git listing in `root` within [`LISTING_TIME`], reading records that end in the
/// byte `end` and keeping what `pick` takes from each. Inputs: the project folder, git's
/// arguments, the closing byte and the choice of each record. Output: the kept names, or
/// `None` when git fails, runs late, ends a record short, names a path that is not UTF-8 or
/// the kept names pass [`LISTING_BYTES_MAX`].
fn listing(
    root: &Path,
    arguments: &[&str],
    end: u8,
    pick: fn(&[u8]) -> Option<&[u8]>,
) -> Option<Vec<String>> {
    let mut git = tracked_git(root).ok()??;
    git.stdout(Stdio::piped()).args(arguments);
    let mut listing = kernel_processes::spawn_gate::spawn(&mut git).ok()?;
    let mut printed = BufReader::new(listing.stdout.take()?);
    let keeping = std::thread::spawn(move || {
        let kept = records(&mut printed, end, pick);
        let _ = io::copy(&mut printed, &mut io::sink());
        kept
    });
    let succeeded = succeeds_within(&mut listing, LISTING_TIME);
    let kept = keeping.join().ok()?;
    kept.filter(|_| succeeded)
}

/// Whether the child ends well within `limit`. One that does not end, or cannot be asked,
/// is killed and reaped.
fn succeeds_within(child: &mut Child, limit: Duration) -> bool {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if started.elapsed() < limit => std::thread::sleep(LISTING_POLL),
            _ => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}

fn records(
    source: &mut impl BufRead,
    end: u8,
    pick: fn(&[u8]) -> Option<&[u8]>,
) -> Option<Vec<String>> {
    let mut kept: Vec<String> = Vec::new();
    let mut bytes = 0;
    let mut record = Vec::new();
    loop {
        record.clear();
        let read = source
            .by_ref()
            .take(RECORD_BYTES_MAX)
            .read_until(end, &mut record)
            .ok()?;
        if read == 0 {
            return Some(kept);
        }
        if record.pop() != Some(end) {
            return None;
        }
        if let Some(name) = pick(&record)
            && kept.last().is_none_or(|last| last.as_bytes() != name)
        {
            bytes += name.len() as u64 + 1;
            if bytes > LISTING_BYTES_MAX {
                return None;
            }
            kept.push(String::from_utf8(name.to_vec()).ok()?);
        }
    }
}

/// Checks that each folder picked under Chosen folders that is still there is a real folder
/// under that exact name; one that is gone shares nothing. Inputs: the canonical project folder and the choice. Output: nothing, or the
/// refusal code.
fn chosen_present(root: &Path, shared: &SharedFolders) -> Result<(), &'static str> {
    if shared.scope != SharedScope::Chosen {
        return Ok(());
    }
    for name in &shared.chosen {
        let folder = root.join(name);
        let found = match fs::symlink_metadata(&folder) {
            Ok(found) => found,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return Err(MISSING),
        };
        if found.file_type().is_symlink() {
            return Err(LINKED);
        }
        if !found.is_dir() || paths::canonical(&folder).map_err(|_| MISSING)? != folder {
            return Err(MISSING);
        }
    }
    Ok(())
}

impl LaunchPaths {
    /// Gives a sandbox the project's shared folders choice: the folders it does not share are
    /// kept out, the shared untracked folders open to writes under Read-write, and the
    /// project's secret files stay closed, open again only those the owner shared back inside
    /// a shared folder. Full access keeps nothing out. The owner's
    /// project shell is left as it is, whatever agents share. Inputs: the hooks, the sandbox, the project
    /// root and who it is for. Output: the sandbox, or the refusal.
    pub(super) fn shared(
        &self,
        hooks: &AccessHooks,
        sandbox: ProjectSandbox,
        project_root: &Path,
        reader: Reader,
    ) -> Result<ProjectSandbox, SandboxError> {
        let shared = &self.policy.shared_folders;
        if self.policy.access == AgentAccess::Full || reader == Reader::ProjectShell {
            return Ok(sandbox);
        }
        if cfg!(not(target_os = "macos")) && !shared.plain_reach() {
            return Err(invalid(NEEDS_MACOS));
        }
        let root = paths::canonical(project_root)?;
        chosen_present(&root, shared).map_err(invalid)?;
        let plan = plan(hooks, &root, shared).map_err(invalid)?;
        let revealed: Vec<PathBuf> = plan
            .revealed
            .into_iter()
            .filter(|path| {
                let top = path
                    .strip_prefix(&root)
                    .ok()
                    .and_then(|below| below.components().next()?.as_os_str().to_str());
                top.is_some_and(|top| shared.shares(top))
            })
            .collect();
        let refused = |_| invalid(REFUSED);
        let mut sandbox = sandbox.keep_project_secrets(&root, &revealed)?;
        for path in &plan.kept_out {
            sandbox = sandbox.keep_out(path).map_err(refused)?;
        }
        if let Some(open) = &plan.open_tops {
            sandbox = sandbox.open_only_tops(open).map_err(refused)?;
        }
        for folder in &plan.writes {
            sandbox = sandbox.allow_shared_write(folder).map_err(refused)?;
        }
        if plan.held_read_only {
            sandbox = sandbox.hold_shared_read_only();
        }
        Ok(sandbox)
    }
}

#[cfg(all(test, unix))]
mod listing_tests;
