use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::time::{Duration, Instant};

use kernel_processes::spawn_gate;
use kernel_sandbox::hidden_paths;
use sdk::Refusal;
use sdk::generated::project_policy::FileList;

use super::{failed, rejected, tracked_git};

/// The longest query and the longest listed path, in bytes.
const QUERY_BYTES_MAX: usize = 256;
const PATH_BYTES_MAX: usize = 512;

/// How long one listing runs, how much of git's answer it reads and how many paths it gives.
#[derive(Clone, Copy)]
struct Bounds {
    time: Duration,
    bytes: usize,
    found: usize,
}

/// The bytes of git's answer read at a time.
const CHUNK: usize = 64 * 1024;
const UNREADABLE: &str = "project_files_unreadable";

/// The characters that draw nothing or turn text around.
const UNSEEN: [std::ops::RangeInclusive<char>; 16] = [
    '\u{ad}'..='\u{ad}',
    '\u{34f}'..='\u{34f}',
    '\u{61c}'..='\u{61c}',
    '\u{115f}'..='\u{1160}',
    '\u{17b4}'..='\u{17b5}',
    '\u{180b}'..='\u{180f}',
    '\u{200b}'..='\u{200f}',
    '\u{202a}'..='\u{202e}',
    '\u{2060}'..='\u{206f}',
    '\u{3164}'..='\u{3164}',
    '\u{fe00}'..='\u{fe0f}',
    '\u{feff}'..='\u{feff}',
    '\u{ffa0}'..='\u{ffa0}',
    '\u{fff0}'..='\u{fffb}',
    '\u{1d173}'..='\u{1d17a}',
    '\u{e0000}'..='\u{e0fff}',
];

const BOUNDS: Bounds = Bounds {
    time: Duration::from_secs(5),
    bytes: 32 * 1024 * 1024,
    found: 200,
};

/// Lists a project's files by name: tracked and unignored untracked regular files whose path
/// holds the query in any case, reached through no link and outside every hidden folder.
/// Inputs: the canonical project folder, its saved hidden folders and the query. Output: the
/// paths, those whose own name holds the query first, whether the list was cut, and how many
/// matching files have a name a message cannot hold.
pub(super) fn list(project: &Path, hidden: &[String], query: &str) -> Result<FileList, Refusal> {
    listed(project, hidden, query, BOUNDS)
}

fn listed(
    project: &Path,
    hidden: &[String],
    query: &str,
    bounds: Bounds,
) -> Result<FileList, Refusal> {
    if query.len() > QUERY_BYTES_MAX || query.chars().any(char::is_control) {
        return Err(rejected("project_files_query_invalid"));
    }
    let deadline = Instant::now() + bounds.time;
    let mut kept = HashSet::new();
    for folder in hidden_paths::checked_all(hidden, project).map_err(rejected)? {
        kept.insert(identity(
            &fs::metadata(folder).map_err(|_| failed(UNREADABLE))?,
        ));
    }
    let wanted = query.to_lowercase();
    let (mut matching, mut more) = asked(project, &wanted, deadline, bounds.bytes)?;
    let (unwritable, rest): (Vec<_>, Vec<_>) =
        matching.into_iter().partition(|path| !writable(path));
    matching = rest;
    matching.sort_by_cached_key(|path| {
        let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
        (!name.contains(&wanted), path.len(), path.clone())
    });
    matching.dedup();
    let mut folders = HashMap::new();
    let mut paths = Vec::new();
    for path in matching {
        if Instant::now() >= deadline {
            more = true;
            break;
        }
        if !reachable(project, &path, &kept, &mut folders) {
            continue;
        }
        if paths.len() == bounds.found {
            more = true;
            break;
        }
        paths.push(path);
    }
    let mut left_out = 0u32;
    for path in unwritable {
        if Instant::now() >= deadline {
            more = true;
            break;
        }
        left_out += u32::from(reachable(project, &path, &kept, &mut folders));
    }
    assert!(paths.len() <= bounds.found);
    Ok(FileList {
        paths,
        more,
        left_out,
    })
}

