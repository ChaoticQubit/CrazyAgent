use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;

/// The text of an id the caller owns, so the views borrow the caller's ids as they are.
pub trait Text {
    /// The id's text. Input: the id. Output: its text.
    fn text(&self) -> &str;
}

/// The second reason of every route decision: the target's known capacity was checked.
pub const CAPACITY_CHECKED: &str = "known_capacity_checked";

/// The provenance of a route decision's usage, which no native harness reports yet.
pub const USAGE_NOT_OBSERVED: &str = "native_usage_not_observed";

/// A resource budget as its seven dimensions: slots, CPU milliseconds, memory MiB,
/// processes, output bytes, wall time milliseconds and spend microunits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget(pub [u64; 7]);

/// Who asks for a pool account: the workspace leader, a project leader, a worker or a
/// harness's own descendant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    WorkspaceLeader,
    ProjectLeader,
    Worker,
    NativeDescendant,
}

/// How the work queue ranks projects: by fair share of slots or by strict priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheduling {
    FairShare,
    StrictPriority,
}

/// Why a route or pool account check refused, each with the text callers match on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteFailure {
    PoolMissing,
    PoolScopeDenied,
    AccountDenied,
    PoolAccountDenied,
    PoolConnectionAmbiguous,
    BudgetExhausted,
    ScopeDenied,
    AdmissionUnavailable,
    RequiredTargetUnavailable,
    NoEligibleTarget,
}

impl RouteFailure {
    /// The refusal's text. Input: the refusal. Output: its text.
    pub fn text(self) -> &'static str {
        match self {
            Self::PoolMissing => "route_pool_missing",
            Self::PoolScopeDenied => "route_pool_scope_denied",
            Self::AccountDenied => "route_account_denied",
            Self::PoolAccountDenied => "route_pool_account_denied",
            Self::PoolConnectionAmbiguous => "route_pool_connection_ambiguous",
            Self::BudgetExhausted => "resource_budget_exhausted",
            Self::ScopeDenied => "route_scope_denied",
            Self::AdmissionUnavailable => "native_admission_unavailable",
            Self::RequiredTargetUnavailable => "required_target_unavailable",
            Self::NoEligibleTarget => "no_eligible_target",
        }
    }
}

/// One model connection as the pool check reads it, in the caller's own type: its id
/// and its account.
pub trait ConnectionRead<I> {
    /// The connection's id. Input: the connection. Output: the id.
    fn id(&self) -> &I;
    /// The connection's account. Input: the connection. Output: the account.
    fn account(&self) -> &I;
}

/// One account pool as the pool check reads it, in the caller's own type: its id,
/// members, projects and roles.
pub trait PoolRead<I> {
    /// The pool's id. Input: the pool. Output: the id.
    fn id(&self) -> &I;
    /// The pool's member connection ids. Input: the pool. Output: the ids.
    fn members(&self) -> &[I];
    /// The projects the pool serves. Input: the pool. Output: the project ids.
    fn projects(&self) -> &[I];
    /// The role words the pool allows. Input: the pool. Output: the words.
    fn roles(&self) -> &[I];
}

/// The model access catalog as the pool check reads it: the caller's connection and pool
/// slices, read in place.
#[derive(Debug, Clone, Copy)]
pub struct Catalog<'a, C, P> {
    pub connections: &'a [C],
    pub pools: &'a [P],
}

/// The routing settings a route reads: approved accounts, the preference order, whether
/// fallback is allowed, the per-task capacity and the allowed and revoked destinations.
#[derive(Debug, Clone, Copy)]
pub struct Policy<'a, I> {
    pub approved_accounts: &'a [I],
    pub preference_order: &'a [I],
    pub fallback_allowed: bool,
    pub task_capacity: Budget,
    pub allowed: &'a [I],
    pub revoked: &'a [I],
}

/// One route request: its preferred and required targets, capabilities, account and the
/// resources it needs.
#[derive(Debug, Clone, Copy)]
pub struct Request<'a, I> {
    pub preferred: Option<&'a I>,
    pub required: Option<&'a I>,
    pub capabilities: &'a [String],
    pub account: &'a I,
    pub resources: Budget,
}

