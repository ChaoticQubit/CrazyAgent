use super::tests::{access, database};
use super::*;
use crate::config::AccountPool;
use crate::perf_kit::{Row, SAMPLES, time};
use crate::usage::{AccountLimits, LimitWindow};
use std::hint::black_box;

const NOW_MS: i64 = 1_800_000_000_000;
const HOUR_MS: i64 = 3_600_000;

/// The connection id of account `at`. Output: the id.
fn member(at: usize) -> CredentialRef {
    CredentialRef::new(format!("account-{at}")).unwrap()
}

/// The 5-hour and weekly windows of account `at`: uses and resets spread so the order
/// compares every key field. Output: the two windows.
fn windows(at: usize) -> (LimitWindow, LimitWindow) {
    let spread = |step: usize| f64::from(u32::try_from(at * step % 90).unwrap());
    let hours = i64::try_from(at % 7 + 1).unwrap();
    (
        LimitWindow {
            used_percent: spread(13),
            resets_at_ms: Some(NOW_MS + hours * HOUR_MS),
        },
        LimitWindow {
            used_percent: spread(37),
            resets_at_ms: Some(NOW_MS + hours * 24 * HOUR_MS),
        },
    )
}

/// A choice under `strategy` over `size` accounts, each with limits and every third with
/// a rank. Output: the choice and its candidates in pool order.
fn choice(strategy: Strategy, size: usize) -> (Choice, Vec<Candidate>) {
    let mut choice = Choice {
        strategy,
        now_ms: NOW_MS,
        ..Choice::default()
    };
    let mut candidates = Vec::with_capacity(size);
    for at in 0..size {
        let connection = member(at);
        let (five_hour, weekly) = windows(at);
        if at % 3 == 0 {
            choice.schedule.accounts.push(AccountEntry {
                connection: connection.clone(),
                plan: AccountPlan {
                    rank: Some(u16::try_from(at % 5 + 1).unwrap()),
                    ..AccountPlan::default()
                },
            });
        }
        choice.limits.insert(
            connection.clone(),
            AccountLimits {
                account: connection.clone(),
                plan: None,
                five_hour: Some(five_hour),
                weekly: Some(weekly),
                polled_five_hour: Some(five_hour),
                polled_weekly: Some(weekly),
                five_hour_reset_override_ms: None,
                weekly_reset_override_ms: None,
                source: None,
                observed_ms: None,
                checked_ms: None,
                failure: None,
                five_hour_left_out: None,
                weekly_left_out: None,
                five_hour_left_out_label: None,
                weekly_left_out_label: None,
            },
        );
        candidates.push(Candidate {
            connection,
            load: at % 3,
            current: at == size / 2,
        });
    }
    (choice, candidates)
}

/// An engine store and model access with `pools` pools of 15 members, every member with a
/// polled reading. Output: the store's folder guard, the store and the access.
fn ranked_store(pools: usize) -> (tempfile::TempDir, Connection, ModelAccess) {
    let ids: Vec<String> = (0..pools * 15)
        .map(|at| member(at).as_str().to_owned())
        .collect();
    let names: Vec<&str> = ids.iter().map(String::as_str).collect();
    let mut model = access(&names);
    let template = model.pools[0].clone();
    model.pools = (0..pools)
        .map(|pool| AccountPool {
            id: CredentialRef::new(format!("pool-{pool}")).unwrap(),
            members: (pool * 15..pool * 15 + 15).map(member).collect(),
            ..template.clone()
        })
        .collect();
    let (folder, connection) = database();
    crate::usage::initialize(&connection).unwrap();
    for at in 0..pools * 15 {
        let (five_hour, weekly) = windows(at);
        crate::usage::record_observation(
            &connection,
            &member(at),
            &crate::usage::Observation {
                plan: None,
                five_hour: Some(five_hour),
                weekly: Some(weekly),
                provider: Some(crate::usage::poll::Provider::Claude),
            },
            crate::usage::LimitSource::Poll,
            NOW_MS,
        )
        .unwrap();
    }
    (folder, connection, model)
}

