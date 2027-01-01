use kernel_processes::exec::TERMINAL_SHIM;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

/// Where the unified control group tree is mounted.
pub(crate) const MOUNT: &str = "/sys/fs/cgroup";

/// How the folder name of a run's control group starts.
const PREFIX: &str = "crazyagent-run-";

/// The helper argument that starts bubblewrap around a run.
const NEST: &str = "--nest";

/// How a command starts a run, as far as what ends its processes goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Start {
    /// Not through the sandbox helper.
    Bare,
    /// Through the helper into a process namespace, which ends with its first process.
    Nested,
    /// Through this helper alone, where a process in a session of its own outlives its group.
    Alone(PathBuf),
}

/// Reads how a command starts a run, itself or through [`TERMINAL_SHIM`]. Inputs: the command and
/// the helper's file name. Output: the way.
pub(crate) fn start_of(command: &Command, helper: &str) -> Start {
    let mut words: Vec<&OsStr> = std::iter::once(command.get_program())
        .chain(command.get_args())
        .collect();
    if words.len() > TERMINAL_SHIM.len()
        && words
            .iter()
            .zip(TERMINAL_SHIM)
            .all(|(at, part)| *at == part)
    {
        words.drain(..TERMINAL_SHIM.len());
    }
    let program = Path::new(words[0]);
    if program.file_name() != Some(OsStr::new(helper)) {
        return Start::Bare;
    }
    let mut flags = words[1..].iter().take_while(|word| **word != "--");
    if flags.any(|word| *word == NEST) {
        Start::Nested
    } else {
        Start::Alone(program.to_path_buf())
    }
}

/// The folder of the control group a process is in, under the unified tree. Input: the text of its
/// `/proc/<pid>/cgroup`. Output: the folder, or none where the unified tree does not hold the
/// process or names it by a path that leads out of the reader's own tree.
pub(crate) fn own(text: &str) -> Option<PathBuf> {
    let path = text.lines().find_map(|line| line.strip_prefix("0::/"))?;
    let below = Path::new(path);
    if path.ends_with(" (deleted)") || !plain(below) {
        return None;
    }
    Some(Path::new(MOUNT).join(below))
}

fn plain(path: &Path) -> bool {
    path.components()
        .all(|part| matches!(part, Component::Normal(_)))
}

/// The folder name of one run's control group. Inputs: the process that makes it and its count of
/// runs so far. Output: the name.
pub(crate) fn name(process: u32, run: u64) -> String {
    format!("{PREFIX}{process}-{run}")
}

/// Whether a path is one [`name`] gives below the unified tree, the only kind of group a stop ends.
/// Input: the path. Output: the answer.
pub(crate) fn is_run_group(path: &Path) -> bool {
    let number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    path.strip_prefix(MOUNT).is_ok_and(plain)
        && path
            .file_name()
            .and_then(OsStr::to_str)
            .and_then(|name| name.strip_prefix(PREFIX))
            .and_then(|numbers| numbers.split_once('-'))
            .is_some_and(|(process, run)| number(process) && number(run))
}

