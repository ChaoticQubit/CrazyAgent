use super::{Containment, Unconfirmed, locked};
use crate::{fd_wait, spawn_gate};
use crazyagent_macos_fs::{Birth, Forks, all_pids, birth, named, signal_born};
use rustix::event::{PollFd, PollFlags};
use rustix::process::{Pid, Signal};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::process::{Child, Command};
use std::sync::{Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// How long a stop tries to end everything its run started.
const END_TIME: Duration = Duration::from_secs(2);

/// How long a stop waits for a process the run may have started to end by itself.
const UNSURE_TIME: Duration = Duration::from_millis(500);

/// The wait between two looks of a stop, for processes it signalled to be gone.
const END_PAUSE: Duration = Duration::from_micros(200);

/// The wait between two looks of a stop, for a process it must not signal to end by itself.
const UNSURE_PAUSE: Duration = Duration::from_millis(5);

/// The longest time between two looks while a run is followed. The shorter it is, the fewer
/// processes of other programs fall into the time in which a run may have started one unseen.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// How long a process number seen twice is taken for the same process without reading it again. The
/// kernel hands numbers out in order, about 99,000 of them, before one comes back.
const SAME_WITHIN: Duration = Duration::from_secs(2);

/// The most looks in a row that each leave something unseen.
const LOOKS_MAX: usize = 8;

/// The process that starts every other one and takes in those whose parent ended.
const LAUNCHD: i32 = 1;

/// Why a stop is not confirmed: when the time was over a process of the run still ran, or no look
/// had yet seen all it started.
const LEFT: &str = "lineage_left";

/// Why a stop is not confirmed: a process still runs that the run may have started.
const UNSURE: &str = "lineage_unsure";

/// Why a stop is not confirmed: the kernel did not tell what the run started.
const UNREAD: &str = "lineage_unread";

/// The run a process belongs to, by the unique id of the run's leader.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Kin {
    /// No followed run started it.
    Other,
    /// This run started it.
    Of(u64),
    /// Its parent was born and ended between two looks, in which each of these runs started a
    /// process that no look saw.
    Perhaps(Vec<u64>),
}

impl Kin {
    fn may_be_of(&self, run: u64) -> bool {
        match self {
            Self::Other => false,
            Self::Of(of) => *of == run,
            Self::Perhaps(runs) => runs.contains(&run),
        }
    }
}

/// What one look of a stop found of its run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Found {
    /// Every process of the run that the look found had ended before the look, and each of them
    /// started what it did by then, so none of the run is left.
    Nothing,
    /// Only processes the run may have started.
    Unsure,
    /// A process the run surely started, or the look may have left one unseen.
    Sure,
}

/// What is known of one followed run besides its processes.
#[derive(Debug, Default)]
struct Followed {
    /// Whether the run may have started a process no look has seen yet.
    stirred: bool,
    /// The processes of the run, by unique id, that the kernel refused to follow. While one is there
    /// the run may start something unseen at any time.
    unfollowed: HashSet<u64>,
}

/// Every process of this computer with the run that started it, kept from look to look. A look takes
/// the kernel's word of each followed process that started another, lists all processes and takes
/// that word again. So a process whose parent it does not know was started by a run only if that run
/// started something since the list before, and then it reads as [`Kin::Perhaps`].
#[derive(Debug, Default)]
struct Seen {
    numbers: HashMap<i32, Birth>,
    kin: HashMap<u64, Kin>,
    runs: BTreeMap<u64, Followed>,
    looked: Option<Instant>,
}

/// The followed runs of this process and the kernel queue that tells what they start.
struct Lineages {
    forks: Forks,
    seen: Mutex<Seen>,
    begun: Condvar,
}

