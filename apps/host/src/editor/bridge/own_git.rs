use std::fs;
use std::io::Read as _;
use std::os::fd::OwnedFd;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rustix::fs::{Mode, OFlags};
use serde::Deserialize;
use serde_json::{Value, json};

mod question;

use self::question::Question;
use super::{Allowance, INVALID, Limit, Served, Token, hex, locked, random, read};
use crate::editor::git_shim::{Hold, OwnGit, Reach, Reached};

#[cfg(test)]
mod tests;

/// The private index inside the folder of one hold.
const INDEX: &str = "index";
const INDEX_BYTES_MAX: u64 = 64 << 20;
/// How long a hold lasts that its command no longer asks to keep, and the longest one.
const KEPT: Duration = Duration::from_secs(20);
const HELD_MAX: Duration = Duration::from_secs(600);
/// How long one call waits for a job, and how long a job goes on that nobody asks for.
const WAIT: Duration = Duration::from_secs(5);
const FORGOTTEN: Duration = Duration::from_secs(60);
const JOBS_MAX: usize = 4;

const HOLDS: Limit = Limit {
    most: 40,
    back: Duration::from_millis(500),
};

/// How often an editor reaches a remote.
const RUNS: Limit = Limit {
    most: 12,
    back: Duration::from_secs(5),
};
/// The most ids the project says it has.
const HAVE_MAX: usize = 1000;

/// The refusal of a hold that is no longer there, on which its command must stop.
const GONE: &str = "ide_git_hold_gone";
const JOB_UNKNOWN: &str = "ide_git_job_unknown";

const NOT_HERE: &str = "The editor runs this in the project's own folder only, not in a folder \
     below it, an agent's copy or another project. Use your own terminal there.";
const RUNNING: &str = "Another fetch, pull or push of this project is running. Wait until it is \
     done.";
const TOO_OFTEN: &str = "The editor runs git too often. Wait a moment and try again.";
const UNREADABLE: &str = "The editor's private index cannot be read, so the project's index is \
     as it was. Run the command again.";
const FAILED: &str = "CrazyAgent could not start this. Run the command again.";

/// The project's index, held for one command of the editor.
struct Held {
    id: String,
    hold: Box<dyn Hold>,
    folder: OwnedFd,
    since: Instant,
    asked: Instant,
}

/// What a job left: the text its command prints, and whether it went well.
type Left = Result<Value, String>;

struct Job {
    id: String,
    left: Arc<(Mutex<Option<Left>>, Condvar)>,
    stop: Arc<AtomicBool>,
    asked: Instant,
}

/// The git work one launch's editor has with the host.
pub(super) struct Desk {
    held: Mutex<Option<Held>>,
    jobs: Mutex<Vec<Job>>,
    holds: Mutex<Allowance>,
    runs: Mutex<Allowance>,
    /// Whether a command reaches a remote now.
    running: Arc<AtomicBool>,
    question: Arc<Question>,
}

/// The one command of an editor that reaches a remote. Dropping it lets the next one run.
struct OneRun(Arc<AtomicBool>);

impl OneRun {
    fn begin(running: &Arc<AtomicBool>) -> Option<Self> {
        let free = !running.swap(true, Ordering::SeqCst);
        free.then(|| Self(Arc::clone(running)))
    }
}