/// Whether a control group or one below it holds a process that has not ended. Input: the text of
/// its `cgroup.events`. Output: the answer, or none when the text does not say.
pub(crate) fn populated(text: &str) -> Option<bool> {
    let word = text
        .lines()
        .find_map(|line| line.strip_prefix("populated "))?;
    match word.trim() {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

/// Whether a process handle is of the first process of a process namespace below the reader's own,
/// the process whose exit says that the namespace holds none any more. Input: the text of the
/// handle's `/proc/self/fdinfo` file. Output: the answer, which is also yes for a process that is
/// gone, as the first process of the reader's own namespace never is while the reader runs.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn leads_namespace(told: &str) -> bool {
    let Some(numbers) = told.lines().find_map(|line| line.strip_prefix("NSpid:")) else {
        return false;
    };
    let numbers: Option<Vec<i32>> = numbers
        .split_whitespace()
        .map(|number| number.parse().ok())
        .collect();
    match numbers.as_deref() {
        Some([-1]) => true,
        Some([outer, .., 1]) => *outer > 1,
        _ => false,
    }
}

/// The file of a group that takes the processes moved into it.
pub(crate) const MEMBERS: &str = "cgroup.procs";

/// Gives this user its own rights back on a group and on each one above it, which any process of
/// the user may take away and which making, joining and removing a group below them needs. A group
/// of another user stays as it is. Inputs: the top of the tree, left as it is, and the group's
/// folder below it. Output: done, or why a group cannot be read or changed.
pub(crate) fn reopened(top: &Path, group: &Path) -> io::Result<()> {
    let below = group.strip_prefix(top).ok().filter(|below| plain(below));
    let below = below.ok_or(io::ErrorKind::InvalidInput)?;
    let mut at = top.to_path_buf();
    for part in below.components() {
        at.push(part);
        give_back(&at, 0o700)?;
    }
    give_back(&group.join(MEMBERS), 0o600)
}

/// Adds mode bits this user's own file or folder lacks. Inputs: its path and the bits. Output:
/// done, also for another user's and a link, or why it cannot be read or changed.
fn give_back(path: &Path, bits: u32) -> io::Result<()> {
    let stat = fs::symlink_metadata(path)?;
    let (own, mode) = (rustix::process::geteuid().as_raw(), stat.mode() & 0o7777);
    if stat.is_symlink() || stat.uid() != own || mode & bits == bits {
        return Ok(());
    }
    fs::set_permissions(path, fs::Permissions::from_mode(mode | bits))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_and_those_above_it_get_their_owners_rights_back_and_the_top_stays() {
        let temp = tempfile::tempdir().unwrap();
        let top = temp.path().join("top");
        let [slice, scope] = ["slice", "slice/scope"].map(|name| top.join(name));
        fs::create_dir_all(&scope).unwrap();
        fs::write(scope.join(MEMBERS), "").unwrap();
        let set = |path: &Path, mode| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        };
        let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o7777;
        set(&scope.join(MEMBERS), 0o444);
        set(&scope, 0);
        set(&slice, 0o055);
        set(&top, 0o555);
        reopened(&top, &scope).unwrap();
        assert_eq!(mode(&top), 0o555);
        assert_eq!((mode(&slice), mode(&scope)), (0o755, 0o700));
        assert_eq!(mode(&scope.join(MEMBERS)), 0o644);
        fs::create_dir(scope.join("run")).unwrap();
        fs::remove_dir(scope.join("run")).unwrap();
        for astray in [temp.path().to_path_buf(), scope.join("../../..")] {
            assert!(reopened(&top, &astray).is_err(), "{astray:?}");
        }
        assert!(reopened(&top, &top.join("gone")).is_err());
        set(&top, 0o755);
    }

    const HELPER: &str = "/opt/crazyagent/crazyagent-landlock";

    #[test]
    fn a_process_is_placed_by_its_unified_group_alone() {
        let own_of = |text: &str| own(text).map(|path| path.display().to_string());
        let desktop = "0::/user.slice/user@1000.service/app.slice/app-x.scope\n";
        let placed = "/sys/fs/cgroup/user.slice/user@1000.service/app.slice/app-x.scope";
        assert_eq!(own_of(desktop).as_deref(), Some(placed));
        assert_eq!(own_of("0::/\n").as_deref(), Some("/sys/fs/cgroup/"));
        let hybrid = "4:memory:/user.slice\n1:name=systemd:/user.slice\n0::/user.slice\n";
        assert_eq!(own_of(hybrid).as_deref(), Some("/sys/fs/cgroup/user.slice"));
        for unread in [
            "",
            "4:memory:/user.slice\n",
            "0::/../other.scope\n",
            "0::/gone.scope (deleted)\n",
            "0::relative\n",
        ] {
            assert_eq!(own_of(unread), None, "{unread:?}");
        }
    }

    #[test]
    fn a_group_is_empty_only_when_its_events_say_so() {
        assert_eq!(populated("populated 0\nfrozen 0\n"), Some(false));
        assert_eq!(populated("frozen 0\npopulated 1\n"), Some(true));
        for unread in ["", "frozen 0\n", "populated\n", "populated 2\n"] {
            assert_eq!(populated(unread), None, "{unread:?}");
        }
    }

    #[test]
    fn only_a_folder_made_for_one_run_is_a_run_group() {
        let own = Path::new("/sys/fs/cgroup/app.slice/app-x.scope");
        assert!(is_run_group(&own.join(name(4711, 0))));
        assert!(is_run_group(&own.join(name(u32::MAX, u64::MAX))));
        for other in [
            "/sys/fs/cgroup/app.slice/app-x.scope",
            "/sys/fs/cgroup",
            "/sys/fs/cgroup/app.slice/crazyagent-run-",
            "/sys/fs/cgroup/app.slice/crazyagent-run-1",
            "/sys/fs/cgroup/app.slice/crazyagent-run-1-",
            "/sys/fs/cgroup/app.slice/crazyagent-run-1-2-3",
            "/sys/fs/cgroup/app.slice/crazyagent-run-1-x",
            "/sys/fs/cgroup/app.slice/crazyagent-run-1-2/below",
            "/sys/fs/cgroup/../crazyagent-run-1-2",
            "/tmp/crazyagent-run-1-2",
            "crazyagent-run-1-2",
        ] {
            assert!(!is_run_group(Path::new(other)), "{other}");
        }
    }

    #[test]
    fn only_a_command_of_the_helper_has_a_run_and_only_its_own_flags_nest_it() {
        let start = |program: &str, args: &[&str]| {
            let mut command = Command::new(program);
            command.args(args);
            start_of(&command, "crazyagent-landlock")
        };
        let alone = || Start::Alone(PathBuf::from(HELPER));
        assert_eq!(start("/usr/bin/git", &["--nest"]), Start::Bare);
        assert_eq!(start("/usr/bin/bwrap", &["--", HELPER]), Start::Bare);
        assert_eq!(start(HELPER, &["--nest", "--", "/b"]), Start::Nested);
        let bridged = ["--bridge", "8080", "--nest", "--", "/b"];
        assert_eq!(start(HELPER, &bridged), Start::Nested);
        let agent = ["--read", "/usr", "--", "/bin/tool", "--nest"];
        assert_eq!(start(HELPER, &agent), alone());
        let [shim, words @ ..] = TERMINAL_SHIM;
        let on_terminal = |rest: &[&str]| start(shim, &[&words[..], rest].concat());
        assert_eq!(on_terminal(&[HELPER, "--", "/bin/tool"]), alone());
        assert_eq!(on_terminal(&[HELPER, "--nest", "--", "/b"]), Start::Nested);
        assert_eq!(on_terminal(&["/bin/zsh"]), Start::Bare);
        assert_eq!(on_terminal(&[]), Start::Bare);
    }

    #[test]
    fn only_the_first_process_of_a_namespace_below_stands_for_all_of_it() {
        let told = |numbers: &str| format!("pos:\t0\nflags:\t02000002\nPid:\t7\nNSpid:{numbers}\n");
        for first in ["\t4242\t1", "\t4242\t17\t1", "\t-1"] {
            assert!(leads_namespace(&told(first)), "{first:?}");
        }
        for other in [
            "",
            "\t1",
            "\t4242",
            "\t0",
            "\t4242\t2",
            "\t4242\t1\t2",
            "\t1\t1",
            "\t-1\t1",
            "\tx\t1",
        ] {
            assert!(!leads_namespace(&told(other)), "{other:?}");
        }
        assert!(!leads_namespace("pos:\t0\nPid:\t4242\n"));
    }
}
