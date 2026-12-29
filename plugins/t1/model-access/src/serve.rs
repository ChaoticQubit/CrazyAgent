use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::model::{
    self, Account, AccountDraft, AccountPage, AccountPlan, AccountProfile, Catalog, CheckResult,
    LimitRead, LimitReads, ModelChanged, ModelNames, MoneySettings, Pick, Pool, PoolList, Rankings,
    ResetList, ScheduleView, Serve, Usage, UsageTable, WindowUse,
};
use sdk::generated::model_rows::{self, CandidateRow};
use sdk::generated::model_store;

use crate::{accounts, catalog, money, order, resets, schedule};

/// The page sizes `model.accounts` takes, the bound of the engine's projects page.
pub const LIMITS: core::ops::RangeInclusive<u16> = 1..=32;

/// The length of one usage hour, the step `model.usage` rounds its start down to.
pub const HOUR_MS: u64 = 3_600_000;

/// The cost units in one cent: usage rows count cost in nanodollars.
pub const NANOS_PER_CENT: u64 = 10_000_000;

/// A refusal of the call itself with `code`. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected { code: code.into() }
}

/// One window as the order reads it: the used percent from its bits and the reset time
/// back to signed milliseconds. Input: the row window. Output: the window.
fn window(row: model_rows::Window) -> order::Window {
    let used_percent = f64::from_bits(row.used_percent_bits);
    assert!(used_percent.is_finite());
    assert_eq!(used_percent.to_bits(), row.used_percent_bits);
    order::Window {
        used_percent,
        resets_at_ms: row.resets_at_ms.map(|at| at as i64),
    }
}

/// One account's limits as the order reads them. Input: the row limits. Output: them.
pub(crate) fn limits(row: &model_rows::Limits) -> order::Limits {
    order::Limits {
        five_hour: row.five_hour.map(window),
        weekly: row.weekly.map(window),
        polled_five_hour: row.polled_five_hour.map(window),
        polled_weekly: row.polled_weekly.map(window),
        five_hour_reset_override_ms: row.five_hour_reset_override_ms.map(|at| at as i64),
        weekly_reset_override_ms: row.weekly_reset_override_ms.map(|at| at as i64),
    }
}

/// What one window shows the owner: the used share rounded down with the reset time the
/// order goes by, and no share once that time has passed. Inputs: the window as read, the
/// owner's reset time and the clock. Output: the window, or none when none was read.
fn window_use(
    observed: Option<order::Window>,
    override_ms: Option<i64>,
    now_ms: i64,
) -> Option<WindowUse> {
    let order::Window {
        used_percent,
        resets_at_ms,
    } = observed?;
    assert!((0.0..=100.0).contains(&used_percent));
    let reset = override_ms.or(resets_at_ms);
    let percent = match reset {
        Some(at) if at <= now_ms => None,
        _ => Some((used_percent + 1e-9) as u16),
    };
    Some(WindowUse {
        percent,
        resets_at_ms: reset.map(|at| at as u64),
    })
}

/// The owner's plan for one account as the order reads it. Inputs: the rank, the weekly
/// percent kept back, 0 to 100, and the pin. Output: the plan.
pub(crate) fn plan(
    rank: Option<u16>,
    reserve_percent: u16,
    pin: Option<model_rows::Pin>,
) -> order::Plan {
    assert!(reserve_percent <= 100);
    order::Plan {
        rank,
        reserve_percent: u8::try_from(reserve_percent).expect("a reserve is at most 100"),
        pin: pin.map(|pin| match pin {
            model_rows::Pin::UseLast => order::Pin::UseLast,
            model_rows::Pin::NeverUse => order::Pin::NeverUse,
        }),
    }
}

/// The order's strategy for a row strategy. Input: the strategy. Output: its mirror.
pub fn strategy(strategy: model_rows::Strategy) -> order::Strategy {
    match strategy {
        model_rows::Strategy::UseItOrLoseIt => order::Strategy::UseItOrLoseIt,
        model_rows::Strategy::ManualRank => order::Strategy::ManualRank,
        model_rows::Strategy::Balanced => order::Strategy::Balanced,
    }
}

