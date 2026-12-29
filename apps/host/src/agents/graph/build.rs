//! One build of a graph, in two sandboxes without network. The first reads the project and
//! writes the committed files that may be read into a private folder, with a git folder of the
//! host's own, so no setting of the project is heard. The second reads that folder and the
//! tool, never the project, and writes the graph beside the files.

use std::ffi::OsString;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use kernel_processes::exec::{Owner, RunId, Runs};
use kernel_processes::spawn_gate;
use kernel_sandbox::engine_scratch::EngineScratch;
use kernel_sandbox::profile::installed::InstalledSandbox;
use kernel_sandbox::python_tool::PythonTool;

use super::super::SEQ;
use super::super::repository::{holds_private_key, named_secret};
use super::FOLDER;
use crate::layout::{HOST_HOOKS, HostLayout, looking_sandbox, tool_sandbox};
use crate::sdk_exec::{ExecCaps, Leaves, run_key, torn_down};

/// The folder of the running build's files, under the host's own.
pub(super) const SCRATCH: &str = "graph-work";

pub(super) const UNREADABLE: &str = "graph_files_unreadable";
pub(super) const TOO_LARGE: &str = "graph_project_too_large";
pub(super) const TOO_LONG: &str = "graph_took_too_long";
pub(super) const TOO_MUCH_MEMORY: &str = "graph_needed_too_much_memory";
pub(super) const FAILED: &str = "graph_build_failed";
pub(super) const STOPPED: &str = "graph_build_stopped";

/// The failures that come from the project's own files, so the same files give them again.
pub(super) const OF_THE_PROJECT: [&str; 5] =
    [UNREADABLE, TOO_LARGE, TOO_LONG, TOO_MUCH_MEMORY, FAILED];

const NO_SANDBOX: &str = "graph_sandbox_refused";

/// The folder of the files a graph is built from, in a build's own folder.
const SOURCE: &str = "project";
const GIT: &str = "git";
const LISTED: &str = "listed";
const KEPT: &str = "kept";

/// The wait between two looks at a running program.
const POLL: Duration = Duration::from_millis(50);
/// The wait between two looks at the memory a program holds.
const MEMORY_EVERY: Duration = Duration::from_secs(2);
/// The most bytes of the list of a project's files.
const LIST_BYTES_MAX: u64 = 64 << 20;
/// The most bytes of one file a graph is built from; a larger one is left out.
const SOURCE_FILE_BYTES_MAX: u64 = 2 << 20;
const PATH_BYTES_MAX: usize = 512;
/// The most bytes read of a program's first line, which is its process id.
const FIRST_LINE_BYTES_MAX: usize = 32;
/// The unit of the shell's limit on the size of a written file.
const BLOCK_BYTES: u64 = 512;

/// Says the process id, then starts a program at low priority with its input and output on
/// files and a limit on every file it writes.
const START: &str = "echo $$; ulimit -f \"$1\" || exit 125; from=$2; to=$3; shift 3; \
     exec /usr/bin/nice -n 10 \"$@\" <\"$from\" >\"$to\"";

/// What the tool is told: no network tips, no bytecode in its own folder, no packages of the
/// owner's, and few workers.
const TOOL_ENV: [&str; 4] = [
    "GRAPHIFY_NO_TIPS=1",
    "GRAPHIFY_MAX_WORKERS=2",
    "PYTHONDONTWRITEBYTECODE=1",
    "PYTHONNOUSERSITE=1",
];

const GIT_SETTINGS: [&str; 10] = [
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    "core.attributesFile=/dev/null",
    "core.excludesFile=/dev/null",
    "core.autocrlf=false",
    "core.symlinks=false",
    "core.protectHFS=true",
    "core.protectNTFS=true",
    "gc.auto=0",
    "maintenance.auto=false",
];

/// The endings of program sources, which may have a secret's word in their name.
const SOURCES: [&str; 34] = [
    "c", "cc", "cpp", "cs", "dart", "ex", "exs", "go", "h", "hpp", "java", "jl", "js", "jsx", "kt",
    "kts", "lua", "m", "mjs", "mm", "php", "pl", "py", "r", "rb", "rs", "scala", "sh", "sql",
    "svelte", "swift", "ts", "tsx", "vue",
];

/// The most a build may use.
#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    pub(super) time: Duration,
    pub(super) memory: u64,
    pub(super) files: usize,
    pub(super) bytes: u64,
}

impl Limits {
    pub(super) const USUAL: Self = Self {
        time: Duration::from_secs(600),
        memory: 2 << 30,
        files: 50_000,
        bytes: 512 << 20,
    };
}

