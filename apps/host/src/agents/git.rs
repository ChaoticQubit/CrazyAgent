use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use kernel_processes::exec::{
    Apart, End, Ending, INPUT_CLOSED, INPUT_FULL, Owner, RUN_ENDED, RunId, Runs, Said,
};
use kernel_sandbox::host::GitGap;
use kernel_sandbox::profile::installed::InstalledSandbox;
use landing::diff::DIFF_BYTES_MAX;
use landing::reads::{self, Tip};
use landing::write::STAGED_PARTLY;
use landing::{Identity, LISTING_BYTES_MAX, Lease, Prefix, Verb};

use super::land::large::UNREAD;
use super::land::list::{INDEX_LOCK, Lock, Noted};
use super::land::settle::{INDEX_LEFT, UNSETTLED};
use super::land::steps::{at, git_began, git_ended, now};
use super::land::swap::lease_name;
use crate::layout::{HostLayout, repo_sandbox};
use crate::own_lock::{Same, tells_apart};
use crate::plain_file;
use crate::sdk_exec::{ExecCaps, Leaves, run_key, torn_down};
use kernel_storage::folder::{Below, folders_of};
use look::Look;
pub(crate) use look::{Looks, Stamp};

/// The index that the reads of an agent's copy work on.
mod look;

/// The failure of a git run that could not start in its sandbox.
pub(crate) const SANDBOX: &str = "agents_git_sandbox_refused";

/// The failure of a git run that ended with an error or printed more than the bound.
pub(crate) const FAILED: &str = "agents_git_failed";

/// The refusal of a git run that would change the project's git folder on a Linux where no call
/// supervisor keeps the hooks, the settings and the owner's index from it. Input: why none does.
/// Output: the code.
fn unguarded(gap: GitGap) -> &'static str {
    match gap {
        GitGap::SupervisorOff => "agents_git_supervisor_off",
        GitGap::Root => "agents_git_as_root",
        GitGap::NoLandlock => "agents_git_needs_landlock",
        GitGap::SupervisorFails => "agents_git_supervisor_unavailable",
    }
}

/// The most bytes kept of one git run's output.
const OUTPUT_BYTES_MAX: usize = 8 * 1024 * 1024;

/// The longest one git run is waited for by a call.
pub(crate) const WAIT_MAX: Duration = Duration::from_secs(120);

/// The wait between two reads of a quiet run.
const POLL: Duration = Duration::from_millis(2);
/// The least a run that was started is waited for, so that one cut while it writes in a git
/// folder has taken that folder's index lock.
const RUN_LEAST: Duration = Duration::from_secs(1);

/// The longest a run that was ended is waited for until its end is seen.
const END_WITHIN: Duration = Duration::from_secs(5);

/// What git says last when the system gave it no more memory.
const STARVED: &[u8] = b"fatal: Out of memory";

/// The refusal while the project is on no branch.
pub(crate) const DETACHED: &str = "agents_head_detached";

/// The longest the git runs that read an agent's copy take together while the host holds every
/// agent, which is longer than looking again through a large copy takes.
pub(crate) const COPY_WITHIN: Duration = Duration::from_secs(20);

/// The longest the files that were moved out of agents' copies take to be moved back. What is left
/// then waits for the next start.
const BACK_WITHIN: Duration = Duration::from_secs(60);

/// The longest a change of the project's files, or making an agent's copy again, takes until it is
/// given up and taken back.
const CHANGE_WITHIN: Duration = Duration::from_secs(240);

/// What git says of a folder it cannot open, before its name.
const UNOPENED: &[u8] = b"warning: could not open directory '";

/// How git ends that line for a folder whose rights keep it out, the kinds it may pass over
/// rightly.
const DENIED: [&[u8]; 2] = [b"': Permission denied", b"': Operation not permitted"];

/// The most memory the processes of one git run hold together. A merge of a text file of short
/// lines holds about ten times its size, so files of up to about 200 MB merge.
const MEMORY_MAX: u64 = 2 << 30;

/// The least age of an index lock that counts as left. A commit of the owner's in the copy holds one
/// for as long as its editor is open.
const LOCK_LEFT: Duration = Duration::from_secs(60 * 60);

/// What the host's git may take of the computer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    /// The longest the runs that read an agent's copy for one call take together.
    pub(crate) copy_within: Duration,
    /// The longest moving files back into copies takes.
    pub(crate) back_within: Duration,
    /// The longest changing the project's files or making a copy again takes.
    pub(crate) change_within: Duration,
    /// The most bytes of memory one run holds.
    pub(crate) memory: u64,
    /// The most bytes of one run's answer that are kept.
    pub(crate) output: usize,
    /// How long ago a git that is gone must have taken the index of a copy for it to be freed while
    /// this computer runs on.
    pub(crate) lock_left: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            copy_within: COPY_WITHIN,
            back_within: BACK_WITHIN,
            change_within: CHANGE_WITHIN,
            memory: MEMORY_MAX,
            output: OUTPUT_BYTES_MAX,
            lock_left: LOCK_LEFT,
        }
    }
}

/// Whether a failure says that git could not start here, and so nothing of what it was to read.
pub(crate) fn unstarted(code: &str) -> bool {
    let gaps = [
        GitGap::SupervisorOff,
        GitGap::Root,
        GitGap::NoLandlock,
        GitGap::SupervisorFails,
    ];
    let others = [
        SANDBOX,
        crate::sdk_exec::AGENT_GIT_NEEDS_TOOLS,
        super::entries::TOO_MANY,
    ];
    gaps.map(unguarded).contains(&code) || others.contains(&code)
}

/// The settings the host refuses a repository for, because git would start a program they
/// name while it reads or writes files.
const PROGRAM_SETTINGS: [(&str, &str); 5] = [
    ("filter.", ".clean"),
    ("filter.", ".smudge"),
    ("filter.", ".process"),
    ("merge.", ".driver"),
    ("diff.", ".external"),
];

/// The refusal of a repository whose settings name a program git would start.
const RUNS_PROGRAMS: &str = "agents_repo_runs_programs";

/// The most bytes of a run's input sent at once.
const INPUT_BYTES: usize = 16 * 1024;

/// Whether a line of a listing is kept.
type Takes = fn(&[u8]) -> bool;