/// The order's strategy for a stored word, use-it-or-lose-it for any other. Input: the
/// word. Output: the strategy.
pub(crate) fn named(word: &str) -> order::Strategy {
    match word {
        "manual_rank" => order::Strategy::ManualRank,
        "balanced" => order::Strategy::Balanced,
        _ => order::Strategy::UseItOrLoseIt,
    }
}

/// Whether the order leaves an account out on its limits now: a full 5-hour window or
/// weekly use at its reserve ceiling. A `never_use` pin is the owner's choice, not a
/// limit. Inputs: the plan, the limits and the clock. Output: the answer.
pub fn limited(plan: order::Plan, limits: Option<order::Limits>, now_ms: i64) -> bool {
    let account = order::Account {
        plan: order::Plan { pin: None, ..plan },
        limits,
        load: 0,
        current: false,
    };
    let placed = order::order(order::Strategy::Balanced, now_ms, &[account]);
    assert_eq!(placed.ready.len() + placed.excluded.len(), 1);
    matches!(
        placed.excluded.first(),
        Some((
            _,
            order::Excluded::FiveHourCap { .. } | order::Excluded::WeeklyReserve { .. }
        ))
    )
}

/// The account the stored state puts first: the candidates not paused, ordered with no
/// live load and no running work. It reads stored state only and is not the launch
/// decision, which also counts live agents and the in-memory sign-in check. Inputs: the
/// strategy, the clock and the candidates. Output: the index of the first, or none.
pub fn first(strategy: order::Strategy, now_ms: i64, candidates: &[CandidateRow]) -> Option<usize> {
    let open: Vec<usize> = (0..candidates.len())
        .filter(|at| candidates.get(*at).is_some_and(|row| !row.paused))
        .collect();
    let accounts: Vec<order::Account> = open
        .iter()
        .filter_map(|at| candidates.get(*at))
        .map(|row| order::Account {
            plan: plan(row.rank, row.reserve_percent, row.pin),
            limits: row.limits.as_ref().map(limits),
            load: 0,
            current: false,
        })
        .collect();
    assert_eq!(accounts.len(), open.len());
    let placed = order::order(strategy, now_ms, &accounts);
    placed.ready.first().and_then(|at| open.get(*at)).copied()
}

/// The usage of one account in owner units: input tokens with cache reads and writes,
/// output tokens, and cost in whole cents rounded down. Inputs: the account and the sums.
/// Output: the usage.
pub fn usage(account: u64, sums: &model_rows::UsageSums) -> Usage {
    Usage {
        account,
        input_tokens: sums
            .input
            .saturating_add(sums.cache_read)
            .saturating_add(sums.cache_write),
        output_tokens: sums.output,
        cents: sums.cost_nanos / NANOS_PER_CENT,
    }
}

/// The model access plugin's server for `model.*`: it holds no state; every read goes
/// through the host the gateway bound to model access.
pub struct Model;

/// The served provider the engine's generated `served()` names for the `model` stem.
pub static MODEL: Model = Model;

/// Tells watchers of model that something changed once a write lands. Inputs: the host and
/// the write's outcome. Output: that outcome. A refused event costs only a redraw, so it never
/// fails a write that landed.
fn told<T>(host: &dyn sdk::Host, done: Result<T, Refusal>) -> Result<T, Refusal> {
    let done = done?;
    let _ = model::emit_model_changed(host, &ModelChanged { changed: true });
    Ok(done)
}

