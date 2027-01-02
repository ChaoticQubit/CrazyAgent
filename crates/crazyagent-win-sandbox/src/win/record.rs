use super::given::Below;
use super::records::{self, lock, mark_of, marked, recorded, replace, text};
use super::spot::{self, Place, Spot};
use super::turn::{Queue, Turn};
use super::undo::{Back, Tally, cleared};
use super::walk::{Stopped, limit};
use super::ways::Walk;
use super::{BoundaryError, Words, acl, container, failing, given};
use crate::back::{Root, walks};
use crate::cuts::{self, Needs, Snapshots, narrowed};
use crate::grants::{self, RECORD_BYTES_MAX, granting};
use crate::order::{Step, steps};
use crate::others::{Others, Standing};
use crate::plan::{Access, Ace, same, within};
use crate::say::say;
use crate::snapshot::{self, Gone, Recorded, Snapshot};
use crate::wait::Wait;
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

const STAYS: &str = "its access list still names the agent";
const AWAY: &str = "its drive is not there";
/// How a helper ends that a test stops between two changes.
pub(super) const STOPPED_EXIT: i32 = 86;
const CHANGED: BoundaryError = BoundaryError::Refused(
    "the folders of this agent changed while it was starting; start it again",
);
/// How many protected paths another program may keep a lock on before a start that waits for each of them in
/// its turn is refused.
const LOCKED_MAX: usize = 4;
const AT_ONCE: Duration = Duration::ZERO;
const STARTING: &str = "another launch of this agent is still setting its access";
pub(super) const RUN_ENDS: Duration = Duration::from_millis(200);
/// How long a helper that was killed may take to be gone.
pub(super) const KILLED_ENDS: Duration = Duration::from_secs(2);
const SHARED_LOCK: &str = "protected.lock";
const SHARED_RECORD: &str = "protected.dacls";

/// The access entries the boundary has put on paths for one container, read from its record
/// in the grants folder and held under that container's lock, so two launches of one agent
/// never interleave their changes.
pub(super) struct Record {
    folder: PathBuf,
    container: String,
    path: PathBuf,
    /// What the file holds.
    saved: grants::Record,
    _lock: File,
}

impl Record {
    /// Takes the container's lock, waiting as long as the queue does for another launch of the
    /// same agent to finish setting its access, then reads its record; a missing record is empty.
    /// The grants folder must be a plain folder, not a link or junction. Inputs: the grants
    /// folder, the container name and the queue. Output: the record, or the refusal.
    pub(super) fn open(
        folder: &str,
        container: &str,
        queue: &Queue,
    ) -> Result<Self, BoundaryError> {
        Self::locked(folder.into(), container, &queue.wait)
    }

