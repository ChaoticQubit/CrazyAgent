use crate::config::{
    AccountPool, EffectiveConfig, ModelConnection, ModelReference, ProviderQuotaPolicy,
};
use crate::engine::EngineError;
use crate::model_gateway::{
    AttemptCompletion, AttemptOutcome, AttemptRequest, ConnectionState, Effects, FailureKind,
    Health, Observation, ObservationKind, Quota,
};
use crate::protocol::CredentialRef;
use crazyagent_plugin_model_access::gateway as plugin;
use crazyagent_plugin_model_access::routing::Budget;
use std::collections::BTreeSet;

const _: () = assert!(plugin::POOL_MEMBERS_MAX == crate::config::POOL_MEMBERS_MAX);

impl From<plugin::GatewayFailure> for EngineError {
    /// The engine refusal for a plugin refusal, with the same text. Input: the refusal.
    /// Output: the engine error.
    #[inline]
    fn from(failure: plugin::GatewayFailure) -> Self {
        EngineError(failure.text().into())
    }
}

/// The plugin's health for an engine health. Input: the health. Output: its mirror.
#[inline]
fn health_view(health: &Health) -> plugin::Health {
    match health {
        Health::Unknown => plugin::Health::Unknown,
        Health::Ready => plugin::Health::Ready,
        Health::RateLimited => plugin::Health::RateLimited,
        Health::InvalidAuthentication => plugin::Health::InvalidAuthentication,
        Health::TransientFailure => plugin::Health::TransientFailure,
    }
}

/// The engine health for a plugin health. Input: the health. Output: its mirror.
#[inline]
fn health(health: plugin::Health) -> Health {
    match health {
        plugin::Health::Unknown => Health::Unknown,
        plugin::Health::Ready => Health::Ready,
        plugin::Health::RateLimited => Health::RateLimited,
        plugin::Health::InvalidAuthentication => Health::InvalidAuthentication,
        plugin::Health::TransientFailure => Health::TransientFailure,
    }
}

/// The plugin's quota for an engine quota. Input: the quota. Output: its mirror.
#[inline]
fn quota_view(quota: &Quota) -> plugin::Quota {
    match quota {
        Quota::Unknown => plugin::Quota::Unknown,
        Quota::Exhausted => plugin::Quota::Exhausted,
    }
}

/// The engine quota for a plugin quota. Input: the quota. Output: its mirror.
#[inline]
fn quota(quota: plugin::Quota) -> Quota {
    match quota {
        plugin::Quota::Unknown => Quota::Unknown,
        plugin::Quota::Exhausted => Quota::Exhausted,
    }
}

/// The plugin's failure kind for an engine failure kind. Input: the kind. Output: its
/// mirror.
#[inline]
fn failure_view(kind: &FailureKind) -> plugin::Failure {
    match kind {
        FailureKind::QuotaExhausted => plugin::Failure::QuotaExhausted,
        FailureKind::RateLimited => plugin::Failure::RateLimited,
        FailureKind::InvalidAuthentication => plugin::Failure::InvalidAuthentication,
        FailureKind::TransientFailure => plugin::Failure::TransientFailure,
        FailureKind::Unknown => plugin::Failure::Unknown,
    }
}

/// The plugin's outcome for an engine outcome. Input: the outcome. Output: its mirror.
#[inline]
fn outcome_view(outcome: &AttemptOutcome) -> plugin::Outcome {
    match outcome {
        AttemptOutcome::Succeeded => plugin::Outcome::Succeeded,
        AttemptOutcome::Failed(kind) => plugin::Outcome::Failed(failure_view(kind)),
    }
}

/// The plugin's latest reading for a stored observation. Input: the observation.
/// Output: its time and sequence.
#[inline]
fn latest_view(observation: &Observation) -> plugin::Latest {
    plugin::Latest {
        observed_at_ms: observation.observed_at_ms,
        sequence: observation.sequence,
    }
}

impl plugin::Reading for ConnectionState {
    /// The plugin's view of this state. Input: the state. Output: the view.
    #[inline]
    fn state(&self) -> plugin::State<'_> {
        plugin::State {
            health: health_view(&self.health),
            quota: quota_view(&self.quota),
            cooldown_until_ms: self.cooldown_until_ms,
            observed_at_ms: self.observed_at_ms,
            capabilities: &self.capabilities,
        }
    }
}

/// The retry time an observation kind carries. Input: the kind. Output: the time, when
/// the kind has one.
#[inline]
pub(crate) fn retry_at(kind: &ObservationKind) -> Option<u64> {
    match kind {
        ObservationKind::QuotaExhausted { retry_at_ms }
        | ObservationKind::RateLimited { retry_at_ms }
        | ObservationKind::TransientFailure { retry_at_ms } => *retry_at_ms,
        ObservationKind::Ready { .. }
        | ObservationKind::InvalidAuthentication
        | ObservationKind::Unknown => None,
    }
}

/// Checks an observation's sequence, times and retry time. Input: the observation.
/// Output: nothing, or the bounds refusal.
#[inline]
pub(crate) fn observation_bounds(observation: &Observation) -> Result<(), EngineError> {
    Ok(plugin::observation_bounds(
        observation.sequence,
        observation.observed_at_ms,
        observation.valid_until_ms,
        retry_at(&observation.kind),
    )?)
}

