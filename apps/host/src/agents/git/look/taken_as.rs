use std::collections::BTreeSet;
use std::io::{self, Read as _};
use std::time::{Duration, SystemTime};

use kernel_storage::folder::{Below, folders_of};
use landing::Lease;
use rustix::fs::{AtFlags, Stat, fstat, statat};
use rustix::io::Errno;

use super::super::Git;
use crate::agents::land::way::Way;

/// The file of a folder that says how git takes the files there and below.
const ATTRIBUTES: &[u8] = b".gitattributes";

/// The file of a repository that says so for all of its copies, below its git folder.
const OF_ALL: &[u8] = b"info/attributes";

/// The most bytes of that file that are read.
const BYTES_MAX: u64 = 1 << 20;

/// How much older than a look a file is at the least that is taken to have been as it is all through
/// the look, more than what the clock of a disk is behind.
pub(super) const OLDER: Duration = Duration::from_millis(100);

/// A folder with a file of attributes, and what tells that file from itself after any change: its
/// number on the disk, its size and its times.
type Found = (Vec<u8>, (u64, i64, [(i64, i64); 2]));

/// When a file was last written, and when that or anything else of it changed.
#[allow(clippy::unnecessary_cast)]
fn times(of: &Stat) -> [(i64, i64); 2] {
    [
        (of.st_mtime as i64, of.st_mtime_nsec as i64),
        (of.st_ctime as i64, of.st_ctime_nsec as i64),
    ]
}

/// The folder a path is a file of attributes in, none for any other path.
fn folder_of(path: &[u8]) -> Option<&[u8]> {
    let folder = path.strip_suffix(ATTRIBUTES)?;
    match folder.is_empty() {
        true => Some(folder),
        false => folder.strip_suffix(b"/"),
    }
}

/// What says how git takes the files in some folders of a copy, beside its settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Attributes(Vec<Found>);

impl Attributes {
    /// Looks for them. Inputs: the copy and the folders, sorted. Output: them, or the failure.
    #[allow(clippy::unnecessary_cast)]
    pub(super) fn of(copy: &Below, folders: &BTreeSet<Vec<u8>>) -> io::Result<Self> {
        let mut way = Way::new(copy);
        let mut all = Vec::new();
        for path in folders {
            let Some(folder) = way.to(path)? else {
                continue;
            };
            let found: Stat = match statat(folder, ATTRIBUTES, AtFlags::SYMLINK_NOFOLLOW) {
                Err(Errno::NOENT) => continue,
                found => found?,
            };
            let one = (found.st_ino as u64, found.st_size as i64, times(&found));
            all.push((path.clone(), one));
        }
        Ok(Self(all))
    }

    /// Whether git found these and no others all through a look. One the index holds and that is not on
    /// the disk may lie outside a sparse checkout, or was there until a moment ago. Inputs: the copy, the
    /// paths the index holds and when the look began. Output: no also where it cannot be told.
    pub(super) fn were_all<'a>(
        &self,
        copy: &Below,
        held: impl Iterator<Item = &'a [u8]>,
        began: SystemTime,
    ) -> bool {
        let since = began.duration_since(SystemTime::UNIX_EPOCH).ok();
        let Some(until) = since.and_then(|since| since.checked_sub(OLDER)) else {
            return false;
        };
        let older = |(seconds, nanos): (i64, i64)| {
            u64::try_from(seconds).is_ok_and(|seconds| {
                (seconds, nanos) < (until.as_secs(), i64::from(until.subsec_nanos()))
            })
        };
        let mut way = Way::new(copy);
        let mut gone_before = |folder: &[u8]| {
            let mut near = None;
            for path in std::iter::once(&b""[..])
                .chain(folders_of(folder))
                .chain([folder])
            {
                let Ok(Some(there)) = way.to(path) else {
                    break;
                };
                near = fstat(there).ok().map(|found| times(&found));
            }
            near.is_some_and(|[_, changed]| older(changed))
        };
        self.0
            .iter()
            .all(|(_, (_, _, [_, changed]))| older(*changed))
            && held.filter_map(folder_of).all(|folder| {
                let has = |(path, _): &Found| path[..].cmp(folder);
                self.0.binary_search_by(has).is_ok() || gone_before(folder)
            })
    }

    /// The bytes they take.
    pub(super) fn bytes(&self) -> usize {
        let of = |(folder, _): &Found| size_of::<Found>() + folder.len();
        self.0.iter().map(of).sum()
    }
}

impl Git<'_> {
    /// What says for a whole copy how git takes its files: the settings that were read before it was
    /// staged, and the attributes of the project for all of its copies. No git runs for it but where a
    /// staging would run it too. Input: the lease of the copy. Output: the bytes of all of them, none
    /// where they cannot be read.
    pub(super) fn taken_as(&self, lease: &Lease) -> Option<Vec<u8>> {
        let mut all = self.settings_of_files(lease).ok()?;
        let folder = Below::open(&self.root.join(".git")).ok()?;
        if let Some(file) = folder.file(OF_ALL).ok()? {
            let mut bytes = Vec::new();
            file.take(BYTES_MAX + 1).read_to_end(&mut bytes).ok()?;
            if bytes.len() as u64 > BYTES_MAX {
                return None;
            }
            all.push(0);
            all.extend(bytes);
        }
        Some(all)
    }
}
