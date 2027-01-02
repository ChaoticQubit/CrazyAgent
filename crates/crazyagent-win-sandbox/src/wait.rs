use std::time::{Duration, Instant};

const PAUSE: Duration = Duration::from_millis(20);

/// How long one call waits for a program that holds a lock on a file to answer that it gives it back, where Windows
/// itself waits without end, and a walk for the next of the files that programs are deleting.
pub const ANSWER_WAIT: Duration = Duration::from_millis(500);

/// How long one start or end of an agent waits for others in all. The time runs from the moment
/// this is made, so every lock taken with the same wait shares it.
#[derive(Debug, Clone, Copy)]
pub struct Wait {
    until: Instant,
}

impl Wait {
    pub fn lasting(time: Duration) -> Self {
        Self {
            until: Instant::now() + time,
        }
    }

    /// Asks until there is an answer or the time is over, and at least once, also when the time
    /// was over before. Input: the question, which gives none while something is in its way.
    /// Output: the answer, none when the time ran out, or the first error.
    pub fn answer<T, E>(
        &self,
        mut ask: impl FnMut() -> Result<Option<T>, E>,
    ) -> Result<Option<T>, E> {
        loop {
            if let Some(answer) = ask()? {
                return Ok(Some(answer));
            }
            let left = self.until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            std::thread::sleep(PAUSE.min(left));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_locks_that_stay_busy_share_one_time() {
        let time = Duration::from_millis(200);
        let begun = Instant::now();
        let wait = Wait::lasting(time);
        let mut asked = [0; 20];
        for asked in &mut asked {
            let got = wait.answer(|| {
                *asked += 1;
                Ok::<Option<()>, ()>(None)
            });
            assert_eq!(got, Ok(None));
        }
        let taken = begun.elapsed();
        assert!(taken >= time && taken < time * 5, "{taken:?}");
        assert!(asked[0] > 1, "the first one waited");
        assert_eq!(asked[1..], [1; 19], "the others are asked once");
    }

    #[test]
    fn an_answer_or_an_error_ends_the_wait_at_once() {
        let wait = Wait::lasting(Duration::from_secs(600));
        let mut busy = 2;
        let got = wait.answer(|| {
            if busy == 0 {
                return Ok::<_, ()>(Some(7));
            }
            busy -= 1;
            Ok(None)
        });
        assert_eq!(got, Ok(Some(7)));
        assert_eq!(wait.answer(|| Err::<Option<()>, _>(5)), Err(5));
    }
}
