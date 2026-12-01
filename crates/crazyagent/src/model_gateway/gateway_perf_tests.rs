use super::*;
use crate::config::resolve_config;
use crate::perf_kit::{Row, SAMPLES, time};
use std::hint::black_box;

const NOW_MS: u64 = 1_000;

/// Whether this run times pools of `size` members: every size, or only the one
/// `PERF_GATEWAY_SIZE` names, so a flame can sample one size alone. Input: the size.
/// Output: true when it is timed.
fn timed(size: usize) -> bool {
    match std::env::var("PERF_GATEWAY_SIZE") {
        Ok(only) => only == size.to_string(),
        Err(_) => true,
    }
}

/// A config with one pool of `size` connections, each on its own account. Output: the
/// resolved config.
fn config(size: usize) -> EffectiveConfig {
    let accounts: Vec<String> = (0..size).map(|at| format!("\"account-{at}\"")).collect();
    let members: Vec<String> = (0..size).map(|at| format!("\"connection-{at}\"")).collect();
    let mut text = format!(
        "allowed_destinations = [\"sandbox-profile\"]\n[routing]\napproved_accounts = [{0}]\n[model_access]\naccounts = [{0}]\n",
        accounts.join(", ")
    );
    for at in 0..size {
        text.push_str(&format!(
            "[[model_access.connections]]\nid = \"connection-{at}\"\nprovider = \"provider-{at}\"\nharness = \"codex\"\nprotocol = \"native\"\naccount_ref = \"account-{at}\"\nendpoint = {{ kind = \"native\" }}\nmodel = {{ id = \"coding-model\", author = \"model-author\" }}\nauth = {{ method = \"native_managed\", profile_ref = \"auth-profile-{at}\" }}\n"
        ));
    }
    text.push_str(&format!(
        "[[model_access.pools]]\nid = \"worker-pool\"\nmembers = [{}]\nprojects = [\"project-a\"]\nroles = [\"worker\"]\nfallback_allowed = true\n",
        members.join(", ")
    ));
    let directory = tempfile::tempdir().unwrap();
    let global = directory.path().join("global.toml");
    std::fs::write(&global, text).unwrap();
    resolve_config(&global, &directory.path().join("project.toml")).unwrap()
}

/// A worker request on the pool's last account, after `previous`. Output: the request.
fn request(size: usize, id: &str, previous: Option<&str>) -> AttemptRequest {
    AttemptRequest {
        id: RequestId::new(id).unwrap(),
        task_id: TaskId::new("task-a").unwrap(),
        project_id: ProjectId::new("project-a").unwrap(),
        role: Role::Worker,
        pool_ref: CredentialRef::new("worker-pool").unwrap(),
        target_profile_ref: CredentialRef::new("sandbox-profile").unwrap(),
        route: RouteRequest {
            preferred_target: Some(CredentialRef::new("sandbox-profile").unwrap()),
            required_target: None,
            required_capabilities: vec!["coding".into()],
            account_ref: CredentialRef::new(format!("account-{}", size - 1)).unwrap(),
            budget_ref: CredentialRef::new("budget-a").unwrap(),
            resources: ResourceBudget::unit(),
        },
        previous_attempt: previous.map(|value| RequestId::new(value).unwrap()),
    }
}

/// An in-memory engine store with a ready reading for every connection of `config`.
/// Output: the store.
fn store(config: &EffectiveConfig) -> Connection {
    let mut database = Connection::open_in_memory().unwrap();
    initialize(&database).unwrap();
    let tx = database.transaction().unwrap();
    for (at, connection) in config
        .settings
        .model_access
        .as_ref()
        .unwrap()
        .connections
        .iter()
        .enumerate()
    {
        observe(
            &tx,
            config,
            &Observation {
                id: RequestId::new(format!("observation-{at}")).unwrap(),
                connection: connection.clone(),
                sequence: 1,
                observed_at_ms: 100,
                valid_until_ms: 50_000,
                kind: ObservationKind::Ready {
                    remaining: None,
                    capabilities: vec!["coding".into()],
                },
            },
        )
        .unwrap();
    }
    tx.commit().unwrap();
    database
}

