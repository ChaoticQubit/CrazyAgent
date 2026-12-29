//! The git of a publish. Every run is started in one sandbox that reads the project, writes
//! only this call's private folder and reaches no network, and its input and output are files
//! in that folder, so nothing it prints is lost or held in memory.

use std::ffi::OsString;
use std::fs::File;
use std::io::{BufReader, Read as _, Seek as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use kernel_processes::exec::{Owner, RunId, Runs};
use kernel_sandbox::engine_scratch::EngineScratch;
use kernel_sandbox::profile::installed::InstalledSandbox;

use super::scan::{BYTES_MAX, LISTING_BYTES_MAX, TOO_LARGE};
use super::{FAILED, GitPublish, files};
use crate::agents::SEQ;
use crate::git_remote::command;
use crate::layout::{HOST_HOOKS, looking_sandbox};
use crate::sdk_exec::{Leaves, torn_down};

const NO_GIT: &str = "github_git_missing";
const NO_SANDBOX: &str = "github_publish_sandbox_refused";
const STOPPED: &str = "github_publish_stopped";
const TIMED_OUT: &str = "github_publish_timed_out";

const WORK_TIME: Duration = Duration::from_secs(600);
/// The wait between two looks at a running git.
const POLL: Duration = Duration::from_millis(2);
pub(super) const OUTPUT_BYTES_MAX: u64 = BYTES_MAX + (16 << 20);
const ERROR_BYTES_MAX: usize = 64 << 10;
/// The unit of the shell's limit on the size of a written file.
const BLOCK_BYTES: u64 = 512;

/// The git folder that borrows the project's objects.
pub(super) const THEIRS: &str = "theirs.git";
/// The git folder that holds only copies, each checked against its name.
pub(super) const STORE: &str = "store.git";

const SHELL: &str = "/bin/sh";
/// Starts git with its input and output on files and a limit on every file it writes.
const START: &str =
    "ulimit -f \"$1\" || exit 125; from=$2; to=$3; shift 3; exec \"$@\" <\"$from\" >\"$to\"";

const SETTINGS: [&str; 15] = [
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    "core.attributesFile=/dev/null",
    "core.excludesFile=/dev/null",
    "core.autocrlf=false",
    "core.precomposeUnicode=true",
    "core.protectHFS=true",
    "core.protectNTFS=true",
    "core.commitGraph=false",
    "core.multiPackIndex=false",
    "core.bigFileThreshold=1m",
    "fastimport.unpackLimit=1",
    "pack.writeReverseIndex=false",
    "gc.auto=0",
    "maintenance.auto=false",
];

/// The private folder of one call and the sandbox its git runs in, both removed when
/// dropped.
pub(super) struct Work<'a> {
    pub publish: &'a GitPublish<'a>,
    project: PathBuf,
    git: PathBuf,
    folder: EngineScratch,
    leaves: Leaves,
    installed: InstalledSandbox,
    runs: Runs,
    since: Instant,
}

impl Drop for Work<'_> {
    fn drop(&mut self) {
        torn_down(&self.leaves.folder, &self.leaves.profile);
        let _ = std::fs::remove_dir_all(self.folder.path());
    }
}

/// What a git left: whether it ended well, its output from the start and what it said.
pub(super) struct Ran {
    pub ok: bool,
    pub out: File,
    pub err: Vec<u8>,
}

/// One run of git: which git folder it reads, whether it stands in the project, its words,
/// the private file it reads, if any, the one its output stays in, if any, and the most it may
/// write to one file.
pub(super) struct Call<'c> {
    pub gitdir: &'c str,
    pub over: bool,
    pub settings: &'c [String],
    pub args: &'c [&'c str],
    pub input: Option<&'c str>,
    pub output: Option<&'c str>,
    pub max: u64,
}

impl<'c> Call<'c> {
    pub(super) fn new(gitdir: &'c str, args: &'c [&'c str]) -> Self {
        Self {
            gitdir,
            over: false,
            settings: &[],
            args,
            input: None,
            output: None,
            max: OUTPUT_BYTES_MAX,
        }
    }

    pub(super) fn reading(mut self, input: &'c str) -> Self {
        self.input = Some(input);
        self
    }

    pub(super) fn into(mut self, output: &'c str) -> Self {
        self.output = Some(output);
        self
    }
}

impl<'a> Work<'a> {
    /// Makes the private folder and installs the sandbox. Inputs: the provider and the
    /// project's folder with every link followed. Output: the work, or the refusal.
    pub(super) fn new(publish: &'a GitPublish<'a>, project: &Path) -> Result<Self, &'static str> {
        use std::os::unix::fs::DirBuilderExt as _;
        let (layout, exec) = (publish.sandbox)().ok_or(NO_GIT)?;
        let git = exec.git.clone().filter(|_| exec.agent_git_ready());
        let git = git.ok_or(NO_GIT)?;
        let refused = |error: kernel_sandbox::error::SandboxError| {
            eprintln!("{NO_SANDBOX} {error}");
            NO_SANDBOX
        };
        let name = files::random()?;
        let folder =
            EngineScratch::make(&HOST_HOOKS, layout.state_root(), &[super::SCRATCH], &name)
                .map_err(refused)?;
        let leaves = exec.reserve(
            &crate::sdk_exec::run_key(std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)),
            Owner(0),
        );
        let leaves = leaves.inspect_err(|_| {
            let _ = std::fs::remove_dir_all(folder.path());
        })?;
        let installed = looking_sandbox(
            &layout,
            &folder,
            project,
            &leaves.home,
            &leaves.folder.join("tmp"),
            &leaves.profile,
        );
        let installed = match installed {
            Ok(installed) => installed,
            Err(error) => {
                torn_down(&leaves.folder, &leaves.profile);
                let _ = std::fs::remove_dir_all(folder.path());
                return Err(refused(error));
            }
        };
        let work = Self {
            publish,
            project: project.to_path_buf(),
            git,
            folder,
            leaves,
            installed,
            runs: Runs::contained(kernel_sandbox::profile::warden::contained),
            since: Instant::now(),
        };
        let mut private = std::fs::DirBuilder::new();
        private.recursive(true).mode(0o700);
        for name in [THEIRS, STORE] {
            let git = work.path(name);
            for inner in ["objects/info", "objects/pack", "refs/heads", "info"] {
                private.create(git.join(inner)).map_err(|_| FAILED)?;
            }
            std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").map_err(|_| FAILED)?;
        }
        Ok(work)
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    /// The folder this call's own is in, which no git of a publish can write.
    pub(super) fn beside(&self) -> &Path {
        self.folder.path().parent().unwrap_or(self.folder.path())
    }

