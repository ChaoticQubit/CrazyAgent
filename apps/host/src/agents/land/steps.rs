#[cfg(test)]
use std::cell::{Cell, RefCell};
#[cfg(test)]
use std::time::{Duration, Instant};

use landing::Verb;

#[cfg(test)]
type Act = Box<dyn FnMut(&str)>;

#[cfg(test)]
thread_local! {
    static ACT: RefCell<Option<Act>> = const { RefCell::new(None) };
    static LACKS: Cell<&'static [Step]> = const { Cell::new(&[]) };
    static RUNS: RefCell<Option<Vec<GitRun>>> = const { RefCell::new(None) };
}

/// What a disk can do in one step.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// Rename a file and refuse to replace another.
    RenameNew,
    /// Give a file a second name.
    Link,
}

/// Has this thread's disk lack steps while `run` runs. Inputs: the steps and what runs.
#[cfg(test)]
pub(crate) fn lacking<T>(steps: &'static [Step], run: impl FnOnce() -> T) -> T {
    LACKS.set(steps);
    let done = run();
    LACKS.set(&[]);
    done
}

/// Whether the disk is told to lack a step.
#[cfg(test)]
pub(crate) fn lacks(step: Step) -> bool {
    LACKS.get().contains(&step)
}

/// Whether the disk is told to lack a step.
#[cfg(not(test))]
pub(crate) fn lacks(_: Step) -> bool {
    false
}

/// Has every point a landing passes on this thread told to `act` while `run` runs.
#[cfg(test)]
pub(crate) fn acting<T>(act: impl FnMut(&str) + 'static, run: impl FnOnce() -> T) -> T {
    ACT.set(Some(Box::new(act)));
    let done = run();
    ACT.take();
    done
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
