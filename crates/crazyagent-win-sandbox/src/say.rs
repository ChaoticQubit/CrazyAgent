use std::collections::VecDeque;
use std::fmt::Display;
use std::io::Write;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

/// The longest the helper waits for its lines before it ends.
const LONGEST: Duration = Duration::from_secs(5);
/// The most lines that wait for an output nobody reads; later ones are dropped.
const WAITING: usize = 4096;

/// Writes one line to the error output, whole and after the earlier ones, without waiting for it. An
/// output that is closed or full never fails or holds up the caller. Input: the line.
pub fn say(line: impl Display) {
    static OUTPUT: OnceLock<()> = OnceLock::new();
    OUTPUT.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("error-output".into())
            .spawn(|| said().write(&mut std::io::stderr()));
    });
    said().add(format!("{line}\n"));
}

/// Has a panic say its words the same way, and waits for them a limited time.
pub fn panics() {
    std::panic::set_hook(Box::new(|panic| {
        say(panic);
        said().written(LONGEST);
    }));
}

/// Ends this process once every line is written, or after 5 seconds when the output takes no more.
/// Input: the exit code.
pub fn leave(code: i32) -> ! {
    said().written(LONGEST);
    std::process::exit(code)
}

fn said() -> &'static Lines {
    static LINES: OnceLock<Lines> = OnceLock::new();
    LINES.get_or_init(Lines::default)
}

/// Lines on their way to an output that one thread writes.
#[derive(Default)]
struct Lines {
    waiting: Mutex<VecDeque<Arc<str>>>,
    changed: Condvar,
}

impl Lines {
    fn locked(&self) -> MutexGuard<'_, VecDeque<Arc<str>>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&self, line: String) {
        let mut waiting = self.locked();
        if waiting.len() < WAITING {
            waiting.push_back(line.into());
            self.changed.notify_all();
        }
    }

    /// Writes every line, one call for each, and goes on after a line the output refuses. A line
    /// counts as waiting until it is written. Input: the output.
    fn write(&self, output: &mut impl Write) -> ! {
        let mut waiting = self.locked();
        loop {
            let Some(line) = waiting.front().cloned() else {
                waiting = self
                    .changed
                    .wait(waiting)
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            drop(waiting);
            let _ = output.write_all(line.as_bytes());
            let _ = output.flush();
            waiting = self.locked();
            waiting.pop_front();
            self.changed.notify_all();
        }
    }

    /// Waits until no line waits any more, at most this long. Output: whether that is so.
    fn written(&self, longest: Duration) -> bool {
        let waiting = self.locked();
        let (waiting, _) = self
            .changed
            .wait_timeout_while(waiting, longest, |waiting| !waiting.is_empty())
            .unwrap_or_else(PoisonError::into_inner);
        waiting.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error, ErrorKind, Read, Result, pipe};

    fn lines(mut output: impl Write + Send + 'static) -> &'static Lines {
        let lines: &Lines = Box::leak(Box::default());
        std::thread::spawn(move || lines.write(&mut output));
        lines
    }

    #[test]
    fn lines_of_many_threads_arrive_whole_and_each_threads_in_order() {
        let (mut reader, output) = pipe().unwrap();
        let read = std::thread::spawn(move || {
            let (mut all, mut some) = (Vec::new(), [0; 4096]);
            while all.iter().filter(|byte| **byte == b'\n').count() < 800 {
                let length = reader.read(&mut some).unwrap();
                all.extend_from_slice(&some[..length]);
            }
            String::from_utf8(all).unwrap()
        });
        let lines = lines(output);
        std::thread::scope(|scope| {
            for thread in 0..8 {
                scope.spawn(move || {
                    for count in 0..100 {
                        lines.add(format!("{thread} {count} {}\n", "x".repeat(300)));
                    }
                });
            }
        });
        assert!(lines.written(LONGEST));
        let all = read.join().unwrap();
        for thread in 0..8 {
            let own = all
                .lines()
                .filter(|line| line.starts_with(&format!("{thread} ")));
            let wanted = (0..100).map(|count| format!("{thread} {count} {}", "x".repeat(300)));
            assert!(own.eq(wanted));
        }
    }

    /// An output that refuses its first line.
    struct Refuses(bool, std::sync::mpsc::Sender<Vec<u8>>);

    impl Write for Refuses {
        fn write(&mut self, line: &[u8]) -> Result<usize> {
            if std::mem::take(&mut self.0) {
                return Err(Error::from(ErrorKind::BrokenPipe));
            }
            self.1.send(line.to_vec()).unwrap();
            Ok(line.len())
        }

        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_refused_line_stops_no_later_one() {
        let (sent, got) = std::sync::mpsc::channel();
        let lines = lines(Refuses(true, sent));
        lines.add("lost\n".into());
        lines.add("kept\n".into());
        assert!(lines.written(LONGEST));
        assert_eq!(got.recv().unwrap(), b"kept\n");
    }

    #[test]
    fn an_output_that_takes_nothing_holds_up_nobody_and_keeps_a_limited_number_of_lines() {
        let (_unread, output) = pipe().unwrap();
        let lines = lines(output);
        for _ in 0..WAITING + 10 {
            lines.add("x".repeat(1024));
        }
        assert!(!lines.written(Duration::from_millis(100)));
        assert!(lines.locked().len() <= WAITING);
    }
}
