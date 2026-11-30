use crate::config::{AccountPool, EffectiveConfig, ModelConnection};
use crate::coordination::Role;
use crate::protocol::{CredentialRef, ProjectId};
use crate::routing::{
    AdmittedTarget, QueueEntry, RouteDecision, RouteError, RouteRequest, SchedulingPolicy, Usage,
};
use crazyagent_plugin_model_access::routing as plugin;

impl plugin::Text for CredentialRef {
    fn text(&self) -> &str {
        self.as_str()
    }
}

impl plugin::ConnectionRead<CredentialRef> for ModelConnection {
    fn id(&self) -> &CredentialRef {
        &self.id
    }

    fn account(&self) -> &CredentialRef {
        &self.account_ref
    }
}

impl plugin::PoolRead<CredentialRef> for AccountPool {
    fn id(&self) -> &CredentialRef {
        &self.id
    }

    fn members(&self) -> &[CredentialRef] {
        &self.members
    }

    fn projects(&self) -> &[CredentialRef] {
        &self.projects
    }

    fn roles(&self) -> &[CredentialRef] {
        &self.roles
    }
}

impl plugin::TargetRead<CredentialRef> for AdmittedTarget {
    fn profile(&self) -> &CredentialRef {
        &self.profile
    }

    fn account(&self) -> &CredentialRef {
        &self.account
    }

    fn capabilities(&self) -> &std::collections::BTreeSet<String> {
        &self.capabilities
    }

    fn remaining(&self) -> Option<plugin::Budget> {
        self.remaining
            .as_ref()
            .map(|remaining| plugin::Budget(remaining.dimensions()))
    }

    fn provenance(&self) -> &str {
        &self.provenance
    }
}

/// The plugin's role for an engine role. Input: the role. Output: its mirror.
fn role(role: &Role) -> plugin::Role {
    match role {
        Role::WorkspaceLeader => plugin::Role::WorkspaceLeader,
        Role::ProjectLeader => plugin::Role::ProjectLeader,
        Role::Worker => plugin::Role::Worker,
        Role::NativeDescendant => plugin::Role::NativeDescendant,
    }
}

/// The plugin's queue policy for an engine policy. Input: the policy. Output: its mirror.
fn scheduling(policy: &SchedulingPolicy) -> plugin::Scheduling {
    match policy {
        SchedulingPolicy::FairShare => plugin::Scheduling::FairShare,
        SchedulingPolicy::StrictPriority => plugin::Scheduling::StrictPriority,
    }
}

/// The engine error for a plugin refusal, with the same text. Input: the refusal.
/// Output: the error.
fn error(failure: plugin::RouteFailure) -> RouteError {
    RouteError(failure.text().into())
}

/// The engine catalog type as the plugin reads it, the config's own slices in place.
type Catalog<'a> = plugin::Catalog<'a, ModelConnection, AccountPool>;

/// Runs a pool check over the config's connection and pool slices, read in place with
/// no copy. Inputs: the config and the check over the catalog and the approved
/// accounts. Output: what the check returns.
fn with_catalog<T>(
    config: &EffectiveConfig,
    check: impl FnOnce(Option<&Catalog<'_>>, &[CredentialRef]) -> T,
) -> T {
    let approved = &config.settings.routing.approved_accounts;
    let Some(access) = config.settings.model_access.as_ref() else {
        return check(None, approved);
    };
    let catalog = plugin::Catalog {
        connections: &access.connections,
        pools: &access.pools,
    };
    check(Some(&catalog), approved)
}

/// Checks a pool account through the plugin. Inputs: the config, the pool, the project,
/// the role and the account. Output: nothing, or the refusal.
pub(crate) fn validate_pool_scope(
    config: &EffectiveConfig,
    pool_ref: &CredentialRef,
    project: &ProjectId,
    asker: &Role,
    account: &CredentialRef,
) -> Result<(), RouteError> {
    with_catalog(config, |catalog, approved| {
        plugin::validate_pool_scope(
            catalog,
            approved,
            pool_ref,
            project.as_str(),
            role(asker),
            account,
        )
    })
    .map_err(error)
}

/// The one pool member connection on an account, through the plugin. Inputs: as
/// `validate_pool_scope`. Output: the connection, or the refusal.
pub(crate) fn select_pool_connection<'a>(
    config: &'a EffectiveConfig,
    pool_ref: &CredentialRef,
    project: &ProjectId,
    asker: &Role,
    account: &CredentialRef,
) -> Result<&'a ModelConnection, RouteError> {
    let at = with_catalog(config, |catalog, approved| {
        plugin::select_pool_connection(
            catalog,
            approved,
            pool_ref,
            project.as_str(),
            role(asker),
            account,
        )
    })
    .map_err(error)?;
    Ok(&config.settings.model_access.as_ref().unwrap().connections[at])
}

/// Routes a request to an admitted target: the request and the routing policy are
/// checked first, then the plugin picks, and the decision carries the request's budget
/// and the config id. Inputs: the request, the config and at most 64 admitted targets.
/// Output: the decision, or the refusal.
pub(crate) fn select(
    request: &RouteRequest,
    config: &EffectiveConfig,
    targets: &[AdmittedTarget],
) -> Result<RouteDecision, RouteError> {
    request.validate().map_err(RouteError)?;
    config.settings.routing.validate().map_err(RouteError)?;
    let routing = &config.settings.routing;
    let policy = plugin::Policy {
        approved_accounts: &routing.approved_accounts,
        preference_order: &routing.preference_order,
        fallback_allowed: routing.fallback_allowed,
        task_capacity: plugin::Budget(routing.task_capacity.dimensions()),
        allowed: &config.settings.allowed_destinations,
        revoked: &config.settings.revoked_destinations,
    };
    let asked = plugin::Request {
        preferred: request.preferred_target.as_ref(),
        required: request.required_target.as_ref(),
        capabilities: &request.required_capabilities,
        account: &request.account_ref,
        resources: plugin::Budget(request.resources.dimensions()),
    };
    let chosen = plugin::select(&asked, &policy, targets).map_err(error)?;
    let target = &targets[chosen.target];
    Ok(RouteDecision {
        target_profile_ref: target.profile.clone(),
        reasons: vec![
            chosen.reason.into(),
            target.provenance.clone(),
            plugin::CAPACITY_CHECKED.into(),
        ],
        budget_ref: request.budget_ref.clone(),
        config_id: config.id.clone(),
        usage: Usage::Unavailable {
            provenance: plugin::USAGE_NOT_OBSERVED.into(),
        },
    })
}

/// One queued project as the plugin's queue order reads it. Input: the entry. Output:
/// its key, borrowing the project id.
fn key(entry: &QueueEntry) -> plugin::QueueKey<'_> {
    plugin::QueueKey {
        project: entry.project_id.as_str(),
        priority_weight: entry.priority_weight,
        allocated_slots: entry.allocated_slots,
        queued_revision: entry.queued_revision,
    }
}

/// Sorts the work queue through the plugin's order, a stable sort as before. Inputs: the
/// entries and the policy. Output: none; the entries are reordered in place.
pub(crate) fn order_queue(entries: &mut [QueueEntry], policy: &SchedulingPolicy) {
    let scheduling = scheduling(policy);
    entries.sort_by(|a, b| plugin::queue_order(&key(a), &key(b), scheduling));
}
