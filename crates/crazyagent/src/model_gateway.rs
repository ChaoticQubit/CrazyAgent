use crate::config::{EffectiveConfig, ModelConnection};
use crate::coordination::Role;
use crate::engine::EngineError;
use crate::engine::owner::{
    NativeAuthAction, NativeAuthFact, NativeAuthMethod, NativeAuthPhase, NativeProfileBinding,
};
use crate::master_session::{ListedAccountProof, RcliConfiguredProfileProof};
use crate::model_access_plugin::gateway::{self, retry_at};
use crate::protocol::{ConfigId, CredentialRef, ProjectId, RequestId, TaskId};
use crate::routing::{ResourceBudget, RouteRequest, validate_pool_scope};
use crazyagent_plugin_model_access::gateway::Probe;
use rusqlite::{Connection, Transaction};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[path = "storage/model_gateway.rs"]
mod persistence;
pub mod relay;

#[cfg(test)]
mod initial_conversation_tests;

#[cfg(all(test, unix))]
mod configured_conversation_tests;
#[cfg(test)]
mod local_completion_tests;

#[cfg(test)]
#[rustfmt::skip]
mod gateway_reference_tests;
#[cfg(all(test, target_os = "macos"))]
mod gateway_perf_tests;

const OBSERVATION_LIFETIME_MAX_MS: u64 =
    crazyagent_plugin_model_access::gateway::OBSERVATION_LIFETIME_MAX_MS;