/// The host's git: every run is one landing verb, started through `exec_cap` with the git
/// kind's variables inside a sandbox of its own over the project.
pub(crate) struct Git<'a> {
    /// Which lines of a listing are kept as it arrives, so that they alone count against the cap.
    sift: Cell<Option<Takes>>,
    pub(crate) layout: &'a HostLayout,
    pub(crate) exec: &'a ExecCaps,
    pub(crate) runs: &'a Runs,
    pub(crate) root: &'a Path,
    /// The longest one run is waited for.
    pub(crate) wait_max: Duration,
    pub(crate) limits: Limits,
    /// Whether the caller wants no more of this git, asked while a run goes on.
    pub(crate) quit: Option<&'a dyn Fn() -> bool>,
    /// When all of its runs together are over.
    until: Cell<Option<Instant>>,
    cut: Cell<bool>,
    /// Whether the last run was not seen to end.
    left: Cell<bool>,
    /// Whether the last run ended without an answer of its own, as one that is killed does.
    broken: Cell<bool>,
    /// Whether the last run writes the index of a copy and another git held it as it began.
    locked: Cell<bool>,
    look: RefCell<Option<Look>>,
    /// Whether the next look begins with the copy's own index, since one that went on failed.
    anew: Cell<bool>,
    /// Whether git could not stage some file of a copy when it was last to stage all of it.
    partly: Cell<bool>,
    /// The looks that ended before, none where each begins with the copy's own index.
    pub(crate) looks: Option<&'a Looks>,
    owner: OnceCell<Identity>,
    hooks: RefCell<Vec<Hooks>>,
}

/// The names of the hooks the settings held when they were read in one git folder, whether they
/// have git refuse a line ending change it could not undo, whether git may read other settings in
/// another git folder of the project, and whether these hold in every one.
struct Hooks {
    gitdir: PathBuf,
    everywhere: bool,
    differs: bool,
    safecrlf: bool,
    names: Vec<String>,
    /// The settings themselves, without those of branches and of other repositories.
    of_files: Vec<u8>,
}

/// Drops the NUL-ended lines `keep` does not take from those `out` has in full past `whole`.
/// Output: where the line not yet ended begins.
fn sift(out: &mut Vec<u8>, whole: usize, keep: Takes) -> usize {
    let (mut kept, mut start) = (whole, whole);
    while let Some(end) = out[start..].iter().position(|byte| *byte == 0) {
        let next = start + end + 1;
        if keep(&out[start..next]) {
            out.copy_within(start..next, kept);
            kept += next - start;
        }
        start = next;
    }
    out.copy_within(start.., kept);
    out.truncate(kept + out.len() - start);
    kept
}

/// The most bytes logged of what a failed git run printed, and of what it said.
const LOGGED_BYTES_MAX: usize = 2048;

/// What a git run left: its exit code, its answer, which is its standard output alone, and what
/// it said on its standard error.
pub(crate) struct Ran {
    pub(crate) code: i32,
    pub(crate) out: Vec<u8>,
    pub(crate) said: Said,
}

/// The end of what a git said, as it is logged.
fn logged(said: &Said) -> String {
    let from = said.data.len().saturating_sub(LOGGED_BYTES_MAX);
    String::from_utf8_lossy(&said.data[from..]).into_owned()
}

/// Whether a git ended since the system gave it no more memory. Inputs: its exit code and what
/// it said.
fn starved(code: i32, said: &Said) -> bool {
    const DIED: i32 = 128;
    let mut lines = said.data.split(|byte| *byte == b'\n');
    code == DIED && lines.any(|line| line.starts_with(STARVED))
}

/// The folders git may have printed as `printed`, where `?` also stands for a control byte of a
/// name. Inputs: the working folder and the printed path. Output: every such path.
fn printed_as(root: &Path, printed: &[u8]) -> Vec<PathBuf> {
    let parts = printed.split(|byte| *byte == b'/');
    let mut found = vec![root.to_path_buf()];
    for part in parts.filter(|part| !part.is_empty()) {
        let same = |name: &[u8]| {
            let mut bytes = name.iter().zip(part);
            name.len() == part.len()
                && bytes.all(|(n, p)| n == p || *p == b'?' && n.is_ascii_control())
        };
        let step = |folder: PathBuf| match part.contains(&b'?') {
            false => vec![folder.join(OsStr::from_bytes(part))],
            true => fs::read_dir(folder)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|entry| same(entry.file_name().as_bytes()))
                .map(|entry| entry.path())
                .collect(),
        };
        found = found.into_iter().flat_map(step).collect();
    }
    found
}

/// Whether a warning names a folder the host too is refused for its rights, which a name git
/// broke off does not. Inputs: the working folder and the warning up to its ending.
fn refused(root: &Path, warning: &[u8]) -> bool {
    let shut = |folder: &PathBuf| {
        fs::read_dir(folder).is_err_and(|e| e.kind() == ErrorKind::PermissionDenied)
    };
    DENIED
        .iter()
        .find_map(|end| warning.strip_suffix(*end))
        .and_then(|rest| rest.strip_prefix(UNOPENED))
        .filter(|name| name.ends_with(b"/"))
        .map(|name| printed_as(root, name))
        .is_some_and(|found| !found.is_empty() && found.iter().all(shut))
}

/// Whether git may have passed over a folder, which it only warns of. No only where every such
/// warning ends on the refusal of a folder the host cannot read either, and all git said was
/// kept. Inputs: what it said and the working folder.
fn passed_over(said: &Said, root: &Path) -> bool {
    const ENDS: [&[u8]; 3] = [
        b": File name too long",
        b": Too many open files",
        b": Too many open files in system",
    ];
    let (mut at, mut open) = (0, None);
    let unread = said.data.split(|byte| *byte == b'\n').any(|line| {
        let (start, end) = (at, at + line.len());
        at = end + 1;
        open = open.or(line.starts_with(UNOPENED).then_some(start));
        if open.is_some_and(|from| refused(root, &said.data[from..end])) {
            open = None;
        }
        ENDS.iter().any(|end| line.ends_with(end))
    });
    !said.whole || unread || open.is_some()
}

