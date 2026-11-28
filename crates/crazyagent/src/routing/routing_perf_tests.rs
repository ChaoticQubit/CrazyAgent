use super::*;
use crate::config::{AccountPool, ModelAccess, ModelAuthentication, ModelEndpoint, ModelReference};
use crate::perf_kit::{Row, SAMPLES, time};
use std::hint::black_box;

/// One engine id. Input: the text. Output: the id.
fn id(text: &str) -> CredentialRef {
    CredentialRef::new(text).unwrap()
}

/// A config allowing `size` destinations, all in the preference order, with one approved
/// account, kept alive by its folder. Output: the folder guard and the config.
fn config(size: usize) -> (tempfile::TempDir, EffectiveConfig) {
    let root = tempfile::tempdir().unwrap();
    let global = root.path().join("g");
    std::fs::write(&global, "allowed_destinations=['p0']\n").unwrap();
    let mut config = crate::config::resolve_config(&global, &root.path().join("p")).unwrap();
    let profiles: Vec<CredentialRef> = (0..size).map(|at| id(&format!("p{at}"))).collect();
    config.settings.allowed_destinations = profiles.clone();
    config.settings.routing.preference_order = profiles;
    config.settings.routing.approved_accounts = vec![id("account")];
    (root, config)
}

/// Times the routing calls: `route` over 1, 16 and 64 allowed destinations, which runs
/// every check and stops at the missing native admission, and `order_queue` over 64
/// entries under both policies. The same file runs at the base for the other side.
/// Prints one PERF line per row and asserts no time.
#[test]
#[ignore = "timing row: run through scripts/perf/run.sh"]
fn routing_p95_by_size() {
    for (size, name, batch) in [
        (1, "route.destinations_1", 1000),
        (16, "route.destinations_16", 1000),
        (64, "route.destinations_64", 1000),
    ] {
        let (_root, config) = config(size);
        let request = RouteRequest {
            preferred_target: Some(id(&format!("p{}", size / 2))),
            required_target: None,
            required_capabilities: vec!["coding".into()],
            account_ref: id("account"),
            budget_ref: id("budget"),
            resources: ResourceBudget::unit(),
        };
        assert_eq!(
            route(&request, &config).unwrap_err().0,
            "native_admission_unavailable"
        );
        let row = Row {
            layer: 3,
            module: "app",
            name,
            batch,
        };
        time(&row, SAMPLES, || {
            black_box(route(black_box(&request), black_box(&config)).unwrap_err());
        });
    }
    let entries: Vec<QueueEntry> = (0..64)
        .map(|at: usize| QueueEntry {
            project_id: ProjectId::new(format!("project-{}", at * 37 % 64)).unwrap(),
            priority_weight: u16::try_from(at * 7 % 5 + 1).unwrap(),
            allocated_slots: u64::try_from(at * 13 % 9).unwrap(),
            queued_revision: u64::try_from(at % 4).unwrap(),
        })
        .collect();
    for (policy, name) in [
        (
            SchedulingPolicy::FairShare,
            "order_queue.fair_share.entries_64",
        ),
        (
            SchedulingPolicy::StrictPriority,
            "order_queue.strict_priority.entries_64",
        ),
    ] {
        let row = Row {
            layer: 3,
            module: "app",
            name,
            batch: 100,
        };
        time(&row, SAMPLES, || {
            let mut work = entries.clone();
            order_queue(black_box(&mut work), &policy);
            black_box(work);
        });
    }
}

/// A config whose catalog holds `size` connections, connection `i` on account `ai`, in
/// pools of 15 members taken in turn, every account approved and every pool open to one
/// project and the worker role. Output: the folder guard, the config and the last pool.
fn catalog(size: usize) -> (tempfile::TempDir, EffectiveConfig, CredentialRef) {
    let (root, mut config) = config(1);
    let connections: Vec<ModelConnection> = (0..size)
        .map(|at| ModelConnection {
            id: id(&format!("c{at}")),
            provider: id("provider"),
            harness: id("codex"),
            protocol: id("native"),
            account_ref: id(&format!("a{at}")),
            endpoint: ModelEndpoint::Native {},
            model: ModelReference {
                id: "model".into(),
                author: id("author"),
            },
            auth: ModelAuthentication::NativeManaged {
                profile_ref: id("profile"),
            },
        })
        .collect();
    let pools: Vec<AccountPool> = (0..size.div_ceil(15))
        .map(|pool| AccountPool {
            id: id(&format!("pool-{pool}")),
            name: None,
            members: (0..15)
                .map(|step| connections[(pool * 15 + step) % size].id.clone())
                .collect(),
            projects: vec![id("project-1")],
            roles: vec![id("worker")],
            fallback_allowed: false,
            provider_quota_policy: Default::default(),
        })
        .collect();
    let last = pools.last().unwrap().id.clone();
    config.settings.routing.approved_accounts =
        connections.iter().map(|c| c.account_ref.clone()).collect();
    config.settings.model_access = Some(ModelAccess {
        accounts: connections.iter().map(|c| c.account_ref.clone()).collect(),
        connections,
        pools,
    });
    (root, config, last)
}

/// Times the pool account checks the gateway runs per call: `validate_pool_scope` and
/// `select_pool_connection` over catalogs of 1, 16 and 64 connections in pools of 15,
/// asking the last pool for its first member's account. The same file runs at the base
/// for the other side. Prints one PERF line per row and asserts no time.
#[test]
#[ignore = "timing row: run through scripts/perf/run.sh"]
fn pool_checks_p95_by_size() {
    for (size, scope_name, select_name) in [
        (
            1,
            "pool_scope.connections_1",
            "select_pool_connection.connections_1",
        ),
        (
            16,
            "pool_scope.connections_16",
            "select_pool_connection.connections_16",
        ),
        (
            64,
            "pool_scope.connections_64",
            "select_pool_connection.connections_64",
        ),
    ] {
        let (_root, config, pool) = catalog(size);
        let access = config.settings.model_access.as_ref().unwrap();
        let first = &access.pools.last().unwrap().members[0];
        let account = access
            .connections
            .iter()
            .find(|c| &c.id == first)
            .unwrap()
            .account_ref
            .clone();
        let project = ProjectId::new("project-1").unwrap();
        validate_pool_scope(&config, &pool, &project, &Role::Worker, &account).unwrap();
        assert_eq!(
            &select_pool_connection(&config, &pool, &project, &Role::Worker, &account)
                .unwrap()
                .id,
            first
        );
        let row = |name| Row {
            layer: 3,
            module: "app",
            name,
            batch: 1000,
        };
        time(&row(scope_name), SAMPLES, || {
            black_box(validate_pool_scope(
                black_box(&config),
                &pool,
                &project,
                &Role::Worker,
                &account,
            ))
            .unwrap();
        });
        time(&row(select_name), SAMPLES, || {
            black_box(
                select_pool_connection(
                    black_box(&config),
                    &pool,
                    &project,
                    &Role::Worker,
                    &account,
                )
                .unwrap(),
            );
        });
    }
}
