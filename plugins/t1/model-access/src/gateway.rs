use crate::routing::{Budget, fits};
use alloc::collections::BTreeSet;
use alloc::string::String;

/// The longest an observation of a connection may stay valid: one day.
pub const OBSERVATION_LIFETIME_MAX_MS: u64 = 86_400_000;

/// How long a successful attempt keeps its connection ready: one hour.
pub const SUCCESS_READY_LIFETIME_MS: u64 = 3_600_000;

/// How long a failure with no retry time holds its connection: one minute.
pub const FAILURE_HOLD_MS: u64 = 60_000;

/// The longest chain of attempts one request may follow.
pub const ATTEMPTS_MAX: usize = 64;

/// The most members one account pool holds.
pub const POOL_MEMBERS_MAX: usize = 15;

/// The second reason of every attempt: its quota was not known, so the attempt is bounded.
pub const BOUNDED_QUOTA_UNKNOWN: &str = "bounded_attempt_quota_unknown";

/// The third reason of an initial conversation attempt whose readiness is not known yet.
pub const INITIAL_READINESS_UNKNOWN: &str = "initial_conversation_readiness_unknown";

/// Why the gateway refused, each with the text callers match on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatewayFailure {
    ObservationBounds,
    RouteDenied,
    FallbackDenied,
    HealthUnknown,
    InvalidAuthentication,
    RateLimited,
    TransientFailure,
    QuotaUnknown,
    QuotaExhausted,
    Cooldown,
    CapabilityUnavailable,
    AttemptActive,
    FailoverUnsafe,
    InitialReadinessStale,
    PreferredAccountMissing,
    NoEligibleAccount,
    IncompatibleConnection,
    CompletionBounds,
}

impl GatewayFailure {
    /// The refusal's text. Input: the refusal. Output: its text.
    #[inline]
    pub fn text(self) -> &'static str {
        match self {
            Self::ObservationBounds => "gateway_observation_bounds",
            Self::RouteDenied => "gateway_route_denied",
            Self::FallbackDenied => "gateway_fallback_denied",
            Self::HealthUnknown => "gateway_health_unknown",
            Self::InvalidAuthentication => "gateway_invalid_authentication",
            Self::RateLimited => "gateway_rate_limited",
            Self::TransientFailure => "gateway_transient_failure",
            Self::QuotaUnknown => "gateway_quota_unknown",
            Self::QuotaExhausted => "gateway_quota_exhausted",
            Self::Cooldown => "gateway_cooldown",
            Self::CapabilityUnavailable => "gateway_capability_unavailable",
            Self::AttemptActive => "gateway_attempt_active",
            Self::FailoverUnsafe => "gateway_failover_unsafe",
            Self::InitialReadinessStale => "gateway_initial_readiness_stale",
            Self::PreferredAccountMissing => "gateway_preferred_account_missing",
            Self::NoEligibleAccount => "gateway_no_eligible_account",
            Self::IncompatibleConnection => "gateway_incompatible_connection",
            Self::CompletionBounds => "gateway_completion_bounds",
        }
    }
}

/// A connection's health as its latest valid observation reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Unknown,
    Ready,
    RateLimited,
    InvalidAuthentication,
    TransientFailure,
}

/// A connection's quota: not known, or used up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quota {
    Unknown,
    Exhausted,
}

/// How a pool treats a connection whose quota is not known: refuse it, or allow one
/// bounded attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    Strict,
    BoundedAttempt,
}

/// An observation's kind as the health reading needs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Observed {
    Ready { remaining: Option<Quota> },
    QuotaExhausted,
    RateLimited,
    InvalidAuthentication,
    TransientFailure,
    Unknown,
}

/// A connection's state as the eligibility checks read it, borrowing its capabilities.
#[derive(Debug, Clone, Copy)]
pub struct State<'a> {
    pub health: Health,
    pub quota: Quota,
    pub cooldown_until_ms: Option<u64>,
    pub observed_at_ms: Option<u64>,
    pub capabilities: &'a [String],
}

