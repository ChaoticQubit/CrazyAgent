use std::path::Path;

use kernel_sandbox::extra_paths::{self, LinuxRead};
use sdk::generated::project_policy::{FolderRead, ReadFolder};

/// How an agent started now on Linux reads each extra folder of a project, by the checks and the
/// limits its launch applies. Inputs: the saved folders, the project's folder, the host's state root
/// and whether agents here can be given a folder file by file. Output: one answer a folder, in order.
pub(super) fn told(
    saved: &[String],
    project: &Path,
    state_root: &Path,
    by_file: bool,
) -> Vec<ReadFolder> {
    let read =
        |path: &str| match extra_paths::checked(&crate::layout::HOST_ACCESS, path, state_root) {
            Err("read_path_missing") => FolderRead::Missing,
            Err("read_path_not_folder") => FolderRead::NotFolder,
            Err("read_path_credentials") => FolderRead::Credentials,
            Err(_) => FolderRead::Refused,
            Ok(folder) => match extra_paths::linux_read(&folder, project) {
                LinuxRead::Whole => FolderRead::Whole,
                LinuxRead::Listed | LinuxRead::Unlisted if !by_file => FolderRead::NeedsLandlock,
                LinuxRead::Listed => FolderRead::Listed,
                LinuxRead::Unlisted => FolderRead::Unlisted,
                LinuxRead::TooMany => FolderRead::TooMany,
                LinuxRead::TooDeep => FolderRead::TooDeep,
                LinuxRead::Unreadable => FolderRead::Unreadable,
            },
        };
    saved
        .iter()
        .map(|path| ReadFolder {
            path: path.clone(),
            read: read(path),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    /// Scratch space with a project, the host's folder and folders beside them.
    struct Case {
        _scratch: tempfile::TempDir,
        root: PathBuf,
    }

    impl Case {
        fn new() -> Self {
            let scratch = tempfile::tempdir().unwrap();
            let root = kernel_sandbox::paths::canonical(scratch.path()).unwrap();
            for folder in ["project", "state"] {
                fs::create_dir(root.join(folder)).unwrap();
            }
            Self {
                _scratch: scratch,
                root,
            }
        }

        fn told(&self, folders: &[&Path], by_file: bool) -> Vec<FolderRead> {
            let saved: Vec<String> = folders
                .iter()
                .map(|folder| folder.to_str().unwrap().to_owned())
                .collect();
            let (project, state) = (self.root.join("project"), self.root.join("state"));
            let told = told(&saved, &project, &state, by_file);
            let paths: Vec<&String> = told.iter().map(|folder| &folder.path).collect();
            assert_eq!(paths, saved.iter().collect::<Vec<_>>());
            told.into_iter().map(|folder| folder.read).collect()
        }
    }

    #[test]
    fn a_folder_over_the_limit_is_told_as_left_out() {
        let case = Case::new();
        let (large, small) = (case.root.join("large"), case.root.join("small"));
        fs::create_dir(&large).unwrap();
        fs::create_dir(&small).unwrap();
        for file in 0..=32_768 {
            fs::File::create(large.join(file.to_string())).unwrap();
        }
        let told = case.told(&[&large, &small], true);
        assert_eq!(told, [FolderRead::TooMany, FolderRead::Listed]);
        fs::remove_file(large.join("0")).unwrap();
        assert_eq!(case.told(&[&large], true), [FolderRead::Listed]);
    }

    #[test]
    fn each_other_reason_is_told_apart() {
        let case = Case::new();
        let folder = |path: &str| {
            let path = case.root.join(path);
            fs::create_dir_all(&path).unwrap();
            path
        };
        let deep = folder(&"deep/".repeat(66));
        let deep = deep.ancestors().nth(65).unwrap().to_owned();
        let keys = folder("keys/.aws").parent().unwrap().to_owned();
        let (inner, file) = (folder("project/docs"), case.root.join("file"));
        let (plain, gone) = (folder("plain"), case.root.join("gone"));
        fs::write(&file, "a").unwrap();
        let state = case.root.join("state");
        let folders: [&Path; 7] = [&deep, &keys, &inner, &file, &gone, &state, &plain];
        let wanted = |keys, plain| {
            [
                FolderRead::TooDeep,
                keys,
                FolderRead::Whole,
                FolderRead::NotFolder,
                FolderRead::Missing,
                FolderRead::Refused,
                plain,
            ]
        };
        let held = case.told(&folders, true);
        assert_eq!(held, wanted(FolderRead::Unlisted, FolderRead::Listed));
        let old = case.told(&folders, false);
        let none = || FolderRead::NeedsLandlock;
        assert_eq!(old, wanted(none(), none()));
    }
}
