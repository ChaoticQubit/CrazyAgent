use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use crate::layout::{HOST_HOOKS, open_up, remove_folder};
#[cfg(unix)]
use crate::plain_file;
#[cfg(unix)]
use kernel_sandbox::toolchains::{GIT_FOLDER, GIT_PROGRAM, GitCopy, git_script, tmp_path};

/// The refusal of a shell whose home keeps something that would run in it.
const STAYS: &str = "terminal_home_unwritable";

/// What the shells sh, bash, zsh, csh, tcsh, ksh, mksh and fish run or load on their own as they
/// start, end or take a line, by its place in the home.
const STARTUP: [&str; 29] = [
    ".zshenv",
    ".zshenv.zwc",
    ".zprofile",
    ".zprofile.zwc",
    ".zshrc",
    ".zshrc.zwc",
    ".zlogin",
    ".zlogin.zwc",
    ".zlogout",
    ".zlogout.zwc",
    ".zcompdump",
    ".zcompdump.zwc",
    ".profile",
    ".bash_profile",
    ".bash_login",
    ".bashrc",
    ".bash_logout",
    ".inputrc",
    ".cshrc",
    ".tcshrc",
    ".login",
    ".logout",
    ".kshrc",
    ".mkshrc",
    ".config/fish",
    ".local/share/fish/vendor_conf.d",
    ".local/share/fish/vendor_functions.d",
    ".local/share/fish/vendor_completions.d",
    ".local/share/fish/generated_completions",
];

/// The settings in a home by which git, cargo, npm and yarn run a program.
#[cfg(any(target_os = "linux", all(test, unix)))]
const TOOL_SETTINGS: [&str; 8] = [
    ".gitconfig",
    ".config/git",
    ".cargo/config",
    ".cargo/config.toml",
    ".cargo/bin",
    ".npmrc",
    ".yarnrc",
    ".yarnrc.yml",
];

/// Where a home holds a user's own Python packages, one folder for each version.
#[cfg(any(target_os = "linux", all(test, unix)))]
const PYTHON_PARENT: &str = ".local/lib";
#[cfg(any(target_os = "linux", all(test, unix)))]
const PYTHON: &str = "python";

/// The git settings each shell on Linux starts with: names with accents are printed as they are.
#[cfg(any(target_os = "linux", all(test, unix)))]
const GIT_SETTINGS: &str = "[core]\n\tquotePath = false\n";

