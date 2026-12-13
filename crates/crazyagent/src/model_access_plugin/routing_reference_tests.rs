#[path = "routing_tests.rs"]
mod routing_tests;
use crate::config::{EffectiveConfig, ModelConnection};
use crate::coordination::Role;
use crate::protocol::{CredentialRef, ProjectId};
use crate::routing::{
    AdmittedTarget, QueueEntry, RouteDecision, RouteError, RouteRequest, SchedulingPolicy, Usage,
};
use std::collections::BTreeSet;

pub(crate) fn reference_validate_pool_scope(
    config: &EffectiveConfig,
    pool_ref: &CredentialRef,
    project: &ProjectId,
    role: &Role,
    account: &CredentialRef,
) -> Result<(), RouteError> {
    let catalog = config
        .settings
        .model_access
        .as_ref()
        .ok_or_else(|| RouteError("route_pool_missing".into()))?;
    let pool = catalog
        .pools
        .iter()
        .find(|pool| &pool.id == pool_ref)
        .ok_or_else(|| RouteError("route_pool_missing".into()))?;
    let role = match role {
        Role::WorkspaceLeader => "workspace_leader",
        Role::ProjectLeader => "project_leader",
        Role::Worker => "worker",
        Role::NativeDescendant => "native_descendant",
    };
    if !pool
        .projects
        .iter()
        .any(|id| id.as_str() == project.as_str())
        || !pool.roles.iter().any(|id| id.as_str() == role)
    {
        return Err(RouteError("route_pool_scope_denied".into()));
    }
    if !config.settings.routing.approved_accounts.contains(account) {
        return Err(RouteError("route_account_denied".into()));
    }
    if !catalog.connections.iter().any(|connection| {
        &connection.account_ref == account && pool.members.contains(&connection.id)
    }) {
        return Err(RouteError("route_pool_account_denied".into()));
    }
    Ok(())
}

pub(crate) fn reference_select_pool_connection<'a>(
    config: &'a EffectiveConfig,
    pool_ref: &CredentialRef,
    project: &ProjectId,
    role: &Role,
    account: &CredentialRef,
) -> Result<&'a ModelConnection, RouteError> {
    reference_validate_pool_scope(config, pool_ref, project, role, account)?;
    let catalog = config.settings.model_access.as_ref().unwrap();
    let pool = catalog
        .pools
        .iter()
        .find(|pool| &pool.id == pool_ref)
        .unwrap();
    let mut matching = catalog.connections.iter().filter(|connection| {
        &connection.account_ref == account && pool.members.contains(&connection.id)
    });
    let connection = matching
        .next()
        .ok_or_else(|| RouteError("route_pool_account_denied".into()))?;
    if matching.next().is_some() {
        return Err(RouteError("route_pool_connection_ambiguous".into()));
    }
    Ok(connection)
}
pub fn reference_route(
    request: &RouteRequest,
    config: &EffectiveConfig,
) -> Result<RouteDecision, RouteError> {
    reference_select(request, config, &[])
}

fn reference_select(
    request: &RouteRequest,
    config: &EffectiveConfig,
    targets: &[AdmittedTarget],
) -> Result<RouteDecision, RouteError> {
    request.validate().map_err(RouteError)?;
    config.settings.routing.validate().map_err(RouteError)?;
    if !config
        .settings
        .routing
        .approved_accounts
        .contains(&request.account_ref)
    {
        return Err(RouteError("route_account_denied".into()));
    }
    assert!(targets.len() <= 64);
    assert_eq!(
        targets
            .iter()
            .map(|t| &t.profile)
            .collect::<BTreeSet<_>>()
            .len(),
        targets.len()
    );
    if !request
        .resources
        .fits(&config.settings.routing.task_capacity)
    {
        return Err(RouteError("resource_budget_exhausted".into()));
    }
    if [&request.preferred_target, &request.required_target]
        .into_iter()
        .flatten()
        .any(|target| !reference_authorized_target(config, target))
    {
        return Err(RouteError("route_scope_denied".into()));
    }
    if targets.is_empty() {
        return Err(RouteError("native_admission_unavailable".into()));
    }
    let candidates = reference_candidate_order(request, config);
    for (index, profile) in candidates.iter().enumerate() {
        let Some(target) = targets.iter().find(|t| &t.profile == *profile) else {
            continue;
        };
        if !reference_eligible(request, config, target) {
            continue;
        }
        assert!(!target.provenance.is_empty());
        let reason = if request.required_target.is_some() {
            "required_target"
        } else if index == 0 {
            "approved_preference"
        } else {
            "approved_fallback"
        };
        return Ok(reference_decision(request, config, target, reason));
    }
    Err(RouteError(
        if request.required_target.is_some() {
            "required_target_unavailable"
        } else {
            "no_eligible_target"
        }
        .into(),
    ))
}

fn reference_authorized_target(config: &EffectiveConfig, target: &CredentialRef) -> bool {
    config.settings.allowed_destinations.contains(target)
        && !config.settings.revoked_destinations.contains(target)
}

fn reference_eligible(request: &RouteRequest, config: &EffectiveConfig, target: &AdmittedTarget) -> bool {
    reference_authorized_target(config, &target.profile)
        && target.account == request.account_ref
        && request
            .required_capabilities
            .iter()
            .all(|c| target.capabilities.contains(c))
        && target
            .remaining
            .as_ref()
            .is_some_and(|remaining| request.resources.fits(remaining))
}

fn reference_decision(
    request: &RouteRequest,
    config: &EffectiveConfig,
    target: &AdmittedTarget,
    reason: &str,
) -> RouteDecision {
    RouteDecision {
        target_profile_ref: target.profile.clone(),
        reasons: vec![
            reason.into(),
            target.provenance.clone(),
            "known_capacity_checked".into(),
        ],
        budget_ref: request.budget_ref.clone(),
        config_id: config.id.clone(),
        usage: Usage::Unavailable {
            provenance: "native_usage_not_observed".into(),
        },
    }
}

fn reference_candidate_order<'a>(
    request: &'a RouteRequest,
    config: &'a EffectiveConfig,
) -> Vec<&'a CredentialRef> {
    if let Some(required) = &request.required_target {
        return vec![required];
    }
    let mut candidates: Vec<_> = request.preferred_target.iter().collect();
    for profile in config
        .settings
        .routing
        .preference_order
        .iter()
        .chain(config.settings.allowed_destinations.iter())
    {
        if !candidates.contains(&profile) {
            candidates.push(profile);
        }
    }
    if !config.settings.routing.fallback_allowed {
        candidates.truncate(1);
    }
    assert!(candidates.len() <= 129);
    candidates
}
pub fn reference_order_queue(entries: &mut [QueueEntry], policy: &SchedulingPolicy) {
    entries.sort_by(|a, b| {
        let rank = match policy {
            SchedulingPolicy::FairShare => (u128::from(a.allocated_slots)
                * u128::from(b.priority_weight))
            .cmp(&(u128::from(b.allocated_slots) * u128::from(a.priority_weight))),
            SchedulingPolicy::StrictPriority => b.priority_weight.cmp(&a.priority_weight),
        };
        rank.then(a.queued_revision.cmp(&b.queued_revision))
            .then(a.project_id.cmp(&b.project_id))
    });
}