impl Ran {
    /// The answer of a run that ended with 0. Output: the bytes, or [`FAILED`] with what git
    /// said and printed logged.
    pub(crate) fn ok(self) -> Result<Vec<u8>, &'static str> {
        self.heard().map(|(out, _)| out)
    }

    /// The answer of a run that ended with 0 and what git said beside it. Output: both, or the
    /// failure as [`Ran::ok`] gives it.
    pub(crate) fn heard(self) -> Result<(Vec<u8>, Said), &'static str> {
        if self.code == 0 {
            return Ok((self.out, self.said));
        }
        eprintln!(
            "{FAILED} code={} said={} out={}",
            self.code,
            logged(&self.said),
            String::from_utf8_lossy(&self.out[..self.out.len().min(LOGGED_BYTES_MAX)])
        );
        Err(FAILED)
    }

    /// The answer of a run that ended with 0 and said nothing, for a question whose answer lacks
    /// what git warns of. Output: the bytes, or [`FAILED`] with what git said logged.
    pub(crate) fn unwarned(self) -> Result<Vec<u8>, &'static str> {
        let (out, said) = self.heard()?;
        if said.whole && said.data.is_empty() {
            return Ok(out);
        }
        eprintln!("{FAILED} whole={} said={}", said.whole, logged(&said));
        Err(FAILED)
    }
}

/// The most packs a project may have for a change to be staged as one more. Past some hundreds
/// each git run takes longer to open them than the pack saves.
pub(super) const PACKS_MAX: usize = 200;

impl<'a> Git<'a> {
    /// The git of a project. Inputs: the layout, the programs, the table of runs, the project's
    /// folder and the longest one run is waited for.
    pub(crate) fn new(
        layout: &'a HostLayout,
        exec: &'a ExecCaps,
        runs: &'a Runs,
        root: &'a Path,
        wait_max: Duration,
    ) -> Self {
        Self {
            layout,
            exec,
            runs,
            root,
            wait_max,
            limits: Limits::default(),
            quit: None,
            until: Cell::new(None),
            cut: Cell::new(false),
            left: Cell::new(false),
            broken: Cell::new(false),
            locked: Cell::new(false),
            sift: Cell::new(None),
            look: RefCell::default(),
            anew: Cell::default(),
            partly: Cell::default(),
            looks: None,
            owner: OnceCell::new(),
            hooks: RefCell::default(),
        }
    }

    /// The same git with one limit for all of its runs together: none starts once `until` has
    /// passed, and one still going then is stopped.
    pub(crate) fn until(self, until: Instant) -> Self {
        self.until.set(Some(until));
        self
    }

    /// Has the runs that `work` starts share one limit, beside the one this git has already.
    /// Inputs: the longest they take together and what starts them. Output: what that gave.
    pub(crate) fn within<T>(&self, longest: Duration, work: impl FnOnce() -> T) -> T {
        let before = self.until.get();
        let until = now() + longest;
        let until = before.map_or(until, |before| before.min(until));
        self.until.set(Some(until));
        let done = work();
        self.until.set(before);
        done
    }

    /// Whether the last run was refused or stopped for a limit.
    pub(crate) fn cut(&self) -> bool {
        self.cut.get()
    }

    /// Whether the last run was to write the index of a copy that another git held.
    pub(crate) fn locked(&self) -> bool {
        self.locked.get()
    }

    /// Whether the time its runs have together is over.
    pub(crate) fn over(&self) -> bool {
        self.until.get().is_some_and(|until| now() >= until)
    }

