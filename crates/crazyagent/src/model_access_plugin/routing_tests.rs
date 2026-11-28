use super::{
    reference_order_queue, reference_route, reference_select, reference_select_pool_connection,
    reference_validate_pool_scope,
};
use crate::config::{
    AccountPool, EffectiveConfig, ModelAccess, ModelAuthentication, ModelConnection, ModelEndpoint,
    ModelReference,
};
use crate::coordination::Role;
use crate::model_access_plugin::routing as adapter;
use crate::protocol::{CredentialRef, ProjectId};
use crate::routing::{AdmittedTarget, QueueEntry, ResourceBudget, RouteRequest, SchedulingPolicy};
use crazyagent_plugin_model_access::routing::RouteFailure;
use std::collections::BTreeSet;

/// One engine id. Input: the text. Output: the id.
fn id(text: &str) -> CredentialRef {
    CredentialRef::new(text).unwrap()
}

/// A resolved config with default routing, kept alive by its folder. Output: the folder
/// guard and the config.
fn base() -> (tempfile::TempDir, EffectiveConfig) {
    let root = tempfile::tempdir().unwrap();
    let global = root.path().join("g");
    std::fs::write(&global, "allowed_destinations=['p0']\n").unwrap();
    let config = crate::config::resolve_config(&global, &root.path().join("p")).unwrap();
    (root, config)
}

/// Profile `at`. Output: the id.
fn profile(at: usize) -> CredentialRef {
    id(&format!("p{at}"))
}

/// `size` admitted targets, where target `i` is eligible unless `i % 5` puts it on another
/// account, without the capability, without a known budget, or with an empty one.
/// Output: the targets.
fn targets(size: usize, capacity: &ResourceBudget) -> Vec<AdmittedTarget> {
    (0..size)
        .map(|at| AdmittedTarget {
            profile: profile(at),
            account: id(if at % 5 == 1 { "other" } else { "account" }),
            capabilities: if at % 5 == 2 {
                BTreeSet::new()
            } else {
                BTreeSet::from(["coding".to_owned()])
            },
            remaining: match at % 5 {
                3 => None,
                4 => Some(ResourceBudget::zero()),
                _ => Some(capacity.clone()),
            },
            provenance: format!("admitted-{at}"),
        })
        .collect()
}

/// The reference copies are the base bodies with `reference_` added at the start of
/// each copied name, line for line. Output: none.
#[test]
fn the_reference_routing_copies_are_byte_equal_to_the_base() {
    let file = include_str!("routing_reference_tests.rs");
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
    let base = include_str!("routing_tests_base.txt");
    assert_eq!(stripped.lines().count(), base.lines().count());
    for (at, (copied, original)) in stripped.lines().zip(base.lines()).enumerate() {
        assert_eq!(copied, original, "line {}", at + 1);
    }
}