/// Writes a valid observation's health, quota and capabilities into a state. Inputs:
/// the state and the observation's kind. Output: nothing.
#[inline]
pub(crate) fn read_into(state: &mut ConnectionState, kind: ObservationKind) {
    let observed = match &kind {
        ObservationKind::Ready { remaining, .. } => plugin::Observed::Ready {
            remaining: remaining.as_ref().map(quota_view),
        },
        ObservationKind::QuotaExhausted { .. } => plugin::Observed::QuotaExhausted,
        ObservationKind::RateLimited { .. } => plugin::Observed::RateLimited,
        ObservationKind::InvalidAuthentication => plugin::Observed::InvalidAuthentication,
        ObservationKind::TransientFailure { .. } => plugin::Observed::TransientFailure,
        ObservationKind::Unknown => plugin::Observed::Unknown,
    };
    let (read_health, read_quota) = plugin::reading(observed);
    state.health = health(read_health);
    state.quota = quota(read_quota);
    match kind {
        ObservationKind::Ready { capabilities, .. } => state.capabilities = capabilities,
        ObservationKind::QuotaExhausted { .. }
        | ObservationKind::RateLimited { .. }
        | ObservationKind::InvalidAuthentication
        | ObservationKind::TransientFailure { .. }
        | ObservationKind::Unknown => {}
    }
}

/// Checks an attempt's target and resources against a config's routing policy, after
/// the caller checked the config, the route and the pool scope. Inputs: the config and
/// the request. Output: nothing, or the route or fallback refusal.
#[inline]
pub(crate) fn authority(
    config: &EffectiveConfig,
    request: &AttemptRequest,
) -> Result<(), EngineError> {
    Ok(plugin::authority(&plugin::Authority {
        target: &request.target_profile_ref,
        allowed: &config.settings.allowed_destinations,
        revoked: &config.settings.revoked_destinations,
        required: request.route.required_target.as_ref(),
        preferred: request.route.preferred_target.as_ref(),
        fallback_allowed: config.settings.routing.fallback_allowed,
        resources: Budget(request.route.resources.dimensions()),
        capacity: Budget(config.settings.routing.task_capacity.dimensions()),
    })?)
}

/// Whether an earlier attempt lets this one fail over. Inputs: its completion when
/// finished and the clock. Output: nothing, or why not.
#[inline]
pub(crate) fn prior_failover(
    completion: Option<&AttemptCompletion>,
    now_ms: u64,
) -> Result<(), EngineError> {
    Ok(plugin::prior_failover(
        completion.map(|value| plugin::Prior {
            quota_exhausted: value.outcome == AttemptOutcome::Failed(FailureKind::QuotaExhausted),
            effects_none: value.effects == Effects::None,
            finished_at_ms: value.finished_at_ms,
        }),
        now_ms,
    )?)
}

/// The facts one attempt choice reads besides the pool members.
pub(crate) struct Ask<'a> {
    pub pinned: &'a EffectiveConfig,
    pub current: &'a EffectiveConfig,
    pub pool: &'a AccountPool,
    pub live_pool: &'a AccountPool,
    pub binding: Option<&'a ModelConnection>,
    pub request: &'a AttemptRequest,
    pub previous: &'a BTreeSet<CredentialRef>,
    pub initial: bool,
    pub now_ms: u64,
}