/// A caller-owned connection state the choice can read. Output: its borrowed view.
pub trait Reading {
    /// The state view. Input: the state. Output: the view.
    fn state(&self) -> State<'_>;
}

/// The route facts the gateway checks against the routing policy for one attempt.
pub struct Authority<'a, I> {
    pub target: &'a I,
    pub allowed: &'a [I],
    pub revoked: &'a [I],
    pub required: Option<&'a I>,
    pub preferred: Option<&'a I>,
    pub fallback_allowed: bool,
    pub resources: Budget,
    pub capacity: Budget,
}

/// An earlier attempt's completion as the failover check reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prior {
    pub quota_exhausted: bool,
    pub effects_none: bool,
    pub finished_at_ms: u64,
}

/// One pool member connection as the choice reads it.
pub struct Member<'a, I, M> {
    pub account: &'a I,
    pub model: &'a M,
    pub harness: &'a I,
    pub protocol: &'a I,
}

impl<I, M> Clone for Member<'_, I, M> {
    /// A copy of the member's borrows. Input: the member. Output: the copy.
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}

impl<I, M> Copy for Member<'_, I, M> {}

/// What the engine found for one candidate: refused by the live config, or its state.
pub enum Probe<R, E> {
    Denied(E),
    Read(R),
}

/// The facts the attempt choice reads: the pool's members in order, the request's
/// account, the accounts earlier attempts used, the four fallback switches (pinned pool,
/// live pool, pinned routing, current routing), whether either pool is strict, whether
/// this is an initial conversation, the capabilities asked for and the clock.
pub struct Choose<'a, I, M> {
    pub members: &'a [Member<'a, I, M>],
    pub account: &'a I,
    pub previous: &'a BTreeSet<I>,
    pub fallback: [bool; 4],
    pub strict: [bool; 2],
    pub initial: bool,
    pub required: &'a [String],
    pub now_ms: u64,
}

/// The chosen member: its index into the members, its first reason and whether its
/// readiness is not known yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    pub member: usize,
    pub reason: &'static str,
    pub readiness_unknown: bool,
}

/// A failed attempt's outcome kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    QuotaExhausted,
    RateLimited,
    InvalidAuthentication,
    TransientFailure,
    Unknown,
}

/// An attempt's outcome: it succeeded, or failed with a kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Succeeded,
    Failed(Failure),
}

/// The kind a failure observation records, with its retry time where the kind has one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureObserved {
    QuotaExhausted { retry_at_ms: Option<u64> },
    RateLimited { retry_at_ms: Option<u64> },
    InvalidAuthentication,
    TransientFailure { retry_at_ms: Option<u64> },
    Unknown,
}

/// The latest stored observation of a connection, as the next one reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Latest {
    pub observed_at_ms: u64,
    pub sequence: u64,
}

/// The time fields and sequence of an observation to record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recorded<K> {
    pub sequence: u64,
    pub observed_at_ms: u64,
    pub valid_until_ms: u64,
    pub kind: K,
}

/// Checks an observation's sequence, time window, lifetime and retry time. Inputs: the
/// sequence, the observed and valid-until times and the retry time when the kind has one.
/// Output: nothing, or the bounds refusal.
#[inline]
pub fn observation_bounds(
    sequence: u64,
    observed_at_ms: u64,
    valid_until_ms: u64,
    retry_at_ms: Option<u64>,
) -> Result<(), GatewayFailure> {
    if sequence == 0
        || sequence > i64::MAX as u64
        || observed_at_ms >= valid_until_ms
        || valid_until_ms > i64::MAX as u64
        || valid_until_ms - observed_at_ms > OBSERVATION_LIFETIME_MAX_MS
        || retry_at_ms.is_some_and(|retry| retry <= observed_at_ms || retry > valid_until_ms)
    {
        return Err(GatewayFailure::ObservationBounds);
    }
    Ok(())
}

