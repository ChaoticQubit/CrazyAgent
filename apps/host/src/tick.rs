use crate::gateway::bundled_grants;
use crate::prune::{self, TICK_EVERY};
use crate::serving::Serving;
use crate::switches::HostSwitches;
use crate::workflow_host;
use kernel_storage::StorageError;
use kernel_storage::state_log::Clock;
use rusqlite::Connection;
use sdk::Refusal;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::task::JoinSet;

#[cfg(test)]
mod tests;

/// How often the host tick runs its jobs.
pub const EVERY: Duration = TICK_EVERY;

/// The code a tick reports for a job that panicked.
const PANICKED: &str = "host_tick_job_panicked";

/// One unit of periodic host work: a name for its failure line and a body that runs on a
/// blocking task of its own.
#[derive(Clone)]
pub struct Job {
    name: &'static str,
    body: Arc<dyn Fn() -> Result<(), StorageError> + Send + Sync>,
}

impl Job {
    /// A job. Inputs: its name and its body. Output: the job.
    ///
    /// # Panics
    ///
    /// When the name is empty.
    pub fn new(
        name: &'static str,
        body: impl Fn() -> Result<(), StorageError> + Send + Sync + 'static,
    ) -> Self {
        assert!(!name.is_empty(), "a tick job has a name");
        Self {
            name,
            body: Arc::new(body),
        }
    }

    /// The job's name. Output: it.
    pub fn name(&self) -> &'static str {
        self.name
    }
}

/// The periodic prune as a job: each run is one [`prune::tick`] of the store's writer under
/// the bundled plugins' grants and subscriptions. Input: the store's writer. Output: the job.
pub fn prune_job(writer: Connection) -> Job {
    let writer = Mutex::new(writer);
    Job::new("prune", move || {
        let mut db = writer.lock().unwrap_or_else(PoisonError::into_inner);
        prune::tick(
            &mut db,
            Clock::System.now_ms(),
            bundled_grants(),
            prune::bundled_held(),
        )
        .map(|_| ())
    })
}

/// The resume of workflow runs as a job: each run sends what pending runs owe. Inputs: a
/// writer of the store, the switches and the serving flag. Output: the job.
pub fn resume_job(writer: Connection, switches: HostSwitches, serving: Arc<Serving>) -> Job {
    let writer = Mutex::new(writer);
    Job::new("workflow-resume", move || {
        let mut db = writer.lock().unwrap_or_else(PoisonError::into_inner);
        workflow_host::resume(&mut db, &switches, &serving)
            .map(|_| ())
            .map_err(|refusal| match refusal {
                Refusal::Rejected { code } | Refusal::Failed { code } => StorageError(code),
                _ => StorageError("workflow_resume_refused".to_owned()),
            })
    })
}

/// The jobs one tick runs, in the order they are started.
pub struct Tick {
    jobs: Vec<Job>,
}

impl Tick {
    /// A tick over its jobs, the periodic prune first. Input: the prune job. Output: the tick.
    pub fn new(prune: Job) -> Self {
        assert_eq!(prune.name(), "prune", "the periodic prune is the first job");
        Self { jobs: vec![prune] }
    }

    /// Adds a job after those already held. Input: the job. Output: the tick.
    ///
    /// # Panics
    ///
    /// When a job of the same name is already held.
    #[must_use]
    pub fn with(mut self, job: Job) -> Self {
        assert!(
            self.jobs.iter().all(|held| held.name != job.name),
            "a tick job name is held once"
        );
        self.jobs.push(job);
        self
    }

    /// The names of the jobs, in start order. Output: them.
    pub fn names(&self) -> Vec<&'static str> {
        self.jobs.iter().map(Job::name).collect()
    }

    /// Runs every job once, each on a blocking task of its own, and returns when all have
    /// ended. A failed or panicked job is reported and never stops the others. Input: the
    /// sink of each failure as (job name, code). Output: none.
    pub async fn once(&self, mut report: impl FnMut(&'static str, &str)) {
        let mut running: JoinSet<(&'static str, Result<(), StorageError>)> = JoinSet::new();
        for job in &self.jobs {
            let job = job.clone();
            running.spawn_blocking(move || (job.name, (job.body)()));
        }
        while let Some(ended) = running.join_next().await {
            match ended {
                Ok((_, Ok(()))) => {}
                Ok((name, Err(error))) => report(name, &error.0),
                Err(_) => report("tick", PANICKED),
            }
        }
    }

    /// Runs the jobs now and again after each wait that says to go on. Jobs of one round
    /// never overlap the next round. Inputs: the wait (true to run again, false to end) and
    /// the sink of each failure. Output: none.
    pub async fn run<W, F>(&self, mut wait: W, mut report: impl FnMut(&'static str, &str))
    where
        W: FnMut() -> F,
        F: Future<Output = bool>,
    {
        loop {
            self.once(&mut report).await;
            if !wait().await {
                return;
            }
        }
    }

    /// Runs the jobs now and every [`EVERY`] until the host stops, each failure printed as
    /// one `host_tick_failed` line. Input: the flag. Output: none.
    pub async fn serve(&self, serving: Arc<Serving>) {
        self.run(
            || {
                let serving = Arc::clone(&serving);
                async move {
                    tokio::task::spawn_blocking(move || serving.wait(EVERY))
                        .await
                        .unwrap_or(false)
                }
            },
            |name, code| eprintln!("host_tick_failed {name} {code}"),
        )
        .await;
    }
}
