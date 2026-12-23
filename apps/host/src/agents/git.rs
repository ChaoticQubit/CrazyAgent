use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use kernel_processes::exec::{Owner, RunId, Runs};
use landing::{Lease, Prefix, Verb};

use crate::layout::{HostLayout, repo_sandbox};
use crate::sdk_exec::{ExecCaps, Leaves, run_key, torn_down};

/// The failure of a git run that could not start in its sandbox.
pub(crate) const SANDBOX: &str = "agents_git_sandbox_refused";

/// The failure of a git run that ended with an error or printed more than the bound.
pub(crate) const FAILED: &str = "agents_git_failed";

/// The most bytes kept of one git run's output.
const OUTPUT_BYTES_MAX: usize = 8 * 1024 * 1024;

/// The longest one git run is waited for.
const WAIT_MAX: Duration = Duration::from_secs(120);

/// The wait between two reads of a quiet run.
const POLL: Duration = Duration::from_millis(2);

/// The settings the host refuses a repository for, because git would start a program they
/// name while it reads or writes files.
const PROGRAM_SETTINGS: [(&str, &str); 5] = [
    ("filter.", ".clean"),
    ("filter.", ".smudge"),
    ("filter.", ".process"),
    ("merge.", ".driver"),
    ("diff.", ".external"),
];

/// The host's git: every run is one landing verb, started through `exec_cap` with the git
/// kind's variables inside a sandbox of its own over the project.
pub(crate) struct Git<'a> {
    pub(crate) layout: &'a HostLayout,
    pub(crate) exec: &'a ExecCaps,
    pub(crate) runs: &'a Runs,
    pub(crate) root: &'a Path,
}

/// A git run's exit code and output, standard error included.
pub(crate) struct Ran {
    pub(crate) code: i32,
    pub(crate) out: Vec<u8>,
}

impl Ran {
    /// The output of a run that ended with 0. Output: the bytes, or [`FAILED`] with git's
    /// output logged.
    pub(crate) fn ok(self) -> Result<Vec<u8>, &'static str> {
        if self.code == 0 {
            return Ok(self.out);
        }
        eprintln!(
            "agents_git_failed code={} out={}",
            self.code,
            String::from_utf8_lossy(&self.out[..self.out.len().min(2048)])
        );
        Err(FAILED)
    }
}