/// The health and quota a valid observation gives. Input: its kind. Output: the health
/// and the quota.
#[inline]
pub fn reading(kind: Observed) -> (Health, Quota) {
    match kind {
        Observed::Ready { remaining } => (Health::Ready, remaining.unwrap_or(Quota::Unknown)),
        Observed::QuotaExhausted => (Health::Ready, Quota::Exhausted),
        Observed::RateLimited => (Health::RateLimited, Quota::Unknown),
        Observed::InvalidAuthentication => (Health::InvalidAuthentication, Quota::Unknown),
        Observed::TransientFailure => (Health::TransientFailure, Quota::Unknown),
        Observed::Unknown => (Health::Unknown, Quota::Unknown),
    }
}

/// Checks the attempt's target and resources against the routing policy, after the
/// caller checked the config, the route and the pool scope. Input: the route facts.
/// Output: nothing, or the route or fallback refusal.
#[inline]
pub fn authority<I: Eq>(facts: &Authority<'_, I>) -> Result<(), GatewayFailure> {
    if !facts.allowed.contains(facts.target)
        || facts.revoked.contains(facts.target)
        || facts
            .required
            .is_some_and(|required| required != facts.target)
        || !fits(&facts.resources, &facts.capacity)
    {
        return Err(GatewayFailure::RouteDenied);
    }
    if !facts.fallback_allowed
        && facts.required.is_none()
        && facts
            .preferred
            .is_some_and(|preferred| preferred != facts.target)
    {
        return Err(GatewayFailure::FallbackDenied);
    }
    assert!(fits(&facts.resources, &facts.capacity));
    assert!(!facts.revoked.contains(facts.target));
    Ok(())
}

/// Whether a connection may take an ordinary attempt: ready, quota allowed by the
/// policy, no cooldown and every capability asked for. Inputs: its state, the
/// capabilities and the policy. Output: nothing, or why not.
#[inline]
pub fn eligible(
    state: &State<'_>,
    required: &[String],
    policy: Policy,
) -> Result<(), GatewayFailure> {
    match state.health {
        Health::Unknown => return Err(GatewayFailure::HealthUnknown),
        Health::InvalidAuthentication => return Err(GatewayFailure::InvalidAuthentication),
        Health::RateLimited => return Err(GatewayFailure::RateLimited),
        Health::TransientFailure => return Err(GatewayFailure::TransientFailure),
        Health::Ready => {}
    }
    match state.quota {
        Quota::Unknown if policy == Policy::Strict => {
            return Err(GatewayFailure::QuotaUnknown);
        }
        Quota::Exhausted => return Err(GatewayFailure::QuotaExhausted),
        Quota::Unknown => {}
    }
    if state.cooldown_until_ms.is_some() {
        return Err(GatewayFailure::Cooldown);
    }
    if !required
        .iter()
        .all(|needed| state.capabilities.contains(needed))
    {
        return Err(GatewayFailure::CapabilityUnavailable);
    }
    assert_eq!(state.health, Health::Ready);
    assert_eq!(state.quota, Quota::Unknown);
    assert_eq!(policy, Policy::BoundedAttempt);
    Ok(())
}

/// Whether a connection may take an initial conversation attempt: as an ordinary one
/// once its health is known, else with no newer reading, quota allowed, no cooldown and
/// no capability asked for. Inputs: its state, the capabilities, the policy and the
/// clock. Output: nothing, or why not.
#[inline]
pub fn initial_eligible(
    state: &State<'_>,
    required: &[String],
    policy: Policy,
    now_ms: u64,
) -> Result<(), GatewayFailure> {
    if state.health != Health::Unknown {
        return eligible(state, required, policy);
    }
    if state.observed_at_ms.is_some_and(|at| now_ms < at) {
        return Err(GatewayFailure::InitialReadinessStale);
    }
    match state.quota {
        Quota::Unknown if policy == Policy::Strict => {
            return Err(GatewayFailure::QuotaUnknown);
        }
        Quota::Exhausted => return Err(GatewayFailure::QuotaExhausted),
        Quota::Unknown => {}
    }
    if state.cooldown_until_ms.is_some() {
        return Err(GatewayFailure::Cooldown);
    }
    if !required.is_empty() {
        return Err(GatewayFailure::CapabilityUnavailable);
    }
    assert_eq!(state.health, Health::Unknown);
    assert!(required.is_empty());
    assert_eq!(policy, Policy::BoundedAttempt);
    Ok(())
}