impl Serve for Model {
    /// Serves one page of saved accounts in `accounts.seq` order, each with whether its
    /// limits leave it out now and whether it can sign in from stored state. Inputs: the
    /// host, the calling plugin's id, the seq the page starts after and the page size, 1 to 32. Output: the page,
    /// `model_accounts_limit` for another size, or the refusal.
    fn accounts(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        after: Option<u64>,
        limit: u16,
    ) -> Result<AccountPage, Refusal> {
        if !LIMITS.contains(&limit) {
            return Err(rejected("model_accounts_limit"));
        }
        let page = model_rows::accounts(host, after, limit)?;
        assert!(page.rows.len() <= usize::from(limit));
        let now_ms = page.now_ms as i64;
        let items: Vec<Account> = page
            .rows
            .into_iter()
            .map(|row| {
                let read = row.limits.as_ref().map(limits);
                let held = read.unwrap_or_default();
                Account {
                    id: row.seq,
                    limited: limited(plan(None, row.reserve_percent, row.pin), read, now_ms),
                    signed_in: row.signed_in,
                    provider: row.provider,
                    label: row.name,
                    five_hour: window_use(held.five_hour, held.five_hour_reset_override_ms, now_ms),
                    weekly: window_use(held.weekly, held.weekly_reset_override_ms, now_ms),
                }
            })
            .collect();
        assert!(items.windows(2).all(|pair| pair[0].id < pair[1].id));
        Ok(AccountPage {
            items,
            more: page.more,
        })
    }

    /// Picks the account the stored state puts first for a harness in a project: the
    /// role and task do not move it. It reads stored state only, never live workers, so
    /// it is not the launch decision. Inputs: the host, the calling plugin's id, the harness, the role, the
    /// project and the task. Output: the account seq and its model, `model_pick_project`
    /// with no project before any read, `model_pick_none` when no account can take work,
    /// or the refusal.
    fn pick(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        harness: String,
        _role: Option<String>,
        project: Option<String>,
        _task: String,
    ) -> Result<Pick, Refusal> {
        if project.is_none() {
            return Err(rejected("model_pick_project"));
        }
        let rows = model_rows::choice(host, harness, project)?;
        let chosen = first(
            strategy(rows.strategy),
            rows.now_ms as i64,
            &rows.candidates,
        )
        .and_then(|at| rows.candidates.into_iter().nth(at))
        .ok_or_else(|| rejected("model_pick_none"))?;
        assert!(!chosen.paused);
        Ok(Pick {
            account: chosen.seq,
            model: chosen.model,
        })
    }

    /// Reads one account's usage since the start of the hour holding `since_ms`, as the
    /// usage report counts it. Inputs: the host, the calling plugin's id, the account seq and the start. Output:
    /// the usage, or the refusal.
    fn usage(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        account: u64,
        since_ms: u64,
    ) -> Result<Usage, Refusal> {
        let hour = since_ms - since_ms % HOUR_MS;
        assert!(hour <= since_ms && since_ms - hour < HOUR_MS);
        let sums = model_rows::usage(host, account, hour)?;
        Ok(usage(account, &sums))
    }

    fn catalog(&self, _host: &dyn sdk::Host, _caller: &'static str) -> Result<Catalog, Refusal> {
        Ok(Catalog {
            providers: catalog::catalog(),
        })
    }

    fn profile(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        account: u64,
    ) -> Result<AccountProfile, Refusal> {
        accounts::profile(host, account)
    }

    fn add(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        draft: AccountDraft,
    ) -> Result<u64, Refusal> {
        told(host, accounts::add(host, draft))
    }

    fn rename(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        account: u64,
        name: String,
    ) -> Result<(), Refusal> {
        told(host, accounts::rename(host, account, &name))
    }

    fn remove(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        account: u64,
    ) -> Result<(), Refusal> {
        told(host, accounts::remove(host, account))
    }

    fn check(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        account: u64,
    ) -> Result<CheckResult, Refusal> {
        told(host, accounts::check(host, account))
    }

    fn local_models(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        url: String,
    ) -> Result<ModelNames, Refusal> {
        Ok(ModelNames {
            models: accounts::local_models(host, &url)?,
        })
    }

    fn pools(&self, host: &dyn sdk::Host, _caller: &'static str) -> Result<PoolList, Refusal> {
        schedule::pools(host)
    }

    fn save_pool(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        pool: Pool,
    ) -> Result<(), Refusal> {
        told(host, schedule::save_pool(host, pool))
    }