    /// The work of [`Self::open`], waiting for the lock as long as `wait` lasts.
    fn locked(folder: PathBuf, container: &str, wait: &Wait) -> Result<Self, BoundaryError> {
        let meta = fs::symlink_metadata(&folder)
            .map_err(|_| BoundaryError::Refused("the grants folder cannot be read"))?;
        if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(BoundaryError::Refused(
                "the grants folder is not a plain folder",
            ));
        }
        let lock = lock(
            &folder.join(format!("container-{container}.lock")),
            STARTING,
            wait,
        )?;
        let path = folder.join(format!("container-{container}.grants"));
        let saved = match File::open(&path) {
            Ok(file) => {
                let text = text(file, RECORD_BYTES_MAX).map_err(|_| {
                    BoundaryError::Refused("the record of granted paths cannot be read")
                })?;
                grants::decode(&text).map_err(BoundaryError::Refused)?
            }
            Err(error) if error.kind() == ErrorKind::NotFound => grants::Record::default(),
            Err(_) => {
                return Err(BoundaryError::Refused(
                    "the record of granted paths cannot be read",
                ));
            }
        };
        Ok(Self {
            folder,
            container: container.to_owned(),
            path,
            saved,
            _lock: lock,
        })
    }

    /// Marks that this helper runs the agent, for as long as the mark is kept or until the helper
    /// is killed, after it looked whether another one does. Output: the mark, or the refusal.
    pub(super) fn begin(&self) -> Result<Run, BoundaryError> {
        let beside = self.runs(AT_ONCE);
        let mark = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(self.marks())
            .map_err(|_| BoundaryError::Refused("the grants folder cannot be written"))?;
        Ok(Run {
            folder: self.folder.clone(),
            container: self.container.clone(),
            mark,
            beside,
        })
    }

    fn marks(&self) -> PathBuf {
        mark_of(&self.folder, &self.container)
    }

    /// Whether a helper runs this agent now: its mark keeps the file from being opened alone.
    /// Input: how long to give one that ends right now.
    fn runs(&self, ends: Duration) -> bool {
        marked(&self.marks(), &Wait::lasting(ends))
    }

    /// Takes back every way recorded for the container, unless a helper still runs the agent, and
    /// keeps the ones that failed in the record, saying so in the helper's log. Inputs: the
    /// container SID, how long to give a helper that ends right now, and the queue. Output: Ok, or
    /// the refusal.
    fn close_ways(
        &mut self,
        container: &Words,
        ends: Duration,
        queue: &Queue,
    ) -> Result<(), BoundaryError> {
        if grants::passed(&self.saved.entries, &[]).is_empty() || self.runs(ends) {
            return Ok(());
        }
        let turn = queue.take()?;
        let left = close(
            &mut Walk::new(container, turn.leave()),
            &grants::passed(&self.saved.entries, &[]),
        );
        drop(turn);
        let granted = self
            .saved
            .entries
            .iter()
            .filter(|entry| entry.access != Access::Pass);
        let kept = granted.cloned().chain(left).collect();
        self.save(kept, self.saved.clearing.clone())
    }

    /// Takes back what the recorded profile granted and the plan does not, opens the ways, then
    /// applies the plan in its order, guarded paths first (DEC-193 D1). Beside another run of the
    /// agent it closes no way; the end of the last run does. Every folder on the way is looked at
    /// before anything changes, and only those not open to every packaged program count as ways. The
    /// record first lists both plans, so a launch interrupted at any step still knows every path to
    /// withdraw, and lists only the new one once every entry is in place, with what is on a drive that
    /// is not there. The shared lock and the turn are held for what agents share: the guarded paths, the
    /// ways, the other records and each root's own list, guarded paths first. They are never held while
    /// this launch goes through its folders, to take back or to hand a root's entry on, which it does
    /// one file at a time beside other launches ([`Files::alone`]). What it takes back there stands in the
    /// record from before the shared lock is given up ([`grants::Record::declares`]) until the lists are the new
    /// plan's: others that meanwhile look at a guarded path take entries of this agent that are missing for its
    /// own change. Where an earlier helper did not come to the end of a root, what is left there is taken back
    /// first if the plan gives less than it. Where it gives no less, what is left stays, also what nobody can
    /// take back for now, and what is gone comes again ([`grants::given_again`]). A root is marked in the record
    /// before its list changes and until all below it has its entry ([`grants::begun`]), and so is a
    /// guarded path; one whose guard ends is from before that until all below it follows
    /// ([`grants::ended`]). So a launch after a stop hands each of them on again. Every path is opened once
    /// for all that is done on its list ([`Spot`]), and once they are open the plan is made again: one
    /// that differs then is refused. A path with a file below it whose list is still to be changed stays
    /// marked, so the next launch tries again, and so does a guarded one that stands as it should and only lacks
    /// this container's entry while another program keeps a lock on it ([`acl::stands`]). A root behind a link in
    /// the project is refused. Inputs: the container SID, what makes the plan, that plan as it was made and the
    /// folders on the way, the project's folder, this run and the queue. Output: Ok, or the refusal or failed
    /// step, with the record kept for the next launch.
    pub(super) fn reconcile(
        mut self,
        container: &Words,
        plans: &dyn Fn() -> Result<Vec<Ace>, BoundaryError>,
        (aces, ways): (&[Ace], &[Ace]),
        project: Option<&str>,
        run: &Run,
        queue: &Queue,
    ) -> Result<(), BoundaryError> {
        let mut shared = Shared::open(&self.folder, queue)?;
        let mut walk = Walk::new(container, shared.turn.leave());
        let mut opening = Vec::new();
        for way in ways {
            if let Some(held) = walk.needs(&way.path)? {
                opening.push((way, held));
            }
        }
        let mut planned = aces.to_vec();
        planned.extend(opening.iter().map(|(way, _)| (*way).clone()));
        let before = self.saved.entries.clone();
        let (away, left): (Vec<_>, Vec<_>) = self
            .saved
            .clearing
            .iter()
            .cloned()
            .partition(|root| acl::away(&root.path));
        let less = left.iter().filter(|root| !grants::given_again(aces, root));
        let less: Vec<_> = less.cloned().collect();
        let ending = shared.guards(&before, &planned);
        let both = grants::ended(&grants::union(&before, &planned), &ending);
        self.save(both, self.saved.clearing.clone())?;
        let mut others = records::others(&self.folder, &self.path);
        let mut back = shared.withdraw_all(container, &before, &planned, &others);
        let taken_back = grants::taken_back(&before, &planned, &back.undone());
        let taken_back = grants::unguarded(taken_back, &planned, &back.ended);
        let granted = granting(aces);
        let mut guards = grants::shut(&before, aces);
        guards.retain(|guard| spot::present(guard.path, &granted));
        back.roots = grants::to_clear(&[&back.roots[..], &guards].concat(), &less);
        let mut clearing = grants::clearing(&grants::to_clear(&back.roots, &left));
        clearing.extend(away.iter().cloned());
        let guards = grants::to_clear(&guards, &left);
        self.save(grants::with_roots(&before, taken_back), clearing)?;
        if failing("saved") {
            std::process::exit(STOPPED_EXIT);
        }
        std::mem::take(&mut back.left).refusal()?;
        if !guards.is_empty() {
            shared.unnamed(container, &guards, &[], &others);
        }
        if !back.roots.is_empty() {
            drop(shared);
            super::held_up("walks");
            let through: Vec<&str> = back.roots.iter().map(|root| root.path).collect();
            let files = queue.files(self.saved.declares(&through))?;
            let mut limit = limit();
            let mut left = Tally::default();
            for walk in walks(&back.roots, &[]) {
                cleared(container, &walk, &files, &mut limit, &mut left);
            }
            left.refusal()?;
            if failing("walked") {
                std::process::exit(STOPPED_EXIT);
            }
            super::held_up("walked");
            shared = Shared::open(&self.folder, &queue.afterwards())?;
            walk = Walk::new(container, shared.turn.leave());
            others = records::others(&self.folder, &self.path);
            let mut left = Tally::default();
            for path in shared.unnamed(container, &back.roots, &[], &others) {
                left.add(1, &path, false);
            }
            left.refusal()?;
        }
        let open = if run.beside {
            grants::left_to_others(&before, &planned)
        } else {
            close(&mut walk, &grants::passed(&before, &planned))
        };
        for (way, held) in &opening {
            walk.open(&way.path, held)?;
        }
        if run.beside {
            keep_open(&mut walk, &open);
        }
        let mut opened = Vec::new();
        for ace in aces {
            let spot = if ace.access.cuts() {
                spot::guarded(&ace.path, &granted)?.spot()
            } else {
                Some(spot::at(&ace.path, project)?.granted()?)
            };
            let needs = spot
                .as_ref()
                .map(|spot| shared.needs(container, ace, spot, &others));
            opened.push((ace, needs.transpose()?.unwrap_or_default(), spot));
        }
        if plans()? != aces {
            return Err(CHANGED);
        }
        let mut handed = follow(&back.ended, &granting(&before))?;
        let mut giving = Vec::new();
        for (ace, needs, spot) in opened {
            let Some(spot) = spot else { continue };
            let path = ace.path.as_str();
            let ended = grants::has_ended(&before, path);
            let lacks = grants::unfinished(&before, path)
                || grants::lacks_below(&left, path)
                || grants::cleared_below(&back.roots, path);
            let follows = needs.change || ended || lacks;
            giving.push((ace, needs, handed.len(), follows && spot.folder()));
            handed.push(Below {
                root: Root {
                    path,
                    wrote: ace.access.writes_below(),
                },
                spot,
                whole: needs.others || ace.access.cuts() || ended,
                strict: ace.access.shuts(),
            });
        }
        let marked = giving.iter().filter(|(.., follows)| *follows);
        let marked: Vec<&str> = marked.map(|(ace, ..)| ace.path.as_str()).collect();
        self.save(grants::begun(&self.saved.entries, &marked), away.clone())?;
        let locked = shared.give_all(container, &giving, &handed, &others);
        let settled = shared.settle();
        let locked = locked?;
        settled?;
        drop(shared);
        let strict: Vec<&str> = giving
            .iter()
            .filter(|(ace, .., follows)| *follows && ace.access.shuts())
            .map(|(ace, ..)| ace.path.as_str())
            .collect();
        for (ace, _, at, follows) in giving.iter().rev() {
            if !follows && !strict.iter().any(|guard| within(&ace.path, guard)) {
                handed.remove(*at);
            }
        }
        let (mut lacking, mut behind) = (Vec::new(), Vec::new());
        if !handed.is_empty() {
            let through: Vec<&str> = handed.iter().map(|below| below.root.path).collect();
            let files = queue.files(self.saved.declares(&through))?;
            let kept = |held: &File| snapshot_of(&self.folder, held);
            for one in given::hand_on(container, &handed, &files, &kept, &mut limit())? {
                if aces.iter().any(|ace| same(&ace.path, one.path)) {
                    lacking.push(one.path);
                }
                if one.later.is_some() && back.ended.iter().any(|path| same(path, one.path)) {
                    behind.push(one.path);
                }
            }
        }
        lacking.extend(locked);
        planned.extend(open);
        let done = grants::union(&planned, &grants::undone(&before, &back.away));
        let done = grants::ended(&grants::begun(&done, &lacking), &behind);
        self.save(grants::with_roots(&before, done), away)?;
        assert!(self.saved.entries.len() >= aces.len() + opening.len());
        Ok(())
    }

    /// Takes back every recorded entry, a guarded path through its snapshot, and every entry that
    /// names the container below the folders it was granted, then deletes the container and, last, the
    /// record and the files beside it. This container's lock is held to the end, so a start of the same
    /// agent comes after it; the lock every agent shares is held only for the guarded paths and the
    /// ways, never while the folders are gone through. From before the first change until the end the
    /// files say that nobody runs the agent, by which others that end beside this release bring none of
    /// its entries back ([`Others`]); the record says which folders are gone through, for a start of the agent
    /// that comes after a release that was stopped. A guarded path that is done leaves the record at once, so it guards
    /// nothing for others, and the folders leave it when no saved list names the agent any more. One that
    /// fails or comes to no end is said in the helper's log and does not stop the rest. Inputs: the
    /// container SID, how long to give a helper that ends right now and the queue. Output: Ok, or
    /// `Running` with nothing changed while a helper runs the agent, or what is left, in the record for a
    /// retry.
    pub(super) fn release(
        mut self,
        container: &Words,
        ends: Duration,
        queue: &Queue,
    ) -> Result<(), BoundaryError> {
        if self.runs(ends) {
            return Err(BoundaryError::Running);
        }
        if let Err(error) = fs::remove_file(self.marks())
            && error.kind() != ErrorKind::NotFound
        {
            return Err(BoundaryError::Refused(
                "the grants folder cannot be written",
            ));
        }
        let grants::Record {
            entries: recorded,
            clearing: unfinished,
        } = self.saved.clone();
        let mut shared = Shared::open(&self.folder, queue)?;
        let roots = grants::to_clear(&grants::off(&recorded), &unfinished);
        let clearing = grants::clearing(&roots);
        let ending = grants::ended(&recorded, &shared.guards(&recorded, &[]));
        self.save(ending, clearing)?;
        let others = records::others(&self.folder, &self.path);
        let mut back = shared.withdraw_all(container, &recorded, &[], &others);
        let (away, unfinished): (Vec<_>, Vec<_>) = unfinished
            .into_iter()
            .partition(|root| acl::away(&root.path));
        back.roots = grants::to_clear(&back.roots, &unfinished);
        let mut walk = Walk::new(container, shared.turn.leave());
        let ways = close(&mut walk, &grants::passed(&recorded, &[]));
        let mut left = std::mem::take(&mut back.left);
        for root in &away {
            if !back.away.iter().any(|path| same(path, &root.path)) {
                left.add(1, &root.path, true);
            }
        }
        for way in &ways {
            left.add(1, &way.path, acl::away(&way.path));
        }
        let mut undone = back.undone();
        undone.extend(ways.iter().map(|way| way.path.as_str()));
        let mut behind = std::mem::take(&mut back.ended);
        let still = grants::unguarded(grants::undone(&recorded, &undone), &[], &behind);
        let clearing = grants::still_clearing(&back.roots, &[], &away);
        self.save(grants::with_roots(&recorded, still), clearing)?;
        drop(shared);
        let walked = back.walked();
        let through = walked.iter().map(|root| root.path);
        let through: Vec<&str> = through.chain(behind.iter().copied()).collect();
        let files = queue.files(self.saved.declares(&through))?;
        let mut limit = limit();
        let kept = |held: &File| snapshot_of(&self.folder, held);
        let mut done = Vec::new();
        for walk in back.walks() {
            done.extend(cleared(container, &walk, &files, &mut limit, &mut left));
        }
        let followed = follow(&behind, &granting(&recorded))
            .and_then(|below| given::hand_on(container, &below, &files, &kept, &mut limit));
        match followed {
            Ok(lacking) => {
                behind.clear();
                for one in lacking {
                    if let Some(later) = one.later {
                        left.add_once(&later);
                        behind.push(one.path);
                    }
                }
            }
            Err(why) => {
                for path in &behind {
                    say(format_args!(
                        "crazyagent-win-boundary: not all in {path} has its own access again ({why:?})"
                    ));
                }
                left.add_behind(behind[0], why);
            }
        }
        if !walked.is_empty() {
            let mut shared = Shared::open(&self.folder, &queue.afterwards())?;
            let others = records::others(&self.folder, &self.path);
            for path in shared.unnamed(container, &walked, &back.failed, &others) {
                left.add(1, &path, false);
                done.retain(|root| !within(&path, root));
            }
        }
        undone.retain(|path| !done.iter().any(|root| same(root, path)));
        let still = grants::unguarded(grants::undone(&recorded, &undone), &[], &behind);
        let clearing = grants::still_clearing(&back.roots, &done, &away);
        self.save(grants::with_roots(&recorded, still), clearing)?;
        left.answer()?;
        assert!(
            undone.is_empty() && behind.is_empty(),
            "what is left is told"
        );
        container::delete(&self.container)?;
        if let Err(error) = fs::remove_file(&self.path)
            && error.kind() != ErrorKind::NotFound
        {
            return Err(BoundaryError::Refused(
                "the record of granted paths cannot be removed",
            ));
        }
        let lock = self.lock_file();
        drop(self);
        let _ = fs::remove_file(lock);
        Ok(())
    }

    fn lock_file(&self) -> PathBuf {
        self.folder
            .join(format!("container-{}.lock", self.container))
    }

    /// Replaces the record in one step; what it holds already is not written again. Inputs: the entries and the
    /// roots that are being cleared.
    fn save(
        &mut self,
        entries: Vec<Ace>,
        clearing: Vec<grants::Clearing>,
    ) -> Result<(), BoundaryError> {
        let wanted = grants::Record { entries, clearing };
        if wanted == self.saved {
            return Ok(());
        }
        let text = grants::encode(&wanted).map_err(BoundaryError::Refused)?;
        if !replace(&self.path, "grants-new", &text) {
            return Err(BoundaryError::Refused(
                "the record of granted paths cannot be written",
            ));
        }
        self.saved = wanted;
        Ok(())
    }
}

