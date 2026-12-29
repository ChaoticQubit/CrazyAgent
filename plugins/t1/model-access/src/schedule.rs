use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use sdk::generated::model::{
    AccountPlan, Held, Pool, PoolList, PoolRanking, ProjectStrategy, Rankings, ScheduleView,
};
use sdk::generated::model_rows::{self, AccountRow};
use sdk::generated::model_store::{self, PlanRow, PoolRow, Setting};
use sdk::{Host, Refusal};

use crate::{catalog, order, serve};

/// The most accounts of one pool.
pub const MEMBERS_MAX: usize = 15;
/// The most projects of one pool, as many as one reply lists.
pub const PROJECTS_MAX: usize = sdk::LIST_ITEMS_MAX;
/// The most bytes of a pool or project id, the bound of a project's own id.
const ID_MAX: usize = 128;
/// The id of the pool the host makes for the owner's only account.
pub const FIRST_POOL: &str = "first-pool";
/// The name that pool starts with.
pub const FIRST_POOL_NAME: &str = "Main pool";
/// The most accounts a schedule or ranking read covers.
const ACCOUNTS_MAX: usize = 64;

const STRATEGIES: [&str; 3] = ["use_it_or_lose_it", "manual_rank", "balanced"];
const LIVE_MASTER: [&str; 2] = ["keep", "move_when_idle"];
const RETRY: [&str; 3] = ["stop_at_once", "retry_briefly", "harness_default"];

/// A refusal of the call itself with `code`. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected { code: code.into() }
}

/// A pool or project id: 1 to 128 letters, digits, `-`, `_` or `.`. Input: the text.
/// Output: the answer.
fn id(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= ID_MAX
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}

/// Checks a word is one of the choices. Inputs: the word, the choices and the code.
/// Output: nothing, or the refusal.
fn one_of(word: &str, choices: &[&str], code: &str) -> Result<(), Refusal> {
    match choices.contains(&word) {
        true => Ok(()),
        false => Err(rejected(code)),
    }
}

/// Whether no value repeats. Input: the values. Output: the answer.
fn distinct<T: PartialEq>(values: &[T]) -> bool {
    values
        .iter()
        .enumerate()
        .all(|(at, value)| !values[..at].contains(value))
}

/// The value of one setting. Inputs: the settings and the key. Output: it, or none.
fn value<'s>(settings: &'s [Setting], key: &str) -> Option<&'s str> {
    settings
        .iter()
        .find(|setting| setting.key == key)
        .map(|setting| setting.value.as_str())
}

/// The account rows in seq order, at most 64. Input: the host. Output: the clock and the
/// rows, or the refusal.
fn accounts(host: &dyn Host) -> Result<(u64, Vec<AccountRow>), Refusal> {
    let mut rows: Vec<AccountRow> = Vec::new();
    let mut after = None;
    loop {
        let page = model_rows::accounts(host, after, *serve::LIMITS.end())?;
        after = page.rows.last().map(|row| row.seq);
        rows.extend(page.rows);
        if !page.more || after.is_none() || rows.len() >= ACCOUNTS_MAX {
            rows.truncate(ACCOUNTS_MAX);
            return Ok((page.now_ms, rows));
        }
    }
}

/// Every pool. Input: the host. Output: the pools, or the refusal.
pub fn pools(host: &dyn Host) -> Result<PoolList, Refusal> {
    Ok(PoolList {
        pools: model_store::pools(host)?
            .pools
            .into_iter()
            .map(|row| Pool {
                id: row.id,
                name: row.name,
                members: row.members,
                projects: row.projects,
                strategy: row.strategy,
                fallback_allowed: row.fallback_allowed,
            })
            .collect(),
    })
}