/// What a build is made from: the project's folder, the commit, the folders its agents are
/// kept out of and the tool.
pub(super) struct Build<'a> {
    pub(super) layout: &'a HostLayout,
    pub(super) exec: &'a ExecCaps,
    pub(super) root: &'a Path,
    pub(super) tip: &'a str,
    pub(super) hidden: &'a [String],
    pub(super) tool: &'a PythonTool,
    pub(super) limits: Limits,
    pub(super) stopping: &'a dyn Fn() -> bool,
}

/// A finished build: the private folder that holds the tool's own, removed when dropped.
pub(super) struct Built(EngineScratch);

impl Built {
    /// The folder the tool's folder is in.
    pub(super) fn folder(&self) -> PathBuf {
        self.0.path().join(SOURCE)
    }
}

impl Drop for Built {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.0.path());
    }
}

/// One sandbox and the files of its runs, removed when dropped.
struct Room {
    leaves: Leaves,
    installed: InstalledSandbox,
}

impl Drop for Room {
    fn drop(&mut self) {
        torn_down(&self.leaves.folder, &self.leaves.profile);
    }
}

/// One start of a program: where it stands, its words, and the files it reads and writes.
struct Start<'s> {
    at: &'s Path,
    words: Vec<OsString>,
    from: &'s Path,
    to: &'s Path,
    file_bytes: u64,
}