/// Asks git for the project's files and keeps the listable ones that hold the query, until
/// the deadline or the byte bound, then ends git. Inputs: the project folder, the lowercased
/// query, the deadline and the bound. Output: the paths and whether git's answer was cut.
fn asked(
    project: &Path,
    wanted: &str,
    deadline: Instant,
    bytes_max: usize,
) -> Result<(Vec<String>, bool), Refusal> {
    let mut command = tracked_git(project)
        .map_err(|()| rejected("project_files_unavailable"))?
        .ok_or_else(|| rejected("project_files_no_git"))?;
    command
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .stdout(Stdio::piped());
    let mut child = spawn_gate::spawn(&mut command).map_err(|_| failed(UNREADABLE))?;
    let mut output = child.stdout.take().expect("stdout is piped");
    let (send, chunks) = sync_channel::<Vec<u8>>(4);
    std::thread::spawn(move || {
        let mut buffer = [0; CHUNK];
        while let Ok(read @ 1..) = output.read(&mut buffer) {
            if send.send(buffer[..read].to_vec()).is_err() {
                return;
            }
        }
    });
    let (mut found, mut rest, mut read, mut cut) = (Vec::new(), Vec::new(), 0, false);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            cut = true;
            break;
        }
        let chunk = match chunks.recv_timeout(left) {
            Ok(chunk) => chunk,
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                cut = true;
                break;
            }
        };
        let allowed = chunk.len().min(bytes_max - read);
        read += allowed;
        rest.extend_from_slice(&chunk[..allowed]);
        let ended = rest
            .iter()
            .rposition(|byte| *byte == 0)
            .map_or(0, |at| at + 1);
        for name in rest[..ended].split(|byte| *byte == 0) {
            if let Ok(path) = std::str::from_utf8(name)
                && listable(path)
                && path.to_lowercase().contains(wanted)
            {
                found.push(path.to_owned());
            }
        }
        rest.drain(..ended);
        if allowed < chunk.len() {
            cut = true;
            break;
        }
    }
    drop(chunks);
    if cut {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|_| failed(UNREADABLE))?;
    if !cut && !status.success() {
        return Err(failed(UNREADABLE));
    }
    Ok((found, cut))
}

/// Whether a path from git is a relative file path outside every `.git` and `.crazyagent`
/// folder.
fn listable(path: &str) -> bool {
    path.split('/').all(|part| {
        !matches!(part, "" | "." | "..")
            && !part.eq_ignore_ascii_case(".git")
            && !part.eq_ignore_ascii_case(".crazyagent")
    })
}

/// Whether a path can be typed into a message as it is or between quotes: short, with no quote
/// mark, control or unseen character and no white space but the plain space.
fn writable(path: &str) -> bool {
    let refused = |c: char| {
        c == '"'
            || c.is_control()
            || (c.is_whitespace() && c != ' ')
            || UNSEEN.iter().any(|held| held.contains(&c))
    };
    path.len() <= PATH_BYTES_MAX && !path.chars().any(refused)
}

/// Whether a path names a regular file reached from the project folder through folders that
/// are neither links nor hidden. Hidden folders are matched by the file system's identity, so
/// no spelling of a name reaches one. Inputs: the project, the path, the hidden folders and
/// the folders already judged.
fn reachable(
    project: &Path,
    path: &str,
    hidden: &HashSet<(u64, u64)>,
    folders: &mut HashMap<String, bool>,
) -> bool {
    for (at, _) in path.match_indices('/') {
        let folder = &path[..at];
        let open = *folders.entry(folder.to_owned()).or_insert_with(|| {
            fs::symlink_metadata(project.join(folder))
                .is_ok_and(|found| found.is_dir() && !hidden.contains(&identity(&found)))
        });
        if !open {
            return false;
        }
    }
    fs::symlink_metadata(project.join(path)).is_ok_and(|found| found.is_file())
}

#[cfg(unix)]
fn identity(found: &fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (found.dev(), found.ino())
}

