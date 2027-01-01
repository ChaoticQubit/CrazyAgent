use crate::profile::consts::CREDENTIAL_NAMES;
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags};
use rustix::io::Errno;
use std::ffi::{CStr, OsStr};
use std::fmt;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

/// The most entries of one granted folder a launch goes through, each file of which it grants by
/// itself.
pub(crate) const ENTRIES_MAX: usize = 32_768;

/// How many folders deep a granted folder is gone through, one open folder for each.
const DEPTH_MAX: usize = 64;

/// What a granted folder holds that a launch may give: a file, by its open folder and its name
/// there, and a folder that may be listed with all below it.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) enum Found<'a> {
    File(BorrowedFd<'a>, &'a CStr),
    Listed(BorrowedFd<'a>),
}

/// Why a folder is not read file by file: it holds more entries than a launch goes through, or
/// folders further down, or something of it could not be read or given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Unfit {
    Many(PathBuf, usize),
    Deep(PathBuf),
    Failed(String),
}

impl fmt::Display for Unfit {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Many(top, most) => {
                write!(out, "{} holds more than {most} entries", top.display())
            }
            Self::Deep(top) => {
                let top = top.display();
                write!(out, "{top} holds folders more than {DEPTH_MAX} deep")
            }
            Self::Failed(reason) => out.write_str(reason),
        }
    }
}

/// Goes through a folder the sandbox reads file by file and hands out each file whose path ends with
/// none of [`CREDENTIAL_NAMES`] and lies below none, and each folder that holds no folder of such a
/// name, as a right to list one is a right to list all below it. What is mounted below the folder is
/// gone through with it. A grant is of the file itself, so one with more names is read by each of
/// them, a credential's name and one outside the folder included. A link, a folder of `others` and
/// what this user cannot open are passed over. A file made later is in no grant, whatever its name.
/// Inputs: the folder, its path, the folders that have grants of their own, the most entries to go
/// through and what takes each. Output: whether the folder itself may be listed, or the reason.
pub(crate) fn each(
    folder: OwnedFd,
    path: &Path,
    others: &[PathBuf],
    most: usize,
    take: &mut dyn FnMut(Found<'_>) -> Result<(), String>,
) -> Result<bool, Unfit> {
    assert!(path.is_absolute());
    let mut walk = Walk {
        top: path,
        others,
        most,
        left: most,
        take,
    };
    walk.below(folder, path, DEPTH_MAX)
}

struct Walk<'a> {
    top: &'a Path,
    others: &'a [PathBuf],
    most: usize,
    left: usize,
    take: &'a mut dyn FnMut(Found<'_>) -> Result<(), String>,
}

impl Walk<'_> {
    /// Goes through one folder. Inputs: it, open for reading, its path and how much deeper the walk
    /// may go. Output: whether it and all below it may be listed, or the reason the walk ends.
    fn below(&mut self, folder: OwnedFd, path: &Path, deeper: usize) -> Result<bool, Unfit> {
        let unread = |error: Errno| Unfit::Failed(format!("{}: {error}", path.display()));
        let mut listed = true;
        for entry in Dir::read_from(&folder).map_err(unread)? {
            let entry = entry.map_err(unread)?;
            let name = entry.file_name();
            if matches!(name.to_bytes(), b"." | b"..") {
                continue;
            }
            let Some(left) = self.left.checked_sub(1) else {
                return Err(Unfit::Many(self.top.to_path_buf(), self.most));
            };
            self.left = left;
            let at = path.join(OsStr::from_bytes(name.to_bytes()));
            let kind = match entry.file_type() {
                FileType::Unknown => {
                    match rustix::fs::statat(&folder, name, AtFlags::SYMLINK_NOFOLLOW) {
                        Ok(stat) => FileType::from_raw_mode(stat.st_mode),
                        Err(_) => continue,
                    }
                }
                kind => kind,
            };
            match kind {
                FileType::Directory if credential(&at) => listed = false,
                FileType::RegularFile if !credential(&at) => {
                    (self.take)(Found::File(folder.as_fd(), name)).map_err(Unfit::Failed)?;
                }
                FileType::Directory if !self.others.contains(&at) => {
                    let Some(deeper) = deeper.checked_sub(1) else {
                        return Err(Unfit::Deep(self.top.to_path_buf()));
                    };
                    match rustix::fs::openat(&folder, name, READING, Mode::empty()) {
                        Ok(next) => listed &= self.below(next, &at, deeper)?,
                        Err(
                            Errno::ACCESS
                            | Errno::PERM
                            | Errno::NOENT
                            | Errno::NOTDIR
                            | Errno::LOOP,
                        ) => {}
                        Err(error) => {
                            return Err(Unfit::Failed(format!("{}: {error}", at.display())));
                        }
                    }
                }
                _ => {}
            }
        }
        if listed {
            (self.take)(Found::Listed(folder.as_fd())).map_err(Unfit::Failed)?;
        }
        Ok(listed)
    }
}

/// How a folder is opened to be gone through.
pub(crate) const READING: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// Whether a path ends with a name credentials are kept under, in any case of its letters. Input:
/// the path. Output: the answer.
fn credential(path: &Path) -> bool {
    CREDENTIAL_NAMES.iter().any(|name| {
        let mut ends = path.components().rev();
        name.split('/').rev().all(|part| {
            matches!(ends.next(), Some(Component::Normal(end)) if end.eq_ignore_ascii_case(part))
        })
    })
}