impl Build<'_> {
    /// Builds the graph. Output: the folder it is in, not yet judged, or why there is none.
    pub(super) fn run(&self) -> Result<Built, &'static str> {
        let since = Instant::now();
        let mut drawn = [0_u8; 8];
        getrandom::fill(&mut drawn).map_err(|_| NO_SANDBOX)?;
        let name = format!("{:016x}", u64::from_be_bytes(drawn));
        let built = EngineScratch::make(&HOST_HOOKS, self.layout.state_root(), &[SCRATCH], &name)
            .map(Built)
            .map_err(refused)?;
        self.write_files(&built.0, since)?;
        fs::remove_dir_all(built.0.path().join(GIT)).map_err(|_| FAILED)?;
        let room = self.room(|leaves| {
            let tmp = leaves.folder.join("tmp");
            tool_sandbox(
                self.layout,
                &built.0,
                self.tool,
                &leaves.home,
                &tmp,
                &leaves.profile,
            )
        })?;
        let mut words: Vec<OsString> = vec!["/usr/bin/env".into()];
        words.extend(TOOL_ENV.map(OsString::from));
        words.extend([self.tool.program().into(), "update".into(), ".".into()]);
        let start = Start {
            at: &built.folder(),
            words,
            from: Path::new("/dev/null"),
            to: Path::new("/dev/null"),
            file_bytes: super::FILE_BYTES_MAX,
        };
        self.ran(&room, &built.0, &start, false, since)?
            .then_some(built)
            .ok_or(FAILED)
    }

    /// A sandbox of its own with fresh run files. Input: what builds it over them.
    fn room(
        &self,
        sandbox: impl FnOnce(&Leaves) -> Result<InstalledSandbox, kernel_sandbox::error::SandboxError>,
    ) -> Result<Room, &'static str> {
        let key = run_key(std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
        let leaves = self.exec.reserve(&key, Owner(0)).map_err(|_| NO_SANDBOX)?;
        match sandbox(&leaves) {
            Ok(installed) => Ok(Room { leaves, installed }),
            Err(error) => {
                torn_down(&leaves.folder, &leaves.profile);
                Err(refused(error))
            }
        }
    }

    /// Writes the files of the commit that a graph may hold into the build's folder.
    fn write_files(&self, scratch: &EngineScratch, since: Instant) -> Result<(), &'static str> {
        let git = self
            .exec
            .git
            .clone()
            .filter(|_| self.exec.agent_git_ready());
        let git = git.ok_or(UNREADABLE)?;
        let folder = scratch.path();
        self.borrowing(&folder.join(GIT))?;
        let source = folder.join(SOURCE);
        fs::create_dir(&source).map_err(|_| FAILED)?;
        let room = self.room(|leaves| {
            let tmp = leaves.folder.join("tmp");
            looking_sandbox(
                self.layout,
                scratch,
                self.root,
                &leaves.home,
                &tmp,
                &leaves.profile,
            )
        })?;
        let run = |args: &[&str], from: &Path, to: &Path, file_bytes: u64| {
            let mut words: Vec<OsString> = vec![git.clone().into()];
            words.extend(["--git-dir".into(), folder.join(GIT).into()]);
            words.extend(["--work-tree".into(), source.clone().into()]);
            words.extend(["--no-replace-objects", "--no-lazy-fetch"].map(OsString::from));
            for setting in GIT_SETTINGS {
                words.extend(["-c".into(), setting.into()]);
            }
            words.extend(args.iter().map(OsString::from));
            let start = Start {
                at: &source,
                words,
                from,
                to,
                file_bytes,
            };
            self.ran(&room, scratch, &start, true, since)?
                .then_some(())
                .ok_or(UNREADABLE)
        };
        let nothing = Path::new("/dev/null");
        let (listed, kept) = (folder.join(LISTED), folder.join(KEPT));
        let list = ["ls-tree", "-r", "-z", "-l", "--full-tree", self.tip];
        run(&list, nothing, &listed, LIST_BYTES_MAX)?;
        let found = fs::read(&listed).map_err(|_| UNREADABLE)?;
        let files = self.may_hold(&found)?;
        let mut index = Vec::new();
        for (id, path) in &files {
            index.extend_from_slice(format!("100644 {id}\t{path}\0").as_bytes());
        }
        fs::write(&kept, index).map_err(|_| FAILED)?;
        let add = ["update-index", "-z", "--index-info"];
        run(&add, &kept, nothing, LIST_BYTES_MAX * 2)?;
        let write = ["checkout-index", "-a", "-f", "-q"];
        run(&write, nothing, nothing, SOURCE_FILE_BYTES_MAX * 4)?;
        for (_, path) in files.iter().filter(|(_, path)| !is_source(path)) {
            let file = source.join(path);
            if holds_private_key(&file) {
                fs::remove_file(file).map_err(|_| FAILED)?;
            }
        }
        Ok(())
    }

    /// Makes a git folder that borrows the project's objects and holds nothing else of it.
    fn borrowing(&self, git: &Path) -> Result<(), &'static str> {
        let theirs = self.root.join(".git");
        let plain = fs::symlink_metadata(&theirs).is_ok_and(|found| found.is_dir());
        let objects = theirs.join("objects");
        let line = objects
            .to_str()
            .filter(|text| plain && !text.contains('\n'))
            .ok_or(UNREADABLE)?;
        let format = match self.tip.len() {
            64 => "1\n[extensions]\n\tobjectformat = sha256",
            _ => "0",
        };
        let written = ["objects/info", "refs"]
            .iter()
            .try_for_each(|made| fs::create_dir_all(git.join(made)))
            .and_then(|()| fs::write(git.join("objects/info/alternates"), format!("{line}\n")))
            .and_then(|()| fs::write(git.join("HEAD"), "ref: refs/heads/main\n"))
            .and_then(|()| {
                let config = format!("[core]\n\trepositoryformatversion = {format}\n");
                fs::write(git.join("config"), config)
            });
        written.map_err(|_| FAILED)
    }

    /// The committed files a graph may hold: plain files that are no link, are not hidden, are
    /// in no folder the agents are kept out of and look like no secret. Input: git's list.
    /// Output: each file's object and path, or [`TOO_LARGE`].
    fn may_hold(&self, listed: &[u8]) -> Result<Vec<(String, String)>, &'static str> {
        let mut hidden = Vec::new();
        for folder in self.hidden {
            let folder = Path::new(folder);
            let below = match folder.is_absolute() {
                true => folder.strip_prefix(self.root).map_err(|_| UNREADABLE)?,
                false => folder,
            };
            let below = below.to_str().ok_or(UNREADABLE)?.trim_matches('/');
            hidden.push(below.to_lowercase());
        }
        let mut files = Vec::new();
        let mut bytes = 0_u64;
        for entry in listed
            .split(|byte| *byte == 0)
            .filter(|one| !one.is_empty())
        {
            let entry = std::str::from_utf8(entry).ok();
            let Some((head, path)) = entry.and_then(|entry| entry.split_once('\t')) else {
                continue;
            };
            let head: Vec<&str> = head.split_ascii_whitespace().collect();
            let [mode, "blob", id, size] = head[..] else {
                continue;
            };
            let size = size.parse().unwrap_or(u64::MAX);
            let lower = path.to_lowercase();
            let left_out = !matches!(mode, "100644" | "100755")
                || !id.bytes().all(|byte| byte.is_ascii_hexdigit())
                || size > SOURCE_FILE_BYTES_MAX
                || path.len() > PATH_BYTES_MAX
                || path.chars().any(char::is_control)
                || path.split('/').any(|part| part.starts_with('.'))
                || lower.starts_with(&format!("{FOLDER}/"))
                || hidden.iter().any(|folder| {
                    let rest = lower.strip_prefix(folder.as_str());
                    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
                })
                || (named_secret(path) && !is_source(path));
            if left_out {
                continue;
            }
            bytes = bytes.saturating_add(size);
            files.push((id.to_owned(), path.to_owned()));
            if files.len() > self.limits.files || bytes > self.limits.bytes {
                return Err(TOO_LARGE);
            }
        }
        Ok(files)
    }

    /// Runs one program to its end in a sandbox. Inputs: the sandbox, the build's folder, the
    /// start, whether it is git, and when the build began. Output: whether it ended well, or
    /// why it was ended.
    fn ran(
        &self,
        room: &Room,
        scratch: &EngineScratch,
        start: &Start<'_>,
        git: bool,
        since: Instant,
    ) -> Result<bool, &'static str> {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", START, "sh"])
            .arg((start.file_bytes / BLOCK_BYTES).to_string())
            .arg(start.from)
            .arg(start.to)
            .args(&start.words)
            .current_dir(start.at);
        let confine = if git {
            kernel_exec_cap::confined_git
        } else {
            kernel_exec_cap::confined
        };
        let confined = confine(&room.installed, scratch.path(), &command)?;
        let runs = Runs::contained(kernel_sandbox::profile::warden::contained);
        let id = kernel_exec_cap::start(&runs, room.leaves.owner, confined)?;
        let ended = self.ended(&runs, room.leaves.owner, id, since);
        let _ = runs.stop(room.leaves.owner, id);
        if let Ok(code) = &ended
            && *code != Some(0)
        {
            eprintln!("graph_step_failed git={git} code={code:?}");
        }
        ended.map(|code| code == Some(0))
    }

    /// Waits for a run's end, giving up when the host stops, the time is over or the run holds
    /// too much memory. Output: its exit code, or why it was given up.
    fn ended(
        &self,
        runs: &Runs,
        owner: Owner,
        id: RunId,
        since: Instant,
    ) -> Result<Option<i32>, &'static str> {
        let mut at = 0;
        let mut first = Vec::new();
        let mut looked: Option<Instant> = None;
        loop {
            let read = runs.read(owner, id, at)?;
            at = read.next;
            let room = FIRST_LINE_BYTES_MAX.saturating_sub(first.len());
            first.extend_from_slice(&read.data[..read.data.len().min(room)]);
            if read.ended {
                return Ok(read.exit_code);
            }
            if (self.stopping)() {
                return Err(STOPPED);
            }
            if since.elapsed() >= self.limits.time {
                return Err(TOO_LONG);
            }
            if looked.is_none_or(|looked| looked.elapsed() >= MEMORY_EVERY)
                && let Some(group) = leader(&first)
            {
                looked = Some(Instant::now());
                if held_by(group).is_some_and(|held| held > self.limits.memory) {
                    return Err(TOO_MUCH_MEMORY);
                }
            }
            if read.data.is_empty() {
                std::thread::sleep(POLL);
            }
        }
    }
}

