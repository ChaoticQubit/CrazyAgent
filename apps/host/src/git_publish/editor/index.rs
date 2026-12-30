//! The project's own index for one command of the editor. The editor's git may not write it, so
//! that git works on a private copy while the host holds the project's own lock, and the host
//! puts only what the copy says differently into the project's own.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read as _;
use std::os::fd::{AsFd as _, BorrowedFd, OwnedFd};
use std::path::PathBuf;

use super::super::commit::{self, INDEX_BYTES_MAX};
use super::super::confined::{Call, THEIRS, Work};
use super::super::files;
use super::super::held::{Held, Locked, Refused};
use super::super::{GitPublish, SCRATCH};

const INDEX: &str = "index";
/// The start of the name of the file that holds most of an index git keeps in two, and the name
/// of the part of the other one that names it.
const SHARED: &str = "sharedindex";
const LINK: &[u8] = b"link";
/// Has git write an index as one file.
const WHOLE: &str = "core.splitIndex=false";
/// The private lists of entries that change.
const CHANGES: &str = "changes";
const NEW: &str = "new-blobs";
const LEFT_OUT: &str = "left-out";
/// The letter by which git lists a file that is left out of the project's folder on purpose.
const LEFT_OUT_TAG: u8 = b'S';

const NO_REPOSITORY: &str = "This project has no git repository of its own that the editor can \
     stage in. Use your own terminal.";
/// Worded as git words it, so that the editor waits and tries again.
const BUSY: &str = "Unable to create '.git/index.lock': File exists. Another git process seems \
     to be running in this repository.";
const FAILED: &str = "CrazyAgent could not put the change into the project's index, which is as \
     it was. Run the command again.";
const DISK: &str = "This project is on a disk that has no safe way to lock Git's files, so nothing \
     was changed. Move the project to the disk of this computer, then try again.";
const TOO_LARGE: &str = "The project's index is too large for the editor. Use your own terminal.";
const UNKNOWN_FILES: &str = "The staged files are not in the project's repository, so its index \
     is as it was. Run the command again.";

/// A project's index, locked until this is dropped. The lock is on record, so a host that
/// starts after one that died takes it away.
pub(crate) struct Taken {
    git: OwnedFd,
    path: PathBuf,
    held: Held,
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

    let place = (path.as_path(), git.as_fd());
    let held = Held::take(publish, &records, place, "", Locked::Index);
    let held = held.map_err(|refused| match refused {
        Refused::Taken => BUSY,
        Refused::Disk => DISK,
        Refused::Failed => FAILED,
    })?;
    Ok(Taken { git, path, held })
}

/// The entries of an index by path, each as git's letter for it, its mode, id and stage.
type Entries = BTreeMap<Vec<u8>, Vec<Vec<u8>>>;

/// Puts an index in the borrowing folder, with the project's file that holds the rest of it when
/// git keeps it in two, and lists it in the sandbox. Inputs: the work, the project's git folder
/// and the index. Output: its entries and the names of the files put beside it.
fn listed(
    work: &Work<'_>,
    git: BorrowedFd<'_>,
    index: &[u8],
) -> Result<(Entries, Vec<String>), &'static str> {
    let mut beside = Vec::new();
    if let Some(name) = shared(index)
        && let Some(rest) = files::read(git, &name, INDEX_BYTES_MAX, TOO_LARGE)?
    {
        let name = format!("{THEIRS}/{name}");
        work.write(&name, &rest).map_err(|_| FAILED)?;
        beside.push(name);
    }
    work.write(&format!("{THEIRS}/{INDEX}"), index)
        .map_err(|_| FAILED)?;
    Ok((entries_of(work)?, beside))
}

/// The name of the file with the rest of an index, for ids of either length. Input: the index.
/// Output: the name, or none for an index that is whole.
pub(crate) fn shared(index: &[u8]) -> Option<String> {
    let id = [20, 32].into_iter().find_map(|size| linked(index, size))?;
    let id: String = id.iter().map(|byte| format!("{byte:02x}")).collect();
    Some(format!("{SHARED}.{id}"))
}

/// The id in the part of an index that names the file with the rest of it. The entries are gone
/// over one by one, then the parts after them, which must end where the index's own id starts.
/// Inputs: the index and the size of an id. Output: the id, or none for an index with no such
/// part or with ids of another size.
fn linked(index: &[u8], size: usize) -> Option<&[u8]> {
    const TIMES_AND_OWNER: usize = 40;
    let number = |at: usize| {
        let four = index.get(at..)?.first_chunk::<4>()?;
        usize::try_from(u32::from_be_bytes(*four)).ok()
    };
    let end = index.len().checked_sub(size)?;
    let (packed, count) = (number(4)? == 4, number(8)?);
    let mut at = 12;
    for _ in 0..count {
        let flags = at + TIMES_AND_OWNER + size;
        let more = index.get(flags)? & 0x40 != 0;
        let mut name = flags + if more { 4 } else { 2 };
        if packed {
            let shorter = index.get(name..end)?.iter();
            name += shorter.take_while(|byte| **byte & 0x80 != 0).count() + 1;
        }
        let length = index.get(name..end)?.iter().position(|byte| *byte == 0)?;
        let entry = name + length - at;
        at += if packed {
            entry + 1
        } else {
            (entry / 8 + 1) * 8
        };
    }
    let mut id = None;
    while at < end {
        let (name, start) = (index.get(at..at + 4)?, at + 8);
        at = start + number(at + 4)?;
        let part = index.get(start..at)?;
        if name == LINK {
            id = Some(part.get(..size)?);
        }
    }
    id.filter(|_| at == end)
}