/// One admitted target as the route reads it, in the caller's own type: its profile,
/// account, capabilities, remaining budget when known and where its admission came from.
pub trait TargetRead<I> {
    /// The target's profile. Input: the target. Output: the profile id.
    fn profile(&self) -> &I;
    /// The target's account. Input: the target. Output: the account id.
    fn account(&self) -> &I;
    /// The target's capabilities. Input: the target. Output: the capability set.
    fn capabilities(&self) -> &BTreeSet<String>;
    /// The target's remaining budget, when known. Input: the target. Output: the budget.
    fn remaining(&self) -> Option<Budget>;
    /// Where the target's admission came from. Input: the target. Output: the text.
    fn provenance(&self) -> &str;
}

/// The chosen target: its index into the caller's targets and the first reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decision {
    pub target: usize,
    pub reason: &'static str,
}

/// One queued project as the queue order reads it.
#[derive(Debug, Clone, Copy)]
pub struct QueueKey<'a> {
    pub project: &'a str,
    pub priority_weight: u16,
    pub allocated_slots: u64,
    pub queued_revision: u64,
}

/// Whether `used` fits under `limit` in every dimension. Inputs: the two budgets.
/// Output: true when no dimension is over.
pub fn fits(used: &Budget, limit: &Budget) -> bool {
    used.0.iter().zip(limit.0).all(|(used, cap)| *used <= cap)
}

/// The settings word for a role. Input: the role. Output: the word pools list.
fn role_word(role: Role) -> &'static str {
    match role {
        Role::WorkspaceLeader => "workspace_leader",
        Role::ProjectLeader => "project_leader",
        Role::Worker => "worker",
        Role::NativeDescendant => "native_descendant",
    }
}

/// Checks that a pool lets this project and role use this approved account through one
/// of its members. Inputs: the catalog when set, the approved accounts, the pool, the
/// project, the role and the account. Output: nothing, or why it is refused.
pub fn validate_pool_scope<I: Text + Ord, C: ConnectionRead<I>, P: PoolRead<I>>(
    catalog: Option<&Catalog<'_, C, P>>,
    approved_accounts: &[I],
    pool_ref: &I,
    project: &str,
    role: Role,
    account: &I,
) -> Result<(), RouteFailure> {
    let catalog = catalog.ok_or(RouteFailure::PoolMissing)?;
    let pool = catalog
        .pools
        .iter()
        .find(|pool| pool.id() == pool_ref)
        .ok_or(RouteFailure::PoolMissing)?;
    let role = role_word(role);
    if !pool.projects().iter().any(|id| id.text() == project)
        || !pool.roles().iter().any(|id| id.text() == role)
    {
        return Err(RouteFailure::PoolScopeDenied);
    }
    if !approved_accounts.contains(account) {
        return Err(RouteFailure::AccountDenied);
    }
    if !catalog.connections.iter().any(|connection| {
        connection.account() == account && pool.members().contains(connection.id())
    }) {
        return Err(RouteFailure::PoolAccountDenied);
    }
    Ok(())
}

/// The one pool member connection on this account, after the scope check. Inputs: as
/// `validate_pool_scope`. Output: the connection's index into the catalog, or why none
/// or more than one is.
pub fn select_pool_connection<I: Text + Ord, C: ConnectionRead<I>, P: PoolRead<I>>(
    catalog: Option<&Catalog<'_, C, P>>,
    approved_accounts: &[I],
    pool_ref: &I,
    project: &str,
    role: Role,
    account: &I,
) -> Result<usize, RouteFailure> {
    validate_pool_scope(catalog, approved_accounts, pool_ref, project, role, account)?;
    let catalog = catalog.unwrap();
    let pool = catalog
        .pools
        .iter()
        .find(|pool| pool.id() == pool_ref)
        .unwrap();
    let mut matching = catalog
        .connections
        .iter()
        .enumerate()
        .filter(|(_, connection)| {
            connection.account() == account && pool.members().contains(connection.id())
        })
        .map(|(at, _)| at);
    let connection = matching.next().ok_or(RouteFailure::PoolAccountDenied)?;
    if matching.next().is_some() {
        return Err(RouteFailure::PoolConnectionAmbiguous);
    }
    assert!(connection < catalog.connections.len());
    Ok(connection)
}

