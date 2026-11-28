use super::*;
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
        (1, "route.connections_1.catalog_1", 1000),
        (16, "route.connections_16.catalog_16", 1000),
        (64, "route.connections_64.catalog_64", 1000),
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