/// Whether this run times `size`: every size, or only the one `PERF_ORDER_SIZE` names, so a
/// flame can sample one size alone. Input: the size. Output: true when it is timed.
fn timed(size: usize) -> bool {
    match std::env::var("PERF_ORDER_SIZE") {
        Ok(only) => only == size.to_string(),
        Err(_) => true,
    }
}

/// How many times each timed row runs: 1, or the count `PERF_REPEAT` names, so a sample
/// flame of one small size runs long enough to see. Output: the count, at least 1.
fn repeat() -> usize {
    std::env::var("PERF_REPEAT")
        .ok()
        .and_then(|count| count.parse::<usize>().ok())
        .map_or(1, |count| count.clamp(1, 100_000))
}

/// Times the account order the engine picks with: `Choice::order` and `clearly_before`
/// over 1, 2, 4, 15 and 64 candidates under Balanced and Use it or lose it, and `ranking`
/// over 1 and 64 pools of 15 members, each row `repeat()` times. The same file runs at the
/// base for the other side. Prints one PERF line per row and asserts no time.
#[test]
#[ignore = "timing row: run through scripts/perf/run.sh"]
fn order_p95_by_size() {
    let rows: [(Strategy, usize, &str, &str, usize); 10] = [
        (
            Strategy::Balanced,
            1,
            "order.balanced.1",
            "move.balanced.1",
            1000,
        ),
        (
            Strategy::Balanced,
            2,
            "order.balanced.2",
            "move.balanced.2",
            500,
        ),
        (
            Strategy::Balanced,
            4,
            "order.balanced.4",
            "move.balanced.4",
            250,
        ),
        (
            Strategy::Balanced,
            15,
            "order.balanced.15",
            "move.balanced.15",
            100,
        ),
        (
            Strategy::Balanced,
            64,
            "order.balanced.64",
            "move.balanced.64",
            10,
        ),
        (
            Strategy::UseItOrLoseIt,
            1,
            "order.reset.1",
            "move.reset.1",
            1000,
        ),
        (
            Strategy::UseItOrLoseIt,
            2,
            "order.reset.2",
            "move.reset.2",
            500,
        ),
        (
            Strategy::UseItOrLoseIt,
            4,
            "order.reset.4",
            "move.reset.4",
            250,
        ),
        (
            Strategy::UseItOrLoseIt,
            15,
            "order.reset.15",
            "move.reset.15",
            100,
        ),
        (
            Strategy::UseItOrLoseIt,
            64,
            "order.reset.64",
            "move.reset.64",
            10,
        ),
    ];
    for (strategy, size, order_name, move_name, batch) in rows {
        if !timed(size) {
            continue;
        }
        let (choice, candidates) = choice(strategy, size);
        let order = choice.order(&candidates);
        assert_eq!(order.ready.len() + order.excluded.len(), size);
        let row = |name| Row {
            layer: 3,
            module: "app",
            name,
            batch,
        };
        let (top, held) = (&candidates[0], &candidates[size - 1]);
        for _ in 0..repeat() {
            time(&row(order_name), SAMPLES, || {
                black_box(choice.order(black_box(&candidates)));
            });
            time(&row(move_name), SAMPLES, || {
                black_box(choice.clearly_before(black_box(top), black_box(held)));
            });
        }
    }
    for (pools, name, batch) in [(1, "ranking.pools.1", 10), (64, "ranking.pools.64", 1)] {
        if !timed(pools) {
            continue;
        }
        let (_folder, connection, model) = ranked_store(pools);
        let tx = connection.unchecked_transaction().unwrap();
        assert_eq!(ranking(&tx, &model, NOW_MS).unwrap().len(), pools);
        let row = Row {
            layer: 3,
            module: "app",
            name,
            batch,
        };
        time(&row, SAMPLES, || {
            black_box(ranking(black_box(&tx), black_box(&model), NOW_MS).unwrap());
        });
    }
}