    /// What a verb that writes to a file wrote there, read from the run's own home so that
    /// no byte of it is lost. Inputs: what makes the verb from the file, and the bytes
    /// wanted, past which git is stopped. Output: at most one byte more than `most`, or the
    /// failure.
    fn filed(
        &self,
        verb: impl FnOnce(PathBuf) -> Verb,
        most: usize,
    ) -> Result<Vec<u8>, &'static str> {
        const NAME: &str = "written";
        self.run_in(
            |home| Ok(verb(home.join(NAME))),
            &[],
            |home| fs::symlink_metadata(home.join(NAME)).is_ok_and(|at| at.len() > most as u64),
            |home, ran| {
                ran.ok()?;
                let file = home.join(NAME);
                if !fs::symlink_metadata(&file).is_ok_and(|found| found.is_file()) {
                    return Err(FAILED);
                }
                let mut out = Vec::new();
                plain_file::opened(&file)
                    .and_then(|file| file.take(most as u64 + 1).read_to_end(&mut out))
                    .map_err(|_| FAILED)?;
                Ok(out)
            },
        )
    }

    /// The patch between two commits, cut one byte past what a diff reads. Inputs: the two
    /// commits. Output: the bytes, or the failure.
    pub(crate) fn patch(&self, from: &str, to: &str) -> Result<Vec<u8>, &'static str> {
        let (from, to) = (from.to_owned(), to.to_owned());
        self.filed(|file| Verb::Patch { from, to, file }, DIFF_BYTES_MAX)
    }

    /// Every path that differs between two commits, as `--raw -z` records. Inputs: the two
    /// commits and whether renames are found. Output: the bytes, or the failure.
    pub(crate) fn changed(
        &self,
        from: &str,
        to: &str,
        renames: bool,
    ) -> Result<Vec<u8>, &'static str> {
        let (from, to) = (from.to_owned(), to.to_owned());
        self.filed(
            |file| Verb::Changed {
                from,
                to,
                renames,
                file,
            },
            LISTING_BYTES_MAX,
        )
    }

    /// The tree of a commit. Input: the commit. Output: the tree's id.
    pub(crate) fn tree_of(&self, commit: &str) -> Result<String, &'static str> {
        self.id(&Verb::TreeOf {
            commit: commit.to_owned(),
        })
    }

    /// Stages everything in a working copy, as one pack while the project has few of them. Of an
    /// agent's copy that is also what lies outside its sparse checkout and what is in a repository
    /// without a commit.
    pub(crate) fn stage_all(&self, lease: &Lease) -> Result<(), &'static str> {
        let packs = fs::read_dir(self.root.join(".git/objects/pack")).map_or(0, |found| {
            let packs = found.flatten().map(|entry| entry.path());
            packs
                .filter(|path| path.extension().is_some_and(|end| end == "pack"))
                .take(PACKS_MAX)
                .count()
        });
        let verb = Verb::StageAll {
            eol: self.safecrlf(lease)?,
            lease: lease.clone(),
            packed: packs < PACKS_MAX,
            whole: self.is_of_agent(&lease.gitdir),
        };
        let staged = self.staged_whole(lease, &verb)?;
        let (_, said) = staged.heard()?;
        match passed_over(&said, &lease.path) {
            true => Err(UNREAD),
            false => Ok(()),
        }
    }

    /// The output of a verb that must end with 0. Input: the verb. Output: the bytes.
    pub(crate) fn output(&self, verb: &Verb) -> Result<Vec<u8>, &'static str> {
        self.run(verb)?.ok()
    }

    /// The lines of a listing of NUL-ended lines that `keep` takes, however long the listing is.
    /// Inputs: the verb and `keep`. Output: the bytes, or the failure.
    pub(crate) fn sifted(&self, verb: &Verb, keep: Takes) -> Result<Vec<u8>, &'static str> {
        self.sift.set(Some(keep));
        let out = self.output(verb);
        self.sift.set(None);
        out
    }

    /// The identity the repository names for the owner's commits, else the engine's. It is
    /// read once for one `Git`, so every commit of one change carries the same. Output: the
    /// identity.
    pub(crate) fn owner_identity(&self) -> Result<Identity, &'static str> {
        if let Some(known) = self.owner.get() {
            return Ok(known.clone());
        }
        let ran = self.run(&Verb::OwnerIdentity)?;
        let found = Some(ran)
            .filter(|ran| ran.code == 0)
            .and_then(|ran| reads::identity(&ran.out))
            .unwrap_or_else(landing::engine_identity);
        Ok(self.owner.get_or_init(|| found).clone())
    }

    /// Runs one verb to its end. Input: the verb. Output: its code and output, or the
    /// failure code.
    pub(crate) fn run(&self, verb: &Verb) -> Result<Ran, &'static str> {
        self.run_in(|_| Ok(verb.clone()), &[], |_| false, |_, ran| Ok(ran))
    }

    /// What a verb that reads its input prints. Inputs: the verb and the input. Output: the
    /// bytes, or the failure.
    pub(crate) fn told(&self, verb: &Verb, input: &[u8]) -> Result<Vec<u8>, &'static str> {
        self.run_in(|_| Ok(verb.clone()), input, |_| false, |_, ran| ran.ok())
    }

    /// The files git would add to the root, read with a throwaway repository in the run's
    /// own home, so nothing under the root is written. The root's exclude file is heeded
    /// when it has a repository. Output: the paths, each ended by NUL, or the failure code, also
    /// when git warns, since it then left out a folder or heeded no ignore file.
    pub(crate) fn untracked(&self) -> Result<Vec<u8>, &'static str> {
        let exclude = self.root.join(".git/info/exclude");
        let make = |home: &Path| {
            let gitdir = home.join("plan.git");
            for folder in ["objects", "refs", "info"] {
                fs::create_dir_all(gitdir.join(folder)).map_err(|_| FAILED)?;
            }
            fs::write(gitdir.join("HEAD"), "ref: refs/heads/main\n").map_err(|_| FAILED)?;
            if let Ok(mut kept) = plain_file::opened(&exclude) {
                fs::File::create(gitdir.join("info/exclude"))
                    .and_then(|mut copy| std::io::copy(&mut kept, &mut copy))
                    .map_err(|_| FAILED)?;
            }
            Ok(Verb::Untracked {
                lease: Lease {
                    gitdir,
                    path: self.root.to_path_buf(),
                },
            })
        };
        self.run_in(make, &[], |_| false, |_, ran| ran.unwarned())
    }

    /// [`Git::run`] for a verb that names a folder of the run's own home. Inputs: what
    /// makes the verb from that home, the input it is given, whether the run has written
    /// enough there to be stopped, which counts as its end, and what is read before the home
    /// is removed. Output: what that reads, or the failure.
    fn run_in<T>(
        &self,
        verb: impl FnOnce(&Path) -> Result<Verb, &'static str>,
        input: &[u8],
        enough: impl Fn(&Path) -> bool,
        then: impl FnOnce(&Path, Ran) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        let over = self.over();
        self.cut.set(over);
        self.left.set(false);
        self.broken.set(false);
        self.locked.set(false);
        if over {
            return Err(FAILED);
        }
        let program = self.program()?;
        let owner = Owner(0);
        let key = run_key(
            std::process::id(),
            super::SEQ.fetch_add(1, Ordering::Relaxed),
        );
        let leaves = self.exec.reserve(&key, owner)?;
        let mut locked = None;
        let mut stages = false;
        let ran = verb(&leaves.home)
            .and_then(|verb| Ok((self.named_for(&verb)?, verb)))
            .and_then(|(hooks, verb)| Ok((hooks, self.looking(verb, &leaves.home)?)))
            .inspect(|(_, verb)| {
                git_began(verb);
                stages = matches!(verb, Verb::StageAll { lease, .. } | Verb::IndexInfo { lease }
                    if lease.gitdir.starts_with(&leaves.home));
                if let Verb::StageAll { lease, .. }
                | Verb::IndexInfo { lease }
                | Verb::WriteTree { lease } = verb
                {
                    let lock = lease.gitdir.join("index.lock");
                    let none = fs::symlink_metadata(&lock)
                        .is_err_and(|error| error.kind() == ErrorKind::NotFound);
                    self.locked.set(!none);
                    locked = none.then_some(lock);
                }
            })
            .and_then(|(hooks, verb)| {
                let prefix = Prefix {
                    repo: self.root.to_path_buf(),
                    none: "/dev/null".to_owned(),
                    hooks,
                };
                Ok((landing::argv(&prefix, &verb)?, verb.writes()))
            })
            .and_then(|(words, writes)| {
                let installed = self.installed(&leaves, &program, writes)?;
                self.confined(&installed, &leaves, program, words, input, &enough)
            })
            .and_then(|ran| {
                self.looked(
                    &leaves.home,
                    stages && matches!(ran.code, 0 | STAGED_PARTLY),
                )?;
                then(&leaves.home, ran)
            });
        let ended = (self.cut() || self.broken.get()) && !self.left.get();
        if let Some(lock) = locked.filter(|_| ended) {
            let _ = fs::remove_file(lock);
        }
        torn_down(&leaves.folder, &leaves.profile);
        git_ended();
        ran
    }

    /// Whether git may change the project's git folder here, asked before the host makes
    /// anything for it: on Linux the sandbox of such a run is installed and starts nothing, and
    /// no other system has a reason. Output: Ok, or the code of [`unguarded`] or [`SANDBOX`].
    pub(crate) fn may_write(&self) -> Result<(), &'static str> {
        if !cfg!(target_os = "linux") {
            return Ok(());
        }
        let program = self.program()?;
        let key = run_key(
            std::process::id(),
            super::SEQ.fetch_add(1, Ordering::Relaxed),
        );
        let leaves = self.exec.reserve(&key, Owner(0))?;
        let may = self.installed(&leaves, &program, true).map(drop);
        torn_down(&leaves.folder, &leaves.profile);
        may
    }

    /// Whether a change to the project may begin, asked before anything of it is removed:
    /// git may write here ([`Git::may_write`]) and every hook the project's settings
    /// name can be switched off. Output: Ok, or the refusal's code.
    pub(crate) fn may_change(&self) -> Result<(), &'static str> {
        self.may_write()?;
        self.settings(&self.whole()).map(drop)
    }

    /// The git every run starts. Output: its path, or the refusal while an agent's git is not
    /// ready.
    fn program(&self) -> Result<PathBuf, &'static str> {
        let ready = self.exec.git.clone();
        ready
            .filter(|_| self.exec.agent_git_ready())
            .ok_or(crate::sdk_exec::AGENT_GIT_NEEDS_TOOLS)
    }

    /// Installs a run's sandbox, in which no program but git starts. Inputs: the run's folders,
    /// git and whether the run changes the project's git folder. Output: the sandbox, or [`SANDBOX`], or
    /// that the project has too many copies, or the code of [`unguarded`] for a run
    /// that changes what nothing would keep it from.
    fn installed(
        &self,
        leaves: &Leaves,
        program: &Path,
        writes: bool,
    ) -> Result<InstalledSandbox, &'static str> {
        let installed = repo_sandbox(
            self.layout,
            program,
            self.root,
            &leaves.home,
            &leaves.folder.join("tmp"),
            &leaves.profile,
        )
        .map_err(|error| {
            eprintln!("{SANDBOX} {error}");
            if super::entries::full(self.root) {
                super::entries::TOO_MANY
            } else {
                SANDBOX
            }
        })?;
        match installed.git_gap().filter(|_| writes) {
            Some(gap) => Err(unguarded(gap)),
            None => Ok(installed),
        }
    }

    /// Starts git in an installed sandbox, gives it its input, collects its output and ends it.
    fn confined(
        &self,
        installed: &InstalledSandbox,
        leaves: &Leaves,
        program: PathBuf,
        words: Vec<OsString>,
        input: &[u8],
        enough: &dyn Fn(&Path) -> bool,
    ) -> Result<Ran, &'static str> {
        let mut command = Command::new(program);
        command.args(words).current_dir(self.root);
        let confined = kernel_exec_cap::confined_git(installed, self.root, &command)?;
        let run = kernel_exec_cap::start_apart(self.runs, leaves.owner, confined)?;
        let ran = self
            .runs
            .limit_memory(leaves.owner, run.id(), self.limits.memory)
            .map_err(|_| FAILED)
            .and_then(|()| self.given(leaves.owner, run.id(), input))
            .and_then(|()| self.collected(leaves.owner, run, &|| enough(&leaves.home)));
        if self.ended(leaves.owner, run.id()) {
            self.broken.set(ran.is_err());
            return ran;
        }
        self.left.set(true);
        eprintln!("{FAILED} its end is not confirmed");
        Err(FAILED)
    }

    /// When a run that began at a moment is stopped.
    fn deadline(&self, started: Instant) -> Instant {
        let longest = started + self.wait_max;
        let until = self.until.get();
        until.map_or(longest, |until| until.max(started + RUN_LEAST).min(longest))
    }

    /// Gives a run its input as fast as it takes it and ends it, also when there is none. A run
    /// without any may have ended before.
    fn given(&self, owner: Owner, id: RunId, input: &[u8]) -> Result<(), &'static str> {
        let deadline = self.deadline(now());
        for part in input.chunks(INPUT_BYTES) {
            while let Err(code) = self.runs.write(owner, id, part) {
                if code != INPUT_FULL {
                    return Err(code);
                }
                if now() >= deadline || self.quit.is_some_and(|quit| quit()) {
                    self.cut.set(true);
                    return Err(FAILED);
                }
                std::thread::sleep(POLL);
            }
        }
        match self.runs.write(owner, id, &[]) {
            Err(RUN_ENDED | INPUT_CLOSED) if input.is_empty() => Ok(()),
            ended => ended,
        }
    }

    /// Ends a run and forgets it. Output: whether git was seen to end and nothing says that
    /// another process of the run did not.
    fn ended(&self, owner: Owner, id: RunId) -> bool {
        let end = self.runs.kill(owner, id);
        let until = now() + END_WITHIN;
        let seen = loop {
            match self.runs.read(owner, id, 0).map(|read| read.ending) {
                Ok(Some(ending)) => break matches!(ending, Ending::Code(_) | Ending::Signal(_)),
                Ok(None) if now() < until => std::thread::sleep(POLL),
                _ => break false,
            }
        };
        let stopped = self.runs.stop(owner, id);
        seen && stopped.is_ok() && matches!(end, Ok(End::Whole | End::Untold))
    }

    /// Reads a run until it ends or has written enough. Output: what it left, or [`FAILED`] when
    /// bytes were dropped, the bound passed, the wait ran out or the run took more memory than
    /// it may. A run that ended without an exit code answered nothing, so it is [`FAILED`] too,
    /// and how it ended is logged.
    pub(super) fn collected(
        &self,
        owner: Owner,
        run: Apart,
        enough: &dyn Fn() -> bool,
    ) -> Result<Ran, &'static str> {
        let deadline = self.deadline(now());
        let mut out = Vec::new();
        let (mut at, mut whole) = (0, 0);
        loop {
            let read = self.runs.read(owner, run.id(), at)?;
            if read.dropped > 0 {
                return Err(FAILED);
            }
            at = read.next;
            let quiet = read.data.is_empty();
            out.extend_from_slice(&read.data);
            if let Some(keep) = self.sift.get() {
                whole = sift(&mut out, whole, keep);
            }
            if out.len() > self.limits.output {
                return Err(FAILED);
            }
            if let Some(ending) = read.ending.filter(|_| read.ended && quiet) {
                let Ending::Code(code) = ending else {
                    eprintln!("{FAILED} {ending} out_bytes={}", out.len());
                    return Err(FAILED);
                };
                let said = self.runs.said(owner, run)?;
                if starved(code, &said) {
                    self.cut.set(true);
                }
                return Ok(Ran { code, out, said });
            }
            if self.runs.holds_over(owner, run.id(), self.limits.memory)? {
                eprintln!("{FAILED} over_memory={}", self.limits.memory);
                self.cut.set(true);
                return Err(FAILED);
            }
            if self.quit.is_some_and(|quit| quit()) {
                self.cut.set(true);
                return Err(FAILED);
            }
            if quiet && enough() {
                let said = self.runs.said(owner, run)?;
                return Ok(Ran { code: 0, out, said });
            }
            if quiet {
                if now() >= deadline {
                    self.cut.set(true);
                    return Err(FAILED);
                }
                std::thread::sleep(POLL);
            }
        }
    }

    /// The object id a verb prints. Input: the verb. Output: the id.
    pub(crate) fn id(&self, verb: &Verb) -> Result<String, &'static str> {
        landing::object_id(&self.output(verb)?)
    }

    /// Where a branch is, read by one run. Input: the branch. Output: its commit, that
    /// commit's tree and whether the project is on it, or none when one run cannot tell,
    /// which the reads of one thing each then say why.
    pub(crate) fn branch_tip(&self, branch: &str) -> Option<Tip> {
        let ran = self.run(&Verb::BranchTip {
            branch: branch.to_owned(),
        });
        let ran = ran.ok().filter(|ran| ran.code == 0)?;
        reads::branch_tip(branch, &ran.out)
    }

    /// The branch the project is on. Output: its short name, `agents_head_detached` when it is
    /// on none, or the failure when git cannot tell.
    pub(crate) fn current_branch(&self) -> Result<String, &'static str> {
        const ON_NONE: i32 = 1;
        let ran = self.run(&Verb::CurrentBranch)?;
        if ran.code == ON_NONE {
            return Err(DETACHED);
        }
        let text = String::from_utf8(ran.ok()?).map_err(|_| FAILED)?;
        let name = text.strip_suffix('\n').filter(|name| !name.is_empty());
        name.map(str::to_owned).ok_or(FAILED)
    }

    /// Refuses a repository or worktree whose settings, as git reads them there, name a
    /// program to run over files or a hook that cannot be switched off. Input: the lease.
    /// Output: done, or `agents_repo_runs_programs`.
    pub(crate) fn no_programs(&self, lease: &Lease) -> Result<(), &'static str> {
        names_no_program(&self.settings(lease)?)
    }

    /// The project's own git folder and files.
    fn whole(&self) -> Lease {
        Lease {
            gitdir: self.root.join(".git"),
            path: self.root.to_path_buf(),
        }
    }

    /// Reads the settings git holds to in a git folder and keeps the names of their hooks for
    /// the runs that follow. Input: the lease. Output: the settings, or
    /// `agents_repo_runs_programs` for a hook that cannot be switched off.
    fn settings(&self, lease: &Lease) -> Result<Vec<u8>, &'static str> {
        let ran = self.run(&Verb::EffectiveConfig {
            lease: lease.clone(),
        })?;
        let settings = ran.unwarned()?;
        let names = landing::hooks::named(&settings).map_err(|_| RUNS_PROGRAMS)?;
        let differs = differ_by_folder(&settings);
        self.hooks.borrow_mut().push(Hooks {
            everywhere: self.shares(&lease.gitdir) && !differs,
            differs,
            safecrlf: refuses_loss(&settings),
            gitdir: lease.gitdir.clone(),
            names,
            of_files: of_files(&settings),
        });
        Ok(settings)
    }

    /// Whether a git folder is the project's own or the one of a worktree of it.
    fn shares(&self, gitdir: &Path) -> bool {
        let whole = self.root.join(".git");
        gitdir == whole || gitdir.parent() == Some(&whole.join("worktrees"))
    }

    /// The hooks to switch off for a verb, read where it stands unless they were already. A verb
    /// that writes nothing in a git folder starts none. Input: the verb. Output: their names, or
    /// the failure of [`Git::settings`].
    fn named_for(&self, verb: &Verb) -> Result<Vec<String>, &'static str> {
        if !verb.writes() {
            return Ok(Vec::new());
        }
        let lease = verb.written().cloned().unwrap_or_else(|| self.whole());
        self.read_in(&lease, |read| read.names.clone())
    }

    /// What `take` takes from the settings of a git folder, read there unless they were already.
    /// Inputs: the lease and `take`. Output: what it took, or the failure of [`Git::settings`].
    fn read_in<T>(&self, lease: &Lease, take: impl Fn(&Hooks) -> T) -> Result<T, &'static str> {
        let known = || {
            let read = self.hooks.borrow();
            let mut last_first = read.iter().rev();
            last_first
                .find(|read| {
                    read.gitdir == lease.gitdir || (read.everywhere && self.shares(&lease.gitdir))
                })
                .map(&take)
        };
        if known().is_none() {
            self.settings(lease)?;
        }
        known().ok_or(FAILED)
    }

    /// Whether staging in a git folder refuses a line ending change that could not be undone: its
    /// own settings ask for that, or the project's do where the two may differ, so that a copy's
    /// settings never lift what the project asks. Input: the lease. Output: the answer, or the
    /// failure of [`Git::settings`].
    fn safecrlf(&self, lease: &Lease) -> Result<bool, &'static str> {
        let (own, differs) = self.read_in(lease, |read| (read.safecrlf, read.differs))?;
        Ok(own || (differs && self.read_in(&self.whole(), |read| read.safecrlf)?))
    }

    /// The settings that say how git takes the files of a copy: its own, and the project's where the two
    /// may differ. Input: the lease. Output: them, or the failure of [`Git::settings`].
    fn settings_of_files(&self, lease: &Lease) -> Result<Vec<u8>, &'static str> {
        let own = self.read_in(lease, |read| (read.of_files.clone(), read.differs))?;
        let (mut all, differs) = own;
        if differs {
            all.push(0);
            all.extend(self.read_in(&self.whole(), |read| read.of_files.clone())?);
        }
        Ok(all)
    }

    /// Makes the project's `worktrees` folder under its state folder, refusing a link or a
    /// file anywhere on the way, and keeps the state folder out of the owner's history
    /// through the repository's exclude file. Nothing is made where git may not add a worktree
    /// ([`Git::may_write`]) or would run a program ([`Git::no_programs`]). Output: the worktrees
    /// folder.
    pub(crate) fn worktrees_folder(&self) -> Result<PathBuf, &'static str> {
        let git = self.root.join(".git");
        if !fs::symlink_metadata(&git).is_ok_and(|found| found.is_dir()) {
            return Err("agents_project_not_a_repo");
        }
        self.may_write()?;
        self.no_programs(&self.whole())?;
        let state = self.root.join(kernel_common::names::CRAZYAGENT_DIRECTORY);
        real(&state)?;
        let worktrees = state.join("worktrees");
        real(&worktrees)?;
        self.exclude(&format!("/{}/", kernel_common::names::CRAZYAGENT_DIRECTORY))?;
        Ok(worktrees)
    }

    /// Adds a line at the end of the repository's exclude file once, which keeps what it names
    /// out of every worktree's changes. Input: the line. Output: done, or
    /// `agents_project_folder_unsafe` for a link or anything else that is no file there.
    pub(crate) fn exclude(&self, line: &str) -> Result<(), &'static str> {
        let info = self.root.join(".git/info");
        real(&info)?;
        let exclude = info.join("exclude");
        let mut text = Vec::new();
        match plain_file::opened(&exclude) {
            Ok(mut kept) => {
                kept.read_to_end(&mut text).map_err(|_| UNSAFE)?;
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return Err(UNSAFE),
        }
        if text
            .split(|byte| *byte == b'\n')
            .any(|have| have == line.as_bytes())
        {
            return Ok(());
        }
        let ended = text.is_empty() || text.ends_with(b"\n");
        let added = format!("{}{line}\n", if ended { "" } else { "\n" });
        fs::File::options()
            .append(true)
            .create(true)
            .custom_flags(plain_file::unfollowed())
            .open(&exclude)
            .and_then(|mut file| file.write_all(added.as_bytes()))
            .map_err(|_| UNSAFE)
    }
}

