//! The project's own index for one command of the editor. The editor's git may not write it, so
//! that git works on a private copy while the host holds the project's own lock, and the host
//! puts only what the copy says differently into the project's own.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read as _, Write as _};
use std::os::fd::{AsFd as _, OwnedFd};
use std::os::unix::fs::MetadataExt as _;
use std::path::PathBuf;

use rustix::fs::RenameFlags;
use rustix::io::Errno;

use super::super::commit::{self, INDEX_BYTES_MAX};
use super::super::confined::{Call, THEIRS, Work};
use super::super::files;
use super::super::held::{Held, Locked};
use super::super::{GitPublish, SCRATCH};

const INDEX: &str = "index";
const LOCK: &str = "index.lock";
/// The lock before it has its name, so that it is on record before it locks anything.
const NEXT: &str = "index.crazyagent-lock";
/// The private lists of entries that change.
const CHANGES: &str = "changes";
const NEW: &str = "new-blobs";

const NO_REPOSITORY: &str = "This project has no git repository of its own that the editor can \
     stage in. Use your own terminal.";
/// Worded as git words it, so that the editor waits and tries again.
const BUSY: &str = "Unable to create '.git/index.lock': File exists. Another git process seems \
     to be running in this repository.";
const FAILED: &str = "CrazyAgent could not put the change into the project's index, which is as \
     it was. Run the command again.";
const TOO_LARGE: &str = "The project's index is too large for the editor. Use your own terminal.";
const UNKNOWN_FILES: &str = "The staged files are not in the project's repository, so its index \
     is as it was. Run the command again.";

/// A project's index, locked until this is dropped. The lock is on record, so a host that
/// starts after one that died takes it away.
pub(crate) struct Taken {
    git: OwnedFd,
    path: PathBuf,
    lock: File,
    _held: Held,
}

impl Taken {
    /// Whether the lock's name is still this very file.
    fn ours(&self) -> bool {
        let own = self.lock.metadata().map(|found| (found.dev(), found.ino()));
        let named = files::open_plain(self.git.as_fd(), LOCK).ok().flatten();
        let named = named.and_then(|file| file.metadata().ok());
        named.is_some_and(|found| own.is_ok_and(|own| own == (found.dev(), found.ino())))
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        if self.ours() {
            files::remove(self.git.as_fd(), LOCK);
        }
    }
}