/// Picks the pool member for an attempt. Each member resolves once against the pinned
/// catalog into a stack buffer; `probe` checks a candidate against the live config and
/// reads its state. Inputs: the facts and the probe. Output: the chosen connection and
/// the choice, or the last reason none fits.
#[inline]
pub(crate) fn choose<'a, F>(
    ask: &Ask<'a>,
    mut probe: F,
) -> Result<(&'a ModelConnection, plugin::Choice), EngineError>
where
    F: FnMut(
        &'a ModelConnection,
    ) -> Result<plugin::Probe<ConnectionState, EngineError>, EngineError>,
{
    let catalog = ask.pinned.settings.model_access.as_ref().unwrap();
    let mut connections: [Option<&'a ModelConnection>; plugin::POOL_MEMBERS_MAX] =
        [None; plugin::POOL_MEMBERS_MAX];
    let mut length = 0;
    for id in &ask.pool.members {
        let Some(connection) = catalog
            .connections
            .iter()
            .find(|connection| &connection.id == id)
        else {
            continue;
        };
        if ask.binding.is_some_and(|binding| connection != binding) {
            continue;
        }
        assert!(length < plugin::POOL_MEMBERS_MAX);
        *connections.get_mut(length).unwrap() = Some(connection);
        length += 1;
    }
    let member = |connection: &'a ModelConnection| plugin::Member::<CredentialRef, ModelReference> {
        account: &connection.account_ref,
        model: &connection.model,
        harness: &connection.harness,
        protocol: &connection.protocol,
    };
    let Some(first) = connections[0] else {
        return choose_from(ask, &[], &connections, &mut probe);
    };
    let mut buffer = [member(first); plugin::POOL_MEMBERS_MAX];
    for (slot, connection) in buffer.iter_mut().zip(&connections).take(length).skip(1) {
        *slot = member(connection.unwrap());
    }
    choose_from(ask, &buffer[..length], &connections, &mut probe)
}

/// Runs the plugin choice over resolved members and maps the chosen index back to its
/// connection. Inputs: the facts, the members, their connections and the probe. Output:
/// the chosen connection and the choice, or the last reason none fits.
#[inline]
fn choose_from<'a, F>(
    ask: &Ask<'a>,
    members: &[plugin::Member<'a, CredentialRef, ModelReference>],
    connections: &[Option<&'a ModelConnection>; plugin::POOL_MEMBERS_MAX],
    probe: &mut F,
) -> Result<(&'a ModelConnection, plugin::Choice), EngineError>
where
    F: FnMut(
        &'a ModelConnection,
    ) -> Result<plugin::Probe<ConnectionState, EngineError>, EngineError>,
{
    let at = |index: usize| connections.get(index).copied().flatten().unwrap();
    let choice = plugin::choose(
        &plugin::Choose {
            members,
            account: &ask.request.route.account_ref,
            previous: ask.previous,
            fallback: [
                ask.pool.fallback_allowed,
                ask.live_pool.fallback_allowed,
                ask.pinned.settings.routing.fallback_allowed,
                ask.current.settings.routing.fallback_allowed,
            ],
            strict: [
                policy_strict(ask.pool.provider_quota_policy),
                policy_strict(ask.live_pool.provider_quota_policy),
            ],
            initial: ask.initial,
            required: &ask.request.route.required_capabilities,
            now_ms: ask.now_ms,
        },
        |index| probe(at(index)),
    )?;
    assert!(choice.member < members.len());
    Ok((at(choice.member), choice))
}

/// Whether a pool's quota policy is strict. Input: the policy. Output: true when strict.
#[inline]
fn policy_strict(policy: ProviderQuotaPolicy) -> bool {
    match policy {
        ProviderQuotaPolicy::Strict => true,
        ProviderQuotaPolicy::BoundedAttempt => false,
    }
}

/// The reasons an attempt records for its choice. Input: the choice. Output: the
/// reasons in order.
#[inline]
pub(crate) fn reasons(choice: &plugin::Choice) -> Vec<String> {
    let mut reasons = vec![choice.reason.into(), plugin::BOUNDED_QUOTA_UNKNOWN.into()];
    if choice.readiness_unknown {
        reasons.push(plugin::INITIAL_READINESS_UNKNOWN.into());
    }
    reasons
}

/// Checks a completion against its attempt's selection time. Inputs: the selection time
/// and the completion. Output: nothing, or the bounds refusal.
#[inline]
pub(crate) fn completion_bounds(
    selected_at_ms: u64,
    completion: &AttemptCompletion,
) -> Result<(), EngineError> {
    Ok(plugin::completion_bounds(
        selected_at_ms,
        outcome_view(&completion.outcome),
        completion.finished_at_ms,
        completion.retry_at_ms,
    )?)
}

/// The fields of the observation a failed attempt records. Inputs: the failure, the
/// completion and the latest stored observation. Output: the sequence, the times and
/// the kind, or the bounds refusal.
#[inline]
pub(crate) fn failure_observation(
    kind: &FailureKind,
    completion: &AttemptCompletion,
    latest: Option<&Observation>,
) -> Result<(u64, u64, u64, ObservationKind), EngineError> {
    let recorded = plugin::failure_observation(
        failure_view(kind),
        completion.finished_at_ms,
        completion.retry_at_ms,
        latest.map(latest_view),
    )?;
    let kind = match recorded.kind {
        plugin::FailureObserved::QuotaExhausted { retry_at_ms } => {
            ObservationKind::QuotaExhausted { retry_at_ms }
        }
        plugin::FailureObserved::RateLimited { retry_at_ms } => {
            ObservationKind::RateLimited { retry_at_ms }
        }
        plugin::FailureObserved::InvalidAuthentication => ObservationKind::InvalidAuthentication,
        plugin::FailureObserved::TransientFailure { retry_at_ms } => {
            ObservationKind::TransientFailure { retry_at_ms }
        }
        plugin::FailureObserved::Unknown => ObservationKind::Unknown,
    };
    Ok((
        recorded.sequence,
        recorded.observed_at_ms,
        recorded.valid_until_ms,
        kind,
    ))
}

/// The sequence and times of the ready observation a successful attempt records, or
/// none when a newer reading exists. Inputs: the finish time and the latest stored
/// observation. Output: the fields, none, or the bounds refusal.
#[inline]
pub(crate) fn success_observation(
    finished_at_ms: u64,
    latest: Option<&Observation>,
) -> Result<Option<(u64, u64, u64)>, EngineError> {
    Ok(
        plugin::success_observation(finished_at_ms, latest.map(latest_view))?.map(|recorded| {
            (
                recorded.sequence,
                recorded.observed_at_ms,
                recorded.valid_until_ms,
            )
        }),
    )
}