/// Refuses settings that name a program to run over files. Input: the settings, each a key, a
/// newline and its value ended by NUL. Output: done, or `agents_repo_runs_programs`.
pub(crate) fn names_no_program(settings: &[u8]) -> Result<(), &'static str> {
    let named = keys(settings).any(|key| {
        let mut programs = PROGRAM_SETTINGS.iter();
        programs.any(|(start, end)| key.starts_with(start) && key.ends_with(end))
    });
    if named {
        return Err(RUNS_PROGRAMS);
    }
    Ok(())
}

/// Whether listed settings have git refuse a line ending change it could not undo. The last
/// `core.safecrlf` holds; any value but one that is false or `warn` asks for it, and so does the
/// key with no value. Input: the settings. Output: the answer.
fn refuses_loss(settings: &[u8]) -> bool {
    const NOT: [&[u8]; 6] = [b"", b"0", b"false", b"no", b"off", b"warn"];
    let mut held = settings.split(|byte| *byte == 0).filter_map(|entry| {
        let mut parts = entry.splitn(2, |byte| *byte == b'\n');
        let key = parts.next()?;
        key.eq_ignore_ascii_case(b"core.safecrlf")
            .then(|| parts.next())
    });
    held.next_back().is_some_and(|value| {
        value.is_none_or(|value| !NOT.iter().any(|not| value.eq_ignore_ascii_case(not)))
    })
}