/// Lists the index in the borrowing folder.
fn entries_of(work: &Work<'_>) -> Result<Entries, &'static str> {
    let mut text = Vec::new();
    work.open(&Call::new(THEIRS, &["ls-files", "-t", "--stage", "-z"]))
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

/// What git reads to turn one index into another.
#[derive(Default)]
struct Difference {
    /// The lines of the entries: every path that differs is taken out first, so that a file
    /// can take a folder's place, then its entries go in.
    changes: Vec<u8>,
    /// The ids of the blobs that go in.
    blobs: Vec<u8>,
    /// The paths that go in and are left out of the project's folder.
    left_out: Vec<u8>,
}

fn difference(from: &Entries, to: &Entries) -> Difference {
    let mut found = Difference::default();
    let out = &mut found.changes;
    let differs = |path: &Vec<u8>| from.get(path) != to.get(path);
    for path in from.keys().filter(|path| differs(path)) {
        out.extend_from_slice(b"0 0000000000000000000000000000000000000000\t");
        out.extend_from_slice(path);
        out.push(0);
    }
    for (path, entries) in to.iter().filter(|(path, _)| differs(path)) {
        for entry in entries {
            let (tag, entry) = entry.split_at(entry.len().min(2));
            out.extend_from_slice(entry);
            out.push(b'\t');
            out.extend_from_slice(path);
            out.push(0);
            if tag.first() == Some(&LEFT_OUT_TAG) {
                found.left_out.extend_from_slice(path);
                found.left_out.push(0);
            }
            let mut words = entry.split(|byte| *byte == b' ');
            let (mode, id) = (words.next(), words.next());
            if let Some(id) = id.filter(|_| mode != Some(b"160000")) {
                found.blobs.extend_from_slice(id);
                found.blobs.push(b'\n');
            }
        }
    }
    found
}

/// Puts what a private index says differently into the project's own, through the lock that is
/// held, and lets go. The private index itself is only listed, in the sandbox: its entries go
/// in by git, which checks each path, and only when the project holds the file they name. The
/// copy git changes has the time of the project's own index, by which git knows which files may
/// have changed in the second they were staged in, and git takes a file for one of them by its
/// time and size alone, as the least careful settings of a project do. An index git keeps in two
/// files becomes one, which git reads as well and splits again when the project's settings say so.
/// A file that is left out of the project's folder on purpose, as in a sparse checkout, stays left out.
/// A file that is left out of the project's folder on purpose, as in a sparse checkout, stays so.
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
    let git = taken.git.as_fd();
    let (wanted, mut beside) = listed(&work, git, private)?;
    let place = work.path(THEIRS).join(INDEX);
    let held = match &own {
        Some(own) => {
            let (entries, more) = listed(&work, git, own)?;
            beside.extend(more);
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
    let differs = difference(&held, &wanted);
    for (name, lines) in [
        (CHANGES, &differs.changes),
        (NEW, &differs.blobs),
        (LEFT_OUT, &differs.left_out),
    ] {
        work.write(name, lines).map_err(|_| FAILED)?;
    }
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
    let mut staging = vec![
        "-c",
        "core.trustctime=false",
        "-c",
        "core.checkStat=minimal",
        "-c",
        WHOLE,
    ];
    staging.extend(["update-index", "-z", "--index-info"]);
    let mut staging = Call::new(THEIRS, &staging).reading(CHANGES);
    staging.over = true;
    work.read(staging).map_err(|_| FAILED)?;
    if !differs.left_out.is_empty() {
        let marking = [
            "-c",
            WHOLE,
            "update-index",
            "--skip-worktree",
            "-z",
            "--stdin",
        ];
        let mut marking = Call::new(THEIRS, &marking).reading(LEFT_OUT);
        marking.over = true;
        work.read(marking).map_err(|_| FAILED)?;
    }
    let mut refresh = Call::new(
        THEIRS,
        &[
            "-c",
            WHOLE,
            "update-index",
            "-q",
            "--ignore-submodules",
            "--refresh",
        ],
    );
    refresh.over = true;
    let _only_faster = work.run(&refresh, &mut || None);

    for name in beside {
        let _put_there_twice = std::fs::remove_file(work.path(&name));
    }
    if entries_of(&work)? != wanted {
        return Err(FAILED);
    }
    let whole = std::fs::read(&place).map_err(|_| FAILED)?;
    taken.held.fill(&whole).map_err(|_| FAILED)?;
    publish.reached("filled");
    taken.held.put().map_err(|_| FAILED)
}
