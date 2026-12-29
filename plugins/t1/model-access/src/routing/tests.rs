use super::{
    Budget, Catalog, ConnectionRead, Decision, Policy, PoolRead, Request, Role, RouteFailure,
    TargetRead, Text, select, select_pool_connection, validate_pool_scope,
};
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// A test id over static text, ordered by its text.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Id(&'static str);

impl Text for Id {
    fn text(&self) -> &str {
        self.0
    }
}

/// A test connection: its id and its account.
struct Conn {
    id: Id,
    account: Id,
}

impl ConnectionRead<Id> for Conn {
    fn id(&self) -> &Id {
        &self.id
    }

    fn account(&self) -> &Id {
        &self.account
    }
}

/// A test pool: its id, members, projects and roles.
struct Group {
    id: Id,
    members: Vec<Id>,
    projects: Vec<Id>,
    roles: Vec<Id>,
}

impl PoolRead<Id> for Group {
    fn id(&self) -> &Id {
        &self.id
    }

    fn members(&self) -> &[Id] {
        &self.members
    }

    fn projects(&self) -> &[Id] {
        &self.projects
    }

    fn roles(&self) -> &[Id] {
        &self.roles
    }
}

/// A test target: its profile, account, capabilities, remaining budget and provenance.
struct Tgt {
    profile: Id,
    account: Id,
    capabilities: BTreeSet<String>,
    remaining: Option<Budget>,
    provenance: &'static str,
}

impl TargetRead<Id> for Tgt {
    fn profile(&self) -> &Id {
        &self.profile
    }

    fn account(&self) -> &Id {
        &self.account
    }

    fn capabilities(&self) -> &BTreeSet<String> {
        &self.capabilities
    }

    fn remaining(&self) -> Option<Budget> {
        self.remaining
    }

    fn provenance(&self) -> &str {
        self.provenance
    }
}

/// A pool over `members` for the project `proj` and the worker role. Output: the pool.
fn group(id: &'static str, members: &[&'static str]) -> Group {
    Group {
        id: Id(id),
        members: members.iter().copied().map(Id).collect(),
        projects: vec![Id("proj")],
        roles: vec![Id("worker")],
    }
}

/// Both pool checks over the test catalog with three approved accounts. Inputs: the
/// catalog, the pool, project, role and account. Output: the scope check and the
/// selected index, each as its refusal text when refused.
fn checks(
    catalog: Option<&Catalog<'_, Conn, Group>>,
    pool: &'static str,
    project: &str,
    role: Role,
    account: &'static str,
) -> (Result<(), &'static str>, Result<usize, &'static str>) {
    let approved = [Id("acct-a"), Id("acct-b"), Id("acct-c")];
    let (pool, account) = (Id(pool), Id(account));
    (
        validate_pool_scope(catalog, &approved, &pool, project, role, &account)
            .map_err(RouteFailure::text),
        select_pool_connection(catalog, &approved, &pool, project, role, &account)
            .map_err(RouteFailure::text),
    )
}

