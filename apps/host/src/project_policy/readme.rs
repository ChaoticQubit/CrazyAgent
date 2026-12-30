#[cfg(unix)]
use super::files::is_own_file;
use std::fs;
use std::io::Read;
use std::path::Path;

use sdk::generated::project_policy::Readme;

/// The usual README names at a project's root, the first one found being shown.
#[cfg(unix)]
const NAMES: [&str; 7] = [
    "README.md",
    "Readme.md",
    "readme.md",
    "README.markdown",
    "README",
    "README.txt",
    "README.rst",
];

/// The most bytes of a README that are shown.
const README_BYTES_MAX: usize = 24 * 1024;

/// Reads a project's README: the first of [`NAMES`] at the folder's root that is a regular
/// file of the host's user, opened through no link. Input: the canonical project folder.
/// Output: its name, at most `README_BYTES_MAX` bytes of UTF-8 cut at the last whole line,
/// and whether it was cut; none without one, for one that is not text or for a blank one.
pub(super) fn read(project: &Path) -> Option<Readme> {
    let (name, file) = found(project)?;
    let mut bytes = Vec::new();
    let most = u64::try_from(README_BYTES_MAX).expect("the bound fits u64");
    file.take(most + 1).read_to_end(&mut bytes).ok()?;
    let cut = bytes.len() > README_BYTES_MAX;
    bytes.truncate(README_BYTES_MAX);
    let mut text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => {
            let broken = error.utf8_error();
            if !cut || error.as_bytes().len() - broken.valid_up_to() > 3 {
                return None;
            }
            let mut bytes = error.into_bytes();
            bytes.truncate(broken.valid_up_to());
            String::from_utf8(bytes).ok()?
        }
    };
    if cut {
        text.truncate(text.rfind('\n').map_or(text.len(), |at| at + 1));
    }
    assert!(text.len() <= README_BYTES_MAX);
    if text.trim().is_empty() {
        return None;
    }
    Some(Readme {
        name: name.to_owned(),
        text: text.into_bytes(),
        cut,
    })
}

/// The first README of a project and its open file. Input: the project folder. Output: none
/// when the folder is a link or holds no README the host may read.
#[cfg(unix)]
fn found(project: &Path) -> Option<(&'static str, fs::File)> {
    use rustix::fs::{Mode, OFlags};
    let flags = OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY;
    let folder = rustix::fs::open(project, OFlags::DIRECTORY | flags, Mode::empty()).ok()?;
    let readable = |name: &'static str| {
        let opened = rustix::fs::openat(&folder, name, OFlags::NONBLOCK | flags, Mode::empty());
        let file = fs::File::from(opened.ok()?);
        is_own_file(&file)
            .is_ok_and(|own| own)
            .then_some((name, file))
    };
    NAMES.into_iter().find_map(readable)
}

/// The host has no judge of a file's owner on this system, so no README is read.
#[cfg(not(unix))]
fn found(_: &Path) -> Option<(&'static str, fs::File)> {
    None
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    use super::{README_BYTES_MAX, read};

    fn project() -> (tempfile::TempDir, PathBuf) {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let made = fs::canonicalize(scratch.path()).map(|base| base.join("project"));
        let made = made.expect("its canonical path");
        fs::create_dir(&made).expect("the project");
        (scratch, made)
    }

    fn shown(project: &std::path::Path) -> Option<(String, String, bool)> {
        read(project).map(|found| {
            (
                found.name,
                String::from_utf8(found.text).unwrap(),
                found.cut,
            )
        })
    }

    #[test]
    fn a_folder_or_a_pipe_named_as_a_readme_is_passed_over() {
        let (_temp, project) = project();
        fs::create_dir(project.join("README.md")).unwrap();
        let pipe = std::process::Command::new("/usr/bin/mkfifo")
            .arg(project.join("README.markdown"))
            .status()
            .unwrap();
        assert!(pipe.success());
        fs::write(project.join("README.txt"), "third").unwrap();
        assert_eq!(
            shown(&project).map(|read| read.0),
            Some("README.txt".to_owned())
        );
    }

    #[test]
    fn a_readme_that_is_a_link_to_a_file_outside_the_project_reads_as_none() {
        let (temp, project) = project();
        let outside = temp.path().join("secret.md");
        fs::write(&outside, "not yours").unwrap();
        symlink(&outside, project.join("README.md")).unwrap();
        assert_eq!(shown(&project), None);
    }

    #[test]
    fn no_link_is_followed_and_the_next_name_is_tried() {
        let (_temp, project) = project();
        fs::write(project.join("notes.md"), "inside").unwrap();
        symlink(project.join("notes.md"), project.join("README.md")).unwrap();
        assert_eq!(shown(&project), None);
        fs::create_dir(project.join("README.markdown")).unwrap();
        fs::write(project.join("README.txt"), "plain\n").unwrap();
        assert_eq!(
            shown(&project),
            Some(("README.txt".to_owned(), "plain\n".to_owned(), false))
        );
    }

    #[test]
    fn a_project_folder_that_became_a_link_is_not_read() {
        let (temp, project) = project();
        fs::write(project.join("README.md"), "moved").unwrap();
        let link = temp.path().join("link");
        symlink(&project, &link).unwrap();
        assert_eq!(shown(&link), None);
    }

    #[test]
    fn a_long_readme_is_cut_at_its_last_whole_line() {
        let (_temp, project) = project();
        let line = format!("{}\n", "a".repeat(999));
        fs::write(project.join("README.md"), line.repeat(30)).unwrap();
        let (_, text, cut) = shown(&project).unwrap();
        assert!(cut);
        assert_eq!(text, line.repeat(24));
        assert!(text.len() <= README_BYTES_MAX);
        fs::write(
            project.join("README.md"),
            format!("a{}", "é".repeat(20_000)),
        )
        .unwrap();
        let (_, text, cut) = shown(&project).unwrap();
        assert_eq!((text.len(), cut), (README_BYTES_MAX - 1, true));
        let mut broken = vec![b'a'; README_BYTES_MAX + 10];
        broken[README_BYTES_MAX - 2] = 0xff;
        fs::write(project.join("README.md"), broken).unwrap();
        let (_, text, cut) = shown(&project).unwrap();
        assert_eq!((text.len(), cut), (README_BYTES_MAX - 2, true));
    }

    #[test]
    fn a_readme_that_is_blank_or_not_text_reads_as_none() {
        let (_temp, project) = project();
        for bytes in [&b"  \n\t\n"[..], &[b'a', 0xff, b'b'][..], &[b'a', 0xc3][..]] {
            fs::write(project.join("README.md"), bytes).unwrap();
            assert_eq!(shown(&project), None, "{bytes:?}");
        }
    }
}