/// Locks a project's own index the way git does. Inputs: the provider and the project. Output:
/// the lock, or the sentence that says why not.
pub(crate) fn take(publish: &GitPublish<'_>, project: &str) -> Result<Taken, &'static str> {
    let path = commit::folder_of(publish, project).map_err(|_| NO_REPOSITORY)?;
    let top = files::folder(&path).map_err(|_| NO_REPOSITORY)?;
    let git = files::inside(top.as_fd(), ".git").ok().flatten();
    let git = git.ok_or(NO_REPOSITORY)?;
    if files::exists(git.as_fd(), "commondir") {
        return Err(NO_REPOSITORY);
    }
    let (layout, _) = (publish.sandbox)().ok_or(FAILED)?;
    let records = layout.state_root().join(SCRATCH);
    crate::editor::private(&records).map_err(|_| FAILED)?;

    files::remove(git.as_fd(), NEXT);
    let lock = files::new_file(git.as_fd(), NEXT).map_err(|_| BUSY)?;
    let held = Held::new(&records, &path, "", Locked::Index, &lock).map_err(|_| FAILED);
    let held = held.inspect_err(|_| files::remove(git.as_fd(), NEXT))?;
    publish.reached("recorded");
    let named = rustix::fs::renameat_with(&git, NEXT, &git, LOCK, RenameFlags::NOREPLACE);
    if let Err(error) = named {
        files::remove(git.as_fd(), NEXT);
        return Err(if error == Errno::EXIST { BUSY } else { FAILED });
    }
    publish.reached("held");
    Ok(Taken {
        git,
        path,
        lock,
        _held: held,
    })
}

/// The entries of an index by path, each as its mode, id and stage.
type Entries = BTreeMap<Vec<u8>, Vec<Vec<u8>>>;

/// Puts an index in the borrowing folder and lists it in the sandbox.
fn listed(work: &Work<'_>, index: &[u8]) -> Result<Entries, &'static str> {
    work.write(&format!("{THEIRS}/{INDEX}"), index)
        .map_err(|_| FAILED)?;
    entries_of(work)
}

/// Lists the index in the borrowing folder.
fn entries_of(work: &Work<'_>) -> Result<Entries, &'static str> {
    let mut text = Vec::new();
    work.open(&Call::new(THEIRS, &["ls-files", "--stage", "-z"]))
        .and_then(|mut out| out.read_to_end(&mut text).map_err(|_| super::super::FAILED))
        .map_err(|_| FAILED)?;
    let mut entries = Entries::new();
    for row in text.split(|byte| *byte == 0).filter(|row| !row.is_empty()) {
        let at = row.iter().position(|byte| *byte == b'\t').ok_or(FAILED)?;
        entries
            .entry(row[at + 1..].to_vec())
            .or_default()
            .push(row[..at].to_vec());
    }
    Ok(entries)
}

/// The lines that turn one index into another: every path that differs is taken out first, so
/// that a file can take a folder's place, then its entries go in. Also the ids of the blobs
/// that go in.
fn difference(from: &Entries, to: &Entries) -> (Vec<u8>, Vec<u8>) {
    let (mut out, mut into, mut blobs) = (Vec::new(), Vec::new(), Vec::new());
    let differs = |path: &Vec<u8>| from.get(path) != to.get(path);
    for path in from.keys().filter(|path| differs(path)) {
        out.extend_from_slice(b"0 0000000000000000000000000000000000000000\t");
        out.extend_from_slice(path);
        out.push(0);
    }
    for (path, entries) in to.iter().filter(|(path, _)| differs(path)) {
        for entry in entries {
            into.extend_from_slice(entry);
            into.push(b'\t');
            into.extend_from_slice(path);
            into.push(0);
            let mut words = entry.split(|byte| *byte == b' ');
            let (mode, id) = (words.next(), words.next());
            if let Some(id) = id.filter(|_| mode != Some(b"160000")) {
                blobs.extend_from_slice(id);
                blobs.push(b'\n');
            }
        }
    }
    out.extend(into);
    (out, blobs)
}

/// Puts what a private index says differently into the project's own, through the lock that is
/// held, and lets go. The private index itself is only listed, in the sandbox: its entries go
/// in by git, which checks each path, and only when the project holds the file they name. The
/// copy git changes has the time of the project's own index, by which git knows which files may
/// have changed in the second they were staged in.
/// Inputs: the provider, the held index and the private one. Output: nothing, or the sentence
/// that says why the project's own index is as it was.
pub(crate) fn carry(
    publish: &GitPublish<'_>,
    mut taken: Taken,
    private: &[u8],
) -> Result<(), &'static str> {
    if !private.starts_with(b"DIRC") {
        return Err(FAILED);
    }
    if private.len() as u64 > INDEX_BYTES_MAX {
        return Err(TOO_LARGE);
    }
    let own = files::read(taken.git.as_fd(), INDEX, INDEX_BYTES_MAX, TOO_LARGE)?;
    if own.as_deref() == Some(private) {
        return Ok(());
    }
    let work = Work::new(publish, &taken.path).map_err(|_| FAILED)?;
    commit::borrow(&work, &taken.path).map_err(|_| FAILED)?;
    let wanted = listed(&work, private)?;
    let place = work.path(THEIRS).join(INDEX);
    let held = match &own {
        Some(own) => {
            let entries = listed(&work, own)?;
            let written = files::open_plain(taken.git.as_fd(), INDEX)?.ok_or(FAILED)?;
            let since = written.metadata().and_then(|found| found.modified());
            File::options()
                .write(true)
                .open(&place)
                .and_then(|copy| copy.set_modified(since?))
                .map_err(|_| FAILED)?;
            entries
        }
        None => {
            std::fs::remove_file(&place).map_err(|_| FAILED)?;
            Entries::new()
        }
    };
    if held == wanted {
        return Ok(());
    }
    let (changes, blobs) = difference(&held, &wanted);
    work.write(CHANGES, &changes).map_err(|_| FAILED)?;
    work.write(NEW, &blobs).map_err(|_| FAILED)?;
    let asking = ["cat-file", "--batch-check=%(objecttype)"];
    let kinds = work
        .open(&Call::new(THEIRS, &asking).reading(NEW))
        .and_then(|out| std::io::read_to_string(out).map_err(|_| super::super::FAILED));
    if kinds
        .map_err(|_| FAILED)?
        .lines()
        .any(|kind| kind != "blob")
    {
        return Err(UNKNOWN_FILES);
    }
    let staging = ["update-index", "-z", "--index-info"];
    let mut staging = Call::new(THEIRS, &staging).reading(CHANGES);
    staging.over = true;
    work.read(staging).map_err(|_| FAILED)?;
    let mut refresh = Call::new(
        THEIRS,
        &["update-index", "-q", "--ignore-submodules", "--refresh"],
    );
    refresh.over = true;
    let _only_faster = work.run(&refresh, &mut || None);

    if entries_of(&work)? != wanted {
        return Err(FAILED);
    }
    let whole = std::fs::read(&place).map_err(|_| FAILED)?;
    if let Ok(Some(before)) = files::open_plain(taken.git.as_fd(), INDEX) {
        let mode = before.metadata().map_err(|_| FAILED)?.permissions();
        taken.lock.set_permissions(mode).map_err(|_| FAILED)?;
    }
    taken
        .lock
        .write_all(&whole)
        .and_then(|()| taken.lock.sync_all())
        .map_err(|_| FAILED)?;
    publish.reached("filled");
    if !taken.ours() {
        return Err(FAILED);
    }
    files::rename(taken.git.as_fd(), LOCK, INDEX).map_err(|_| FAILED)
}