    fn remove_pool(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        id: String,
    ) -> Result<(), Refusal> {
        told(host, schedule::remove_pool(host, id))
    }

    fn schedule(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
    ) -> Result<ScheduleView, Refusal> {
        schedule::schedule(host)
    }

    fn set_strategy(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: Option<String>,
        strategy: Option<String>,
    ) -> Result<(), Refusal> {
        told(host, schedule::set_strategy(host, project, strategy))
    }

    fn set_live_master(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        choice: String,
    ) -> Result<(), Refusal> {
        told(host, schedule::set_live_master(host, choice))
    }

    fn set_plan(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        plan: AccountPlan,
    ) -> Result<(), Refusal> {
        told(host, schedule::set_plan(host, plan))
    }

    fn ranking(&self, host: &dyn sdk::Host, _caller: &'static str) -> Result<Rankings, Refusal> {
        schedule::ranking(host)
    }

    fn provider_retry(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
    ) -> Result<String, Refusal> {
        schedule::provider_retry(host)
    }

    fn set_provider_retry(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        choice: String,
    ) -> Result<(), Refusal> {
        told(host, schedule::set_provider_retry(host, choice))
    }

    fn money(&self, host: &dyn sdk::Host, _caller: &'static str) -> Result<MoneySettings, Refusal> {
        money::money(host)
    }

    fn set_money(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        field: String,
        value: String,
    ) -> Result<(), Refusal> {
        told(host, money::set_money(host, field, value))
    }

    fn usage_table(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        since_ms: u64,
    ) -> Result<UsageTable, Refusal> {
        money::usage_table(host, since_ms)
    }

    fn project_usage(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        since_ms: u64,
    ) -> Result<UsageTable, Refusal> {
        money::project_usage(host, project, since_ms)
    }

    fn set_reset(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        account: u64,
        window: String,
        at_ms: Option<u64>,
    ) -> Result<(), Refusal> {
        told(host, money::set_reset(host, account, window, at_ms))
    }

    fn limit_reads(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
    ) -> Result<LimitReads, Refusal> {
        let rows = model_store::limit_reads(host)?;
        let items = rows.items.into_iter().map(|row| LimitRead {
            account: row.account,
            read_ms: row.read_ms,
            tried_ms: row.tried_ms,
            failed: row.failed,
            asked: row.asked,
            next_ms: row.next_ms,
        });
        Ok(LimitReads {
            items: items.collect(),
        })
    }

    fn check_limits(&self, host: &dyn sdk::Host, _caller: &'static str) -> Result<(), Refusal> {
        told(host, model_store::ask_limits(host))
    }

    fn resets(&self, host: &dyn sdk::Host, _caller: &'static str) -> Result<ResetList, Refusal> {
        resets::resets(host)
    }

    fn spend_reset(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        account: u64,
    ) -> Result<(), Refusal> {
        told(host, resets::spend(host, account))
    }

    fn spend_reset_now(
        &self,
        host: &dyn sdk::Host,
        caller: &'static str,
        account: u64,
    ) -> Result<(), Refusal> {
        told(host, resets::spend_now(host, caller, account))
    }

    fn allow_spend(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        field: String,
        value: String,
    ) -> Result<(), Refusal> {
        told(host, money::allow_spend(host, field, value))
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod bounds_tests {
    use super::{order::Window, window_use};

    #[test]
    fn a_passed_reset_takes_the_share_but_keeps_the_time() {
        let read = |override_ms, now| {
            let window = Window {
                used_percent: 41.999_999_999_9,
                resets_at_ms: Some(50),
            };
            let shown = window_use(Some(window), override_ms, now).unwrap();
            (shown.percent, shown.resets_at_ms)
        };
        assert!(window_use(None, Some(1), 0).is_none());
        assert_eq!(read(None, 49), (Some(42), Some(50)));
        assert_eq!(read(None, 50), (None, Some(50)));
        assert_eq!(read(Some(90), 50), (Some(42), Some(90)));
    }
}