impl Seen {
    /// Looks until a look leaves nothing unseen, [`LOOKS_MAX`] times at most. Input: the queue.
    /// Output: Ok, or the system error of a look, after which every run may have started something
    /// unseen.
    fn look(&mut self, forks: &Forks) -> io::Result<()> {
        for _ in 0..LOOKS_MAX {
            match self.look_once(forks) {
                Ok(true) => {}
                Ok(false) => return Ok(()),
                Err(error) => {
                    self.runs.values_mut().for_each(|run| run.stirred = true);
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    /// One look. Input: the queue. Output: whether it may have left something unseen, as what was
    /// started after the list, or by a new process before it was followed or that ended before it
    /// was read, or the system error.
    fn look_once(&mut self, forks: &Forks) -> io::Result<bool> {
        let same = self
            .looked
            .is_some_and(|looked| looked.elapsed() < SAME_WITHIN);
        let before = forks.taken()?;
        let mut pids = all_pids()?;
        let meanwhile = forks.taken()?;
        pids.retain(|pid| *pid > 0);
        pids.sort_unstable();
        let mut unseen: Vec<Kin> = self.kin_told(&meanwhile);
        for kin in self.kin_told(&before).iter().chain(&unseen) {
            for (run, followed) in &mut self.runs {
                followed.stirred |= kin.may_be_of(*run);
            }
        }
        let mut unread = false;
        let mut new = Vec::new();
        for pid in &pids {
            let known = self.numbers.get(pid).map(|born| born.ids.unique);
            if same && known.is_some() {
                continue;
            }
            match birth(*pid) {
                Some(born) if known == Some(born.ids.unique) => {}
                Some(born) => new.push((*pid, born)),
                None => unread |= known.is_none(),
            }
        }
        new.sort_unstable_by_key(|(_, born)| born.ids.unique);
        let launchd = birth(LAUNCHD).ok_or_else(|| io::Error::other("launchd cannot be read"))?;
        for (pid, born) in &new {
            let kin = self.kin_of(*pid, born, &launchd);
            if kin != Kin::Other {
                self.follow(forks, *pid, born, &kin);
                unseen.push(kin.clone());
            }
            self.kin.insert(born.ids.unique, kin);
        }
        let mut gone: Vec<u64> = new
            .iter()
            .filter_map(|(pid, born)| self.numbers.insert(*pid, *born))
            .map(|born| born.ids.unique)
            .collect();
        self.numbers.retain(|pid, born| {
            let listed = pids.binary_search(pid).is_ok();
            if !listed {
                gone.push(born.ids.unique);
            }
            listed
        });
        for unique in gone {
            self.kin.remove(&unique);
        }
        assert_eq!(self.numbers.len(), self.kin.len());
        for (run, followed) in &mut self.runs {
            followed
                .unfollowed
                .retain(|unique| self.kin.contains_key(unique));
            followed.stirred = unread
                || !followed.unfollowed.is_empty()
                || unseen.iter().any(|kin| kin.may_be_of(*run));
        }
        self.looked = Some(Instant::now());
        Ok(unread || !unseen.is_empty())
    }

    /// The runs of the processes the kernel's events name. Input: their unique ids. Output: each
    /// one's.
    fn kin_told(&self, tags: &[u64]) -> Vec<Kin> {
        tags.iter()
            .filter_map(|tag| self.kin.get(tag).cloned())
            .collect()
    }

    /// Forgets each process not older than a new run's leader that no run surely started, as a look
    /// between the leader's start and now took the leader and its first children for processes of
    /// another program or of a run that stirred then. The next look reads them again, and such a run
    /// counts as stirred until then, so it may still have started them. Input: the leader's unique id.
    fn forget_since(&mut self, leader: u64) {
        let Self {
            numbers, kin, runs, ..
        } = self;
        numbers.retain(|_, born| {
            let unique = born.ids.unique;
            if unique < leader || matches!(kin.get(&unique), Some(Kin::Of(_))) {
                return true;
            }
            if let Some(Kin::Perhaps(of)) = kin.remove(&unique) {
                for run in of {
                    if let Some(followed) = runs.get_mut(&run) {
                        followed.stirred = true;
                    }
                }
            }
            false
        });
    }

    /// The run a process seen for the first time belongs to. Inputs: its number, its birth and
    /// launchd's. Output: its parent's run where the parent is known, otherwise each run older than
    /// the process that may have started something unseen, unless its session tells it is another
    /// program's.
    fn kin_of(&self, pid: i32, born: &Birth, launchd: &Birth) -> Kin {
        if self.runs.contains_key(&born.ids.unique) {
            return Kin::Of(born.ids.unique);
        }
        if let Some(kin) = self.parent(born, launchd) {
            return kin;
        }
        let runs: Vec<u64> = self
            .runs
            .iter()
            .filter(|(run, followed)| followed.stirred && **run < born.ids.unique)
            .map(|(run, _)| *run)
            .collect();
        if runs.is_empty() || self.in_another_session(pid) {
            Kin::Other
        } else {
            Kin::Perhaps(runs)
        }
    }

    /// Whether a process is in a session that a process no run started made and still leads. A
    /// session is only ever inherited, so none of a run is in such a one, except in this process's
    /// own, which a run starts in. Input: the process number. Output: the answer, false when nothing
    /// tells.
    fn in_another_session(&self, pid: i32) -> bool {
        let session = |pid| rustix::process::getsid(pid).ok();
        let Some(its) = Pid::from_raw(pid).and_then(|pid| session(Some(pid))) else {
            return false;
        };
        let leader = self.numbers.get(&its.as_raw_pid());
        session(None).is_some_and(|own| own != its)
            && leader.is_some_and(|leader| self.kin.get(&leader.ids.unique) == Some(&Kin::Other))
    }

    /// The run of the process that started another one. A process that lost its parent and then
    /// runs another program names launchd as its parent, but keeps the version its real parent had;
    /// launchd never changes its own. Inputs: the started process's birth and launchd's. Output: the
    /// run, or none for a parent no look saw.
    fn parent(&self, born: &Birth, launchd: &Birth) -> Option<Kin> {
        let unique = if born.ids.forked_from != launchd.ids.unique || born.started_by(launchd) {
            born.ids.forked_from
        } else {
            let mut seen = self.numbers.values();
            seen.find(|parent| born.started_by(parent))?.ids.unique
        };
        self.kin
            .get(&unique)
            .cloned()
            .or_else(|| (unique == launchd.ids.unique).then_some(Kin::Other))
    }

    fn follow(&mut self, forks: &Forks, pid: i32, born: &Birth, kin: &Kin) {
        let Err(error) = forks.follow(pid, born.ids.unique) else {
            return;
        };
        if error.raw_os_error() == Some(rustix::io::Errno::SRCH.raw_os_error()) {
            return;
        }
        for (run, followed) in &mut self.runs {
            if kin.may_be_of(*run) {
                followed.unfollowed.insert(born.ids.unique);
            }
        }
    }

    /// The processes that may belong to a run and were there at the last look, ended ones too.
    /// Input: the run. Output: each one's number, its birth and whether the run surely started it.
    fn members(&self, run: u64) -> impl Iterator<Item = (i32, &Birth, bool)> {
        self.numbers.iter().filter_map(move |(pid, born)| {
            let kin = self.kin.get(&born.ids.unique)?;
            kin.may_be_of(run)
                .then_some((*pid, born, *kin == Kin::Of(run)))
        })
    }

    /// Those of [`Self::members`] that run now, oldest first. Input: the run. Output: as there,
    /// with the birth read now.
    fn running(&self, run: u64) -> Vec<(i32, Birth, bool)> {
        let mut running: Vec<(i32, Birth, bool)> = self
            .members(run)
            .filter_map(|(pid, seen, sure)| {
                let same = |born: &Birth| born.ids.unique == seen.ids.unique && !born.ended;
                Some((pid, birth(pid).filter(same)?, sure))
            })
            .collect();
        running.sort_unstable_by_key(|(_, born, _)| born.ids.unique);
        running
    }

    /// Signals what a run surely started and, once none of that runs, looks for what is left. A
    /// process that ended after the look began counts as left, since it may have started another
    /// one that the look did not find. Inputs: the queue and the run. Output: what was found, or why
    /// nothing can tell.
    fn ended(&mut self, forks: &Forks, run: u64) -> Result<Found, &'static str> {
        let signalled = |running: &[(i32, Birth, bool)]| {
            let mut any = false;
            for (pid, born, _) in running.iter().filter(|(_, _, sure)| *sure) {
                any = true;
                let _ = signal_born(*pid, born, Signal::KILL.as_raw());
            }
            any
        };
        let running = self.running(run);
        if signalled(&running) {
            return Ok(Found::Sure);
        }
        let running: HashSet<u64> = running.iter().map(|(_, born, _)| born.ids.unique).collect();
        let over: HashSet<u64> = self
            .members(run)
            .map(|(_, born, _)| born.ids.unique)
            .filter(|unique| !running.contains(unique))
            .collect();
        self.look(forks).map_err(|_| UNREAD)?;
        signalled(&self.running(run));
        let mut found = match self.runs.get(&run) {
            Some(run) if run.stirred => Found::Sure,
            _ => Found::Nothing,
        };
        for (_, born, sure) in self.members(run) {
            found = match sure {
                _ if over.contains(&born.ids.unique) => found,
                true => Found::Sure,
                false if found == Found::Nothing => Found::Unsure,
                false => found,
            };
        }
        Ok(found)
    }
}

impl Lineages {
    /// The followed runs of this process, with the thread that looks each time one of them started
    /// a process. Without that thread only the looks of a stop are left, and what ended before them
    /// reads as [`Kin::Perhaps`]. Output: them, or none where the kernel gives no queue.
    fn shared() -> Option<&'static Self> {
        static SHARED: OnceLock<Option<Lineages>> = OnceLock::new();
        static LOOKING: OnceLock<()> = OnceLock::new();
        let shared = SHARED
            .get_or_init(|| {
                let forks = spawn_gate::guarded(Forks::new).ok()?;
                Some(Self {
                    forks,
                    seen: Mutex::default(),
                    begun: Condvar::new(),
                })
            })
            .as_ref()?;
        LOOKING.get_or_init(|| {
            let looking = std::thread::Builder::new().name("lineages".to_owned());
            if let Err(error) = looking.spawn(move || shared.watched()) {
                eprintln!("exec_lineage_unwatched error={error}");
            }
        });
        Some(shared)
    }

    /// Looks whenever a followed process started another one and every [`LOOK_EVERY`], and sleeps
    /// while no run is followed.
    fn watched(&self) {
        loop {
            {
                let mut seen = self
                    .begun
                    .wait_while(locked(&self.seen), |seen| seen.runs.is_empty())
                    .unwrap_or_else(PoisonError::into_inner);
                let _ = seen.look(&self.forks);
            }
            let mut told = [PollFd::new(&self.forks, PollFlags::IN)];
            if fd_wait::ready(&mut told, Some(Instant::now() + LOOK_EVERY)).is_err() {
                std::thread::sleep(LOOK_EVERY);
            }
        }
    }

    /// Follows a run from its leader on. Input: the leader, not yet reaped. Output: the run's id,
    /// or none when its birth cannot be read.
    fn begin(&self, leader: &Child) -> Option<u64> {
        let pid = i32::try_from(leader.id()).ok()?;
        let mut seen = locked(&self.seen);
        let born = birth(pid)?;
        let run = born.ids.unique;
        let begun = Followed {
            stirred: true,
            unfollowed: HashSet::new(),
        };
        seen.runs.insert(run, begun);
        seen.forget_since(run);
        if let Some(ended) = seen.numbers.insert(pid, born) {
            seen.kin.remove(&ended.ids.unique);
        }
        seen.kin.insert(run, Kin::Of(run));
        seen.follow(&self.forks, pid, &born, &Kin::Of(run));
        drop(seen);
        self.begun.notify_all();
        Some(run)
    }

    /// [`Self::asked`], after which the run is followed no more.
    fn end(&self, run: u64, wait: Duration) -> Result<(), &'static str> {
        let ended = self.asked(run, wait);
        self.forget(run);
        ended
    }

    /// Stops following a run.
    fn forget(&self, run: u64) {
        locked(&self.seen).runs.remove(&run);
    }

    /// Ends everything a run started, and goes on following it. Inputs: the run and how long to try.
    /// Output: Ok once a look found that none of it runs, otherwise the cause.
    fn asked(&self, run: u64, wait: Duration) -> Result<(), &'static str> {
        let until = Instant::now() + wait;
        let mut unsure_until = None;
        loop {
            let mut seen = locked(&self.seen);
            let found = seen.ended(&self.forks, run);
            let now = Instant::now();
            let (answer, pause) = match found {
                Ok(Found::Nothing) => (Some(Ok(())), END_PAUSE),
                Ok(Found::Sure) => ((now >= until).then_some(Err(LEFT)), END_PAUSE),
                Ok(Found::Unsure) => {
                    let until = *unsure_until.get_or_insert(now + UNSURE_TIME);
                    ((now >= until).then_some(Err(UNSURE)), UNSURE_PAUSE)
                }
                Err(cause) => (Some(Err(cause)), END_PAUSE),
            };
            if let Some(answer) = answer {
                assert!(
                    seen.runs.contains_key(&run),
                    "a run is asked of while followed"
                );
                return answer;
            }
            drop(seen);
            std::thread::sleep(pause);
        }
    }
}