/// One helper's run of an agent. While it lives, no other helper takes the agent's ways back.
/// `beside` says that another run of the same agent was there when this one began.
pub(super) struct Run {
    folder: PathBuf,
    container: String,
    mark: File,
    beside: bool,
}

impl Run {
    /// Ends the run and takes the agent's ways back, unless another helper still runs the agent. A
    /// failure is said in the helper's log and changes nothing for the agent, which has ended; the
    /// record keeps what is left for the next start. Inputs: the container SID and the queue.
    pub(super) fn end(self, container: &Words, queue: &Queue) {
        drop(self.mark);
        let closed = Record::locked(self.folder, &self.container, &queue.wait)
            .and_then(|mut record| record.close_ways(container, RUN_ENDS, queue));
        if let Err(error) = closed {
            say(format_args!(
                "crazyagent-win-boundary: the folders above this agent's files still let it pass; \
                 the next start takes that back ({error:?})"
            ));
        }
    }
}

/// Takes back the ways of every other agent whose helper was killed before it could. An agent that
/// runs or starts right now is passed over, and so is one whose record cannot be read; the next
/// start looks again. However many there are, it waits no longer in all than the queue does. Inputs:
/// the grants folder, the container that is about to start and the queue.
pub(super) fn sweep(folder: &str, own: &str, queue: &Queue) {
    let folder = Path::new(folder);
    let Ok(listing) = fs::read_dir(folder) else {
        return;
    };
    for item in records::records(listing) {
        let name = item.file_name();
        let Some(name) = recorded(&name).filter(|name| *name != own) else {
            continue;
        };
        let text = File::open(item.path()).and_then(|file| text(file, RECORD_BYTES_MAX));
        let record = text.ok().and_then(|text| grants::decode(&text).ok());
        if record.is_none_or(|record| grants::passed(&record.entries, &[]).is_empty()) {
            continue;
        }
        let _ = Record::locked(folder.to_owned(), name, &Wait::lasting(AT_ONCE))
            .and_then(|mut record| record.close_ways(&container::sid(name)?, AT_ONCE, queue));
    }
}

