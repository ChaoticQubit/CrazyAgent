use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

type Job = Box<dyn FnOnce() + Send>;

/// Work that goes on after the call that gave it has answered, one piece after the other on a
/// thread of its own, which is there only while there is work. Work still waiting when this is
/// dropped is not done.
#[derive(Clone, Default)]
pub(crate) struct Later {
    line: Arc<(Mutex<Line>, Condvar)>,
}

#[derive(Default)]
struct Line {
    waiting: VecDeque<Job>,
    at_work: bool,
}

impl Later {
    /// Puts a piece of work at the end of the line and never waits for it. Input: the work.
    pub(crate) fn add(&self, job: impl FnOnce() + Send + 'static) {
        let mut line = self.line();
        line.waiting.push_back(Box::new(job));
        if line.at_work {
            return;
        }
        line.at_work = true;
        drop(line);
        let works = self.clone();
        let started = std::thread::Builder::new()
            .name("exec-release".into())
            .spawn(move || works.work());
        if let Err(error) = started {
            eprintln!("exec_release_thread_not_started kind={:?}", error.kind());
            self.forget();
        }
    }

    /// Waits until no work is left. Input: the longest wait. Output: whether none is.
    pub(crate) fn idle(&self, longest: Duration) -> bool {
        let (line, left) = self
            .line
            .1
            .wait_timeout_while(self.line(), longest, |line| line.at_work)
            .unwrap_or_else(PoisonError::into_inner);
        assert!(line.at_work || line.waiting.is_empty());
        drop(line);
        !left.timed_out()
    }

    /// Drops all work that has not begun. Output: how much that was.
    pub(crate) fn stop(&self) -> usize {
        let waiting = std::mem::take(&mut self.line().waiting);
        waiting.len()
    }

    fn work(&self) {
        loop {
            let mut line = self.line();
            let Some(job) = line.waiting.pop_front() else {
                line.at_work = false;
                drop(line);
                self.line.1.notify_all();
                return;
            };
            drop(line);
            if catch_unwind(AssertUnwindSafe(job)).is_err() {
                eprintln!("exec_release_stopped cause=panic");
            }
        }
    }

    fn forget(&self) {
        let mut line = self.line();
        line.waiting.clear();
        line.at_work = false;
        drop(line);
        self.line.1.notify_all();
    }

    fn line(&self) -> MutexGuard<'_, Line> {
        self.line.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    const LONG: Duration = Duration::from_secs(60);

    /// Work that waits holds up neither the one who gives it nor the one who gives more; each
    /// piece is done in its turn, and one that panics stops none after it.
    #[test]
    fn work_goes_on_in_its_turn_after_the_call_has_answered() {
        let later = Later::default();
        assert!(later.idle(Duration::ZERO), "nothing was given");
        let (go, wait) = mpsc::channel::<()>();
        let (did, done) = mpsc::channel();
        let first = did.clone();
        later.add(move || {
            wait.recv_timeout(LONG).expect("let on");
            first.send(1).expect("heard");
        });
        later.add(|| panic!("a piece of work that fails"));
        later.add(move || did.send(3).expect("heard"));
        assert!(!later.idle(Duration::ZERO));
        assert_eq!(done.try_recv(), Err(mpsc::TryRecvError::Empty));
        go.send(()).expect("it waits");
        assert!(later.idle(LONG));
        assert_eq!(done.iter().collect::<Vec<_>>(), [1, 3]);

        let (again, heard) = mpsc::channel();
        later.add(move || again.send(()).expect("heard"));
        assert!(heard.recv_timeout(LONG).is_ok(), "a later piece is done");
    }

    /// Work that has not begun is dropped by a stop, and what is under way ends by itself.
    #[test]
    fn a_stop_drops_what_has_not_begun() {
        let later = Later::default();
        let (began, begun) = mpsc::channel();
        let (go, wait) = mpsc::channel::<()>();
        later.add(move || {
            began.send(()).expect("heard");
            wait.recv_timeout(LONG).expect("let on");
        });
        begun.recv_timeout(LONG).expect("under way");
        later.add(|| panic!("it never begins"));
        later.add(|| panic!("it never begins"));
        assert_eq!(later.stop(), 2);
        go.send(()).expect("it waits");
        assert!(later.idle(LONG));
    }
}
