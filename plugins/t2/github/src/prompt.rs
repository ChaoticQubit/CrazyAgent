//! The offer to publish a project that is not on GitHub yet, and the owner's answers to it.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::github::{Ended, PromptAnswer, Work};
use sdk::json::Json;

use crate::account::{Kernel, number, number_of, stored};
use crate::publish::{Publisher, flag, known, queue, queued, recorded, unqueued};
use crate::repos::{Phase, STALE, attempt_of, code_of};

/// How long a Not now keeps the offer away.
const SNOOZE_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// The projects that wait for a look or for the end of their snooze to be set.
const QUEUE_KEY: &str = "asking";

/// What is kept about the offer for one project.
struct Row {
    attempt: u64,
    /// Whether the latest look says to offer it.
    offer: bool,
    never: bool,
    /// Whether a Not now waits for the clock.
    snoozing: bool,
    until_ms: u64,
    phase: Phase,
}

fn key(project: &str) -> String {
    format!("ask/{project}")
}

impl Row {
    fn load(kernel: &dyn Kernel, project: &str) -> Result<Row, Refusal> {
        let value = stored(kernel, &key(project))?.unwrap_or_else(Json::null);
        Ok(Row {
            attempt: number_of(&value, "attempt"),
            offer: flag(&value, "offer"),
            never: flag(&value, "never"),
            snoozing: flag(&value, "snoozing"),
            until_ms: number_of(&value, "until_ms"),
            phase: Phase::of(&value),
        })
    }

    fn save(&self, kernel: &mut dyn Kernel, project: &str) -> Result<(), Refusal> {
        let value = Json::object([
            ("attempt", number(self.attempt)),
            ("offer", Json::bool(self.offer)),
            ("never", Json::bool(self.never)),
            ("snoozing", Json::bool(self.snoozing)),
            ("until_ms", number(self.until_ms)),
            ("phase", Json::text(self.phase.word())),
        ]);
        kernel.put(&key(project), value.write())
    }
}

/// Whether to offer publishing a project, as the latest look found. Inputs: the kernel and the
/// project. Output: false before a look, after an answer and once a publish is recorded.
pub(crate) fn prompt(kernel: &dyn Kernel, project: &str) -> Result<bool, Refusal> {
    known(project)?;
    let row = Row::load(kernel, project)?;
    Ok(row.offer && !row.never && !recorded(kernel, project)?)
}

/// Queues a look whether to offer it. Inputs: the kernel and the project. Output: nothing; a
/// look under way is left as it is, and a project never to be asked about gets none.
///
/// # Errors
///
/// `github_publish_project_invalid`, `github_publish_busy` or the kernel's refusal.
pub(crate) fn load(kernel: &mut dyn Kernel, project: &str) -> Result<(), Refusal> {
    known(project)?;
    let mut row = Row::load(kernel, project)?;
    if row.never || row.phase != Phase::Over || recorded(kernel, project)? {
        return Ok(());
    }
    queued(kernel, QUEUE_KEY, project)?;
    row.attempt = row.attempt.saturating_add(1);
    row.phase = Phase::Queued;
    row.save(kernel, project)?;
    kernel.changed()
}

/// Keeps the owner's answer. Not now asks again 7 days on; never stays whatever comes after
/// it. Inputs: the kernel, the project and the answer. Output: nothing.
///
/// # Errors
///
/// As [`load`].
pub(crate) fn answer(
    kernel: &mut dyn Kernel,
    project: &str,
    answer: PromptAnswer,
) -> Result<(), Refusal> {
    known(project)?;
    let mut row = Row::load(kernel, project)?;
    row.attempt = row.attempt.saturating_add(1);
    row.offer = false;
    row.phase = Phase::Over;
    match answer {
        PromptAnswer::Never => row.never = true,
        PromptAnswer::NotNow => {
            queued(kernel, QUEUE_KEY, project)?;
            row.snoozing = true;
        }
    }
    row.save(kernel, project)?;
    kernel.changed()
}

/// Whether a job id is one of this file's. Input: the id.
pub(crate) fn owns(id: &str) -> bool {
    id.starts_with("ask.")
}

/// Sets the end of each new snooze, and starts the look at the next project whose snooze is
/// over. One left running by a host that stopped is run again. Inputs: the kernel and the
/// clock. Output: the job, none while nothing waits.
pub(crate) fn take(kernel: &mut dyn Kernel, now_ms: u64) -> Result<Option<Work>, Refusal> {
    for project in queue(kernel, QUEUE_KEY)? {
        let mut row = Row::load(kernel, &project)?;
        if row.snoozing {
            row.snoozing = false;
            row.until_ms = now_ms.saturating_add(SNOOZE_MS);
        }
        let quiet = row.never || now_ms < row.until_ms;
        if row.phase == Phase::Over || quiet {
            row.offer = row.offer && !quiet;
            row.phase = Phase::Over;
            row.save(kernel, &project)?;
            unqueued(kernel, QUEUE_KEY, &project)?;
            continue;
        }
        row.phase = Phase::Running;
        row.save(kernel, &project)?;
        return Ok(Some(Work {
            job: format!("ask.{}", row.attempt),
            project: Some(project),
        }));
    }
    Ok(None)
}

