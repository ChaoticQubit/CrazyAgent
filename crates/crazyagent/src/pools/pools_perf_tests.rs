use super::*;
use crate::config::{AccountPool, ModelAuthentication, ModelEndpoint, ModelReference};
use crate::perf_kit::{Row, SAMPLES, time};
use std::hint::black_box;

/// One engine id. Input: the text. Output: the id.
fn id(text: &str) -> CredentialRef {
    CredentialRef::new(text).unwrap()
}

/// Connection `at`, cycling through managed ChatGPT and Claude sign-ins, an API key, a
/// keyless local model and a keyless remote URL. Output: the connection.
fn member(at: usize) -> ModelConnection {
    let (harness, auth, url) = match at % 5 {
        0 => ("codex", "managed", None),
        1 => ("claude", "managed", None),
        2 => ("aider", "key", Some("https://api.openai.com/v1")),
        3 => ("aider", "none", Some("http://127.0.0.1:11434/v1")),
        _ => ("aider", "none", Some("https://models.example.com/v1")),
    };
    connection(&format!("member-{at}"), harness, auth, url)
}

/// A keyless remote HTTP connection no pool lists. Input: its index. Output: the
/// connection.
fn stranger(at: usize) -> ModelConnection {
    connection(
        &format!("stranger-{at}"),
        "aider",
        "none",
        Some("https://elsewhere.example.com/v1"),
    )
}

/// One connection with the id, harness, auth word and endpoint URL given (none = native).
/// Output: the connection.
fn connection(name: &str, harness: &str, auth: &str, url: Option<&str>) -> ModelConnection {
    ModelConnection {
        id: id(name),
        provider: id("provider"),
        harness: id(harness),
        protocol: id("native"),
        account_ref: id(&format!("{name}-account")),
        endpoint: match url {
            Some(url) => ModelEndpoint::Http { url: url.into() },
            None => ModelEndpoint::Native {},
        },
        model: ModelReference {
            id: "model".into(),
            author: id("author"),
        },
        auth: match auth {
            "managed" => ModelAuthentication::NativeManaged {
                profile_ref: id("profile"),
            },
            "key" => ModelAuthentication::ApiKey {
                credential_ref: id("key"),
            },
            _ => ModelAuthentication::None {},
        },
    }
}

/// A catalog of `pools` pools of 15 members drawn in turn from 64 member connections,
/// plus `strangers` keyless HTTP connections no pool lists. Output: the catalog.
fn catalog(pools: usize, strangers: usize) -> ModelAccess {
    let mut connections: Vec<ModelConnection> = (0..64).map(member).collect();
    connections.extend((0..strangers).map(stranger));
    let pools = (0..pools)
        .map(|pool| AccountPool {
            id: id(&format!("pool-{pool}")),
            name: Some(format!("Pool {pool}")),
            members: (0..15)
                .map(|step| connections[(pool * 15 + step) % 64].id.clone())
                .collect(),
            projects: Vec::new(),
            roles: Vec::new(),
            fallback_allowed: false,
            provider_quota_policy: ProviderQuotaPolicy::default(),
        })
        .collect();
    ModelAccess {
        accounts: connections.iter().map(|c| c.account_ref.clone()).collect(),
        connections,
        pools,
    }
}

/// Whether this run times `pools` pools: every count, or only the one `PERF_POOLS_SIZE`
/// names, so a flame can sample one count alone. Input: the count. Output: true when it
/// is timed.
fn timed(pools: usize) -> bool {
    match std::env::var("PERF_POOLS_SIZE") {
        Ok(only) => only == pools.to_string(),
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

/// Times the pool list: `summarize` over 1, 15 and 64 pools of 15 members in a catalog of
/// 64 connections, and over 1 pool of 15 members in a catalog of 64 members plus 64
/// keyless HTTP connections no pool lists, each row `repeat()` times. The same file runs
/// at the base for the other side. Prints one PERF line per row and asserts no time.
#[test]
#[ignore = "timing row: run through scripts/perf/run.sh"]
fn summarize_p95_by_size() {
    let rows: [(usize, usize, &str, usize); 4] = [
        (1, 0, "summarize.pools_1.members_15.catalog_64", 1000),
        (15, 0, "summarize.pools_15.members_15.catalog_64", 100),
        (64, 0, "summarize.pools_64.members_15.catalog_64", 10),
        (
            1,
            64,
            "summarize.pools_1.members_15.catalog_64_and_64_unlisted",
            1000,
        ),
    ];
    for (pools, strangers, name, batch) in rows {
        if !timed(pools) {
            continue;
        }
        let catalog = catalog(pools, strangers);
        let signed_in =
            |connection: &ModelConnection| connection.id.as_str().len().is_multiple_of(2);
        let summaries = summarize(&catalog, signed_in);
        assert_eq!(summaries.len(), pools);
        assert!(summaries.iter().all(|summary| summary.members.len() == 15));
        let row = Row {
            layer: 3,
            module: "app",
            name,
            batch,
        };
        for _ in 0..repeat() {
            time(&row, SAMPLES, || {
                black_box(summarize(black_box(&catalog), signed_in));
            });
        }
    }
}