/// Whether an earlier attempt lets this one fail over: finished, with no effects, on a
/// used-up quota, before now. Inputs: its completion when finished and the clock.
/// Output: nothing, or why not.
#[inline]
pub fn prior_failover(prior: Option<Prior>, now_ms: u64) -> Result<(), GatewayFailure> {
    let prior = prior.ok_or(GatewayFailure::AttemptActive)?;
    if !prior.quota_exhausted || !prior.effects_none || prior.finished_at_ms > now_ms {
        return Err(GatewayFailure::FailoverUnsafe);
    }
    Ok(())
}

/// Picks the member for an attempt: the request's account first, then on a used-up
/// quota another account of the same model, harness and protocol, skipping accounts
/// earlier attempts used. `probe` checks a candidate against the live config and reads
/// its state; an `Err` from it stops the choice. Inputs: the facts and the probe.
/// Output: the choice, or the last reason no member fits.
#[inline]
pub fn choose<I, M, R, E, F>(facts: &Choose<'_, I, M>, mut probe: F) -> Result<Choice, E>
where
    I: Ord,
    M: PartialEq,
    R: Reading,
    E: From<GatewayFailure>,
    F: FnMut(usize) -> Result<Probe<R, E>, E>,
{
    assert!(facts.members.len() <= POOL_MEMBERS_MAX);
    let fallback = facts.fallback.iter().all(|allowed| *allowed);
    let policy = if facts.strict.iter().any(|strict| *strict) {
        Policy::Strict
    } else {
        Policy::BoundedAttempt
    };
    if !facts.previous.is_empty() && !fallback {
        return Err(GatewayFailure::FallbackDenied.into());
    }
    let same = |member: &Member<'_, I, M>| member.account == facts.account;
    let ordered = facts
        .members
        .iter()
        .enumerate()
        .filter(|(_, member)| same(member))
        .chain(
            facts
                .members
                .iter()
                .enumerate()
                .filter(|(_, member)| !same(member)),
        );
    let preferred = facts
        .members
        .iter()
        .find(|member| same(member))
        .ok_or(GatewayFailure::PreferredAccountMissing)?;
    let mut quota_fallback = !facts.previous.is_empty();
    let mut unavailable: E = GatewayFailure::NoEligibleAccount.into();
    for (at, member) in ordered {
        if facts.previous.contains(member.account) {
            continue;
        }
        let same_account = same(member);
        if !same_account && (!fallback || !quota_fallback) {
            continue;
        }
        if member.model != preferred.model
            || member.harness != preferred.harness
            || member.protocol != preferred.protocol
        {
            unavailable = GatewayFailure::IncompatibleConnection.into();
            continue;
        }
        let read = match probe(at)? {
            Probe::Denied(failure) => {
                unavailable = failure;
                continue;
            }
            Probe::Read(read) => read,
        };
        let state = read.state();
        let eligibility = if facts.initial {
            initial_eligible(&state, facts.required, policy, facts.now_ms)
        } else {
            eligible(&state, facts.required, policy)
        };
        if let Err(failure) = eligibility {
            if same_account && state.quota == Quota::Exhausted {
                quota_fallback = true;
            }
            unavailable = failure.into();
            continue;
        }
        return Ok(Choice {
            member: at,
            reason: if same_account {
                "preferred_account"
            } else {
                "quota_failover"
            },
            readiness_unknown: facts.initial && state.health == Health::Unknown,
        });
    }
    Err(unavailable)
}

/// Checks a completion against its attempt: not before the selection, within the time
/// bounds, and a retry time only on a failure kind that takes one. Inputs: the selection
/// time, the outcome, the finish time and the retry time. Output: nothing, or the bounds
/// refusal.
#[inline]
pub fn completion_bounds(
    selected_at_ms: u64,
    outcome: Outcome,
    finished_at_ms: u64,
    retry_at_ms: Option<u64>,
) -> Result<(), GatewayFailure> {
    if finished_at_ms < selected_at_ms
        || finished_at_ms > i64::MAX as u64 - OBSERVATION_LIFETIME_MAX_MS
        || retry_at_ms.is_some_and(|retry| {
            retry <= finished_at_ms || retry - finished_at_ms > OBSERVATION_LIFETIME_MAX_MS
        })
        || matches!(
            outcome,
            Outcome::Succeeded | Outcome::Failed(Failure::InvalidAuthentication | Failure::Unknown)
        ) && retry_at_ms.is_some()
    {
        return Err(GatewayFailure::CompletionBounds);
    }
    Ok(())
}

/// The observation a failed attempt records: at its finish time or after the latest
/// reading, its retry time shifted with it, valid until the retry or the failure hold,
/// and the next sequence. Inputs: the failure, the finish time, the retry time and the
/// latest reading. Output: the observation fields, or the bounds refusal.
#[inline]
pub fn failure_observation(
    failure: Failure,
    finished_at_ms: u64,
    retry_at_ms: Option<u64>,
    latest: Option<Latest>,
) -> Result<Recorded<FailureObserved>, GatewayFailure> {
    let observed_at_ms = latest.map_or(finished_at_ms, |value| {
        finished_at_ms.max(value.observed_at_ms)
    });
    let shift = observed_at_ms - finished_at_ms;
    let shifted = retry_at_ms
        .map(|retry| {
            retry
                .checked_add(shift)
                .ok_or(GatewayFailure::ObservationBounds)
        })
        .transpose()?;
    let kind = match failure {
        Failure::QuotaExhausted => FailureObserved::QuotaExhausted {
            retry_at_ms: shifted,
        },
        Failure::RateLimited => FailureObserved::RateLimited {
            retry_at_ms: shifted,
        },
        Failure::InvalidAuthentication => FailureObserved::InvalidAuthentication,
        Failure::TransientFailure => FailureObserved::TransientFailure {
            retry_at_ms: shifted,
        },
        Failure::Unknown => FailureObserved::Unknown,
    };
    let sequence = latest
        .map_or(Some(1), |value| value.sequence.checked_add(1))
        .ok_or(GatewayFailure::ObservationBounds)?;
    let valid_until_ms = match shifted {
        Some(retry) => retry,
        None => observed_at_ms
            .checked_add(FAILURE_HOLD_MS)
            .ok_or(GatewayFailure::ObservationBounds)?,
    };
    assert!(observed_at_ms >= finished_at_ms);
    assert_eq!(
        valid_until_ms - observed_at_ms,
        retry_at_ms.unwrap_or(finished_at_ms + FAILURE_HOLD_MS) - finished_at_ms
    );
    Ok(Recorded {
        sequence,
        observed_at_ms,
        valid_until_ms,
        kind,
    })
}

/// The ready observation a successful attempt records, or none when a newer reading
/// exists. Inputs: the finish time and the latest reading. Output: the observation
/// fields, none, or the bounds refusal.
#[inline]
pub fn success_observation(
    finished_at_ms: u64,
    latest: Option<Latest>,
) -> Result<Option<Recorded<()>>, GatewayFailure> {
    if latest.is_some_and(|value| value.observed_at_ms > finished_at_ms) {
        return Ok(None);
    }
    let sequence = latest
        .map_or(Some(1), |value| value.sequence.checked_add(1))
        .ok_or(GatewayFailure::ObservationBounds)?;
    Ok(Some(Recorded {
        sequence,
        observed_at_ms: finished_at_ms,
        valid_until_ms: finished_at_ms + SUCCESS_READY_LIFETIME_MS,
        kind: (),
    }))
}

#[cfg(test)]
mod tests;
