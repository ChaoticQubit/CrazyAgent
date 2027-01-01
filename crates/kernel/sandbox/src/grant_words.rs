use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

/// How many entries of one folder in a row are named together rather than each by its own path.
const TOGETHER_MIN: usize = 64;

/// The most bytes of names in one argument, below the 128 KiB Linux takes for one.
const NAMES_BYTES: usize = 96 * 1024;

/// The helper words for granted paths, in their order: one flag and the path for each, but for many
/// entries of one folder in a row another flag, the folder and their names with a `/` between them,
/// which no name holds. So a folder of many entries fits the arguments Linux and bubblewrap take.
/// Inputs: the paths, the flag of one path and that of many. Output: the words.
pub(crate) fn words(paths: &[PathBuf], one: &str, many: &str) -> Vec<OsString> {
    let mut words: Vec<OsString> = Vec::new();
    for beside in paths.chunk_by(|a, b| a.parent() == b.parent()) {
        let folder = beside[0].parent();
        let (Some(folder), true) = (folder, beside.len() >= TOGETHER_MIN) else {
            for path in beside {
                words.extend([one.into(), path.into()]);
            }
            continue;
        };
        let mut names: Vec<u8> = Vec::new();
        for path in beside {
            let name = path.file_name().unwrap_or_default().as_bytes();
            assert!(!name.is_empty(), "a granted entry has a name");
            if !names.is_empty() && names.len() + 1 + name.len() > NAMES_BYTES {
                let full = OsString::from_vec(std::mem::take(&mut names));
                words.extend([many.into(), folder.into(), full]);
            }
            if !names.is_empty() {
                names.push(b'/');
            }
            names.extend_from_slice(name);
        }
        words.extend([many.into(), folder.into(), OsString::from_vec(names)]);
    }
    words
}

/// Reads entries of one folder that are named together. Inputs: the folder and the names as
/// [`words`] gives them. Output: their paths, or the reason, as for a name that leads elsewhere.
pub(crate) fn read(folder: &Path, names: &OsStr) -> Result<Vec<PathBuf>, String> {
    names
        .as_bytes()
        .split(|byte| *byte == b'/')
        .map(|name| match name {
            b"" | b"." | b".." => Err(format!(
                "an entry of {} named with others has no plain name",
                folder.display()
            )),
            name => Ok(folder.join(OsStr::from_bytes(name))),
        })
        .collect()
}

/// How many bytes the names of some paths take. Input: the paths. Output: the bytes.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn bytes(paths: &[PathBuf]) -> usize {
    paths
        .iter()
        .filter_map(|path| path.file_name())
        .map(|name| name.len() + 1)
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The paths some words name. Input: the words.
    fn named(words: &[OsString]) -> Vec<PathBuf> {
        let mut rest = words.iter();
        let mut paths = Vec::new();
        while let Some(flag) = rest.next() {
            let path = Path::new(rest.next().unwrap());
            match flag.to_str() {
                Some("--one") => paths.push(path.to_path_buf()),
                Some("--many") => paths.extend(read(path, rest.next().unwrap()).unwrap()),
                _ => panic!("{flag:?}"),
            }
        }
        paths
    }

    #[test]
    fn few_entries_are_named_each_and_many_of_one_folder_together_in_their_order() {
        let odd = OsStr::from_bytes(b"new\nline \xff");
        let mut paths = vec![PathBuf::from("/dev/null"), PathBuf::from("/w/home")];
        paths.extend((0..TOGETHER_MIN - 2).map(|at| PathBuf::from(format!("/w/few/{at}"))));
        let few = words(&paths, "--one", "--many");
        assert_eq!(few.len(), 2 * paths.len());
        assert!(!few.contains(&"--many".into()));
        assert_eq!(named(&few), paths);
        paths.extend((0..5_000).map(|at| PathBuf::from(format!("/w/p/{at}{}", "n".repeat(200)))));
        paths.push(Path::new("/w/p").join(odd));
        paths.push(PathBuf::from("/w/last"));
        let many = words(&paths, "--one", "--many");
        assert_eq!(named(&many), paths);
        assert!(many.len() < 200, "{}", many.len());
        assert!(many.iter().all(|word| word.len() <= NAMES_BYTES));
        assert!(bytes(&paths) > 5_000 * 200);
        assert_eq!(bytes(&paths[..2]), "null/home/".len());
    }

    #[test]
    fn a_name_that_leads_out_of_the_folder_is_refused() {
        for names in ["", ".", "..", "a/../b", "a//b", "/etc", "a/"] {
            assert!(
                read(Path::new("/w"), OsStr::new(names)).is_err(),
                "{names:?}"
            );
        }
        let plain = read(Path::new("/w"), OsStr::new("a/..b")).unwrap();
        assert_eq!(plain, ["/w/a", "/w/..b"].map(PathBuf::from));
    }
}
