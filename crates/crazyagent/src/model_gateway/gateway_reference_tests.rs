#[path = "gateway_tests.rs"]
mod gateway_tests;
use super::*;
use crate::config::ProviderQuotaPolicy;

const OBSERVATION_LIFETIME_MAX_MS: u64 = 86_400_000;
const SUCCESS_READY_LIFETIME_MS: u64 = 3_600_000;
const FAILURE_HOLD_MS: u64 = 60_000;
const ATTEMPTS_MAX: usize = 64;
fn reference_retry_at(kind: &ObservationKind) -> Option<u64> {
    match kind {
        ObservationKind::QuotaExhausted { retry_at_ms }
        | ObservationKind::RateLimited { retry_at_ms }
        | ObservationKind::TransientFailure { retry_at_ms } => *retry_at_ms,
        _ => None,
    }
}

fn reference_validate_observation(observation: &Observation) -> Result<(), EngineError> {
    if observation.sequence == 0
        || observation.sequence > i64::MAX as u64
        || observation.observed_at_ms >= observation.valid_until_ms
        || observation.valid_until_ms > i64::MAX as u64
        || observation.valid_until_ms - observation.observed_at_ms > OBSERVATION_LIFETIME_MAX_MS
        || reference_retry_at(&observation.kind).is_some_and(|retry| {
            retry <= observation.observed_at_ms || retry > observation.valid_until_ms
        })
    {
        return Err(error("gateway_observation_bounds"));
    }
    if let ObservationKind::Ready { capabilities, .. } = &observation.kind {
        let validation = RouteRequest {
            preferred_target: None,
            required_target: None,
            required_capabilities: capabilities.clone(),
            account_ref: observation.connection.account_ref.clone(),
            budget_ref: observation.connection.id.clone(),
            resources: ResourceBudget::unit(),
        };
        validation.validate().map_err(error)?;
    }
    assert!(observation.sequence > 0);
    assert!(observation.valid_until_ms > observation.observed_at_ms);
    Ok(())
}
pub fn reference_connection_state(
    connection: &Connection,
    model: &ModelConnection,
    now_ms: u64,
) -> Result<ConnectionState, EngineError> {
    let revision = connection_revision(model)?;
    let observation = persistence::latest_observation(connection, &revision)?;
    let mut state = ConnectionState {
        health: Health::Unknown,
        quota: Quota::Unknown,
        cooldown_until_ms: None,
        observed_at_ms: observation.as_ref().map(|value| value.observed_at_ms),
        valid_until_ms: observation.as_ref().map(|value| value.valid_until_ms),
        capabilities: vec![],
    };
    let Some(observation) = observation else {
        return Ok(state);
    };
    reference_validate_observation(&observation)?;
    if now_ms < observation.observed_at_ms {
        return Ok(state);
    }
    state.cooldown_until_ms =
        persistence::active_cooldown(connection, &revision, &observation, now_ms)?;
    if now_ms >= observation.valid_until_ms {
        return Ok(state);
    }
    match observation.kind {
        ObservationKind::Ready {
            remaining,
            capabilities,
        } => {
            state.health = Health::Ready;
            state.quota = remaining.unwrap_or(Quota::Unknown);
            state.capabilities = capabilities;
        }
        ObservationKind::QuotaExhausted { .. } => {
            state.health = Health::Ready;
            state.quota = Quota::Exhausted;
        }
        ObservationKind::RateLimited { .. } => state.health = Health::RateLimited,
        ObservationKind::InvalidAuthentication => state.health = Health::InvalidAuthentication,
        ObservationKind::TransientFailure { .. } => state.health = Health::TransientFailure,
        ObservationKind::Unknown => {}
    }
    assert_eq!(state.observed_at_ms, Some(observation.observed_at_ms));
    assert!(state.cooldown_until_ms.is_none_or(|until| until > now_ms));
    Ok(state)
}
fn reference_validate_authority(
    config: &EffectiveConfig,
    request: &AttemptRequest,
) -> Result<(), EngineError> {
    config.validate().map_err(error)?;
    request.route.validate().map_err(error)?;
    validate_pool_scope(
        config,
        &request.pool_ref,
        &request.project_id,
        &request.role,
        &request.route.account_ref,
    )
    .map_err(error)?;
    if !config
        .settings
        .allowed_destinations
        .contains(&request.target_profile_ref)
        || config
            .settings
            .revoked_destinations
            .contains(&request.target_profile_ref)
        || request
            .route
            .required_target
            .as_ref()
            .is_some_and(|required| required != &request.target_profile_ref)
        || !request
            .route
            .resources
            .fits(&config.settings.routing.task_capacity)
    {
        return Err(error("gateway_route_denied"));
    }
    if !config.settings.routing.fallback_allowed
        && request.route.required_target.is_none()
        && request
            .route
            .preferred_target
            .as_ref()
            .is_some_and(|preferred| preferred != &request.target_profile_ref)
    {
        return Err(error("gateway_fallback_denied"));
    }
    assert!(
        request
            .route
            .resources
            .fits(&config.settings.routing.task_capacity)
    );
    assert!(
        !config
            .settings
            .revoked_destinations
            .contains(&request.target_profile_ref)
    );
    Ok(())
}
fn reference_eligible(
    state: &ConnectionState,
    route: &RouteRequest,
    policy: ProviderQuotaPolicy,
) -> Result<(), EngineError> {
    match state.health {
        Health::Unknown => return Err(error("gateway_health_unknown")),
        Health::InvalidAuthentication => return Err(error("gateway_invalid_authentication")),
        Health::RateLimited => return Err(error("gateway_rate_limited")),
        Health::TransientFailure => return Err(error("gateway_transient_failure")),
        Health::Ready => {}
    }
    match &state.quota {
        Quota::Unknown if policy == ProviderQuotaPolicy::Strict => {
            return Err(error("gateway_quota_unknown"));
        }
        Quota::Exhausted => return Err(error("gateway_quota_exhausted")),
        Quota::Unknown => {}
    }
    if state.cooldown_until_ms.is_some() {
        return Err(error("gateway_cooldown"));
    }
    if !route
        .required_capabilities
        .iter()
        .all(|required| state.capabilities.contains(required))
    {
        return Err(error("gateway_capability_unavailable"));
    }
    assert_eq!(state.health, Health::Ready);
    assert_eq!(state.quota, Quota::Unknown);
    assert_eq!(policy, ProviderQuotaPolicy::BoundedAttempt);
    Ok(())
}

