//! The owner is asked one thing about unsaved files at a time.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Who is being asked. A second end of every editor, a quit or a restart, waits for the open
/// question about all of them and takes its answer.
#[derive(Default)]
pub(super) struct Asking {
    one: Mutex<()>,
    /// How many questions about every editor were answered, and the last answer.
    all: Mutex<(u64, bool)>,
    waiting: AtomicUsize,
}

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Asking {
    /// Whether every editor may close. Input: the question, which is not put when another
    /// like it was answered while this waited. It blocks.
    pub(super) fn all(&self, ask: impl FnOnce() -> bool) -> bool {
        let seen = held(&self.all).0;
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let _one = self.alone();
        self.waiting.fetch_sub(1, Ordering::SeqCst);
        let (answered, may) = *held(&self.all);
        if answered != seen {
            return may;
        }
        let may = ask();
        *held(&self.all) = (answered + 1, may);
        may
    }

    /// Waits until no question is open, and keeps any other from opening while held.
    pub(super) fn alone(&self) -> MutexGuard<'_, ()> {
        held(&self.one)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::thread;

    use super::*;

    /// Opens a question that stays open until it is answered through what this returns.
    fn open(asking: &Arc<Asking>) -> (mpsc::Sender<bool>, thread::JoinHandle<bool>) {
        let (answer, told) = mpsc::channel();
        let (asked, shown) = mpsc::channel();
        let asking = Arc::clone(asking);
        let first = thread::spawn(move || {
            asking.all(|| {
                asked.send(()).unwrap();
                told.recv().unwrap()
            })
        });
        shown.recv().unwrap();
        (answer, first)
    }

    #[test]
    fn a_second_end_while_the_question_is_open_takes_the_same_answer() {
        for said in [true, false] {
            let asking = Arc::new(Asking::default());
            let (answer, first) = open(&asking);
            let second = {
                let asking = Arc::clone(&asking);
                thread::spawn(move || asking.all(|| panic!("asked twice")))
            };
            while asking.waiting.load(Ordering::SeqCst) == 0 {
                thread::yield_now();
            }
            answer.send(said).unwrap();
            assert_eq!(first.join().unwrap(), said);
            assert_eq!(second.join().unwrap(), said);
            assert!(asking.all(|| true), "a later end asks anew");
            assert!(!asking.all(|| false));
        }
    }
}