/// The pool checks and the route pick read a caller's own connection, pool and target
/// types through the read traits, with the same refusal words and chosen indices as the
/// engine's equality cases. Output: none.
#[test]
fn the_routing_checks_read_any_catalog_and_targets_through_the_read_traits() {
    let connections = [
        Conn {
            id: Id("c-0"),
            account: Id("acct-a"),
        },
        Conn {
            id: Id("c-1"),
            account: Id("acct-b"),
        },
        Conn {
            id: Id("c-2"),
            account: Id("acct-b"),
        },
        Conn {
            id: Id("c-3"),
            account: Id("acct-c"),
        },
    ];
    let pools = [
        group("p-one", &["c-1", "c-3"]),
        group("p-two", &["c-1", "c-2"]),
    ];
    let catalog = Catalog {
        connections: &connections,
        pools: &pools,
    };
    let some = Some(&catalog);
    let worker = Role::Worker;
    let missing = "route_pool_missing";
    let scope = "route_pool_scope_denied";
    assert_eq!(
        checks(None, "p-one", "proj", worker, "acct-b"),
        (Err(missing), Err(missing))
    );
    assert_eq!(
        checks(some, "p-x", "proj", worker, "acct-b"),
        (Err(missing), Err(missing))
    );
    assert_eq!(
        checks(some, "p-one", "other", worker, "acct-b"),
        (Err(scope), Err(scope))
    );
    let leader = Role::WorkspaceLeader;
    assert_eq!(
        checks(some, "p-one", "proj", leader, "acct-b"),
        (Err(scope), Err(scope))
    );
    let denied = "route_account_denied";
    assert_eq!(
        checks(some, "p-one", "proj", worker, "acct-d"),
        (Err(denied), Err(denied))
    );
    let pool_denied = "route_pool_account_denied";
    let refused = checks(some, "p-one", "proj", worker, "acct-a");
    assert_eq!(refused, (Err(pool_denied), Err(pool_denied)));
    let ambiguous = Err("route_pool_connection_ambiguous");
    assert_eq!(
        checks(some, "p-two", "proj", worker, "acct-b"),
        (Ok(()), ambiguous)
    );
    assert_eq!(
        checks(some, "p-one", "proj", worker, "acct-b"),
        (Ok(()), Ok(1))
    );
    assert_eq!(
        checks(some, "p-one", "proj", worker, "acct-c"),
        (Ok(()), Ok(3))
    );

    let target = |profile, remaining| Tgt {
        profile: Id(profile),
        account: Id("acct-a"),
        capabilities: BTreeSet::new(),
        remaining,
        provenance: "admitted",
    };
    let roomy = Some(Budget([10; 7]));
    let targets = [
        target("t-a", roomy),
        target("t-b", None),
        target("t-c", roomy),
    ];
    let (approved, order) = ([Id("acct-a")], [Id("t-b"), Id("t-c")]);
    let allowed = [Id("t-a"), Id("t-b"), Id("t-c")];
    let policy = |fallback_allowed| Policy {
        approved_accounts: &approved,
        preference_order: &order,
        fallback_allowed,
        task_capacity: Budget([5; 7]),
        allowed: &allowed,
        revoked: &[],
    };
    let account = Id("acct-a");
    let (preferred, required) = (Id("t-a"), Id("t-b"));
    let ask = |preferred, required, need| Request {
        preferred,
        required,
        capabilities: &[],
        account: &account,
        resources: Budget([need; 7]),
    };
    let pick = |request: &Request<'_, Id>, fallback| {
        select(request, &policy(fallback), &targets).map_err(RouteFailure::text)
    };
    let chosen = |target, reason| Ok(Decision { target, reason });
    let first = chosen(0, "approved_preference");
    assert_eq!(pick(&ask(Some(&preferred), None, 1), true), first);
    assert_eq!(
        pick(&ask(None, None, 1), true),
        chosen(2, "approved_fallback")
    );
    let unavailable = Err("required_target_unavailable");
    assert_eq!(pick(&ask(None, Some(&required), 1), true), unavailable);
    let exhausted = Err("resource_budget_exhausted");
    assert_eq!(pick(&ask(Some(&preferred), None, 6), true), exhausted);
    assert_eq!(pick(&ask(None, None, 1), false), Err("no_eligible_target"));
}

#[test]
fn profiles_are_tried_once_each_required_alone_preferred_first() {
    let (a, b, c) = (Id("a"), Id("b"), Id("c"));
    let account = Id("account");
    let preference = [Id("b"), Id("a"), Id("b")];
    let allowed = [Id("a"), Id("c")];
    let mut policy = Policy {
        approved_accounts: &[],
        preference_order: &preference,
        fallback_allowed: true,
        task_capacity: Budget([0; 7]),
        allowed: &allowed,
        revoked: &[],
    };
    let mut request = Request {
        preferred: Some(&c),
        required: None,
        capabilities: &[],
        account: &account,
        resources: Budget([0; 7]),
    };
    assert_eq!(super::candidate_order(&request, &policy), [&c, &b, &a]);
    policy.fallback_allowed = false;
    assert_eq!(super::candidate_order(&request, &policy), [&c]);
    request.preferred = None;
    assert_eq!(super::candidate_order(&request, &policy), [&b]);
    request.required = Some(&a);
    assert_eq!(super::candidate_order(&request, &policy), [&a]);
}

#[test]
fn the_queue_ranks_by_share_or_priority_then_revision_then_project() {
    let key = |project, priority_weight, allocated_slots, queued_revision| super::QueueKey {
        project,
        priority_weight,
        allocated_slots,
        queued_revision,
    };
    let order = |a: super::QueueKey<'_>, b: super::QueueKey<'_>, fair: bool| {
        let scheduling = if fair {
            super::Scheduling::FairShare
        } else {
            super::Scheduling::StrictPriority
        };
        super::queue_order(&a, &b, scheduling)
    };
    use core::cmp::Ordering::{Equal, Greater, Less};
    assert_eq!(order(key("a", 4, 2, 9), key("b", 1, 1, 1), true), Less);
    assert_eq!(order(key("a", 1, 1, 1), key("b", 4, 9, 9), false), Greater);
    assert_eq!(order(key("a", 2, 2, 2), key("b", 1, 1, 1), true), Greater);
    assert_eq!(order(key("b", 1, 0, 1), key("a", 1, 0, 1), false), Greater);
    assert_eq!(order(key("a", 1, 0, 1), key("a", 1, 0, 1), false), Equal);
    assert_eq!(
        order(
            key("a", u16::MAX, u64::MAX, 1),
            key("b", 1, u64::MAX, 1),
            true
        ),
        Less
    );
}