/// Whether git may read other settings in another git folder of the same project: a file is
/// included on a condition, or a worktree has settings of its own.
fn differ_by_folder(settings: &[u8]) -> bool {
    keys(settings).any(|key| key.starts_with("includeif.") || key == "extensions.worktreeconfig")
}

/// Listed settings without those that say nothing of files, of branches, of other repositories and of
/// the owner, which change as work goes on.
fn of_files(settings: &[u8]) -> Vec<u8> {
    const NOT: [&[u8]; 4] = [b"branch.", b"remote.", b"url.", b"user."];
    let says = |entry: &&[u8]| {
        let is_of = |of: &&[u8]| {
            let start = entry.get(..of.len());
            start.is_some_and(|start| start.eq_ignore_ascii_case(of))
        };
        !NOT.iter().any(is_of)
    };
    settings
        .split_inclusive(|byte| *byte == 0)
        .filter(says)
        .flatten()
        .copied()
        .collect()
}

/// The keys of listed settings, in lower case.
fn keys(settings: &[u8]) -> impl Iterator<Item = String> + '_ {
    settings.split(|byte| *byte == 0).map(|entry| {
        let key = entry.split(|byte| *byte == b'\n').next();
        String::from_utf8_lossy(key.unwrap_or_default()).to_ascii_lowercase()
    })
}