impl Drop for OneRun {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl Desk {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            held: Mutex::default(),
            jobs: Mutex::default(),
            holds: Mutex::new(Allowance::full(HOLDS, now)),
            runs: Mutex::new(Allowance::full(RUNS, now)),
            running: Arc::default(),
            question: Arc::default(),
        }
    }

    /// Lets go of an index nobody asks to keep or that was held too long, and stops the jobs
    /// nobody asks for. Input: the time.
    pub(super) fn sweep(&self, now: Instant) {
        let old = |held: &mut Held| {
            now.saturating_duration_since(held.asked) >= KEPT
                || now.saturating_duration_since(held.since) >= HELD_MAX
        };
        let _gone = locked(&self.held).take_if(old);
        locked(&self.jobs).retain(|job| {
            let kept = now.saturating_duration_since(job.asked) < FORGOTTEN;
            if !kept {
                job.stop.store(true, Ordering::SeqCst);
            }
            kept
        });
    }

    /// Lets go of everything, as the launch ends.
    pub(super) fn end(&self) {
        let _gone = locked(&self.held).take();
        for job in locked(&self.jobs).drain(..) {
            job.stop.store(true, Ordering::SeqCst);
        }
    }

    fn taken(&self, id: &str) -> Result<Held, String> {
        locked(&self.held)
            .take_if(|held| held.id == id)
            .ok_or_else(|| GONE.to_owned())
    }

    /// Runs one job on a thread of its own. Input: what it does, given what says to stop.
    /// Output: the job's id, or the sentence when too many run.
    fn start(
        &self,
        work: impl FnOnce(&AtomicBool) -> Left + Send + 'static,
    ) -> Result<String, String> {
        let id = named()?;
        let mut jobs = locked(&self.jobs);
        if jobs.len() >= JOBS_MAX {
            return Err(TOO_OFTEN.to_owned());
        }
        let job = Job {
            id: id.clone(),
            left: Arc::default(),
            stop: Arc::default(),
            asked: Instant::now(),
        };
        let (left, stop) = (Arc::clone(&job.left), Arc::clone(&job.stop));
        std::thread::Builder::new()
            .name("editor-git".to_owned())
            .spawn(move || {
                let done = work(&stop);
                *locked(&left.0) = Some(done);
                left.1.notify_all();
            })
            .map_err(|_| FAILED.to_owned())?;
        jobs.push(job);
        Ok(id)
    }

    /// Stops a job and forgets what it leaves.
    fn forget(&self, id: &str) {
        locked(&self.jobs).retain(|job| {
            let other = job.id != id;
            if !other {
                job.stop.store(true, Ordering::SeqCst);
            }
            other
        });
    }

    /// Waits a while for a job. Output: what it left, once, or none while it runs.
    fn wait(&self, id: &str, wait: Duration) -> Result<Option<Left>, String> {
        let left = {
            let mut jobs = locked(&self.jobs);
            let job = jobs.iter_mut().find(|job| job.id == id);
            let job = job.ok_or(JOB_UNKNOWN)?;
            job.asked = Instant::now();
            Arc::clone(&job.left)
        };
        let (mut done, _) = left
            .1
            .wait_timeout_while(locked(&left.0), wait, |done| done.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        let done = done.take();
        if done.is_some() {
            locked(&self.jobs).retain(|job| job.id != id);
        }
        Ok(done)
    }
}

/// A name nobody guesses.
fn named() -> Result<String, String> {
    let token: Token = random().map_err(|_| FAILED.to_owned())?;
    Ok(hex(&token)[..32].to_owned())
}

/// Makes a new folder in the server's temp folder and opens it, following no link. Inputs: the
/// temp folder and the folder's name.
fn made(tmp: &Path, name: &str) -> Option<(PathBuf, OwnedFd)> {
    let place = tmp.join(name);
    fs::DirBuilder::new().mode(0o700).create(&place).ok()?;
    let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let held = rustix::fs::open(&place, flags, Mode::empty()).ok()?;
    Some((place, held))
}

