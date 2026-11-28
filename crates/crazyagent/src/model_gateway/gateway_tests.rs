use super::{
    reference_begin_attempt_for, reference_connection_state, reference_finish_attempt_inner,
};
use crate::config::resolve_config;
use crate::model_gateway::*;
use crazyagent_plugin_model_access::gateway::{
    BOUNDED_QUOTA_UNKNOWN, GatewayFailure, INITIAL_READINESS_UNKNOWN,
};

const NOW_MS: u64 = 1_000;
const FINISHED_MS: u64 = 1_500;

/// A catalog of `size` connections in one pool, each on its own account, connection
/// `other_model` on another model, with fallback and the quota policy as given.
/// Output: the resolved config.
fn config(
    size: usize,
    other_model: Option<usize>,
    fallback: bool,
    policy: &str,
) -> EffectiveConfig {
    let accounts: Vec<String> = (0..size).map(|at| format!("\"account-{at}\"")).collect();
    let members: Vec<String> = (0..size).map(|at| format!("\"connection-{at}\"")).collect();
    let mut text = format!(
        "allowed_destinations = [\"sandbox-profile\"]\n[routing]\napproved_accounts = [{0}]\nfallback_allowed = {fallback}\n[model_access]\naccounts = [{0}]\n",
        accounts.join(", ")
    );
    for at in 0..size {
        let model = if other_model == Some(at) {
            "other-model"
        } else {
            "coding-model"
        };
        text.push_str(&format!(
            "[[model_access.connections]]\nid = \"connection-{at}\"\nprovider = \"provider-{at}\"\nharness = \"codex\"\nprotocol = \"native\"\naccount_ref = \"account-{at}\"\nendpoint = {{ kind = \"native\" }}\nmodel = {{ id = \"{model}\", author = \"model-author\" }}\nauth = {{ method = \"native_managed\", profile_ref = \"auth-profile-{at}\" }}\n"
        ));
    }
    text.push_str(&format!(
        "[[model_access.pools]]\nid = \"worker-pool\"\nmembers = [{}]\nprojects = [\"project-a\"]\nroles = [\"worker\"]\nfallback_allowed = {fallback}\nprovider_quota_policy = \"{policy}\"\n",
        members.join(", ")
    ));
    let directory = tempfile::tempdir().unwrap();
    let global = directory.path().join("global.toml");
    std::fs::write(&global, text).unwrap();
    resolve_config(&global, &directory.path().join("project.toml")).unwrap()
}

/// A worker request on account `account`, asking for `required`, after `previous`.
/// Output: the request.
fn request(id: &str, account: usize, required: &[&str], previous: Option<&str>) -> AttemptRequest {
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
            required_capabilities: required.iter().map(|value| (*value).to_owned()).collect(),
            account_ref: CredentialRef::new(format!("account-{account}")).unwrap(),
            budget_ref: CredentialRef::new("budget-a").unwrap(),
            resources: ResourceBudget::unit(),
        },
        previous_attempt: previous.map(|value| RequestId::new(value).unwrap()),
    }
}

/// The connection at `at` in the config's catalog. Output: the connection.
fn connection(config: &EffectiveConfig, at: usize) -> ModelConnection {
    config.settings.model_access.as_ref().unwrap().connections[at].clone()
}

/// Records an observation of connection `at`. Inputs: the database, the config, the
/// connection, the sequence, the times and the kind. Output: none.
fn record(
    database: &mut Connection,
    config: &EffectiveConfig,
    at: usize,
    sequence: u64,
    times: (u64, u64),
    kind: ObservationKind,
) {
    let tx = database.transaction().unwrap();
    observe(
        &tx,
        config,
        &Observation {
            id: RequestId::new(format!("observation-{at}-{sequence}")).unwrap(),
            connection: connection(config, at),
            sequence,
            observed_at_ms: times.0,
            valid_until_ms: times.1,
            kind,
        },
    )
    .unwrap();
    tx.commit().unwrap();
}