/// Picks the first eligible target in candidate order. The caller has already checked the
/// request and the policy themselves. Inputs: the request, the policy and the admitted
/// targets, at most 64 with distinct profiles. Output: the chosen target and why, or why
/// none is.
pub fn select<I: Ord, T: TargetRead<I>>(
    request: &Request<'_, I>,
    policy: &Policy<'_, I>,
    targets: &[T],
) -> Result<Decision, RouteFailure> {
    if !policy.approved_accounts.contains(request.account) {
        return Err(RouteFailure::AccountDenied);
    }
    assert!(targets.len() <= 64);
    assert_eq!(
        targets
            .iter()
            .map(|t| t.profile())
            .collect::<BTreeSet<_>>()
            .len(),
        targets.len()
    );
    if !fits(&request.resources, &policy.task_capacity) {
        return Err(RouteFailure::BudgetExhausted);
    }
    if [request.preferred, request.required]
        .into_iter()
        .flatten()
        .any(|target| !authorized_target(policy, target))
    {
        return Err(RouteFailure::ScopeDenied);
    }
    if targets.is_empty() {
        return Err(RouteFailure::AdmissionUnavailable);
    }
    let candidates = candidate_order(request, policy);
    for (index, profile) in candidates.iter().enumerate() {
        let Some(at) = targets.iter().position(|t| t.profile() == *profile) else {
            continue;
        };
        assert!(at < targets.len());
        let target = &targets[at];
        if !eligible(request, policy, target) {
            continue;
        }
        assert!(!target.provenance().is_empty());
        let reason = if request.required.is_some() {
            "required_target"
        } else if index == 0 {
            "approved_preference"
        } else {
            "approved_fallback"
        };
        return Ok(Decision { target: at, reason });
    }
    Err(if request.required.is_some() {
        RouteFailure::RequiredTargetUnavailable
    } else {
        RouteFailure::NoEligibleTarget
    })
}

/// Whether a destination is allowed and not revoked. Inputs: the policy and the
/// destination. Output: true when it may be routed to.
fn authorized_target<I: Ord>(policy: &Policy<'_, I>, target: &I) -> bool {
    policy.allowed.contains(target) && !policy.revoked.contains(target)
}

/// Whether a target may take this request: authorized, on the request's account, with
/// every capability asked for, and with a known remaining budget the request fits.
/// Inputs: the request, the policy and the target. Output: true when eligible.
fn eligible<I: Ord, T: TargetRead<I>>(
    request: &Request<'_, I>,
    policy: &Policy<'_, I>,
    target: &T,
) -> bool {
    authorized_target(policy, target.profile())
        && target.account() == request.account
        && request
            .capabilities
            .iter()
            .all(|c| target.capabilities().contains(c))
        && target
            .remaining()
            .is_some_and(|remaining| fits(&request.resources, &remaining))
}

/// The profiles to try in order: the required target alone, or the preferred target,
/// then the preference order, then the allowed destinations, each once, cut to the first
/// when fallback is off. Inputs: the request and the policy. Output: the profiles.
fn candidate_order<'a, I: Ord>(request: &Request<'a, I>, policy: &Policy<'a, I>) -> Vec<&'a I> {
    if let Some(required) = request.required {
        return vec![required];
    }
    let mut seen = BTreeSet::new();
    let wanted = if policy.fallback_allowed {
        usize::MAX
    } else {
        1
    };
    let candidates: Vec<&I> = request
        .preferred
        .into_iter()
        .chain(policy.preference_order)
        .chain(policy.allowed)
        .filter(|profile| seen.insert(*profile))
        .take(wanted)
        .collect();
    assert!(candidates.len() <= 129);
    candidates
}

/// The queue order of two projects: fewer slots per weight first under fair share, or
/// higher weight first under strict priority, then the earlier revision, then the project
/// id. Inputs: the two projects and the policy. Output: their order.
pub fn queue_order(a: &QueueKey<'_>, b: &QueueKey<'_>, scheduling: Scheduling) -> Ordering {
    let crossed = |one: &QueueKey<'_>, other: &QueueKey<'_>| {
        u128::from(one.allocated_slots) * u128::from(other.priority_weight)
    };
    let standing = |key: &QueueKey<'_>, other: &QueueKey<'_>| {
        let turn = match scheduling {
            Scheduling::FairShare => (crossed(key, other), 0),
            Scheduling::StrictPriority => (0, u16::MAX - key.priority_weight),
        };
        (turn, key.queued_revision)
    };
    standing(a, b)
        .cmp(&standing(b, a))
        .then_with(|| a.project.cmp(b.project))
}

#[cfg(test)]
mod tests;