/// Releases every recorded container that no helper runs or starts an agent in right now. A helper that
/// was killed may still be ending, so the ones a helper keeps are asked about again for as long as that
/// takes, with nothing of theirs held meanwhile. Inputs: the grants folder and the queue. Output: the
/// containers that could not be released and why, each named in the log with its record kept, or the
/// refusal of the folder.
pub(super) fn release_left(
    folder: &Path,
    queue: &Queue,
) -> Result<Vec<(String, BoundaryError)>, BoundaryError> {
    let listing = fs::read_dir(folder)
        .map_err(|_| BoundaryError::Refused("the grants folder cannot be read"))?;
    let named =
        records::records(listing).filter_map(|item| recorded(&item.file_name()).map(str::to_owned));
    let mut names: Vec<String> = named.collect();
    let mut failed = Vec::new();
    Wait::lasting(KILLED_ENDS).answer(|| {
        names.retain(|name| match left_released(folder, name, queue) {
            Ok(()) => false,
            Err(BoundaryError::Running | BoundaryError::Refused(STARTING)) => true,
            Err(error) => {
                say(format_args!(
                    "crazyagent-win-boundary: {name} keeps the access of an agent that ended; it is \
                     taken back later ({error:?})"
                ));
                failed.push((name.clone(), error));
                false
            }
        });
        Ok::<_, BoundaryError>(names.is_empty().then_some(()))
    })?;
    Ok(failed)
}