/// A ready kind with `capabilities` and the remaining quota. Output: the kind.
fn ready(remaining: Option<Quota>, capabilities: &[&str]) -> ObservationKind {
    ObservationKind::Ready {
        remaining,
        capabilities: capabilities
            .iter()
            .map(|value| (*value).to_owned())
            .collect(),
    }
}

/// One stored observation as a case gives it: the sequence, the observed and
/// valid-until times and the kind.
type Stored = (u64, (u64, u64), ObservationKind);

/// The states the preferred connection is put in: none, each observation kind, and a
/// ready reading after a rate limit whose retry is still ahead. Output: the label and
/// the observations as sequence, times and kind.
fn preferred_states() -> Vec<(&'static str, Vec<Stored>)> {
    let window = (100, 10_000);
    vec![
        ("none", vec![]),
        ("ready", vec![(1, window, ready(None, &["coding"]))]),
        (
            "ready_exhausted",
            vec![(1, window, ready(Some(Quota::Exhausted), &["coding"]))],
        ),
        ("ready_uncapable", vec![(1, window, ready(None, &[]))]),
        (
            "quota_exhausted",
            vec![(
                1,
                window,
                ObservationKind::QuotaExhausted {
                    retry_at_ms: Some(5_000),
                },
            )],
        ),
        (
            "rate_limited",
            vec![(
                1,
                window,
                ObservationKind::RateLimited {
                    retry_at_ms: Some(5_000),
                },
            )],
        ),
        (
            "invalid",
            vec![(1, window, ObservationKind::InvalidAuthentication)],
        ),
        (
            "transient",
            vec![(
                1,
                window,
                ObservationKind::TransientFailure { retry_at_ms: None },
            )],
        ),
        ("unknown", vec![(1, window, ObservationKind::Unknown)]),
        (
            "cooled",
            vec![
                (
                    1,
                    (50, 9_000),
                    ObservationKind::RateLimited {
                        retry_at_ms: Some(9_000),
                    },
                ),
                (2, window, ready(None, &["coding"])),
            ],
        ),
    ]
}

/// The attempt start and stored row one begin gives, rolled back after. Inputs: the
/// database, the pinned and current configs, the request, the clock and whether the
/// reference runs.
/// Output: the start or the refusal text, and the stored row.
fn begin_once(
    database: &mut Connection,
    (pinned, current): (&EffectiveConfig, &EffectiveConfig),
    request: &AttemptRequest,
    now_ms: u64,
    reference: bool,
) -> (Result<(Attempt, bool), String>, Option<Attempt>) {
    let tx = database.transaction().unwrap();
    let started = if reference {
        reference_begin_attempt_for(
            &tx,
            pinned,
            current,
            request,
            now_ms,
            AttemptPurpose::Ordinary,
        )
    } else {
        begin_attempt(&tx, pinned, current, request, now_ms)
    };
    let row = read_attempt(&tx, &request.id).unwrap();
    (
        started
            .map(|start| (start.attempt, start.replayed))
            .map_err(|failure| failure.0),
        row,
    )
}