fn reference_previous_accounts(
    tx: &Transaction<'_>,
    pinned: &EffectiveConfig,
    request: &AttemptRequest,
    now_ms: u64,
) -> Result<BTreeSet<CredentialRef>, EngineError> {
    let mut accounts = BTreeSet::new();
    let mut previous = request.previous_attempt.clone();
    while let Some(id) = previous {
        if accounts.len() >= ATTEMPTS_MAX {
            return Err(error("gateway_attempt_limit"));
        }
        let prior =
            read_attempt(tx, &id)?.ok_or_else(|| error("gateway_previous_attempt_missing"))?;
        let mut expected = request.clone();
        expected.id = prior.request.id.clone();
        expected.previous_attempt = prior.request.previous_attempt.clone();
        if prior.request != expected || prior.config_id != pinned.id {
            return Err(error("gateway_previous_attempt_mismatch"));
        }
        let completion = prior
            .completion
            .as_ref()
            .ok_or_else(|| error("gateway_attempt_active"))?;
        if completion.outcome != AttemptOutcome::Failed(FailureKind::QuotaExhausted)
            || completion.effects != Effects::None
            || completion.finished_at_ms > now_ms
        {
            return Err(error("gateway_failover_unsafe"));
        }
        if !accounts.insert(prior.connection.account_ref.clone()) {
            return Err(error("gateway_attempt_cycle"));
        }
        previous = prior.request.previous_attempt;
    }
    assert!(accounts.len() <= ATTEMPTS_MAX);
    assert_eq!(accounts.is_empty(), request.previous_attempt.is_none());
    Ok(accounts)
}
fn reference_initial_conversation_eligible(
    state: &ConnectionState,
    route: &RouteRequest,
    policy: ProviderQuotaPolicy,
    now_ms: u64,
) -> Result<(), EngineError> {
    if state.health != Health::Unknown {
        return reference_eligible(state, route, policy);
    }
    if state.observed_at_ms.is_some_and(|at| now_ms < at) {
        return Err(error("gateway_initial_readiness_stale"));
    }
    match state.quota {
        Quota::Unknown if policy == ProviderQuotaPolicy::Strict => {
            return Err(error("gateway_quota_unknown"));
        }
        Quota::Exhausted => return Err(error("gateway_quota_exhausted")),
        Quota::Unknown => {}
    }
    if state.cooldown_until_ms.is_some() {
        return Err(error("gateway_cooldown"));
    }
    assert_eq!(state.health, Health::Unknown);
    assert!(route.required_capabilities.is_empty());
    assert_eq!(policy, ProviderQuotaPolicy::BoundedAttempt);
    Ok(())
}
fn reference_begin_attempt_for(
    tx: &Transaction<'_>,
    pinned: &EffectiveConfig,
    current: &EffectiveConfig,
    request: &AttemptRequest,
    now_ms: u64,
    purpose: AttemptPurpose<'_>,
) -> Result<AttemptStart, EngineError> {
    if now_ms > i64::MAX as u64 {
        return Err(error("gateway_time_bounds"));
    }
    reference_validate_authority(pinned, request)?;
    reference_validate_authority(current, request)?;
    let initial = match purpose {
        AttemptPurpose::Ordinary => None,
        AttemptPurpose::InitialConversation(auth) => {
            validate_initial_conversation(pinned, current, request, &auth)?;
            Some(auth.binding)
        }
        AttemptPurpose::ConfiguredInitialConversation(auth) => {
            if request.role != Role::ProjectLeader
                || !request.route.required_capabilities.is_empty()
                || request.previous_attempt.is_some()
            {
                return Err(error("gateway_initial_conversation_scope"));
            }
            crate::storage::validate_configured_initial_conversation_receipt(
                tx,
                pinned,
                current,
                request,
                auth.proof,
                auth.binding,
                auth.generation,
            )?;
            Some(auth.binding)
        }
        AttemptPurpose::ListedInitialConversation(auth) => {
            if request.role != Role::ProjectLeader
                || !request.route.required_capabilities.is_empty()
                || request.previous_attempt.is_some()
            {
                return Err(error("gateway_initial_conversation_scope"));
            }
            crate::storage::validate_listed_initial_conversation_receipt(
                tx,
                pinned,
                current,
                request,
                auth.proof,
                auth.binding,
            )?;
            Some(auth.binding)
        }
    };
    if let Some(attempt) = read_attempt(tx, &request.id)? {
        if attempt.request != *request || attempt.config_id != pinned.id {
            return Err(error("gateway_attempt_conflict"));
        }
        live_connection(current, request, &attempt.connection)?;
        return Ok(AttemptStart {
            attempt,
            replayed: true,
        });
    }
    let previous = reference_previous_accounts(tx, pinned, request, now_ms)?;
    persistence::validate_attempt_chain(tx, request, initial.is_none())?;
    let catalog = pinned.settings.model_access.as_ref().unwrap();
    let pool = catalog
        .pools
        .iter()
        .find(|pool| pool.id == request.pool_ref)
        .unwrap();
    let live_pool = current
        .settings
        .model_access
        .as_ref()
        .unwrap()
        .pools
        .iter()
        .find(|pool| pool.id == request.pool_ref)
        .unwrap();
    let fallback = pool.fallback_allowed
        && live_pool.fallback_allowed
        && pinned.settings.routing.fallback_allowed
        && current.settings.routing.fallback_allowed;
    let policy = if pool.provider_quota_policy == ProviderQuotaPolicy::Strict
        || live_pool.provider_quota_policy == ProviderQuotaPolicy::Strict
    {
        ProviderQuotaPolicy::Strict
    } else {
        ProviderQuotaPolicy::BoundedAttempt
    };
    if !previous.is_empty() && !fallback {
        return Err(error("gateway_fallback_denied"));
    }
    let mut candidates: Vec<_> = pool
        .members
        .iter()
        .filter_map(|id| {
            catalog
                .connections
                .iter()
                .find(|connection| &connection.id == id)
        })
        .filter(|connection| {
            initial
                .as_ref()
                .is_none_or(|binding| *connection == &binding.connection)
        })
        .collect();
    candidates.sort_by_key(|connection| connection.account_ref != request.route.account_ref);
    let preferred = candidates
        .iter()
        .find(|connection| connection.account_ref == request.route.account_ref)
        .ok_or_else(|| error("gateway_preferred_account_missing"))?;
    let mut quota_fallback = !previous.is_empty();
    let mut unavailable = error("gateway_no_eligible_account");
    for connection in candidates.iter().copied() {
        if previous.contains(&connection.account_ref) {
            continue;
        }
        let same_account = connection.account_ref == request.route.account_ref;
        if !same_account && (!fallback || !quota_fallback) {
            continue;
        }
        if connection.model != preferred.model
            || connection.harness != preferred.harness
            || connection.protocol != preferred.protocol
        {
            unavailable = error("gateway_incompatible_connection");
            continue;
        }
        if let Err(failure) = live_connection(current, request, connection) {
            unavailable = failure;
            continue;
        }
        let state = reference_connection_state(tx, connection, now_ms)?;
        let eligibility = if initial.is_some() {
            reference_initial_conversation_eligible(&state, &request.route, policy, now_ms)
        } else {
            reference_eligible(&state, &request.route, policy)
        };
        if let Err(failure) = eligibility {
            if same_account && state.quota == Quota::Exhausted {
                quota_fallback = true;
            }
            unavailable = failure;
            continue;
        }
        let reason = if same_account {
            "preferred_account"
        } else {
            "quota_failover"
        };
        let mut reasons = vec![reason.into(), "bounded_attempt_quota_unknown".into()];
        if initial.is_some() && state.health == Health::Unknown {
            reasons.push("initial_conversation_readiness_unknown".into());
        }
        let attempt = Attempt {
            request: request.clone(),
            config_id: pinned.id.clone(),
            connection: connection.clone(),
            connection_revision: connection_revision(connection)?,
            selected_at_ms: now_ms,
            reasons,
            completion: None,
        };
        persistence::insert_attempt(tx, &attempt)?;
        assert_eq!(attempt.config_id, pinned.id);
        assert!(pool.members.contains(&attempt.connection.id));
        return Ok(AttemptStart {
            attempt,
            replayed: false,
        });
    }
    Err(unavailable)
}
fn reference_finish_attempt_inner(
    tx: &Transaction<'_>,
    id: &RequestId,
    completion: &AttemptCompletion,
    record_observation: bool,
) -> Result<(), EngineError> {
    let attempt = read_attempt(tx, id)?.ok_or_else(|| error("gateway_attempt_missing"))?;
    if let Some(previous) = &attempt.completion {
        return if previous == completion {
            Ok(())
        } else {
            Err(error("gateway_completion_conflict"))
        };
    }
    if completion.finished_at_ms < attempt.selected_at_ms
        || completion.finished_at_ms > i64::MAX as u64 - OBSERVATION_LIFETIME_MAX_MS
        || completion.retry_at_ms.is_some_and(|retry| {
            retry <= completion.finished_at_ms
                || retry - completion.finished_at_ms > OBSERVATION_LIFETIME_MAX_MS
        })
        || matches!(
            completion.outcome,
            AttemptOutcome::Succeeded
                | AttemptOutcome::Failed(FailureKind::InvalidAuthentication | FailureKind::Unknown)
        ) && completion.retry_at_ms.is_some()
    {
        return Err(error("gateway_completion_bounds"));
    }
    if record_observation && let AttemptOutcome::Failed(kind) = &completion.outcome {
        let latest = persistence::latest_observation(tx, &attempt.connection_revision)?;
        let observed_at_ms = latest.as_ref().map_or(completion.finished_at_ms, |value| {
            completion.finished_at_ms.max(value.observed_at_ms)
        });
        let shift = observed_at_ms - completion.finished_at_ms;
        let retry_at_ms = completion
            .retry_at_ms
            .map(|retry| {
                retry
                    .checked_add(shift)
                    .ok_or_else(|| error("gateway_observation_bounds"))
            })
            .transpose()?;
        let kind = match kind {
            FailureKind::QuotaExhausted => ObservationKind::QuotaExhausted { retry_at_ms },
            FailureKind::RateLimited => ObservationKind::RateLimited { retry_at_ms },
            FailureKind::InvalidAuthentication => ObservationKind::InvalidAuthentication,
            FailureKind::TransientFailure => ObservationKind::TransientFailure { retry_at_ms },
            FailureKind::Unknown => ObservationKind::Unknown,
        };
        let sequence = latest
            .map_or(Some(1), |value| value.sequence.checked_add(1))
            .ok_or_else(|| error("gateway_observation_bounds"))?;
        let valid_until_ms = match retry_at_ms {
            Some(retry) => retry,
            None => observed_at_ms
                .checked_add(FAILURE_HOLD_MS)
                .ok_or_else(|| error("gateway_observation_bounds"))?,
        };
        let observation = Observation {
            id: RequestId::new(format!(
                "failure:{}",
                kernel_common::hash(id.as_str().as_bytes())
            ))
            .map_err(error)?,
            connection: attempt.connection.clone(),
            sequence,
            observed_at_ms,
            valid_until_ms,
            kind,
        };
        assert!(observation.observed_at_ms >= completion.finished_at_ms);
        assert_eq!(
            observation.valid_until_ms - observation.observed_at_ms,
            completion
                .retry_at_ms
                .unwrap_or(completion.finished_at_ms + FAILURE_HOLD_MS)
                - completion.finished_at_ms
        );
        reference_validate_observation(&observation)?;
        persistence::insert_observation(tx, &observation)?;
    }
    if record_observation && completion.outcome == AttemptOutcome::Succeeded {
        reference_record_success_observation(tx, id, &attempt, completion)?;
    }
    persistence::complete_attempt(tx, id, completion)?;
    let stored = read_attempt(tx, id)?.ok_or_else(|| error("gateway_attempt_missing"))?;
    assert_eq!(stored.connection, attempt.connection);
    assert_eq!(stored.completion.as_ref(), Some(completion));
    Ok(())
}
fn reference_record_success_observation(
    tx: &Transaction<'_>,
    id: &RequestId,
    attempt: &Attempt,
    completion: &AttemptCompletion,
) -> Result<(), EngineError> {
    assert_eq!(completion.outcome, AttemptOutcome::Succeeded);
    let latest = persistence::latest_observation(tx, &attempt.connection_revision)?;
    if latest
        .as_ref()
        .is_some_and(|value| value.observed_at_ms > completion.finished_at_ms)
    {
        return Ok(());
    }
    let capabilities = match latest.as_ref().map(|value| &value.kind) {
        Some(ObservationKind::Ready { capabilities, .. }) => capabilities.clone(),
        _ => Vec::new(),
    };
    let sequence = latest
        .map_or(Some(1), |value| value.sequence.checked_add(1))
        .ok_or_else(|| error("gateway_observation_bounds"))?;
    let observation = Observation {
        id: RequestId::new(format!(
            "success:{}",
            kernel_common::hash(id.as_str().as_bytes())
        ))
        .map_err(error)?,
        connection: attempt.connection.clone(),
        sequence,
        observed_at_ms: completion.finished_at_ms,
        valid_until_ms: completion.finished_at_ms + SUCCESS_READY_LIFETIME_MS,
        kind: ObservationKind::Ready {
            remaining: None,
            capabilities,
        },
    };
    reference_validate_observation(&observation)?;
    persistence::insert_observation(tx, &observation)
}