/// Whether a launch can read a folder file by file ([`each`]). Inputs: the folder and the folders
/// that have grants of their own. Output: whether the folder itself may be listed, or the reason.
pub(crate) fn fits(path: &Path, others: &[PathBuf]) -> Result<bool, Unfit> {
    let folder = rustix::fs::open(path, READING, Mode::empty())
        .map_err(|error| Unfit::Failed(format!("{}: {error}", path.display())))?;
    each(folder, path, others, ENTRIES_MAX, &mut |_| Ok(()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::fs;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::MetadataExt;

    /// Goes through a folder. Output: the files handed out, by path, and the folders that may be
    /// listed, or the reason.
    fn gone_through(
        top: &Path,
        others: &[PathBuf],
        most: usize,
    ) -> Result<(BTreeSet<String>, BTreeSet<String>), Unfit> {
        let mut inodes = Vec::new();
        let mut left = vec![top.to_path_buf()];
        while let Some(path) = left.pop() {
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                left.extend(
                    fs::read_dir(&path)
                        .unwrap()
                        .map(|entry| entry.unwrap().path()),
                );
            }
            let name = path.strip_prefix(top).unwrap().to_str().unwrap().to_owned();
            inodes.push((meta.ino(), name));
        }
        let named = |inode: u64| {
            let found = inodes.iter().find(|(held, _)| *held == inode);
            found.unwrap().1.clone()
        };
        let (mut files, mut listed) = (BTreeSet::new(), BTreeSet::new());
        let folder = rustix::fs::open(top, READING, Mode::empty()).unwrap();
        each(folder, top, others, most, &mut |found| {
            let fresh = match found {
                Found::File(folder, name) => {
                    assert!(folder.as_raw_fd() > 2);
                    let stat = rustix::fs::statat(folder, name, AtFlags::SYMLINK_NOFOLLOW).unwrap();
                    files.insert(named(stat.st_ino as u64))
                }
                Found::Listed(folder) => {
                    listed.insert(named(rustix::fs::fstat(folder).unwrap().st_ino as u64))
                }
            };
            assert!(fresh, "one grant for each");
            Ok(())
        })
        .map(|top| {
            assert_eq!(top, listed.contains(""));
            (files, listed)
        })
    }

    fn made(names: &[&str]) -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let top = temp.path().canonicalize().unwrap().join("top");
        for name in names {
            let path = top.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "text").unwrap();
        }
        (temp, top)
    }

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn every_file_is_handed_out_but_those_credentials_are_kept_in() {
        let (_temp, top) = made(&[
            "tool",
            "lib/part.js",
            "lib/.npmrc",
            "lib/.NETRC",
            "lib/etc/npmrc",
            "lib/npmrc",
            "home/.ssh/id",
            "home/.ssh/deep/id",
            "home/.config/gcloud/key",
            "home/.config/other",
            "home/plain/a",
            "credentials.toml",
            "project/src",
        ]);
        std::os::unix::fs::symlink(top.join("credentials.toml"), top.join("link")).unwrap();
        std::os::unix::fs::symlink("home", top.join("folder-link")).unwrap();
        let (files, listed) = gone_through(&top, &[top.join("project")], ENTRIES_MAX).unwrap();
        let given = [
            "tool",
            "lib/part.js",
            "lib/npmrc",
            "home/.config/other",
            "home/plain/a",
        ];
        assert_eq!(files, set(&given));
        assert_eq!(listed, set(&["lib", "lib/etc", "home/plain"]));
    }

    #[test]
    fn a_folder_with_no_credential_folder_may_be_listed_whole() {
        let (_temp, top) = made(&["tool", ".netrc", "lib/a"]);
        let (files, listed) = gone_through(&top, &[], ENTRIES_MAX).unwrap();
        assert_eq!(files, set(&["tool", "lib/a"]));
        assert_eq!(listed, set(&["", "lib"]));
        assert_eq!(fits(&top, &[]), Ok(true));
        fs::create_dir(top.join("lib/.ssh")).unwrap();
        assert_eq!(fits(&top, &[]), Ok(false));
    }

    #[test]
    fn a_folder_with_more_entries_or_deeper_ones_than_the_bounds_is_refused() {
        let (_temp, top) = made(&["a", "b", "c/d"]);
        gone_through(&top, &[], 4).unwrap();
        let refused = gone_through(&top, &[], 3).unwrap_err().to_string();
        assert!(refused.ends_with("holds more than 3 entries"), "{refused}");
        let deepest: PathBuf = std::iter::repeat_n("d", DEPTH_MAX).collect();
        fs::create_dir_all(top.join(&deepest)).unwrap();
        fits(&top, &[]).unwrap();
        fs::create_dir(top.join(&deepest).join("d")).unwrap();
        let refused = fits(&top, &[]).unwrap_err().to_string();
        assert!(refused.contains("folders more than"), "{refused}");
        let missing = fits(&top.join("none"), &[]).unwrap_err().to_string();
        assert!(missing.contains("none"), "{missing}");
    }
}