const FAILURE_HOLD_MS: u64 = crazyagent_plugin_model_access::gateway::FAILURE_HOLD_MS;
const ATTEMPTS_MAX: usize = crazyagent_plugin_model_access::gateway::ATTEMPTS_MAX;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ObservationKind {
    Ready {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remaining: Option<Quota>,
        capabilities: Vec<String>,
    },
    QuotaExhausted {
        retry_at_ms: Option<u64>,
    },
    RateLimited {
        retry_at_ms: Option<u64>,
    },
    InvalidAuthentication,
    TransientFailure {
        retry_at_ms: Option<u64>,
    },
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub id: RequestId,
    pub connection: ModelConnection,
    pub sequence: u64,
    pub observed_at_ms: u64,
    pub valid_until_ms: u64,
    pub kind: ObservationKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Health {
    Unknown,
    Ready,
    RateLimited,
    InvalidAuthentication,
    TransientFailure,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quota {
    Unknown,
    Exhausted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionState {
    pub health: Health,
    pub quota: Quota,
    pub cooldown_until_ms: Option<u64>,
    pub observed_at_ms: Option<u64>,
    pub valid_until_ms: Option<u64>,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FailureKind {
    QuotaExhausted,
    RateLimited,
    InvalidAuthentication,
    TransientFailure,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AttemptOutcome {
    Succeeded,
    Failed(FailureKind),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Effects {
    None,
    Committed,
    Uncertain,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttemptCompletion {
    pub outcome: AttemptOutcome,
    pub effects: Effects,
    pub finished_at_ms: u64,
    pub retry_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttemptRequest {
    pub id: RequestId,
    pub task_id: TaskId,
    pub project_id: ProjectId,
    pub role: Role,
    pub pool_ref: CredentialRef,
    pub target_profile_ref: CredentialRef,
    pub route: RouteRequest,
    pub previous_attempt: Option<RequestId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attempt {
    pub request: AttemptRequest,
    pub config_id: ConfigId,
    pub connection: ModelConnection,
    pub connection_revision: String,
    pub selected_at_ms: u64,
    pub reasons: Vec<String>,
    pub completion: Option<AttemptCompletion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttemptStart {
    pub attempt: Attempt,
    pub replayed: bool,
}

pub(crate) struct InitialConversationAuth<'a> {
    pub fact: &'a NativeAuthFact,
    pub binding: &'a NativeProfileBinding,
    pub generation: u64,
}

pub(crate) struct ConfiguredInitialConversationAuth<'a> {
    pub proof: &'a RcliConfiguredProfileProof,
    pub binding: &'a NativeProfileBinding,
    pub generation: u64,
}

/// What admits a listed master's first attempt on a turn (DEC-180 T20 Q7): the proof of its
/// pool account and the binding that proof gives.
pub(crate) struct ListedInitialConversationAuth<'a> {
    pub proof: &'a ListedAccountProof,
    pub binding: &'a NativeProfileBinding,
}

enum AttemptPurpose<'a> {
    Ordinary,
    InitialConversation(InitialConversationAuth<'a>),
    ConfiguredInitialConversation(ConfiguredInitialConversationAuth<'a>),
    ListedInitialConversation(ListedInitialConversationAuth<'a>),
}

fn error(value: impl std::fmt::Display) -> EngineError {
    EngineError(value.to_string())
}

pub fn initialize(connection: &Connection) -> Result<(), EngineError> {
    persistence::initialize(connection)
}

fn connection_revision(connection: &ModelConnection) -> Result<String, EngineError> {
    Ok(kernel_common::hash(
        &serde_json::to_vec(connection).map_err(error)?,
    ))
}

fn validate_observation(observation: &Observation) -> Result<(), EngineError> {
    gateway::observation_bounds(observation)?;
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

pub fn observe(
    tx: &Transaction<'_>,
    config: &EffectiveConfig,
    observation: &Observation,
) -> Result<(), EngineError> {
    config.validate().map_err(error)?;
    validate_observation(observation)?;
    if !config
        .settings
        .model_access
        .as_ref()
        .is_some_and(|catalog| {
            catalog
                .connections
                .iter()
                .any(|connection| connection == &observation.connection)
        })
    {
        return Err(error("gateway_observation_connection_changed"));
    }
    persistence::insert_observation(tx, observation)
}

/// Tells whether the provider's latest word on a connection is a rejected sign-in, however
/// old, so an account whose sign-in was refused waits for a fresh sign-in, not a timer.
/// Inputs: the database and the connection. Output: true while that rejection is the
/// connection's newest observation.
pub(crate) fn sign_in_rejected(
    connection: &Connection,
    model: &ModelConnection,
) -> Result<bool, EngineError> {
    let revision = connection_revision(model)?;
    Ok(persistence::latest_observation(connection, &revision)?
        .is_some_and(|observation| observation.kind == ObservationKind::InvalidAuthentication))
}

/// Supersedes a rejected sign-in once the account signed in afresh or got a new API key, so
/// its next turn may run at once instead of waiting out the failure hold. Inputs: the transaction, the
/// connection and the time. Output: an unknown-health observation when the newest one
/// was a rejection; nothing otherwise.
pub(crate) fn sign_in_renewed(
    tx: &Transaction<'_>,
    model: &ModelConnection,
    now_ms: u64,
) -> Result<(), EngineError> {
    let revision = connection_revision(model)?;
    let Some(latest) = persistence::latest_observation(tx, &revision)? else {
        return Ok(());
    };
    if latest.kind != ObservationKind::InvalidAuthentication {
        return Ok(());
    }
    let observed_at_ms = now_ms.max(latest.observed_at_ms);
    let observation = Observation {
        id: RequestId::new(format!(
            "sign-in:{}",
            kernel_common::hash(format!("{revision}\n{}", latest.sequence).as_bytes())
        ))
        .map_err(error)?,
        connection: model.clone(),
        sequence: latest
            .sequence
            .checked_add(1)
            .ok_or_else(|| error("gateway_observation_bounds"))?,
        observed_at_ms,
        valid_until_ms: observed_at_ms
            .checked_add(FAILURE_HOLD_MS)
            .ok_or_else(|| error("gateway_observation_bounds"))?,
        kind: ObservationKind::Unknown,
    };
    validate_observation(&observation)?;
    persistence::insert_observation(tx, &observation)
}

pub fn connection_state(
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
    validate_observation(&observation)?;
    if now_ms < observation.observed_at_ms {
        return Ok(state);
    }
    state.cooldown_until_ms =
        persistence::active_cooldown(connection, &revision, &observation, now_ms)?;
    if now_ms >= observation.valid_until_ms {
        return Ok(state);
    }
    gateway::read_into(&mut state, observation.kind);
    assert_eq!(state.observed_at_ms, Some(observation.observed_at_ms));
    assert!(state.cooldown_until_ms.is_none_or(|until| until > now_ms));
    Ok(state)
}

fn validate_authority(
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
    gateway::authority(config, request)
}

fn live_connection(
    current: &EffectiveConfig,
    request: &AttemptRequest,
    connection: &ModelConnection,
) -> Result<(), EngineError> {
    validate_pool_scope(
        current,
        &request.pool_ref,
        &request.project_id,
        &request.role,
        &connection.account_ref,
    )
    .map_err(error)?;
    let catalog = current.settings.model_access.as_ref().unwrap();
    let pool = catalog
        .pools
        .iter()
        .find(|pool| pool.id == request.pool_ref)
        .unwrap();
    if !pool.members.contains(&connection.id)
        || !catalog.connections.iter().any(|live| live == connection)
    {
        return Err(error("gateway_connection_changed_or_denied"));
    }
    assert!(catalog.accounts.contains(&connection.account_ref));
    assert!(pool.members.contains(&connection.id));
    Ok(())
}

fn previous_accounts(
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
        gateway::prior_failover(prior.completion.as_ref(), now_ms)?;
        if !accounts.insert(prior.connection.account_ref.clone()) {
            return Err(error("gateway_attempt_cycle"));
        }
        previous = prior.request.previous_attempt;
    }
    assert!(accounts.len() <= ATTEMPTS_MAX);
    assert_eq!(accounts.is_empty(), request.previous_attempt.is_none());
    Ok(accounts)
}

pub fn begin_attempt(
    tx: &Transaction<'_>,
    pinned: &EffectiveConfig,
    current: &EffectiveConfig,
    request: &AttemptRequest,
    now_ms: u64,
) -> Result<AttemptStart, EngineError> {
    begin_attempt_for(
        tx,
        pinned,
        current,
        request,
        now_ms,
        AttemptPurpose::Ordinary,
    )
}

pub(crate) fn begin_initial_conversation_attempt(
    tx: &Transaction<'_>,
    pinned: &EffectiveConfig,
    current: &EffectiveConfig,
    request: &AttemptRequest,
    auth: InitialConversationAuth<'_>,
    now_ms: u64,
) -> Result<AttemptStart, EngineError> {
    begin_attempt_for(
        tx,
        pinned,
        current,
        request,
        now_ms,
        AttemptPurpose::InitialConversation(auth),
    )
}

pub(crate) fn begin_configured_initial_conversation_attempt(
    tx: &Transaction<'_>,
    pinned: &EffectiveConfig,
    current: &EffectiveConfig,
    request: &AttemptRequest,
    auth: ConfiguredInitialConversationAuth<'_>,
    now_ms: u64,
) -> Result<AttemptStart, EngineError> {
    begin_attempt_for(
        tx,
        pinned,
        current,
        request,
        now_ms,
        AttemptPurpose::ConfiguredInitialConversation(auth),
    )
}

/// Begins a listed master's first attempt on a turn on the account its proof names, as an
/// RCLI master's begins on its configured profile (DEC-180 T20 Q7). Inputs: the transaction,
/// the pinned and current settings, the request, the proof and the time. Output: the attempt,
/// or the gateway's refusal.
pub(crate) fn begin_listed_initial_conversation_attempt(
    tx: &Transaction<'_>,
    pinned: &EffectiveConfig,
    current: &EffectiveConfig,
    request: &AttemptRequest,
    auth: ListedInitialConversationAuth<'_>,
    now_ms: u64,
) -> Result<AttemptStart, EngineError> {
    begin_attempt_for(
        tx,
        pinned,
        current,
        request,
        now_ms,
        AttemptPurpose::ListedInitialConversation(auth),
    )
}

fn validate_initial_conversation(
    pinned: &EffectiveConfig,
    current: &EffectiveConfig,
    request: &AttemptRequest,
    auth: &InitialConversationAuth<'_>,
) -> Result<(), EngineError> {
    if request.role != Role::ProjectLeader
        || !request.route.required_capabilities.is_empty()
        || request.previous_attempt.is_some()
    {
        return Err(error("gateway_initial_conversation_scope"));
    }
    let method_matches = match &auth.fact.action {
        NativeAuthAction::SignIn {
            method:
                NativeAuthMethod::CodexBrowser
                | NativeAuthMethod::CodexDeviceCode
                | NativeAuthMethod::CodexExisting,
        } => auth.binding.connection.harness.as_str() == "codex",
        NativeAuthAction::SignIn {
            method: NativeAuthMethod::ClaudeOfficial | NativeAuthMethod::ClaudeExisting,
        } => auth.binding.connection.harness.as_str() == "claude",
        NativeAuthAction::Logout => false,
    };
    if auth.fact.phase != NativeAuthPhase::AuthenticatedObserved || !method_matches {
        return Err(error("gateway_initial_authentication_required"));
    }
    if auth.generation == 0
        || auth.fact.generation != auth.generation
        || &auth.fact.binding != auth.binding
        || auth.binding.connection.account_ref != request.route.account_ref
        || !matches!(
            auth.binding.connection.auth,
            crate::config::ModelAuthentication::NativeManaged { .. }
        )
        || !pinned
            .settings
            .model_access
            .as_ref()
            .is_some_and(|catalog| catalog.connections.contains(&auth.binding.connection))
    {
        return Err(error("gateway_initial_authentication_stale"));
    }
    live_connection(current, request, &auth.binding.connection)?;
    assert_eq!(auth.fact.generation, auth.generation);
    assert_eq!(&auth.fact.binding, auth.binding);
    Ok(())
}

fn begin_attempt_for(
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
    validate_authority(pinned, request)?;
    validate_authority(current, request)?;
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
    let previous = previous_accounts(tx, pinned, request, now_ms)?;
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
    let (connection, choice) = gateway::choose(
        &gateway::Ask {
            pinned,
            current,
            pool,
            live_pool,
            binding: initial.as_ref().map(|binding| &binding.connection),
            request,
            previous: &previous,
            initial: initial.is_some(),
            now_ms,
        },
        |connection| {
            if let Err(failure) = live_connection(current, request, connection) {
                return Ok(Probe::Denied(failure));
            }
            connection_state(tx, connection, now_ms).map(Probe::Read)
        },
    )?;
    let attempt = Attempt {
        request: request.clone(),
        config_id: pinned.id.clone(),
        connection: connection.clone(),
        connection_revision: connection_revision(connection)?,
        selected_at_ms: now_ms,
        reasons: gateway::reasons(&choice),
        completion: None,
    };
    persistence::insert_attempt(tx, &attempt)?;
    assert_eq!(attempt.config_id, pinned.id);
    assert!(pool.members.contains(&attempt.connection.id));
    Ok(AttemptStart {
        attempt,
        replayed: false,
    })
}

pub fn finish_attempt(
    tx: &Transaction<'_>,
    id: &RequestId,
    completion: &AttemptCompletion,
) -> Result<(), EngineError> {
    finish_attempt_inner(tx, id, completion, true)
}

pub(crate) fn finish_attempt_without_observation(
    tx: &Transaction<'_>,
    id: &RequestId,
    completion: &AttemptCompletion,
) -> Result<(), EngineError> {
    finish_attempt_inner(tx, id, completion, false)
}

fn finish_attempt_inner(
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
    gateway::completion_bounds(attempt.selected_at_ms, completion)?;
    if record_observation && let AttemptOutcome::Failed(kind) = &completion.outcome {
        let latest = persistence::latest_observation(tx, &attempt.connection_revision)?;
        let (sequence, observed_at_ms, valid_until_ms, kind) =
            gateway::failure_observation(kind, completion, latest.as_ref())?;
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
        validate_observation(&observation)?;
        persistence::insert_observation(tx, &observation)?;
    }
    if record_observation && completion.outcome == AttemptOutcome::Succeeded {
        record_success_observation(tx, id, &attempt, completion)?;
    }
    persistence::complete_attempt(tx, id, completion)?;
    let stored = read_attempt(tx, id)?.ok_or_else(|| error("gateway_attempt_missing"))?;
    assert_eq!(stored.connection, attempt.connection);
    assert_eq!(stored.completion.as_ref(), Some(completion));
    Ok(())
}

/// Records that a connection answered successfully, so later attempts see it as ready.
/// Inputs: the transaction, the finished attempt and its successful completion.
/// Output: Ok after inserting a Ready observation that keeps the previously observed
/// capabilities and leaves quota unknown; a newer existing observation is left unchanged.
fn record_success_observation(
    tx: &Transaction<'_>,
    id: &RequestId,
    attempt: &Attempt,
    completion: &AttemptCompletion,
) -> Result<(), EngineError> {
    assert_eq!(completion.outcome, AttemptOutcome::Succeeded);
    let latest = persistence::latest_observation(tx, &attempt.connection_revision)?;
    let Some((sequence, observed_at_ms, valid_until_ms)) =
        gateway::success_observation(completion.finished_at_ms, latest.as_ref())?
    else {
        return Ok(());
    };
    let capabilities = match latest.map(|value| value.kind) {
        Some(ObservationKind::Ready { capabilities, .. }) => capabilities,
        Some(
            ObservationKind::QuotaExhausted { .. }
            | ObservationKind::RateLimited { .. }
            | ObservationKind::InvalidAuthentication
            | ObservationKind::TransientFailure { .. }
            | ObservationKind::Unknown,
        )
        | None => Vec::new(),
    };
    let observation = Observation {
        id: RequestId::new(format!(
            "success:{}",
            kernel_common::hash(id.as_str().as_bytes())
        ))
        .map_err(error)?,
        connection: attempt.connection.clone(),
        sequence,
        observed_at_ms,
        valid_until_ms,
        kind: ObservationKind::Ready {
            remaining: None,
            capabilities,
        },
    };
    validate_observation(&observation)?;
    persistence::insert_observation(tx, &observation)
}

pub fn read_attempt(
    connection: &Connection,
    id: &RequestId,
) -> Result<Option<Attempt>, EngineError> {
    persistence::read_attempt(connection, id)
}