fn running(kernel: &dyn Kernel, job: &str, project: &str) -> Result<Option<Row>, Refusal> {
    let row = Row::load(kernel, project)?;
    let same = Some(row.attempt) == attempt_of(job, "ask") && row.phase == Phase::Running;
    Ok(same.then_some(row))
}

/// Looks whether a project's repository names a remote. It writes nothing. Inputs: the kernel
/// and the job. Output: an ended job with an output when there is none.
pub(crate) fn run(kernel: &mut dyn Publisher, work: Work) -> Result<Ended, Refusal> {
    let project = work.project.clone().unwrap_or_default();
    known(&project)?;
    let looked = match running(kernel, &work.job, &project)? {
        None => Err(STALE.into()),
        Some(_) => kernel.inspect(&project, false).map_err(code_of),
    };
    let (code, output) = match looked {
        Ok(local) => {
            let offer = Json::bool(local.remote.is_none());
            (None, Json::object([("offer", offer)]).write())
        }
        Err(code) => (Some(code), Vec::new()),
    };
    Ok(Ended {
        job: work.job,
        project: work.project,
        code,
        output,
        ended_ms: 0,
    })
}

/// Records a look. A project that could not be looked at is not offered. Inputs: the kernel and
/// the ended job. Output: nothing, or the refusal.
pub(crate) fn finish(kernel: &mut dyn Kernel, ended: Ended) -> Result<(), Refusal> {
    let project = ended.project.unwrap_or_default();
    known(&project)?;
    let Some(mut row) = running(kernel, &ended.job, &project)? else {
        return Ok(());
    };
    row.phase = Phase::Over;
    row.offer = match ended.output.is_empty() {
        true => false,
        false => flag(&sdk::json::read(&ended.output)?, "offer"),
    };
    row.save(kernel, &project)?;
    unqueued(kernel, QUEUE_KEY, &project)?;
    kernel.changed()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{Fake, NOW_MS, PROJECT};

    /// Looks at the project at a time. Output: whether publishing it is offered.
    fn looked(fake: &mut Fake, now_ms: u64) -> bool {
        load(fake, PROJECT).unwrap();
        if let Some(work) = take(fake, now_ms).unwrap() {
            let ended = run(fake, work).unwrap();
            finish(fake, ended).unwrap();
        }
        assert!(take(fake, now_ms).unwrap().is_none());
        prompt(fake, PROJECT).unwrap()
    }

    #[test]
    fn a_project_with_no_remote_and_no_publish_is_offered() {
        let mut fake = Fake::new();
        assert!(!prompt(&fake, PROJECT).unwrap(), "before a look");
        assert!(looked(&mut fake, NOW_MS));
        fake.local.remote = Some("https://github.com/octo/shop.git".into());
        assert!(!looked(&mut fake, NOW_MS));
        fake.local.remote = None;
        assert!(looked(&mut fake, NOW_MS));
        fake.start_publish();
        assert!(!prompt(&fake, PROJECT).unwrap(), "a publish is recorded");
        load(&mut fake, PROJECT).unwrap();
        assert!(take(&mut fake, NOW_MS).unwrap().is_none());
        assert!(prompt(&fake, "a/b").is_err());
    }

    #[test]
    fn not_now_asks_again_after_seven_days_and_never_stays() {
        let mut fake = Fake::new();
        assert!(looked(&mut fake, NOW_MS));
        answer(&mut fake, PROJECT, PromptAnswer::NotNow).unwrap();
        assert!(
            !prompt(&fake, PROJECT).unwrap(),
            "before the clock is known"
        );
        assert!(take(&mut fake, NOW_MS).unwrap().is_none());
        let days = 24 * 60 * 60 * 1000;
        assert!(!looked(&mut fake, NOW_MS + 7 * days - 1));
        assert!(looked(&mut fake, NOW_MS + 7 * days));
        answer(&mut fake, PROJECT, PromptAnswer::Never).unwrap();
        answer(&mut fake, PROJECT, PromptAnswer::NotNow).unwrap();
        assert!(!looked(&mut fake, NOW_MS + 100 * days));
    }

    #[test]
    fn an_answer_given_during_a_look_is_not_undone_by_it() {
        let mut fake = Fake::new();
        load(&mut fake, PROJECT).unwrap();
        let work = take(&mut fake, NOW_MS).unwrap().expect("a look");
        let ended = run(&mut fake, work).unwrap();
        answer(&mut fake, PROJECT, PromptAnswer::NotNow).unwrap();
        finish(&mut fake, ended).unwrap();
        assert!(!prompt(&fake, PROJECT).unwrap());
        take(&mut fake, NOW_MS).unwrap();
        assert!(!looked(&mut fake, NOW_MS + 1));
    }

    #[test]
    fn a_look_left_by_a_stopped_host_runs_again() {
        let mut fake = Fake::new();
        load(&mut fake, PROJECT).unwrap();
        take(&mut fake, NOW_MS).unwrap().expect("a look");
        let again = take(&mut fake, NOW_MS).unwrap().expect("it again");
        let ended = run(&mut fake, again).unwrap();
        finish(&mut fake, ended).unwrap();
        assert!(prompt(&fake, PROJECT).unwrap());
    }
}