/// The failure for a link or a file where the host keeps a folder of its own in a project.
const UNSAFE: &str = "agents_project_folder_unsafe";

/// Makes a folder when nothing is there, refusing a link or a file in its place.
fn real(path: &Path) -> Result<(), &'static str> {
    if fs::symlink_metadata(path).is_err() {
        fs::create_dir(path).map_err(|_| UNSAFE)?;
    }
    fs::symlink_metadata(path)
        .is_ok_and(|found| found.is_dir())
        .then_some(())
        .ok_or(UNSAFE)
}

/// The owner's index held for one host change. Confined git may not write `.git/index`, so
/// git works on a private copy in an admin folder of its own and the host puts the result
/// in place under git's own `index.lock`, which keeps the owner's git out meanwhile.
pub(crate) struct OwnerIndex {
    root: PathBuf,
    git: Below,
    name: String,
    folder: String,
    lock: fs::File,
    held: bool,
    left: bool,
}

impl OwnerIndex {
    /// Locks the project's index the way git does and copies it with its time, by which git
    /// knows which files may have changed in the second they were staged in. The change's list
    /// says that the lock is next before it is made, and names it before anything else is done;
    /// it says that there is none when none is made. Inputs: the project folder and the change's
    /// list, on disk. Output: the held index, `agents_index_locked` while another git holds it,
    /// `agents_disk_cannot_lock` for a disk a lock could not be known again on
    /// ([`tells_apart`]), or `agents_project_folder_unsafe`.
    pub(crate) fn take(root: &Path, noted: &mut Noted) -> Result<Self, &'static str> {
        assert_eq!(noted.list.lock, Some(Lock::Next), "the list is first");
        let project = Below::open(root).map_err(|_| UNSAFE)?;
        let git = project.below(b".git").ok().flatten().ok_or(UNSAFE)?;
        at("noted");
        let lock = match tells_apart(&git, &noted.list.name) {
            Ok(true) => Lock::make(&git).map_err(|error| match error.kind() {
                ErrorKind::AlreadyExists => "agents_index_locked",
                _ => UNSAFE,
            }),
            Ok(false) => Err("agents_disk_cannot_lock"),
            Err(_) => Err(UNSAFE),
        };
        let lock = lock.inspect_err(|_| noted.list.lock = None)?;
        let held = Self {
            root: root.to_path_buf(),
            git,
            name: noted.list.name.clone(),
            folder: format!("worktrees/{}", lease_name(&noted.list.name)),
            lock,
            held: true,
            left: false,
        };
        let made = held.made().map_err(|_| UNSAFE)?;
        at("made");
        noted.list.lock = Some(made);
        noted.write()?;
        held.lock
            .set_permissions(fs::Permissions::from_mode(held.mode()))
            .map_err(|_| UNSAFE)?;
        at("locked");
        let folder = held.folder.as_bytes();
        held.git.make(folder, |_| None).map_err(|_| UNSAFE)?;
        let head = format!("ref: refs/heads/{}\n", noted.list.branch);
        held.write("HEAD", head.as_bytes()).map_err(|_| UNSAFE)?;
        held.write("commondir", b"../..\n").map_err(|_| UNSAFE)?;
        if let Some(mut index) = held.git.file(b"index").map_err(|_| UNSAFE)? {
            let mut bytes = Vec::new();
            index.read_to_end(&mut bytes).map_err(|_| UNSAFE)?;
            let since = index.metadata().and_then(|about| about.modified());
            held.write("index", &bytes)
                .and_then(|copy| copy.set_modified(since?))
                .map_err(|_| UNSAFE)?;
        }
        Ok(held)
    }

    /// The mode the next index gets: the one of the project's index, or, for a project that has
    /// none yet, the one git gave `HEAD`.
    fn mode(&self) -> u32 {
        let mode = |name: &[u8]| {
            let found = self.git.file(name).ok().flatten()?;
            Some(found.metadata().ok()?.mode())
        };
        let mode = match mode(b"index") {
            Some(mode) => mode & 0o777,
            None => mode(b"HEAD").unwrap_or(0o600) & 0o666,
        };
        mode | 0o400
    }

    fn write(&self, name: &str, bytes: &[u8]) -> std::io::Result<fs::File> {
        let path = format!("{}/{name}", self.folder);
        let mut file = self.git.create(path.as_bytes())?;
        file.write_all(bytes)?;
        Ok(file)
    }

    /// The lease that runs git on the owner's files with the private index. Output: it.
    pub(crate) fn lease(&self) -> Lease {
        self.lease_in(self.root.clone())
    }

    /// The lease that runs git with the private index on another folder's files.
    pub(crate) fn lease_in(&self, path: PathBuf) -> Lease {
        Lease {
            gitdir: self.root.join(".git").join(&self.folder),
            path,
        }
    }

    /// Drops what the private index was copied with, so only what is staged next is in it.
    pub(crate) fn emptied(&self) -> Result<(), &'static str> {
        match self
            .git
            .remove_own(format!("{}/index", self.folder).as_bytes())
        {
            Err(error) if error.kind() != ErrorKind::NotFound => Err("agents_index_write_failed"),
            _ => Ok(()),
        }
    }

    /// Puts a branch that has no commit yet on its first one, in one step. Inputs: the branch
    /// and the commit. Output: done, or the error, with the branch as it was.
    pub(crate) fn begin(&self, branch: &str, commit: &str) -> std::io::Result<()> {
        let head = format!("refs/heads/{branch}").into_bytes();
        for folder in folders_of(&head) {
            self.git.make(folder, |_| None)?;
        }
        self.write("first", format!("{commit}\n").as_bytes())?
            .sync_all()?;
        let staged = format!("{}/first", self.folder);
        self.git.replace(staged.as_bytes(), &head)
    }

    /// Writes the private index into the lock beside the owner's, which stays as it was.
    /// Output: done, or `agents_index_write_failed`.
    pub(crate) fn stage(&mut self) -> Result<(), &'static str> {
        const FAILED: &str = "agents_index_write_failed";
        let index = self.git.file(format!("{}/index", self.folder).as_bytes());
        let mut index = index.ok().flatten().ok_or(FAILED)?;
        std::io::copy(&mut index, &mut self.lock).map_err(|_| FAILED)?;
        self.lock.sync_all().map_err(|_| FAILED)
    }

    /// The lock made here, as its list names it.
    fn made(&self) -> std::io::Result<Lock> {
        Ok(Lock::Made(Same::of(&self.lock)?))
    }

    /// Puts the staged index in place of the owner's, once the branch has moved. Output:
    /// done, `agents_index_left_old` for a lock that is not whole ([`Lock::is_whole`]), which
    /// leaves one of another git where it is, or
    /// `agents_landing_unsettled`, which leaves a lock that cannot be looked at or put in
    /// place for the change's list.
    pub(crate) fn install(mut self) -> Result<(), &'static str> {
        let made = self.made();
        let whole = made.and_then(|made| made.is_whole(&self.git, &self.name));
        let placed = whole.and_then(|whole| {
            if whole {
                self.git.replace(INDEX_LOCK, b"index")?;
            }
            Ok(whole)
        });
        match placed {
            Ok(true) => {
                self.held = false;
                Ok(())
            }
            Ok(false) => Err(INDEX_LEFT),
            Err(error) => {
                eprintln!("agents_index_write_failed {}", error.kind());
                self.leave();
                Err(UNSETTLED)
            }
        }
    }

    /// Leaves the lock and the private folder for the change's list to settle.
    pub(crate) fn leave(mut self) {
        self.left = true;
    }
}

#[cfg(test)]
#[path = "git/unguarded_tests.rs"]
mod unguarded_tests;

#[cfg(test)]
#[path = "git/bounds_tests.rs"]
mod bounds_tests;

impl Drop for OwnerIndex {
    fn drop(&mut self) {
        if self.left || std::thread::panicking() {
            return;
        }
        let ours = || self.made()?.stands(&self.git, &self.name);
        if self.held && matches!(ours(), Ok(true)) {
            let _ = self.git.remove_own(INDEX_LOCK);
        }
        let _ = self.git.remove_all_own(self.folder.as_bytes());
    }
}
