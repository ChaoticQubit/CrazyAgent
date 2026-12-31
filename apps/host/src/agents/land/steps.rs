#[cfg(test)]
use std::cell::{Cell, RefCell};
#[cfg(test)]
use std::collections::BTreeMap;
#[cfg(test)]
use std::time::Duration;
use std::time::Instant;

use landing::Verb;

#[cfg(test)]
type Act = Box<dyn FnMut(&str)>;

#[cfg(test)]
thread_local! {
    static ACT: RefCell<Option<Act>> = const { RefCell::new(None) };
    static RUNS: RefCell<Option<Vec<GitRun>>> = const { RefCell::new(None) };
    static MARKS: Cell<usize> = const { Cell::new(0) };
    static LATER: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    static LATE_CHECK: Cell<(usize, Duration)> = const { Cell::new((0, Duration::ZERO)) };
    static DONE: RefCell<Calls> = const { RefCell::new(Calls::new()) };
    static STOPPED: Cell<bool> = const { Cell::new(false) };
}

/// How often each kind of file work was done while other agents waited.
#[cfg(test)]
pub(crate) type Calls = BTreeMap<&'static str, usize>;

/// The moment a limit of file work is measured at.
#[cfg(not(test))]
pub(crate) fn now() -> Instant {
    Instant::now()
}

/// The moment a limit of file work is measured at, later by what [`later`] was given.
#[cfg(test)]
pub(crate) fn now() -> Instant {
    Instant::now() + LATER.get()
}

/// Has this thread go on as if a time had gone by. Input: the time.
#[cfg(test)]
pub(crate) fn later(by: Duration) {
    LATER.set(LATER.get() + by);
}

/// Marks this thread, while it lives, as one the calls of other agents wait for.
pub(crate) struct Mark(());

impl Mark {
    pub(crate) fn new() -> Self {
        #[cfg(test)]
        MARKS.set(MARKS.get() + 1);
        Self(())
    }
}

impl Drop for Mark {
    fn drop(&mut self) {
        #[cfg(test)]
        MARKS.set(MARKS.get() - 1);
    }
}

/// Counts one call of a kind of file work while this thread is marked. Input: the kind.
#[cfg(test)]
pub(crate) fn did(what: &'static str) {
    if MARKS.get() > 0 {
        DONE.with_borrow_mut(|done| *done.entry(what).or_default() += 1);
    }
}

/// Counts one call of a kind of file work while this thread is marked. Input: the kind.
#[cfg(not(test))]
pub(crate) fn did(_: &'static str) {}

/// The file work this thread did while `run` ran and the calls of other agents waited. Output:
/// what `run` gave and the count of each kind.
#[cfg(test)]
pub(crate) fn while_others_wait<T>(run: impl FnOnce() -> T) -> (T, Calls) {
    DONE.take();
    let done = kernel_storage::folder::seeing(did, run);
    (done, DONE.take())
}

#[cfg(test)]
pub(crate) use kernel_storage::folder::{Step, lacking};

/// Has every point a landing passes on this thread told to `act` while `run` runs.
#[cfg(test)]
pub(crate) fn acting<T>(act: impl FnMut(&str) + 'static, run: impl FnOnce() -> T) -> T {
    STOPPED.set(false);
    ACT.set(Some(Box::new(act)));
    let done = run();
    ACT.take();
    done
}

/// Ends the work of this thread as a host that stops does, with nothing cleaned up.
#[cfg(test)]
pub(crate) fn stops() -> ! {
    STOPPED.set(true);
    std::panic::resume_unwind(Box::new("stopped"))
}

/// Whether the work of this thread ended as [`stops`] has it end.
#[cfg(test)]
pub(crate) fn stopped() -> bool {
    STOPPED.get()
}

/// Whether the work of this thread ended with the host, which cleans nothing up.
#[cfg(not(test))]
pub(crate) fn stopped() -> bool {
    false
}

/// Names a point a landing passes. Input: the point.
#[cfg(test)]
pub(crate) fn at(point: &str) {
    let act = ACT.take();
    if let Some(mut act) = act {
        act(point);
        ACT.set(Some(act));
    }
}

/// Names a point a landing passes. Input: the point.
#[cfg(not(test))]
pub(crate) fn at(_: &str) {}

/// One git run: the kind of its verb, when it began and how long it took.
#[cfg(test)]
pub(crate) struct GitRun {
    pub(crate) kind: String,
    began: Instant,
    pub(crate) took: Duration,
}

/// Lists every git run this thread starts while `run` runs. Output: what `run` gave and
/// the runs in order.
#[cfg(test)]
pub(crate) fn listing_runs<T>(run: impl FnOnce() -> T) -> (T, Vec<GitRun>) {
    RUNS.set(Some(Vec::new()));
    let done = run();
    (done, RUNS.take().unwrap_or_default())
}

/// Notes that a git run begins. Input: its verb.
#[cfg(test)]
pub(crate) fn git_began(verb: &Verb) {
    did("git");
    let named = format!("{verb:?}");
    let kind = named.split([' ', '{', '(']).next().unwrap_or_default();
    RUNS.with_borrow_mut(|runs| {
        if let Some(runs) = runs {
            runs.push(GitRun {
                kind: kind.to_owned(),
                began: Instant::now(),
                took: Duration::ZERO,
            });
        }
    });
}

/// Notes that the last git run is over and its files are gone.
#[cfg(test)]
pub(crate) fn git_ended() {
    RUNS.with_borrow_mut(|runs| {
        if let Some(run) = runs.as_mut().and_then(|runs| runs.last_mut()) {
            run.took = run.began.elapsed();
        }
    });
}

/// Notes that a git run begins. Input: its verb.
#[cfg(not(test))]
pub(crate) fn git_began(_: &Verb) {}

/// Notes that the last git run is over and its files are gone.
#[cfg(not(test))]
pub(crate) fn git_ended() {}

/// Moves the test clock on at a later check of what a discard read. Inputs: which check from now,
/// counted from one, and by how much.
#[cfg(test)]
pub(crate) fn late_at_check(nth: usize, by: Duration) {
    LATE_CHECK.set((nth, by));
}

/// Marks a check that what a discard read still holds, before it is made.
#[cfg(test)]
pub(crate) fn checking() {
    let (left, by) = LATE_CHECK.get();
    LATE_CHECK.set((left.saturating_sub(1), by));
    if left == 1 {
        later(by);
    }
}

#[cfg(not(test))]
pub(crate) fn checking() {}