/// What ends a run nothing confines: the processes the kernel's birth records lead back to its
/// leader, also those that made a session of their own and lost their parent. A process another
/// program started for the run, as launchd does for `launchctl` and `open`, is none of them.
struct Lineage(Option<u64>);

impl Containment for Lineage {
    /// Ends those processes. Output: Ok once none of them runs and no other process can be one,
    /// otherwise the cause.
    fn end(self: Box<Self>) -> Result<(), &'static str> {
        let (lineages, run) = Lineages::shared().zip(self.0).ok_or(UNREAD)?;
        lineages.end(run, END_TIME)
    }

    fn end_or_keep(self: Box<Self>) -> Result<(), Unconfirmed> {
        let Some((lineages, run)) = Lineages::shared().zip(self.0) else {
            return Err((UNREAD, None));
        };
        let asked = lineages.asked(run, END_TIME);
        asked.map_err(|cause| -> Unconfirmed { (cause, Some(self)) })
    }

    fn named(&self) -> Vec<String> {
        let Some((lineages, run)) = Lineages::shared().zip(self.0) else {
            return Vec::new();
        };
        let running = locked(&lineages.seen).running(run);
        running
            .iter()
            .filter_map(|(pid, _, _)| named(*pid))
            .collect()
    }
}

impl Drop for Lineage {
    fn drop(&mut self) {
        if let Some((lineages, run)) = Lineages::shared().zip(self.0) {
            lineages.forget(run);
        }
    }
}

/// Starts a command that nothing confines and follows what it starts. It looks at every process
/// before the start, so the looks after it read only new ones and are quick enough to see a parent
/// that ends at once. Input: the command. Output: the child and what ends its run, which never
/// confirms an end where the run could not be followed, or the spawn's error.
pub fn followed(command: &mut Command) -> io::Result<(Child, Option<Box<dyn Containment>>)> {
    let lineages = Lineages::shared();
    if let Some(lineages) = lineages {
        let _ = locked(&lineages.seen).look(&lineages.forks);
    }
    let child = spawn_gate::spawn(command)?;
    let run = lineages.and_then(|lineages| lineages.begin(&child));
    Ok((child, Some(Box::new(Lineage(run)))))
}

#[cfg(test)]
mod tests;