#[cfg(not(unix))]
fn identity(_: &fs::Metadata) -> (u64, u64) {
    (0, 0)
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;
    use std::process::Command;

    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let done = Command::new("git")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(done.status.success(), "git {args:?} failed");
    }

    fn project() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap().join("project");
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q"]);
        (temp, root)
    }

    fn put(root: &Path, path: &str) {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "x").unwrap();
    }

    fn paths(root: &Path, hidden: &[String], query: &str) -> Vec<String> {
        list(root, hidden, query).unwrap().paths
    }

    fn sorted(mut paths: Vec<String>) -> Vec<String> {
        paths.sort();
        paths
    }

    fn code(refused: Refusal) -> String {
        match refused {
            Refusal::Rejected { code, .. } | Refusal::Failed { code, .. } => code,
            other => panic!("unexpected refusal: {other:?}"),
        }
    }

    #[test]
    fn tracked_and_untracked_files_are_listed_and_ignored_ones_are_not() {
        let (_temp, root) = project();
        put(&root, "src/main.rs");
        put(&root, ".github/ci.yml");
        put(&root, "notes.md");
        put(&root, "secret.env");
        fs::write(root.join(".gitignore"), "secret.env\n").unwrap();
        git(&root, &["add", "src/main.rs"]);
        let found = list(&root, &[], "").unwrap();
        assert_eq!(
            sorted(found.paths),
            [".github/ci.yml", ".gitignore", "notes.md", "src/main.rs"]
        );
        assert!(!found.more);
    }

    #[test]
    fn a_query_matches_any_case_and_a_file_name_match_comes_first() {
        let (_temp, root) = project();
        put(&root, "main/zzz.txt");
        put(&root, "src/deep/Main.rs");
        put(&root, "other.txt");
        assert_eq!(
            paths(&root, &[], "MAIN"),
            ["src/deep/Main.rs", "main/zzz.txt"]
        );
    }

    #[test]
    fn a_hidden_folders_file_a_linked_file_and_git_files_are_never_listed() {
        let (temp, root) = project();
        put(&root, "private/key.txt");
        put(&root, "private/tracked.txt");
        put(&root, "kept/real.txt");
        put(&root, ".crazyagent/state");
        put(&root, "sub/.GIT/config");
        let outside = temp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("passwd"), "x").unwrap();
        symlink(outside.join("passwd"), root.join("linked.txt")).unwrap();
        symlink(&outside, root.join("linked-folder")).unwrap();
        put(&root, "was/passwd");
        git(&root, &["add", "private/tracked.txt", "was/passwd"]);
        fs::remove_dir_all(root.join("was")).unwrap();
        symlink(&outside, root.join("was")).unwrap();
        let hidden = [root.join("private").to_str().unwrap().to_owned()];
        assert_eq!(paths(&root, &hidden, ""), ["kept/real.txt"]);
        assert!(paths(&root, &hidden, "config").is_empty());
    }

    #[test]
    fn a_hidden_folder_stays_hidden_when_the_index_spells_it_in_another_case() {
        let (_temp, root) = project();
        put(&root, "Private/key.txt");
        git(&root, &["add", "Private/key.txt"]);
        fs::rename(root.join("Private"), root.join("moved")).unwrap();
        fs::rename(root.join("moved"), root.join("private")).unwrap();
        let hidden = [root.join("private").to_str().unwrap().to_owned()];
        assert!(paths(&root, &hidden, "").is_empty());
    }

    #[test]
    fn a_hidden_folder_that_is_gone_refuses_the_list() {
        let (_temp, root) = project();
        put(&root, "a.txt");
        let hidden = [root.join("gone").to_str().unwrap().to_owned()];
        assert_eq!(
            code(list(&root, &hidden, "").unwrap_err()),
            "hidden_path_missing"
        );
    }

    #[test]
    fn a_name_with_spaces_is_listed_and_one_a_message_cannot_hold_is_counted() {
        let (_temp, root) = project();
        put(&root, "a b.txt");
        put(&root, "line\nbreak.txt");
        put(&root, "esc\u{1b}[201~.txt");
        put(&root, "sep\u{2028}.txt");
        put(&root, "turn\u{202e}txt.exe");
        put(&root, "zero\u{200b}.txt");
        put(&root, "q\"uote.txt");
        put(&root, "no\u{a0}break.txt");
        put(&root, "plain-\u{e9}.txt");
        put(&root, "private/hid\"den.txt");
        let hidden = [root.join("private").to_str().unwrap().to_owned()];
        let found = list(&root, &hidden, "").unwrap();
        assert_eq!(found.paths, ["a b.txt", "plain-\u{e9}.txt"]);
        assert_eq!(found.left_out, 7);
        assert_eq!(list(&root, &hidden, "plain").unwrap().left_out, 0);
    }

    #[test]
    fn a_repository_that_names_a_program_starts_none() {
        let (temp, root) = project();
        put(&root, "a.txt");
        git(&root, &["add", "a.txt"]);
        let marker = temp.path().join("ran");
        let program = temp.path().join("monitor.sh");
        fs::write(
            &program,
            format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        git(
            &root,
            &["config", "core.fsmonitor", program.to_str().unwrap()],
        );
        git(&root, &["status", "--porcelain"]);
        assert!(marker.exists(), "the program must run under a plain git");
        fs::remove_file(&marker).unwrap();
        assert_eq!(paths(&root, &[], ""), ["a.txt"]);
        assert!(!marker.exists());
    }

    #[test]
    fn a_list_cut_by_count_time_or_size_says_so() {
        let (_temp, root) = project();
        for n in 0..5 {
            put(&root, &format!("f{n}.txt"));
        }
        let cut = |bounds| listed(&root, &[], "", bounds).unwrap();
        let by_count = cut(Bounds { found: 3, ..BOUNDS });
        assert_eq!((by_count.paths.len(), by_count.more), (3, true));
        let exact = cut(Bounds { found: 5, ..BOUNDS });
        assert_eq!((exact.paths.len(), exact.more), (5, false));
        let by_size = cut(Bounds {
            bytes: 16,
            ..BOUNDS
        });
        assert_eq!((by_size.paths.len(), by_size.more), (2, true));
        let by_time = cut(Bounds {
            time: Duration::ZERO,
            ..BOUNDS
        });
        assert_eq!((by_time.paths.len(), by_time.more), (0, true));
    }

    #[test]
    fn a_folder_with_no_repository_and_a_query_out_of_bounds_are_refused() {
        let temp = tempfile::tempdir().unwrap();
        assert_eq!(
            code(list(temp.path(), &[], "").unwrap_err()),
            "project_files_no_git"
        );
        let (_temp, root) = project();
        for query in ["a\nb", &"q".repeat(257)] {
            assert_eq!(
                code(list(&root, &[], query).unwrap_err()),
                "project_files_query_invalid"
            );
        }
    }
}