/// The plugin attempt choice equals the reference over pools of 1 and 15 members, a
/// member on another model, every preferred state, capabilities asked or not, both
/// quota policies, fallback on and off and a clock before, inside and after the
/// readings, comparing the start and the stored row. Output: none.
#[test]
fn the_plugin_attempt_choice_equals_the_reference() {
    let mut cases = 0;
    for (size, other_model) in [(1, None), (15, None), (15, Some(0))] {
        for fallback in [true, false] {
            for policy in ["bounded_attempt", "strict"] {
                let config = config(size, other_model, fallback, policy);
                for (label, observations) in preferred_states() {
                    for required in [&[][..], &["coding"][..]] {
                        for now_ms in [50, NOW_MS, 20_000] {
                            let mut database = Connection::open_in_memory().unwrap();
                            initialize(&database).unwrap();
                            let preferred = size - 1;
                            for at in 0..preferred {
                                record(
                                    &mut database,
                                    &config,
                                    at,
                                    1,
                                    (40, 30_000),
                                    ready(None, &["coding"]),
                                );
                            }
                            for (sequence, times, kind) in &observations {
                                record(
                                    &mut database,
                                    &config,
                                    preferred,
                                    *sequence,
                                    *times,
                                    kind.clone(),
                                );
                            }
                            let ask = request("attempt", preferred, required, None);
                            let plugin =
                                begin_once(&mut database, (&config, &config), &ask, now_ms, false);
                            let reference =
                                begin_once(&mut database, (&config, &config), &ask, now_ms, true);
                            assert_eq!(
                                plugin, reference,
                                "{size} {other_model:?} {fallback} {policy} {label} {required:?} {now_ms}"
                            );
                            cases += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(cases, 3 * 2 * 2 * 10 * 2 * 3);
}

/// The plugin choice after an earlier attempt equals the reference: the earlier one
/// still active, finished with no effects or with effects, or finished on another
/// failure, over pools of 1 and 15 members and fallback on and off. The earlier attempt
/// begins under a bounded pool; the live pool is bounded or strict. Output: none.
#[test]
fn the_plugin_failover_equals_the_reference() {
    let finishes: [Option<(FailureKind, Effects)>; 4] = [
        None,
        Some((FailureKind::QuotaExhausted, Effects::None)),
        Some((FailureKind::QuotaExhausted, Effects::Committed)),
        Some((FailureKind::RateLimited, Effects::None)),
    ];
    for size in [1, 15] {
        for fallback in [true, false] {
            let pinned = config(size, None, fallback, "bounded_attempt");
            for policy in ["bounded_attempt", "strict"] {
                let current = config(size, None, fallback, policy);
                let configs = (&pinned, &current);
                for finish in &finishes {
                    let mut database = Connection::open_in_memory().unwrap();
                    initialize(&database).unwrap();
                    for at in 0..size {
                        record(
                            &mut database,
                            &pinned,
                            at,
                            1,
                            (40, 30_000),
                            ready(None, &["coding"]),
                        );
                    }
                    let prior = request("prior", 0, &["coding"], None);
                    let tx = database.transaction().unwrap();
                    begin_attempt(&tx, &pinned, &pinned, &prior, NOW_MS).unwrap();
                    if let Some((failure, effects)) = finish {
                        finish_attempt(
                            &tx,
                            &prior.id,
                            &AttemptCompletion {
                                outcome: AttemptOutcome::Failed(failure.clone()),
                                effects: effects.clone(),
                                finished_at_ms: FINISHED_MS,
                                retry_at_ms: None,
                            },
                        )
                        .unwrap();
                    }
                    tx.commit().unwrap();
                    let next = request("next", 0, &["coding"], Some("prior"));
                    let plugin = begin_once(&mut database, configs, &next, 2_000, false);
                    let reference = begin_once(&mut database, configs, &next, 2_000, true);
                    assert_eq!(plugin, reference, "{size} {fallback} {policy} {finish:?}");
                    let replay = begin_once(&mut database, configs, &prior, NOW_MS, false);
                    let replay_reference = begin_once(&mut database, configs, &prior, NOW_MS, true);
                    assert_eq!(
                        replay, replay_reference,
                        "{size} {fallback} {policy} {finish:?}"
                    );
                }
            }
        }
    }
}

/// The plugin health equals the reference for every preferred state and a clock before,
/// at, inside, at the end of and after the reading. Output: none.
#[test]
fn the_plugin_health_equals_the_reference_for_every_observation() {
    let config = config(1, None, true, "bounded_attempt");
    let model = connection(&config, 0);
    for (label, observations) in preferred_states() {
        let mut database = Connection::open_in_memory().unwrap();
        initialize(&database).unwrap();
        for (sequence, times, kind) in &observations {
            record(&mut database, &config, 0, *sequence, *times, kind.clone());
        }
        for now_ms in [50, 100, 5_000, 9_000, 10_000, 20_000] {
            let plugin = connection_state(&database, &model, now_ms).map_err(|failure| failure.0);
            let reference =
                reference_connection_state(&database, &model, now_ms).map_err(|failure| failure.0);
            assert_eq!(plugin, reference, "{label} {now_ms}");
        }
    }
}

/// The plugin completion equals the reference for every outcome, effects with and
/// without, a retry time absent, inside and outside its bounds, a finish before and
/// after the selection, and a stored reading older or newer than the finish, comparing
/// the result, the stored attempt and the latest observation. Output: none.
#[test]
fn the_plugin_completion_equals_the_reference() {
    let config = config(1, None, true, "bounded_attempt");
    let outcomes = [
        AttemptOutcome::Succeeded,
        AttemptOutcome::Failed(FailureKind::QuotaExhausted),
        AttemptOutcome::Failed(FailureKind::RateLimited),
        AttemptOutcome::Failed(FailureKind::InvalidAuthentication),
        AttemptOutcome::Failed(FailureKind::TransientFailure),
        AttemptOutcome::Failed(FailureKind::Unknown),
    ];
    let lifetime = crazyagent_plugin_model_access::gateway::OBSERVATION_LIFETIME_MAX_MS;
    for newer in [false, true] {
        let mut database = Connection::open_in_memory().unwrap();
        initialize(&database).unwrap();
        record(
            &mut database,
            &config,
            0,
            1,
            (100, 10_000),
            ready(None, &["coding"]),
        );
        let ask = request("attempt", 0, &["coding"], None);
        let tx = database.transaction().unwrap();
        let start = begin_attempt(&tx, &config, &config, &ask, NOW_MS).unwrap();
        tx.commit().unwrap();
        if newer {
            record(
                &mut database,
                &config,
                0,
                2,
                (2_000, 3_000),
                ready(None, &["coding"]),
            );
        }
        let revision = start.attempt.connection_revision.clone();
        for outcome in &outcomes {
            for effects in [Effects::None, Effects::Committed] {
                for finished_at_ms in [NOW_MS - 1, FINISHED_MS] {
                    for retry_at_ms in [
                        None,
                        Some(finished_at_ms + 100),
                        Some(finished_at_ms),
                        Some(finished_at_ms + lifetime + 1),
                    ] {
                        let completion = AttemptCompletion {
                            outcome: outcome.clone(),
                            effects: effects.clone(),
                            finished_at_ms,
                            retry_at_ms,
                        };
                        let mut sides = Vec::with_capacity(2);
                        for reference in [false, true] {
                            let tx = database.transaction().unwrap();
                            let finished = if reference {
                                reference_finish_attempt_inner(&tx, &ask.id, &completion, true)
                            } else {
                                finish_attempt(&tx, &ask.id, &completion)
                            };
                            sides.push((
                                finished.map_err(|failure| failure.0),
                                read_attempt(&tx, &ask.id).unwrap(),
                                persistence::latest_observation(&tx, &revision).unwrap(),
                            ));
                        }
                        assert_eq!(sides[0], sides[1], "{newer} {completion:?}");
                    }
                }
            }
        }
    }
}

/// Every gateway refusal and reason the plugin gives has the text the 2.4.4 bodies
/// use. Adding a refusal fails to compile here until it is listed. Output: none.
#[test]
fn every_gateway_failure_text_equals_the_2_4_4_text() {
    let listed = [
        (
            GatewayFailure::ObservationBounds,
            "gateway_observation_bounds",
        ),
        (GatewayFailure::RouteDenied, "gateway_route_denied"),
        (GatewayFailure::FallbackDenied, "gateway_fallback_denied"),
        (GatewayFailure::HealthUnknown, "gateway_health_unknown"),
        (
            GatewayFailure::InvalidAuthentication,
            "gateway_invalid_authentication",
        ),
        (GatewayFailure::RateLimited, "gateway_rate_limited"),
        (
            GatewayFailure::TransientFailure,
            "gateway_transient_failure",
        ),
        (GatewayFailure::QuotaUnknown, "gateway_quota_unknown"),
        (GatewayFailure::QuotaExhausted, "gateway_quota_exhausted"),
        (GatewayFailure::Cooldown, "gateway_cooldown"),
        (
            GatewayFailure::CapabilityUnavailable,
            "gateway_capability_unavailable",
        ),
        (GatewayFailure::AttemptActive, "gateway_attempt_active"),
        (GatewayFailure::FailoverUnsafe, "gateway_failover_unsafe"),
        (
            GatewayFailure::InitialReadinessStale,
            "gateway_initial_readiness_stale",
        ),
        (
            GatewayFailure::PreferredAccountMissing,
            "gateway_preferred_account_missing",
        ),
        (
            GatewayFailure::NoEligibleAccount,
            "gateway_no_eligible_account",
        ),
        (
            GatewayFailure::IncompatibleConnection,
            "gateway_incompatible_connection",
        ),
        (
            GatewayFailure::CompletionBounds,
            "gateway_completion_bounds",
        ),
    ];
    let base = include_str!("gateway_tests_base.txt");
    for (at, (failure, text)) in listed.iter().enumerate() {
        let position = match failure {
            GatewayFailure::ObservationBounds => 0,
            GatewayFailure::RouteDenied => 1,
            GatewayFailure::FallbackDenied => 2,
            GatewayFailure::HealthUnknown => 3,
            GatewayFailure::InvalidAuthentication => 4,
            GatewayFailure::RateLimited => 5,
            GatewayFailure::TransientFailure => 6,
            GatewayFailure::QuotaUnknown => 7,
            GatewayFailure::QuotaExhausted => 8,
            GatewayFailure::Cooldown => 9,
            GatewayFailure::CapabilityUnavailable => 10,
            GatewayFailure::AttemptActive => 11,
            GatewayFailure::FailoverUnsafe => 12,
            GatewayFailure::InitialReadinessStale => 13,
            GatewayFailure::PreferredAccountMissing => 14,
            GatewayFailure::NoEligibleAccount => 15,
            GatewayFailure::IncompatibleConnection => 16,
            GatewayFailure::CompletionBounds => 17,
        };
        assert_eq!(position, at);
        assert_eq!(failure.text(), *text);
        assert!(base.contains(&format!("\"{text}\"")), "{text}");
    }
    for reason in [
        "preferred_account",
        "quota_failover",
        BOUNDED_QUOTA_UNKNOWN,
        INITIAL_READINESS_UNKNOWN,
    ] {
        assert!(base.contains(&format!("\"{reason}\"")), "{reason}");
    }
}

/// The reference copies are the base bodies with `reference_` added at the start of
/// each copied name, line for line. Output: none.
#[test]
fn the_reference_gateway_copies_are_byte_equal_to_the_base() {
    let file = include_str!("gateway_reference_tests.rs");
    let (_, body) = file
        .split_once("\n\n")
        .expect("the prelude ends at the first blank line");
    let mut stripped = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(at) = rest.find("reference_") {
        let starts_word = rest[..at]
            .chars()
            .next_back()
            .or_else(|| stripped.chars().next_back())
            .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'));
        stripped.push_str(&rest[..at]);
        if !starts_word {
            stripped.push_str("reference_");
        }
        rest = &rest[at + "reference_".len()..];
    }
    stripped.push_str(rest);
    let base = include_str!("gateway_tests_base.txt");
    assert_eq!(stripped.lines().count(), base.lines().count());
    for (at, (copied, original)) in stripped.lines().zip(base.lines()).enumerate() {
        assert_eq!(copied, original, "line {}", at + 1);
    }
}