/// The bytes of the private index a command left, read through the folder the host made and
/// through no link. Input: the folder.
fn index_in(folder: &OwnedFd) -> Option<Vec<u8>> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = rustix::fs::openat(folder, INDEX, flags, Mode::empty()).ok()?;
    let file = fs::File::from(file);
    let about = file.metadata().ok()?;
    if !about.is_file() || about.len() > INDEX_BYTES_MAX {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(INDEX_BYTES_MAX + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= INDEX_BYTES_MAX).then_some(bytes)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Begin {
    folder: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Holding {
    hold: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Run {
    args: Vec<String>,
    folder: PathBuf,
    have: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Waiting {
    job: String,
}

/// A sentence for the command's own output, in place of what was asked.
fn sentence(said: Result<Value, String>) -> Value {
    said.unwrap_or_else(|words| json!({ "refused": words }))
}

impl Served {
    /// One call of the editor's git. Inputs: the call's name after `ide.git_`, and its
    /// arguments. Output: the reply, where `refused` holds a sentence for the owner, or a code.
    pub(super) fn git(&self, name: &str, args: Value) -> Result<Value, String> {
        let git = self.git.get().ok_or("ide_git_unavailable")?;
        match name {
            "begin" => {
                let Begin { folder } = read(args)?;
                Ok(sentence(self.begin(git, &folder)))
            }
            "keep" => {
                let Holding { hold } = read(args)?;
                let mut held = locked(&self.desk.held);
                let held = held.as_mut().filter(|held| held.id == hold);
                held.ok_or(GONE)?.asked = Instant::now();
                Ok(Value::Null)
            }
            "drop" => {
                let Holding { hold } = read(args)?;
                let _gone = self.desk.taken(&hold)?;
                Ok(Value::Null)
            }
            "end" => {
                let Holding { hold } = read(args)?;
                let held = self.desk.taken(&hold)?;
                let job = self.desk.start(move |_| {
                    let index = index_in(&held.folder).ok_or(UNREADABLE)?;
                    held.hold.carry(index).map(|()| Value::Null)
                });
                Ok(sentence(job.map(|job| json!({ "job": job }))))
            }
            "run" => {
                let run = read(args)?;
                Ok(sentence(self.reach(git, run)))
            }
            "wait" => {
                let Waiting { job } = read(args)?;
                let left = self.desk.wait(&job, WAIT)?;
                Ok(match left {
                    None => json!({ "done": false }),
                    Some(left) => json!({ "done": true, "left": sentence(left) }),
                })
            }
            "stop" => {
                let Waiting { job } = read(args)?;
                self.desk.forget(&job);
                Ok(Value::Null)
            }
            _ => Err(INVALID.to_owned()),
        }
    }

    /// What the owner is asked about a remote, null when there is none.
    pub(crate) fn push_asked(&self) -> Value {
        self.desk.question.shown()
    }

    /// Takes the owner's answer about a remote. Inputs: the question's id and the answer.
    ///
    /// # Errors
    ///
    /// `editor_push_gone` when that question is not open any more.
    pub(crate) fn push_answered(&self, id: &str, approve: bool) -> Result<(), &'static str> {
        self.desk.question.answer(id, approve)
    }

    /// Whether a folder is the launch project's own, whatever links lead to it.
    fn own_folder(&self, folder: &Path) -> bool {
        folder.is_absolute() && fs::canonicalize(folder).is_ok_and(|real| real == self.root)
    }

    /// Starts one command that reaches a remote, one at a time. Output: its job, which leaves
    /// the exit code, what git said and the folder of what a fetch brought.
    fn reach(&self, git: &Arc<dyn OwnGit>, run: Run) -> Result<Value, String> {
        if !self.own_folder(&run.folder) {
            return Err(NOT_HERE.to_owned());
        }
        if run.args.is_empty() || run.have.len() > HAVE_MAX {
            return Err(FAILED.to_owned());
        }
        if !locked(&self.desk.runs).take(Instant::now()) {
            return Err(TOO_OFTEN.to_owned());
        }
        let one = OneRun::begin(&self.desk.running).ok_or(RUNNING)?;
        let name = format!("git-{}", named()?);
        let (place, folder) = made(&self.tmp, &name).ok_or(FAILED)?;
        let (git, project) = (Arc::clone(git), self.project.clone());
        let question = Arc::clone(&self.desk.question);
        let job = self.desk.start(move |stop| {
            let _one = one;
            let asked = Reach {
                words: &run.args,
                have: &run.have,
                folder: &folder,
                stop: &|| stop.load(Ordering::SeqCst),
                confirm: &|asked| question.ask(asked, stop),
            };
            let Reached { code, said } = git.reach(&project, &asked)?;
            Ok(json!({ "code": code, "said": said, "folder": place }))
        })?;
        Ok(json!({ "job": job }))
    }

    /// Holds the project's index for one command. Output: the hold's id and where the command
    /// keeps its private index.
    fn begin(&self, git: &Arc<dyn OwnGit>, folder: &Path) -> Result<Value, String> {
        if !self.own_folder(folder) {
            return Err(NOT_HERE.to_owned());
        }
        if !locked(&self.desk.holds).take(Instant::now()) {
            return Err(TOO_OFTEN.to_owned());
        }
        let hold = git.hold(&self.project)?;
        let id = named()?;
        let (place, folder) = made(&self.tmp, &format!("git-{id}")).ok_or(FAILED)?;
        let now = Instant::now();
        let held = Held {
            id: id.clone(),
            hold,
            folder,
            since: now,
            asked: now,
        };
        let mut kept = locked(&self.desk.held);
        if self.grant().ended {
            return Err(FAILED.to_owned());
        }
        *kept = Some(held);
        drop(kept);
        Ok(json!({ "hold": id, "index": place.join(INDEX) }))
    }
}