fn left_released(folder: &Path, name: &str, queue: &Queue) -> Result<(), BoundaryError> {
    let record = Record::locked(folder.to_owned(), name, &Wait::lasting(AT_ONCE))?;
    record.release(&container::sid(name)?, AT_ONCE, queue)
}

/// Says in the helper's log that a path still lets the agent in. Inputs: the path and why.
fn kept(path: &str, error: &BoundaryError) {
    say(format_args!(
        "crazyagent-win-boundary: {path} still lets this agent in ({error:?})"
    ));
}

/// Closes ways, going on past one that fails. Inputs: the walk and the folders. Output: the ways
/// that are still open, each of which the helper's log names.
fn close(walk: &mut Walk, paths: &[&str]) -> Vec<Ace> {
    let mut left = Vec::new();
    for path in paths {
        let closed = if acl::away(path) {
            Err(BoundaryError::Refused(AWAY))
        } else {
            walk.close(path)
        };
        if let Err(error) = closed {
            say(format_args!(
                "crazyagent-win-boundary: {path} still lets an agent pass ({error:?})"
            ));
            left.push(Ace {
                path: (*path).to_owned(),
                access: Access::Pass,
            });
        }
    }
    assert!(left.len() <= paths.len());
    left
}

/// Opens again the ways of the runs beside this one, which taking back a grant on the same folder
/// may have closed. One that cannot be opened is named in the helper's log and stops nothing.
/// Inputs: the walk and the ways.
fn keep_open(walk: &mut Walk, ways: &[Ace]) {
    for Ace { path, .. } in ways {
        let opened = walk
            .needs(path)
            .and_then(|held| held.map_or(Ok(()), |held| walk.open(path, &held)));
        if let Err(error) = opened {
            say(format_args!(
                "crazyagent-win-boundary: another run of this agent may no longer pass {path} \
                 ({error:?})"
            ));
        }
    }
}

/// The folders whose guards ended, opened so that all below them can follow their lists. Inputs: the paths
/// and the roots around them. Output: the ones that are there, or the failed step.
fn follow<'a>(paths: &[&'a str], granted: &[&str]) -> Result<Vec<Below<'a>>, BoundaryError> {
    let mut below = Vec::new();
    for path in paths {
        let spot = spot::guarded(path, granted)?.spot();
        below.extend(spot.filter(Spot::folder).map(|spot| Below {
            root: Root { path, wrote: false },
            spot,
            whole: true,
            strict: false,
        }));
    }
    Ok(below)
}

/// Reads the shared record of guarded paths. Input: its file. Output: what it says, nothing of a missing one, or the
/// refusal.
fn guarded_paths(path: &Path) -> Result<Recorded, BoundaryError> {
    const UNREADABLE: &str = "the record of guarded paths cannot be read";
    match File::open(path) {
        Ok(file) => {
            let text = text(file, snapshot::RECORD_BYTES_MAX)
                .map_err(|_| BoundaryError::Refused(UNREADABLE))?;
            snapshot::decode(&text).map_err(BoundaryError::Refused)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Recorded::default()),
        Err(_) => Err(BoundaryError::Refused(UNREADABLE)),
    }
}

/// Says in the helper's log of each path an older build guarded that it stays as it is ([`snapshot::decode`]), but for
/// one that is gone or takes from the folder above. Input: the paths.
fn left_by_an_older_build(paths: &[String]) {
    let open = |path: &str| {
        let place = spot::looked_at(path)?.spot();
        place.map_or(Ok(true), |spot| Ok::<_, BoundaryError>(!spot.read(path)?.1))
    };
    for path in paths {
        if acl::away(path) || !open(path).unwrap_or(false) {
            let line = cuts::left_by_an_older_build(path);
            say(format_args!("crazyagent-win-boundary: {line}"));
        }
    }
}

/// The snapshot of an open file or folder, by the record as it is right now: a path is in it before a helper
/// writes its list. A path is the open one's when it leads to the same, by whatever name. Inputs: the grants
/// folder and the open one. Output: the snapshot, none when the record does not name it, or the failed step.
fn snapshot_of(folder: &Path, held: &File) -> Result<Option<Snapshot>, BoundaryError> {
    for saved in guarded_paths(&folder.join(SHARED_RECORD))?.snapshots {
        if acl::away(&saved.path) {
            continue;
        }
        let Some(spot) = spot::looked_at(&saved.path)?.spot() else {
            continue;
        };
        let is = spot.is(held);
        if is.map_err(|_| BoundaryError::Refused("a guarded path cannot be looked at"))? {
            return Ok(Some(saved));
        }
    }
    Ok(None)
}

/// The snapshots of guarded paths every container on the machine shares, read and written
/// under the shared lock, which a launch takes after its container's lock (DEC-193 D2).
struct Shared {
    path: PathBuf,
    snapshots: Snapshots,
    /// The paths whose lists this helper wrote since it saw to them last ([`Self::settle`]).
    written: Vec<String>,
    turn: Turn,
    _lock: File,
}

impl Shared {
    /// Takes the shared lock and this helper's [`Turn`], waiting for both no longer than the queue
    /// does, then reads the shared record; a missing record is empty, and one of an older build is once the log
    /// says what it named. Inputs: the grants folder and the queue. Output: the record, or the refusal.
    fn open(folder: &Path, queue: &Queue) -> Result<Self, BoundaryError> {
        let lock = lock(
            &folder.join(SHARED_LOCK),
            "another agent's launch is still setting access on guarded paths",
            &queue.wait,
        )?;
        let turn = queue.take()?;
        let path = folder.join(SHARED_RECORD);
        let Recorded { snapshots, older } = guarded_paths(&path)?;
        let shared = Self {
            path,
            snapshots: Snapshots::of(snapshots),
            written: Vec::new(),
            turn,
            _lock: lock,
        };
        if !older.is_empty() {
            left_by_an_older_build(&older);
            shared.save()?;
        }
        Ok(shared)
    }