impl Git<'_> {
    /// The lease of the project's own working copy. Output: the lease.
    pub(crate) fn owner_lease(&self) -> Lease {
        Lease {
            gitdir: self.root.join(".git"),
            path: self.root.to_path_buf(),
        }
    }

    /// Runs one verb to its end. Input: the verb. Output: its code and output, or the
    /// failure code.
    pub(crate) fn run(&self, verb: &Verb) -> Result<Ran, &'static str> {
        let prefix = Prefix {
            repo: self.root.to_path_buf(),
            none: "/dev/null".to_owned(),
        };
        let words = landing::argv(&prefix, verb)?;
        let program = self
            .exec
            .git
            .clone()
            .filter(|_| self.exec.agent_git_ready());
        let program = program.ok_or(crate::sdk_exec::AGENT_GIT_NEEDS_TOOLS)?;
        let owner = Owner(0);
        let key = run_key(
            std::process::id(),
            super::SEQ.fetch_add(1, Ordering::Relaxed),
        );
        let leaves = self.exec.reserve(&key, owner)?;
        let ran = self.confined(&leaves, program, words);
        torn_down(&leaves.folder, &leaves.profile);
        ran
    }

    /// Installs the run's sandbox, starts git in it, collects its output and ends it.
    fn confined(
        &self,
        leaves: &Leaves,
        program: PathBuf,
        words: Vec<OsString>,
    ) -> Result<Ran, &'static str> {
        let installed = repo_sandbox(
            self.layout,
            self.root,
            &leaves.home,
            &leaves.folder.join("tmp"),
            &leaves.profile,
        )
        .map_err(|error| {
            eprintln!("{SANDBOX} {error}");
            SANDBOX
        })?;
        let mut command = Command::new(program);
        command.args(words).current_dir(self.root);
        let confined = kernel_exec_cap::confined_git(&installed, self.root, &command)?;
        let id = kernel_exec_cap::start(self.runs, leaves.owner, confined)?;
        let ran = self.collected(leaves.owner, id);
        let _ = self.runs.stop(leaves.owner, id);
        ran
    }

    /// Reads a run until it ends. Output: its code and output, [`FAILED`] when bytes were
    /// dropped, the bound passed or the wait ran out.
    fn collected(&self, owner: Owner, id: RunId) -> Result<Ran, &'static str> {
        let deadline = Instant::now() + WAIT_MAX;
        let mut out = Vec::new();
        let mut at = 0;
        loop {
            let read = self.runs.read(owner, id, at)?;
            if read.dropped > 0 || out.len() + read.data.len() > OUTPUT_BYTES_MAX {
                return Err(FAILED);
            }
            at = read.next;
            let quiet = read.data.is_empty();
            out.extend_from_slice(&read.data);
            if read.ended && quiet {
                return Ok(Ran {
                    code: read.exit_code.unwrap_or(-1),
                    out,
                });
            }
            if quiet {
                if Instant::now() >= deadline {
                    return Err(FAILED);
                }
                std::thread::sleep(POLL);
            }
        }
    }

    /// The object id a verb prints on its last line. Input: the verb. Output: the id.
    pub(crate) fn id(&self, verb: &Verb) -> Result<String, &'static str> {
        let out = self.run(verb)?.ok()?;
        let text = String::from_utf8_lossy(&out);
        let last = text.lines().next_back().unwrap_or_default();
        landing::object_id(format!("{last}\n").as_bytes())
    }

    /// The branch the project is on. Output: its short name, or `agents_head_detached`.
    pub(crate) fn current_branch(&self) -> Result<String, &'static str> {
        let ran = self.run(&Verb::CurrentBranch)?;
        let text = String::from_utf8(ran.out).map_err(|_| FAILED)?;
        let name = text.lines().next_back().unwrap_or_default();
        if ran.code != 0 || name.is_empty() {
            return Err("agents_head_detached");
        }
        Ok(name.to_owned())
    }

    /// Refuses a repository or worktree whose settings, as git reads them there, name a
    /// program to run over files. Input: the lease. Output: done, or
    /// `agents_repo_runs_programs`.
    pub(crate) fn no_programs(&self, lease: &Lease) -> Result<(), &'static str> {
        let out = self
            .run(&Verb::EffectiveConfig {
                lease: lease.clone(),
            })?
            .ok()?;
        let named = out.split(|byte| *byte == 0).any(|entry| {
            let key = entry
                .split(|byte| *byte == b'\n')
                .next()
                .unwrap_or_default();
            let key = String::from_utf8_lossy(key).to_ascii_lowercase();
            PROGRAM_SETTINGS
                .iter()
                .any(|(start, end)| key.starts_with(start) && key.ends_with(end))
        });
        if named {
            return Err("agents_repo_runs_programs");
        }
        Ok(())
    }

    /// Makes the project's `worktrees` folder under its state folder, refusing a link or a
    /// file anywhere on the way, and keeps the state folder out of the owner's history
    /// through the repository's exclude file. Output: the worktrees folder.
    pub(crate) fn worktrees_folder(&self) -> Result<PathBuf, &'static str> {
        const UNSAFE: &str = "agents_project_folder_unsafe";
        let real = |path: &Path| {
            if fs::symlink_metadata(path).is_err() {
                fs::create_dir(path).map_err(|_| UNSAFE)?;
            }
            fs::symlink_metadata(path)
                .is_ok_and(|found| found.is_dir())
                .then_some(())
                .ok_or(UNSAFE)
        };
        let git = self.root.join(".git");
        if !fs::symlink_metadata(&git).is_ok_and(|found| found.is_dir()) {
            return Err("agents_project_not_a_repo");
        }
        let state = self.root.join(kernel_common::names::CRAZYAGENT_DIRECTORY);
        real(&state)?;
        let worktrees = state.join("worktrees");
        real(&worktrees)?;
        let info = git.join("info");
        real(&info)?;
        let exclude = info.join("exclude");
        let found = fs::symlink_metadata(&exclude);
        if found.as_ref().is_ok_and(|found| !found.is_file()) {
            return Err(UNSAFE);
        }
        let mut text = if found.is_ok() {
            fs::read(&exclude).map_err(|_| UNSAFE)?
        } else {
            Vec::new()
        };
        let line = format!("/{}/", kernel_common::names::CRAZYAGENT_DIRECTORY);
        if !text
            .split(|byte| *byte == b'\n')
            .any(|have| have == line.as_bytes())
        {
            if !text.is_empty() && !text.ends_with(b"\n") {
                text.push(b'\n');
            }
            text.extend_from_slice(line.as_bytes());
            text.push(b'\n');
            fs::write(&exclude, text).map_err(|_| UNSAFE)?;
        }
        Ok(worktrees)
    }
}