    pub(super) fn write(&self, name: &str, bytes: &[u8]) -> Result<(), &'static str> {
        std::fs::write(self.path(name), bytes).map_err(|_| FAILED)
    }

    /// The reason to give up now, if there is one: the host stops or the work's time is over.
    pub(super) fn give_up(&self) -> Option<&'static str> {
        command::overdue(
            self.since,
            WORK_TIME,
            self.publish.stopping,
            STOPPED,
            TIMED_OUT,
        )
    }

    /// Runs one git to its end. `stuck` is asked while it runs for a reason of its own to
    /// give up. Output: what it left, or the refusal.
    pub(super) fn run(
        &self,
        call: &Call<'_>,
        stuck: &mut dyn FnMut() -> Option<&'static str>,
    ) -> Result<Ran, &'static str> {
        let passing = format!("out-{}", files::random()?);
        let output = self.path(call.output.unwrap_or(&passing));
        let mut out = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&output)
            .map_err(|_| FAILED)?;
        let input = call
            .input
            .map_or("/dev/null".into(), |name| self.path(name));
        let mut command = Command::new(SHELL);
        command
            .args(["-c", START, "sh"])
            .arg((call.max / BLOCK_BYTES).to_string())
            .arg(input)
            .arg(&output)
            .args(self.words(call))
            .current_dir(self.folder.path());
        let confined =
            kernel_exec_cap::confined_git(&self.installed, self.folder.path(), &command)?;
        let id = kernel_exec_cap::start(&self.runs, self.leaves.owner, confined)?;
        let ended = self.ended(id, stuck);
        let _ = self.runs.stop(self.leaves.owner, id);
        if call.output.is_none() {
            let _ = std::fs::remove_file(&output);
        }
        let (ok, err) = ended?;
        let written = out.metadata().map_err(|_| FAILED)?.len();
        if written >= call.max / BLOCK_BYTES * BLOCK_BYTES {
            return Err(TOO_LARGE);
        }
        out.rewind().map_err(|_| FAILED)?;
        Ok(Ran { ok, out, err })
    }

    fn words(&self, call: &Call<'_>) -> Vec<OsString> {
        let mut words: Vec<OsString> = vec![self.git.clone().into()];
        words.extend(["--git-dir".into(), self.path(call.gitdir).into()]);
        if call.over {
            words.extend(["-C".into(), self.project.clone().into()]);
            words.extend(["--work-tree".into(), self.project.clone().into()]);
        }
        words.extend(
            [
                "--no-replace-objects",
                "--no-optional-locks",
                "--no-lazy-fetch",
                "--literal-pathspecs",
            ]
            .map(OsString::from),
        );
        for setting in SETTINGS
            .into_iter()
            .chain(call.settings.iter().map(String::as_str))
        {
            words.extend(["-c".into(), setting.into()]);
        }
        words.extend(call.args.iter().map(OsString::from));
        words
    }

    fn ended(
        &self,
        id: RunId,
        stuck: &mut dyn FnMut() -> Option<&'static str>,
    ) -> Result<(bool, Vec<u8>), &'static str> {
        let mut err = Vec::new();
        let mut at = 0;
        loop {
            let read = self.runs.read(self.leaves.owner, id, at)?;
            at = read.next;
            let room = ERROR_BYTES_MAX - err.len();
            err.extend_from_slice(&read.data[..read.data.len().min(room)]);
            if read.ended {
                return Ok((read.exit_code == Some(0), err));
            }
            if let Some(code) = self.give_up().or_else(&mut *stuck) {
                return Err(code);
            }
            if read.data.is_empty() {
                std::thread::sleep(POLL);
            }
        }
    }

    /// The output of a git that must end well, as a file read from its start.
    pub(super) fn open(&self, call: &Call<'_>) -> Result<BufReader<File>, &'static str> {
        let ran = self.run(call, &mut || None)?;
        if !ran.ok {
            eprintln!("{FAILED} git={}", call.args.first().unwrap_or(&""));
            return Err(FAILED);
        }
        Ok(BufReader::with_capacity(1 << 16, ran.out))
    }

    /// The short output of a git that must end well.
    pub(super) fn read(&self, call: Call<'_>) -> Result<Vec<u8>, &'static str> {
        let mut bytes = Vec::new();
        self.open(&call)?
            .take(LISTING_BYTES_MAX + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| FAILED)?;
        if bytes.len() as u64 > LISTING_BYTES_MAX {
            return Err(TOO_LARGE);
        }
        Ok(bytes)
    }
}