/// A failed completion at `finished_at_ms`, or a success. Output: the completion.
fn completion(failure: Option<FailureKind>, finished_at_ms: u64) -> AttemptCompletion {
    AttemptCompletion {
        outcome: failure.map_or(AttemptOutcome::Succeeded, AttemptOutcome::Failed),
        effects: Effects::None,
        finished_at_ms,
        retry_at_ms: None,
    }
}

/// A row of this file. Inputs: the name and the batch. Output: the row.
fn row(name: &'static str, batch: usize) -> Row {
    Row {
        layer: 3,
        module: "app",
        name,
        batch,
    }
}

/// Times the attempt ledger over pools of 1 and 15 members on an in-memory store: a
/// begin on a ready account, a begin that fails over past a used-up account, a replayed
/// begin, and a begin then a failed or successful finish. Each step runs in its own
/// transaction, rolled back, so the store does not grow. The same file runs at the base
/// for the other side. Prints one PERF line per row and asserts no time.
#[test]
#[ignore = "timing row: run through scripts/perf/run.sh"]
fn attempt_p95_by_size() {
    for (size, begin_name, failed_name, succeeded_name) in [
        (
            1,
            "begin_attempt.members_1",
            "begin_finish_attempt.members_1.failed",
            "begin_finish_attempt.members_1.succeeded",
        ),
        (
            15,
            "begin_attempt.members_15",
            "begin_finish_attempt.members_15.failed",
            "begin_finish_attempt.members_15.succeeded",
        ),
    ] {
        if !timed(size) {
            continue;
        }
        let config = config(size);
        let database = store(&config);
        let ask = request(size, "attempt", None);
        let begin = || {
            let tx = database.unchecked_transaction().unwrap();
            let start = begin_attempt(&tx, &config, &config, black_box(&ask), NOW_MS).unwrap();
            assert!(!start.replayed);
            black_box(start);
        };
        time(&row(begin_name, 100), SAMPLES, begin);
        for (name, failure) in [
            (failed_name, Some(FailureKind::QuotaExhausted)),
            (succeeded_name, None),
        ] {
            let done = completion(failure, 2_000);
            time(&row(name, 100), SAMPLES, || {
                let tx = database.unchecked_transaction().unwrap();
                begin_attempt(&tx, &config, &config, black_box(&ask), NOW_MS).unwrap();
                finish_attempt(&tx, black_box(&ask.id), black_box(&done)).unwrap();
            });
        }
    }
    if !timed(15) {
        return;
    }
    let config = config(15);
    let database = store(&config);
    let prior = request(15, "prior", None);
    let tx = database.unchecked_transaction().unwrap();
    begin_attempt(&tx, &config, &config, &prior, NOW_MS).unwrap();
    finish_attempt(
        &tx,
        &prior.id,
        &completion(Some(FailureKind::QuotaExhausted), 1_500),
    )
    .unwrap();
    tx.commit().unwrap();
    let next = request(15, "next", Some("prior"));
    time(
        &row("begin_attempt.members_15.failover_1", 100),
        SAMPLES,
        || {
            let tx = database.unchecked_transaction().unwrap();
            let start = begin_attempt(&tx, &config, &config, black_box(&next), 2_000).unwrap();
            assert_eq!(start.attempt.reasons[0], "quota_failover");
            black_box(start);
        },
    );
    time(&row("begin_attempt.replayed", 100), SAMPLES, || {
        let tx = database.unchecked_transaction().unwrap();
        let start = begin_attempt(&tx, &config, &config, black_box(&prior), NOW_MS).unwrap();
        assert!(start.replayed);
        black_box(start);
    });
}