    /// Has each path of a plan get the container's entries, guarded paths first, as [`Record::reconcile`] says.
    /// Inputs: the container SID, the plan, what follows it, in which each path's place is
    /// named, and the other records. Output: the guarded paths that another program keeps a lock on, or the refusal
    /// or failed step.
    fn give_all<'a>(
        &mut self,
        container: &Words,
        giving: &[(&'a Ace, Needs, usize, bool)],
        handed: &[Below<'_>],
        others: &Others,
    ) -> Result<Vec<&'a str>, BoundaryError> {
        let mut locked = Vec::new();
        for (ace, needs, at, _) in giving {
            let spot = &handed[*at].spot;
            if ace.access.cuts() {
                match self.cut(container, ace, spot, others) {
                    Ok(true) if !needs.change => return Err(CHANGED),
                    Ok(_) => {}
                    Err(BoundaryError::Locked(path))
                        if locked.len() < LOCKED_MAX && acl::stands(container, ace, spot)? =>
                    {
                        say(format_args!(
                            "crazyagent-win-boundary: this agent cannot read {path}: another program \
                             keeps a lock on it"
                        ));
                        locked.push(ace.path.as_str());
                    }
                    Err(error) => return Err(error),
                }
            } else if needs.change
                && self.give(container, ace, spot, others)?
                && needs.narrows_a_root(ace.access)
            {
                let line = narrowed(&ace.path);
                say(format_args!("crazyagent-win-boundary: {line}"));
            }
            if ace.access.writes_below() && failing("stopped") {
                std::process::exit(STOPPED_EXIT);
            }
        }
        Ok(locked)
    }

    /// What a planned role needs on its path, by the record as it is ([`acl::needs`]).
    fn needs(
        &self,
        container: &Words,
        ace: &Ace,
        spot: &Spot,
        others: &Others,
    ) -> Result<Needs, BoundaryError> {
        let sid = container.bytes();
        let gone = Gone {
            reaches: &others.leaving(&ace.path),
            agents: &others.agents(&sid),
            private: &[],
        };
        acl::needs(container, ace, spot, self.find(&ace.path), &gone)
    }

    /// Cuts one guarded path for a planned role, saving its snapshot before its list changes, so
    /// a launch stopped between the two still knows the original. What lies below follows later
    /// ([`given::hand_on`]). Output: whether the list was written.
    fn cut(
        &mut self,
        container: &Words,
        ace: &Ace,
        spot: &Spot,
        others: &Others,
    ) -> Result<bool, BoundaryError> {
        let saved = self.find(&ace.path).cloned();
        let (sid, leave) = (container.bytes(), self.turn.leave());
        let gone = Gone {
            reaches: &others.leaving(&ace.path),
            agents: &others.agents(&sid),
            private: &[],
        };
        let keep = |snapshot| self.keep(&ace.path, Some(snapshot));
        let wrote = acl::cut(container, ace, spot, &leave, saved.as_ref(), &gone, keep)?;
        self.written.push(ace.path.clone());
        Ok(wrote)
    }

    /// Gives one root its entries ([`acl::give`]), saving the snapshot of one that others guard first. Output:
    /// whether the list was written.
    fn give(
        &mut self,
        container: &Words,
        ace: &Ace,
        spot: &Spot,
        others: &Others,
    ) -> Result<bool, BoundaryError> {
        let saved = self.find(&ace.path).cloned();
        let (sid, leave) = (container.bytes(), self.turn.leave());
        let gone = Gone {
            reaches: &others.leaving(&ace.path),
            agents: &others.agents(&sid),
            private: &[],
        };
        let keep = |snapshot| self.keep(&ace.path, Some(snapshot));
        let wrote = acl::give(container, ace, spot, &leave, saved.as_ref(), &gone, keep)?;
        self.written.push(ace.path.clone());
        Ok(wrote)
    }

    /// Takes the container off the list of one path and nothing below it, saving the snapshot of one that is
    /// guarded first ([`acl::unnamed`]). Inputs: the container SID, the path by name and, when it is there,
    /// opened, whether the agent could write there and the other records. Output: whether the path may still
    /// name the container, and whether its snapshot may.
    fn take_off(
        &mut self,
        container: &Words,
        (path, spot): (&str, Option<&Spot>),
        wrote: bool,
        others: &Others,
    ) -> (Result<(), Stopped>, Result<(), BoundaryError>) {
        let sid = container.bytes();
        let gone = Gone {
            reaches: &others.reaches(path, &sid, wrote),
            agents: &others.agents(&sid),
            private: &[],
        };
        let without = match self.find(path) {
            Some(saved) => acl::unnamed(saved, spot, &gone),
            None => Ok((None, false)),
        };
        let settles = matches!(without, Ok((_, true)));
        let kept = without.and_then(|(without, _)| match without {
            Some(snapshot) => self.keep(path, Some(snapshot)),
            None => Ok(()),
        });
        let taken = spot.map_or(Ok(()), |spot| {
            spot.without(&self.turn.leave(), container, wrote)
        });
        if settles && taken.is_ok() && kept.is_ok() {
            self.written.push(path.to_owned());
        }
        (taken, kept)
    }

    /// Notes that the lists this helper wrote are on their paths: what each path had before is forgotten, and
    /// with it every container that was taken off.
    fn settle(&mut self) -> Result<(), BoundaryError> {
        let written = std::mem::take(&mut self.written);
        if self.snapshots.settle(&written) {
            return self.save();
        }
        Ok(())
    }

    /// The recorded paths a plan does not keep whose guard ends with this container's, or that other ones
    /// guard. Inputs: the record and the plan. Output: the paths, none on a drive that is not there.
    fn guards<'a>(&self, recorded: &'a [Ace], planned: &[Ace]) -> Vec<&'a str> {
        let mut guards = grants::guards(recorded, planned, |path| self.find(path).is_some());
        guards.retain(|path| !acl::away(path));
        guards
    }

    /// Takes the container off every recorded guarded path the plan does not keep, in the order of
    /// [`steps`], and looks right after that it is gone, going on past one that fails; below a folder
    /// the plan keeps, which passes its own entry on, only the path's own entries count. The roots are
    /// only named: taking an entry off one of them with all that is below it would have every other
    /// launch wait. Inputs: the container SID, the recorded entries, the plan and the other records.
    /// Output: what is left to do; of a release, which plans nothing, a path on a drive that is not
    /// there counts as left.
    fn withdraw_all<'a>(
        &mut self,
        container: &Words,
        recorded: &'a [Ace],
        planned: &[Ace],
        others: &Others,
    ) -> Back<'a> {
        let mut back = Back::default();
        let (away, here): (Vec<&str>, Vec<&str>) = grants::withdrawn(recorded, planned)
            .into_iter()
            .partition(|path| acl::away(path));
        if planned.is_empty() {
            for path in &away {
                kept(path, &BoundaryError::Refused(AWAY));
                back.left.add(1, path, true);
            }
        }
        back.away = away;
        let writes = recorded.iter().filter(|entry| entry.access.writes_below());
        let writes: Vec<&str> = writes.map(|entry| entry.path.as_str()).collect();
        let wrote_in = |path: &str| writes.iter().any(|root| within(path, root));
        let guards = self.guards(recorded, planned);
        let granted = granting(recorded);
        let root = |path: &&'a str| grants::taken_off(recorded, planned, path);
        let around: Vec<Root<'a>> = here.iter().filter_map(root).collect();
        let roots: Vec<&str> = around.iter().map(|root| root.path).collect();
        let wrote = |path: &str| writes.iter().any(|root| same(root, path));
        let through: Vec<_> = here
            .iter()
            .map(|path| match root(path) {
                Some(Root { wrote: false, .. }) => acl::granted(container, path, &granted),
                root => Ok(root.is_some()),
            })
            .collect();
        for step in steps(&roots, &guards) {
            let (path, done) = match step {
                Step::Folder(path) => {
                    let off = match spot::guarded(path, &granted).map(Place::spot) {
                        Ok(spot) => {
                            let at = (path, spot.as_ref());
                            let (taken, kept) = self.take_off(container, at, wrote(path), others);
                            let taken = taken.map_err(|why| why.to_string());
                            taken.and(kept.map_err(|error| error.to_string()))
                        }
                        Err(error) => Err(error.to_string()),
                    };
                    if let Err(why) = off {
                        say(format_args!(
                            "crazyagent-win-boundary: {path} may still name this agent ({why})"
                        ));
                    }
                    continue;
                }
                Step::Guard(path) => {
                    let sid = container.bytes();
                    let gone = Gone {
                        reaches: &others.reaches(path, &sid, wrote_in(path)),
                        agents: &others.agents(&sid),
                        private: &[],
                    };
                    let standing = others.standing(path);
                    let spot = spot::guarded(path, &granted).map(Place::spot);
                    let done = spot.and_then(|spot| {
                        let at = (path, spot.as_ref());
                        self.guard_back(container, at, planned, &gone, standing)
                    });
                    (path, done)
                }
            };
            match done {
                Ok(()) => back.ended.push(path),
                Err(error) => {
                    kept(path, &error);
                    back.left.add(1, path, false);
                    back.failed.push(path);
                }
            }
        }
        let named = self.unnamed(container, &around, &guards, others);
        let named = |path: &str| named.iter().any(|saved| within(saved, path));
        for (path, through) in here.into_iter().zip(through) {
            if back.failed.iter().any(|failed| same(failed, path)) {
                continue;
            }
            let wrote = wrote(path);
            match through {
                Ok(true) => back.roots.push(Root { path, wrote }),
                Ok(false) if named(path) => back.roots.push(Root { path, wrote }),
                Ok(false) => {}
                Err(error) => {
                    kept(path, &error);
                    back.left.add(1, path, false);
                    back.failed.push(path);
                }
            }
        }
        back
    }

    /// Takes the container off the paths in some roots that only other containers guard, and saves
    /// their snapshots without it, so the release of such a container does not take that for the
    /// owner's change ([`snapshot::without_container`]). It is done before the roots are gone through
    /// and again after that, since another launch may have cut a path meanwhile that still had what it
    /// inherited of this container. Inputs: the container SID, the roots, the paths left out and the
    /// other records. Output: the paths that may still name the container or whose snapshot may, each
    /// named in the helper's log, too.
    fn unnamed(
        &mut self,
        container: &Words,
        roots: &[Root<'_>],
        guards: &[&str],
        others: &Others,
    ) -> Vec<String> {
        let theirs = |path: &str| {
            roots.iter().any(|root| within(path, root.path))
                && !guards.iter().any(|guard| same(guard, path))
        };
        let saved = self
            .snapshots
            .all()
            .iter()
            .filter(|saved| theirs(&saved.path));
        let mut failed = Vec::new();
        for path in saved.map(|saved| saved.path.clone()).collect::<Vec<_>>() {
            let path = &path;
            let wrote = roots
                .iter()
                .any(|root| root.wrote && within(path, root.path));
            let granted: Vec<&str> = roots.iter().map(|root| root.path).collect();
            let (taken, kept) = match spot::guarded(path, &granted).map(Place::spot) {
                Ok(spot) => self.take_off(container, (path, spot.as_ref()), wrote, others),
                Err(error) => (Ok(()), Err(error)),
            };
            if let Err(why) = &taken {
                say(format_args!(
                    "crazyagent-win-boundary: {path} may still name this agent ({why})"
                ));
            }
            if let Err(error) = &kept {
                say(format_args!(
                    "crazyagent-win-boundary: the saved list of {path} may still name this agent \
                     ({error:?})"
                ));
            }
            if taken.is_err() || kept.is_err() {
                failed.push(path.clone());
            }
        }
        let written = self.written.clone();
        if let Err(error) = self.settle() {
            say(format_args!(
                "crazyagent-win-boundary: the saved lists of {written:?} may still name this agent ({error:?})"
            ));
            failed.extend(written);
        }
        failed
    }

    /// One guarded path of [`Self::withdraw_all`], by name and, when it is there, opened. Output: Ok once
    /// the path no longer names the container, or why it may.
    fn guard_back(
        &mut self,
        container: &Words,
        (path, spot): (&str, Option<&Spot>),
        planned: &[Ace],
        gone: &Gone<'_>,
        standing: Standing,
    ) -> Result<(), BoundaryError> {
        self.withdraw(container, (path, spot), gone, standing)?;
        let Some(spot) = spot else { return Ok(()) };
        if acl::stays(
            container,
            (path, spot),
            grants::granted_around(planned, path),
        )? {
            return Err(BoundaryError::Refused(STAYS));
        }
        Ok(())
    }

    /// Takes the container off one path, and then forgets what is kept for the path once no guard is left there. When
    /// the owner changed a guarded path's list, it says so on standard error, the helper's log.
    fn withdraw(
        &mut self,
        container: &Words,
        at: (&str, Option<&Spot>),
        gone: &Gone<'_>,
        standing: Standing,
    ) -> Result<(), BoundaryError> {
        let (path, _) = at;
        let saved = self.find(path).cloned();
        let leave = self.turn.leave();
        let keep = |snapshot| self.keep(path, Some(snapshot));
        let saved_now = saved.as_ref();
        let withdrawal = acl::withdraw(container, at, &leave, saved_now, gone, standing, keep)?;
        assert!(saved.is_some() || withdrawal.snapshot.is_none());
        if withdrawal.owner_changed {
            say(format_args!(
                "crazyagent-win-boundary: the access list of {path} changed while it was \
                 guarded; it stays as changed, without this agent's entries"
            ));
        }
        if saved.is_some() {
            self.keep(path, withdrawal.snapshot)?;
            self.written.push(path.to_owned());
        }
        Ok(())
    }

    fn find(&self, path: &str) -> Option<&Snapshot> {
        self.snapshots.find(path)
    }

    /// Puts what the shared record keeps for `path` in place, None removing it, and writes
    /// the record in one step when that changed it.
    fn keep(&mut self, path: &str, snapshot: Option<Snapshot>) -> Result<(), BoundaryError> {
        if self.snapshots.keep(path, snapshot) {
            return self.save();
        }
        Ok(())
    }

    fn save(&self) -> Result<(), BoundaryError> {
        let text = snapshot::encode(self.snapshots.all()).map_err(BoundaryError::Refused)?;
        if !replace(&self.path, "dacls-new", &text) {
            return Err(BoundaryError::Refused(
                "the record of guarded paths cannot be written",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// Several agents whose helpers were killed are found while another helper has the turn.
    #[test]
    fn many_killed_agents_make_a_start_wait_once() {
        let home = tempfile::tempdir().unwrap();
        fs::create_dir_all(home.path().join(r"AppData\Local")).unwrap();
        let grants = tempfile::tempdir().unwrap();
        let way = Ace {
            path: r"C:\crazyagent-no-such-folder\work".into(),
            access: Access::Pass,
        };
        let records = [0, 1, 2, 3].map(|agent| {
            let name = format!("container-crazyagent.test.swept.{agent}.grants");
            let path = grants.path().join(name);
            fs::write(&path, grants::encode(&vec![way.clone()].into()).unwrap()).unwrap();
            path
        });
        let left = || {
            records.each_ref().map(|path| {
                let text = fs::read_to_string(path).unwrap();
                grants::decode(&text).unwrap().entries.len()
            })
        };
        let queue = |time| Queue::below(home.path().to_owned(), time);
        let sweeps = |time| {
            let begun = Instant::now();
            let folder = grants.path().to_str().unwrap();
            sweep(folder, "crazyagent.test.swept.own", &queue(time));
            begun.elapsed()
        };

        let turn = queue(Duration::from_secs(60)).take().unwrap();
        let time = Duration::from_secs(1);
        let taken = sweeps(time);
        assert!(taken >= time && taken < time * 2, "{taken:?}");
        assert_eq!(left(), [1; 4]);
        drop(turn);
        sweeps(Duration::from_secs(60));
        assert_eq!(left(), [0; 4]);
    }

    /// The helper of an agent was killed and is not gone yet when the leftover runs are released.
    #[test]
    fn an_agent_whose_killed_helper_is_just_ending_is_released() {
        const NAME: &str = "crazyagent.test.ending";
        let home = tempfile::tempdir().unwrap();
        fs::create_dir_all(home.path().join(r"AppData\Local")).unwrap();
        let grants = tempfile::tempdir().unwrap();
        let granted = Ace {
            path: r"C:\crazyagent-no-such-folder\work".into(),
            access: Access::Modify,
        };
        let record = grants.path().join(format!("container-{NAME}.grants"));
        fs::write(&record, grants::encode(&vec![granted].into()).unwrap()).unwrap();
        let mark = mark_of(grants.path(), NAME);
        let held = File::create(&mark).unwrap();
        let left = || {
            let queue = Queue::below(home.path().to_owned(), Duration::from_secs(60));
            release_left(grants.path(), &queue).unwrap()
        };
        std::thread::scope(|scope| {
            let released = scope.spawn(left);
            let asked = grants.path().join(format!("container-{NAME}.lock"));
            let wait = Wait::lasting(Duration::from_secs(60));
            let begun = wait.answer(|| Ok::<_, ()>(asked.exists().then_some(())));
            assert_eq!(begun, Ok(Some(())));
            let once = lock(&asked, "busy", &wait).unwrap();
            assert!(record.exists(), "it runs");
            drop(held);
            drop(once);
            assert!(released.join().unwrap().is_empty());
        });
        assert!(!record.exists() && !mark.exists());

        fs::write(&record, grants::encode(&grants::Record::default()).unwrap()).unwrap();
        let _runs = File::create(&mark).unwrap();
        assert!(left().is_empty());
        assert!(record.exists(), "one that runs on keeps its access");
    }
}