/// Whether a folder is at a path, no for a link to one, or none when nothing is there.
fn kind(path: &Path) -> io::Result<Option<bool>> {
    match fs::symlink_metadata(path) {
        Ok(found) => Ok(Some(found.is_dir())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Removes what has a name, a folder with all it holds, without following a link. Input: a path
/// with no link above its name. Output: done, also when nothing is there.
fn removed(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return remove_folder(path);
    #[cfg(not(unix))]
    match kind(path)? {
        None => Ok(()),
        Some(true) => fs::remove_dir_all(path),
        Some(false) => fs::remove_file(path),
    }
}

/// The folder at a place below a base. A link or a file on the way is removed, so nothing is
/// reached through it, and a folder a shell shut is opened up. Inputs: the base and the place.
/// Output: the folder, or none when it is not there.
fn folder_at(base: &Path, place: &Path) -> io::Result<Option<PathBuf>> {
    let mut at = base.to_path_buf();
    for part in std::iter::once(None).chain(place.components().map(Some)) {
        at.extend(part);
        let Some(is_folder) = kind(&at)? else {
            return Ok(None);
        };
        match part {
            _ if is_folder => {}
            None => return Err(io::ErrorKind::NotADirectory.into()),
            Some(_) => return removed(&at).map(|()| None),
        }
        #[cfg(unix)]
        open_up(&at)?;
    }
    Ok(Some(at))
}

/// Removes what is at a place below a base, as [`folder_at`] reaches the folder it is in.
fn cleared(base: &Path, place: &str) -> io::Result<()> {
    let place = Path::new(place);
    let (Some(parent), Some(name)) = (place.parent(), place.file_name()) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    match folder_at(base, parent)? {
        Some(folder) => removed(&folder.join(name)),
        None => Ok(()),
    }
}

/// Removes every entry of a folder below a base but those that stay. Inputs: the base, the
/// folder's place and which entries stay.
#[cfg(unix)]
fn emptied(base: &Path, place: &str, stays: impl Fn(&Path) -> bool) -> io::Result<()> {
    let Some(folder) = folder_at(base, Path::new(place))? else {
        return Ok(());
    };
    for entry in fs::read_dir(folder)? {
        let entry = entry?.path();
        if !stays(&entry) {
            removed(&entry)?;
        }
    }
    Ok(())
}

/// Leaves in the folder that stands first on a shell's search path only the `git` the host writes
/// there, where it writes one and no shell changed it. Inputs: the shell's home and the text of the
/// host's `git`, if it writes one.
#[cfg(unix)]
fn clear_programs(home: &Path, git: Option<&str>) -> io::Result<()> {
    emptied(&tmp_path(home), GIT_FOLDER, |entry| {
        let same = |text: &str| {
            plain_file::bytes(entry, text.len() as u64).is_ok_and(|held| held == text.as_bytes())
        };
        entry.ends_with(GIT_PROGRAM) && git.is_some_and(same)
    })
}

/// Logs why something stays and names it by [`STAYS`].
fn stays(error: &io::Error) -> &'static str {
    eprintln!("{STAYS} {error}");
    STAYS
}

/// Removes from a shell home the host made the files of [`STARTUP`], a folder with such a name
/// too, and from the folder first on its search path every program the host did not put there, so
/// none of them runs when the next shell starts. What else a shell left in its home stays. Inputs:
/// the home and the host's state root, both canonical. Output: unit, or a code when one stays; a
/// home that is not strictly inside the state root is left as it is.
pub(crate) fn remove_shell_startup(home: &Path, state_root: &Path) -> Result<(), &'static str> {
    if home == state_root || !home.starts_with(state_root) {
        return Ok(());
    }
    let cleared = STARTUP.iter().try_for_each(|name| cleared(home, name));
    #[cfg(unix)]
    let cleared = cleared.and_then(|()| {
        let real = (HOST_HOOKS.toolchain.sandboxed_git)();
        clear_programs(home, git_script(real, GitCopy::Worker, false).as_deref())
    });
    cleared.map_err(|error| stays(&error))
}

/// Removes from a shell home the settings of [`TOOL_SETTINGS`] and the user's own Python packages,
/// whatever shell left them, and gives git the settings each shell starts with, one home at a time.
/// Input: the home, canonical and made by the host.
///
/// # Errors
///
/// A code when one of them stays or git's settings cannot be written.
#[cfg(any(target_os = "linux", all(test, unix)))]
pub(crate) fn reset_tool_settings(home: &Path) -> Result<(), &'static str> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    use std::sync::{Mutex, PoisonError};
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let python = |entry: &Path| {
        let name = entry.file_name().unwrap_or_default();
        name.as_encoded_bytes().starts_with(PYTHON.as_bytes())
    };
    let reset = || {
        TOOL_SETTINGS
            .iter()
            .try_for_each(|name| cleared(home, name))?;
        emptied(home, PYTHON_PARENT, |entry| !python(entry))?;
        let mut settings = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(home.join(TOOL_SETTINGS[0]))?;
        settings.write_all(GIT_SETTINGS.as_bytes())
    };
    reset().map_err(|error| stays(&error))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::plain_file::pipes::{pipe, soon};
    use kernel_sandbox::toolchains::make_tmp;
    use std::os::unix::fs::symlink;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// How often the folder first on the search path is cleared beside a program that changes it.
    const CLEARINGS: usize = 4_000;

    /// The host's `git` stays first on the search path as long as it is a file with the host's text,
    /// and goes with any other text, as a link and as a folder.
    #[test]
    fn a_git_a_shell_changed_does_not_stay_first_on_the_search_path() {
        let base = tempfile::tempdir().expect("a folder");
        let home = base.path().canonicalize().expect("a real folder");
        let bin = make_tmp(HOST_HOOKS.toolchain, &home)
            .expect("the temp folder")
            .join(GIT_FOLDER);
        fs::create_dir_all(&bin).expect("the folder");
        let (git, own) = (bin.join(GIT_PROGRAM), home.join("own"));
        fs::write(&own, "host").expect("a file");
        let cleared = || clear_programs(&home, Some("host")).expect("cleared");
        let plants: [&dyn Fn(); 4] = [
            &|| fs::write(&git, "host and more").expect("a file"),
            &|| fs::write(&git, "post").expect("a file"),
            &|| symlink(&own, &git).expect("a link"),
            &|| fs::create_dir(&git).expect("a folder"),
        ];
        let _none = fs::remove_file(&git);
        for (way, plant) in plants.iter().enumerate() {
            plant();
            cleared();
            assert_eq!(kind(&git).expect("read"), None, "way {way}");
        }
        fs::write(&git, "host").expect("a file");
        cleared();
        assert_eq!(fs::read(&git).expect("kept"), b"host");
        clear_programs(&home, None).expect("cleared");
        assert_eq!(kind(&git).expect("read"), None, "the host writes none");
        assert_eq!(fs::read(&own).expect("kept"), b"host");
        removed(&tmp_path(&home)).expect("removed");
    }

    /// Clears the folder first on the search path of a home over and over beside a program that runs
    /// `swap` as often. Inputs: what that program does, given the folder, the path of a named pipe
    /// and a free path, all on one disk. Fails the row when a clearing waits, and when none was done.
    fn cleared_beside(swap: fn(&Path, &Path, &Path)) {
        let base = tempfile::tempdir().expect("a folder");
        let home = base.path().canonicalize().expect("a real folder");
        let tmp = make_tmp(HOST_HOOKS.toolchain, &home).expect("the temp folder");
        let (bin, stage) = (tmp.join(GIT_FOLDER), tmp.join("stage"));
        fs::create_dir(&stage).expect("a folder");
        pipe(&stage.join("pipe"));
        let over = Arc::new(AtomicBool::new(false));
        let swapper = {
            let over = Arc::clone(&over);
            std::thread::spawn(move || {
                while !over.load(Ordering::SeqCst) {
                    let _there = fs::create_dir(&bin);
                    swap(&bin, &stage.join("pipe"), &stage.join("next"));
                }
            })
        };
        let at = home.clone();
        let cleared = soon(move || {
            let clear = || clear_programs(&at, Some("host")).is_ok();
            (0..CLEARINGS).filter(|_| clear()).count()
        });
        over.store(true, Ordering::SeqCst);
        swapper.join().expect("swapped");
        assert!(cleared > 0, "no clearing was done");
        removed(&tmp).expect("removed");
    }

    /// A named pipe that a program puts in the place of the host's `git` at any moment never makes
    /// the clearing wait.
    #[test]
    fn a_pipe_swapped_in_for_a_program_never_stops_the_clearing() {
        cleared_beside(|bin, pipe, next| {
            let git = bin.join(GIT_PROGRAM);
            let _host = fs::write(next, "host").and_then(|()| fs::rename(next, &git));
            let _pipe = fs::hard_link(pipe, next).and_then(|()| fs::rename(next, &git));
        });
    }

    /// A named pipe that a program puts in the place of the folder at any moment never makes the
    /// clearing wait.
    #[test]
    fn a_pipe_swapped_in_for_the_folder_never_stops_the_clearing() {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        cleared_beside(|bin, pipe, next| {
            let _planted = fs::write(bin.join("planted"), "");
            let _pipe = fs::hard_link(pipe, next);
            for _ in 0..2 {
                let _swapped = renameat_with(CWD, bin, CWD, next, RenameFlags::EXCHANGE);
            }
            let _gone = removed(next);
        });
    }
}