fn refused(error: kernel_sandbox::error::SandboxError) -> &'static str {
    eprintln!("{NO_SANDBOX} {error}");
    NO_SANDBOX
}

/// Whether a file is program source by its ending.
fn is_source(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|ending| ending.to_str())
        .is_some_and(|ending| SOURCES.contains(&ending.to_ascii_lowercase().as_str()))
}

/// The process id in a program's first line, once the line is whole.
fn leader(first: &[u8]) -> Option<u32> {
    let end = first.iter().position(|byte| *byte == b'\n')?;
    std::str::from_utf8(&first[..end]).ok()?.parse().ok()
}

/// The bytes of memory every process of a group holds, or none when it cannot be read.
fn held_by(group: u32) -> Option<u64> {
    let mut ps = Command::new("/bin/ps");
    ps.args(["-A", "-o", "pgid=", "-o", "rss="])
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let listed = spawn_gate::output(&mut ps).ok()?;
    let mut text = String::new();
    listed.stdout.as_slice().read_to_string(&mut text).ok()?;
    let held = text.lines().filter_map(|line| {
        let (of, held) = line.trim().split_once(char::is_whitespace)?;
        (of.parse() == Ok(group)).then(|| held.trim().parse::<u64>().ok())?
    });
    Some(held.sum::<u64>().saturating_mul(1024))
}