/// Creates a pool or replaces it whole; the member order is the order stored. Inputs: the
/// host and the pool. Output: nothing, `pool_id_invalid`, `account_name_invalid`,
/// `pool_members_invalid` for more than 15 or a repeat, `pool_projects_invalid`,
/// `account_strategy_invalid` or the refusal.
pub fn save_pool(host: &dyn Host, pool: Pool) -> Result<(), Refusal> {
    if !id(&pool.id) {
        return Err(rejected("pool_id_invalid"));
    }
    let name = catalog::account_name(&pool.name).map_err(rejected)?;
    if pool.members.len() > MEMBERS_MAX || !distinct(&pool.members) {
        return Err(rejected("pool_members_invalid"));
    }
    if pool.projects.len() > PROJECTS_MAX
        || !distinct(&pool.projects)
        || !pool.projects.iter().all(|project| id(project))
    {
        return Err(rejected("pool_projects_invalid"));
    }
    if let Some(strategy) = &pool.strategy {
        one_of(strategy, &STRATEGIES, "account_strategy_invalid")?;
    }
    model_store::save_pool(
        host,
        PoolRow {
            id: pool.id,
            name,
            members: pool.members,
            projects: pool.projects,
            strategy: pool.strategy,
            fallback_allowed: pool.fallback_allowed,
        },
    )
}

/// Removes a pool. Inputs: the host and its id. Output: nothing, `pool_not_found` or the
/// refusal.
pub fn remove_pool(host: &dyn Host, pool: String) -> Result<(), Refusal> {
    match model_store::discard_pool(host, pool)? {
        true => Ok(()),
        false => Err(rejected("pool_not_found")),
    }
}

/// Every account's stored plan in seq order. Input: the host. Output: the plans.
fn plans(host: &dyn Host) -> Result<Vec<AccountPlan>, Refusal> {
    Ok(model_store::plans(host)?
        .plans
        .into_iter()
        .map(|row| AccountPlan {
            account: row.account,
            rank: row.rank,
            reserve_percent: row.reserve_percent,
            pin: row.pin,
        })
        .collect())
}

/// How pools choose: the app strategy, the live master choice, project overrides and each
/// account's plan. Input: the host. Output: the view, or the refusal.
pub fn schedule(host: &dyn Host) -> Result<ScheduleView, Refusal> {
    let settings = model_store::settings(host)?.items;
    let plans = plans(host)?;
    Ok(ScheduleView {
        strategy: value(&settings, "app_strategy")
            .unwrap_or(STRATEGIES[0])
            .to_owned(),
        live_master: value(&settings, "live_master")
            .unwrap_or(LIVE_MASTER[0])
            .to_owned(),
        projects: settings
            .iter()
            .filter_map(|setting| {
                setting
                    .key
                    .strip_prefix("project_strategy:")
                    .map(|project| ProjectStrategy {
                        project: project.to_owned(),
                        strategy: setting.value.clone(),
                    })
            })
            .collect(),
        accounts: plans,
    })
}

/// Sets the strategy everywhere, or for one project; no strategy removes the project's
/// override. Inputs: the host, the project and the strategy. Output: nothing,
/// `account_strategy_invalid`, `pool_projects_invalid` or the refusal.
pub fn set_strategy(
    host: &dyn Host,
    project: Option<String>,
    strategy: Option<String>,
) -> Result<(), Refusal> {
    if let Some(strategy) = &strategy {
        one_of(strategy, &STRATEGIES, "account_strategy_invalid")?;
    }
    let key = match project {
        None => "app_strategy".to_owned(),
        Some(project) if id(&project) => format!("project_strategy:{project}"),
        Some(_) => return Err(rejected("pool_projects_invalid")),
    };
    model_store::set_setting(host, key, strategy)
}

/// Stores the live master choice. Inputs: the host and the choice. Output: nothing,
/// `account_live_master_invalid` or the refusal.
pub fn set_live_master(host: &dyn Host, choice: String) -> Result<(), Refusal> {
    one_of(&choice, &LIVE_MASTER, "account_live_master_invalid")?;
    model_store::set_setting(host, "live_master".to_owned(), Some(choice))
}