/// The plugin route equals the reference over 1, 16 and 64 destinations, with the
/// preference order empty, reversed or partial, the account approved or not, fallback on
/// and off, preferred and required targets known and unknown, a revoked destination, no
/// targets or a mixed set, and a request inside or over the task capacity. Output: none.
#[test]
fn the_plugin_route_equals_the_reference() {
    let (_root, base) = base();
    let mut compared = 0usize;
    for size in [1, 16, 64] {
        let profiles: Vec<CredentialRef> = (0..size).map(profile).collect();
        let capacity = base.settings.routing.global_capacity.clone();
        let admitted = targets(size, &capacity);
        let orders: [Vec<CredentialRef>; 3] = [
            Vec::new(),
            profiles.iter().rev().cloned().collect(),
            profiles.iter().skip(size / 2).take(8).cloned().collect(),
        ];
        let revocations: [Vec<CredentialRef>; 3] =
            [Vec::new(), vec![profile(0)], vec![profile(size - 1)]];
        for order in &orders {
            for revoked in &revocations {
                for approved in [id("account"), id("other")] {
                    for fallback in [true, false] {
                        let mut config = base.clone();
                        config.settings.allowed_destinations = profiles.clone();
                        config.settings.revoked_destinations = revoked.clone();
                        config.settings.routing.preference_order = order.clone();
                        config.settings.routing.approved_accounts = vec![approved.clone()];
                        config.settings.routing.fallback_allowed = fallback;
                        for preferred in [None, Some(profile(size / 2)), Some(id("unknown"))] {
                            for required in [None, Some(profile(size - 1)), Some(profile(0))] {
                                for slots in [1, 17] {
                                    let request = RouteRequest {
                                        preferred_target: preferred.clone(),
                                        required_target: required.clone(),
                                        required_capabilities: vec!["coding".into()],
                                        account_ref: id("account"),
                                        budget_ref: id("budget"),
                                        resources: ResourceBudget {
                                            slots,
                                            ..ResourceBudget::unit()
                                        },
                                    };
                                    for set in [&admitted[..0], &admitted[..]] {
                                        assert_eq!(
                                            adapter::select(&request, &config, set),
                                            reference_select(&request, &config, set),
                                            "{size} destinations"
                                        );
                                        compared += 1;
                                    }
                                    assert_eq!(
                                        crate::routing::route(&request, &config),
                                        reference_route(&request, &config)
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(compared, 3 * 3 * 3 * 2 * 2 * 3 * 3 * 2 * 2);
}

/// The plugin queue order equals the reference under both policies over 0, 1 and 64
/// entries with ties on weight, slots and revision. Output: none.
#[test]
fn the_plugin_queue_order_equals_the_reference() {
    for size in [0, 1, 64] {
        let entries: Vec<QueueEntry> = (0..size)
            .map(|at| QueueEntry {
                project_id: ProjectId::new(format!("project-{}", (at * 37) % 64)).unwrap(),
                priority_weight: u16::try_from(at * 7 % 5 + 1).unwrap(),
                allocated_slots: u64::try_from(at * 13 % 9).unwrap(),
                queued_revision: u64::try_from(at % 4).unwrap(),
            })
            .collect();
        for policy in [
            SchedulingPolicy::FairShare,
            SchedulingPolicy::StrictPriority,
        ] {
            let (mut ordered, mut reference) = (entries.clone(), entries.clone());
            crate::routing::order_queue(&mut ordered, &policy);
            reference_order_queue(&mut reference, &policy);
            assert_eq!(ordered, reference, "{size} entries");
        }
    }
}

/// One connection on `account` with fixed other fields. Output: the connection.
fn connection(name: &str, account: &str) -> ModelConnection {
    ModelConnection {
        id: id(name),
        provider: id("provider"),
        harness: id("codex"),
        protocol: id("native"),
        account_ref: id(account),
        endpoint: ModelEndpoint::Native {},
        model: ModelReference {
            id: "model".into(),
            author: id("author"),
        },
        auth: ModelAuthentication::NativeManaged {
            profile_ref: id("profile"),
        },
    }
}

/// One pool with the members, projects and roles given. Output: the pool.
fn pool(name: &str, members: &[&str], projects: &[&str], roles: &[&str]) -> AccountPool {
    let ids = |list: &[&str]| list.iter().map(|text| id(text)).collect();
    AccountPool {
        id: id(name),
        name: None,
        members: ids(members),
        projects: ids(projects),
        roles: ids(roles),
        fallback_allowed: false,
        provider_quota_policy: Default::default(),
    }
}

/// The plugin pool scope check and pool connection pick equal the reference for every
/// pool, project, role and account, including a missing catalog, a missing pool, an
/// unapproved account, a pool with no member on the account and two members on one
/// account. Output: none.
#[test]
fn the_plugin_pool_scope_check_equals_the_reference() {
    let (_root, mut config) = base();
    config.settings.routing.approved_accounts = vec![id("a"), id("b")];
    let all = [
        "workspace_leader",
        "project_leader",
        "worker",
        "native_descendant",
    ];
    let mut with_catalog = config.clone();
    with_catalog.settings.model_access = Some(ModelAccess {
        accounts: vec![id("a"), id("b"), id("c")],
        connections: vec![
            connection("c0", "a"),
            connection("c1", "a"),
            connection("c2", "b"),
            connection("c3", "c"),
        ],
        pools: vec![
            pool(
                "pool-1",
                &["c0", "c1", "c2"],
                &["project-1"],
                &["worker", "project_leader"],
            ),
            pool(
                "pool-2",
                &["c0", "c3"],
                &["project-1", "project-2"],
                &["workspace_leader", "native_descendant"],
            ),
            pool("pool-3", &[], &[], &all),
        ],
    });
    let roles = [
        Role::WorkspaceLeader,
        Role::ProjectLeader,
        Role::Worker,
        Role::NativeDescendant,
    ];
    for config in [&config, &with_catalog] {
        for pool_ref in ["pool-1", "pool-2", "pool-3", "pool-gone"].map(id) {
            for project in ["project-1", "project-2", "project-3"] {
                let project = ProjectId::new(project).unwrap();
                for role in &roles {
                    for account in ["a", "b", "c", "d"].map(id) {
                        assert_eq!(
                            crate::routing::validate_pool_scope(
                                config, &pool_ref, &project, role, &account
                            ),
                            reference_validate_pool_scope(
                                config, &pool_ref, &project, role, &account
                            )
                        );
                        assert_eq!(
                            crate::routing::select_pool_connection(
                                config, &pool_ref, &project, role, &account
                            )
                            .map(|c| c.id.clone()),
                            reference_select_pool_connection(
                                config, &pool_ref, &project, role, &account
                            )
                            .map(|c| c.id.clone())
                        );
                    }
                }
            }
        }
    }
}

/// Every route refusal's `text()` reads the text 2.4.4 returned, and each text is in the base
/// bodies. Adding a refusal fails to compile here until it is listed. Output: none.
#[test]
fn every_route_failure_text_equals_the_2_4_4_text() {
    let listed = [
        (RouteFailure::PoolMissing, "route_pool_missing"),
        (RouteFailure::PoolScopeDenied, "route_pool_scope_denied"),
        (RouteFailure::AccountDenied, "route_account_denied"),
        (RouteFailure::PoolAccountDenied, "route_pool_account_denied"),
        (
            RouteFailure::PoolConnectionAmbiguous,
            "route_pool_connection_ambiguous",
        ),
        (RouteFailure::BudgetExhausted, "resource_budget_exhausted"),
        (RouteFailure::ScopeDenied, "route_scope_denied"),
        (
            RouteFailure::AdmissionUnavailable,
            "native_admission_unavailable",
        ),
        (
            RouteFailure::RequiredTargetUnavailable,
            "required_target_unavailable",
        ),
        (RouteFailure::NoEligibleTarget, "no_eligible_target"),
    ];
    let base = include_str!("routing_tests_base.txt");
    for (at, (failure, text)) in listed.iter().enumerate() {
        let position = match failure {
            RouteFailure::PoolMissing => 0,
            RouteFailure::PoolScopeDenied => 1,
            RouteFailure::AccountDenied => 2,
            RouteFailure::PoolAccountDenied => 3,
            RouteFailure::PoolConnectionAmbiguous => 4,
            RouteFailure::BudgetExhausted => 5,
            RouteFailure::ScopeDenied => 6,
            RouteFailure::AdmissionUnavailable => 7,
            RouteFailure::RequiredTargetUnavailable => 8,
            RouteFailure::NoEligibleTarget => 9,
        };
        assert_eq!(position, at);
        assert_eq!(failure.text(), *text);
        assert!(base.contains(&format!("\"{text}\"")), "{text}");
    }
}