/// Stores one account's rank, reserve and pin. Inputs: the host and the plan. Output:
/// nothing, `account_plan_invalid`, `account_not_found` or the refusal.
pub fn set_plan(host: &dyn Host, plan: AccountPlan) -> Result<(), Refusal> {
    let pin_ok = plan
        .pin
        .as_deref()
        .is_none_or(|pin| matches!(pin, "use_last" | "never_use"));
    if plan.reserve_percent > 100 || !pin_ok {
        return Err(rejected("account_plan_invalid"));
    }
    let found = model_store::set_plan(
        host,
        PlanRow {
            account: plan.account,
            rank: plan.rank,
            reserve_percent: plan.reserve_percent,
            pin: plan.pin,
        },
    )?;
    match found {
        true => Ok(()),
        false => Err(rejected("account_not_found")),
    }
}

/// The order each pool would try its accounts now, then each held account with why, from
/// stored limits and plans with no live load. Input: the host. Output: the rankings.
pub fn ranking(host: &dyn Host) -> Result<Rankings, Refusal> {
    let settings = model_store::settings(host)?.items;
    let (now_ms, rows) = accounts(host)?;
    let plans = plans(host)?;
    let rank = |seq: u64| {
        plans
            .iter()
            .find(|plan| plan.account == seq)
            .and_then(|plan| plan.rank)
    };
    let rankings = model_store::pools(host)?
        .pools
        .into_iter()
        .map(|pool| {
            let strategy = pool
                .strategy
                .clone()
                .or_else(|| value(&settings, "app_strategy").map(str::to_owned))
                .unwrap_or_else(|| STRATEGIES[0].to_owned());
            let members: Vec<&AccountRow> = pool
                .members
                .iter()
                .filter_map(|member| rows.iter().find(|row| row.seq == *member))
                .collect();
            let ordered: Vec<order::Account> = members
                .iter()
                .map(|row| order::Account {
                    plan: serve::plan(rank(row.seq), row.reserve_percent, row.pin),
                    limits: row.limits.as_ref().map(serve::limits),
                    load: 0,
                    current: false,
                })
                .collect();
            let placed = order::order(serve::named(&strategy), now_ms as i64, &ordered);
            PoolRanking {
                pool: pool.id,
                strategy,
                ready: placed.ready.iter().map(|at| members[*at].seq).collect(),
                held: placed
                    .excluded
                    .iter()
                    .map(|(at, why)| {
                        let (reason, resets) = match why {
                            order::Excluded::NeverUse => ("never_use", None),
                            order::Excluded::FiveHourCap { resets_ms } => {
                                ("five_hour_cap", *resets_ms)
                            }
                            order::Excluded::WeeklyReserve { resets_ms } => {
                                ("weekly_reserve", *resets_ms)
                            }
                        };
                        Held {
                            account: members[*at].seq,
                            reason: reason.to_owned(),
                            resets_at_ms: resets.and_then(|at| u64::try_from(at).ok()),
                        }
                    })
                    .collect(),
            }
        })
        .collect();
    Ok(Rankings { pools: rankings })
}

/// What harnesses do when a provider can't be reached, retry briefly before the first
/// save. Input: the host. Output: the choice, or the refusal.
pub fn provider_retry(host: &dyn Host) -> Result<String, Refusal> {
    let settings = model_store::settings(host)?.items;
    Ok(value(&settings, "provider_retry")
        .unwrap_or(RETRY[1])
        .to_owned())
}

/// Stores the provider retry choice. Inputs: the host and the choice. Output: nothing,
/// `provider_retry_invalid` or the refusal.
pub fn set_provider_retry(host: &dyn Host, choice: String) -> Result<(), Refusal> {
    one_of(&choice, &RETRY, "provider_retry_invalid")?;
    model_store::set_setting(host, "provider_retry".to_owned(), Some(choice))
}
