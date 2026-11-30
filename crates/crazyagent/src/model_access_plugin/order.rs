use crate::scheduling::{Candidate, Choice, Excluded, Order, OrderWhy, Pin, Standing, Strategy};
use crate::usage::{AccountLimits, LimitWindow};
use crazyagent_plugin_model_access::order as plugin;

/// The plugin's strategy for an engine strategy. Input: the strategy. Output: its mirror.
fn strategy(strategy: Strategy) -> plugin::Strategy {
    match strategy {
        Strategy::UseItOrLoseIt => plugin::Strategy::UseItOrLoseIt,
        Strategy::ManualRank => plugin::Strategy::ManualRank,
        Strategy::Balanced => plugin::Strategy::Balanced,
    }
}

/// The plugin's window for an engine window. Input: the window. Output: its mirror.
fn window(window: LimitWindow) -> plugin::Window {
    plugin::Window {
        used_percent: window.used_percent,
        resets_at_ms: window.resets_at_ms,
    }
}

/// The engine's window for a plugin window. Input: the window. Output: its mirror.
fn limit_window(window: plugin::Window) -> LimitWindow {
    LimitWindow {
        used_percent: window.used_percent,
        resets_at_ms: window.resets_at_ms,
    }
}

/// The windows and manual resets of one account's limits that the order reads.
/// Input: the limits. Output: their mirror.
fn limits(limits: &AccountLimits) -> plugin::Limits {
    plugin::Limits {
        five_hour: limits.five_hour.map(window),
        weekly: limits.weekly.map(window),
        polled_five_hour: limits.polled_five_hour.map(window),
        polled_weekly: limits.polled_weekly.map(window),
        five_hour_reset_override_ms: limits.five_hour_reset_override_ms,
        weekly_reset_override_ms: limits.weekly_reset_override_ms,
    }
}

/// One candidate as the plugin sees it: the owner's plan, its limits when read, its load
/// and whether work runs on it. Inputs: the choice and the candidate. Output: the account.
fn account(choice: &Choice, candidate: &Candidate) -> plugin::Account {
    let plan = choice.schedule.plan(&candidate.connection);
    plugin::Account {
        plan: plugin::Plan {
            rank: plan.rank,
            reserve_percent: plan.reserve_percent,
            pin: plan.pin.map(|pin| match pin {
                Pin::UseLast => plugin::Pin::UseLast,
                Pin::NeverUse => plugin::Pin::NeverUse,
            }),
        },
        limits: choice.limits.get(&candidate.connection).map(limits),
        load: candidate.load,
        current: candidate.current,
    }
}

/// The engine's reason for a plugin exclusion. Input: the reason. Output: its mirror.
fn excluded(why: plugin::Excluded) -> Excluded {
    match why {
        plugin::Excluded::NeverUse => Excluded::NeverUse,
        plugin::Excluded::FiveHourCap { resets_ms } => Excluded::FiveHourCap { resets_ms },
        plugin::Excluded::WeeklyReserve { resets_ms } => Excluded::WeeklyReserve { resets_ms },
    }
}

/// The plugin's reason for an engine exclusion. Input: the reason. Output: its mirror.
fn plugin_excluded(why: Excluded) -> plugin::Excluded {
    match why {
        Excluded::NeverUse => plugin::Excluded::NeverUse,
        Excluded::FiveHourCap { resets_ms } => plugin::Excluded::FiveHourCap { resets_ms },
        Excluded::WeeklyReserve { resets_ms } => plugin::Excluded::WeeklyReserve { resets_ms },
    }
}

/// The engine's reason for a plugin order reason. Input: the reason. Output: its mirror.
fn order_why(why: plugin::Why) -> OrderWhy {
    match why {
        plugin::Why::UseLast => OrderWhy::UseLast,
        plugin::Why::LimitReported => OrderWhy::LimitReported,
        plugin::Why::NoReading => OrderWhy::NoReading,
        plugin::Why::ResetsSoonest { resets_ms } => OrderWhy::ResetsSoonest { resets_ms },
        plugin::Why::ResetsLater { resets_ms } => OrderWhy::ResetsLater { resets_ms },
        plugin::Why::LeastUsed => OrderWhy::LeastUsed,
        plugin::Why::MoreUsed => OrderWhy::MoreUsed,
        plugin::Why::MoreFiveHourUsed => OrderWhy::MoreFiveHourUsed,
        plugin::Why::Ranked { rank } => OrderWhy::Ranked { rank },
        plugin::Why::Unranked => OrderWhy::Unranked,
        plugin::Why::TiedRank { rank } => OrderWhy::TiedRank { rank },
        plugin::Why::TiedOrder => OrderWhy::TiedOrder,
    }
}

/// The plugin's reason for an engine order reason. Input: the reason. Output: its mirror.
fn plugin_why(why: OrderWhy) -> plugin::Why {
    match why {
        OrderWhy::UseLast => plugin::Why::UseLast,
        OrderWhy::LimitReported => plugin::Why::LimitReported,
        OrderWhy::NoReading => plugin::Why::NoReading,
        OrderWhy::ResetsSoonest { resets_ms } => plugin::Why::ResetsSoonest { resets_ms },
        OrderWhy::ResetsLater { resets_ms } => plugin::Why::ResetsLater { resets_ms },
        OrderWhy::LeastUsed => plugin::Why::LeastUsed,
        OrderWhy::MoreUsed => plugin::Why::MoreUsed,
        OrderWhy::MoreFiveHourUsed => plugin::Why::MoreFiveHourUsed,
        OrderWhy::Ranked { rank } => plugin::Why::Ranked { rank },
        OrderWhy::Unranked => plugin::Why::Unranked,
        OrderWhy::TiedRank { rank } => plugin::Why::TiedRank { rank },
        OrderWhy::TiedOrder => plugin::Why::TiedOrder,
    }
}

/// The engine's standing for a plugin standing. Input: the standing. Output: its mirror.
fn standing(standing: plugin::Standing) -> Standing {
    match standing {
        plugin::Standing::Next {
            weekly_resets_ms,
            weekly_left_percent,
            use_last,
            why,
        } => Standing::Next {
            weekly_resets_ms,
            weekly_left_percent,
            use_last,
            why: order_why(why),
        },
        plugin::Standing::NeverUse => Standing::NeverUse,
        plugin::Standing::FiveHourCap { until_ms } => Standing::FiveHourCap { until_ms },
        plugin::Standing::ReserveReached {
            reserve_percent,
            until_ms,
        } => Standing::ReserveReached {
            reserve_percent,
            until_ms,
        },
    }
}

/// The plugin order over the candidates' accounts held in a stack buffer of `N`, so a
/// pool of up to `N` members orders with no heap buffer. Inputs: the choice, at most `N`
/// candidates and the first of them. Output: the plugin's order.
fn ordered<const N: usize>(
    choice: &Choice,
    candidates: &[Candidate],
    first: &Candidate,
) -> plugin::Order {
    assert!(!candidates.is_empty() && candidates.len() <= N);
    let mut buffer = [account(choice, first); N];
    for (slot, candidate) in buffer.iter_mut().zip(candidates).skip(1) {
        *slot = account(choice, candidate);
    }
    plugin::order(
        strategy(choice.strategy),
        choice.now_ms,
        &buffer[..candidates.len()],
    )
}

/// Orders candidates through the plugin, each converted once. Inputs: the choice and the
/// candidates in pool order. Output: the order, as indices into the candidates.
pub(crate) fn order(choice: &Choice, candidates: &[Candidate]) -> Order {
    let order = match candidates {
        [] => plugin::order(strategy(choice.strategy), choice.now_ms, &[]),
        [first, ..] => match candidates.len() {
            1 => ordered::<1>(choice, candidates, first),
            2..=4 => ordered::<4>(choice, candidates, first),
            5..=16 => ordered::<16>(choice, candidates, first),
            _ => {
                let accounts: Vec<plugin::Account> = candidates
                    .iter()
                    .map(|candidate| account(choice, candidate))
                    .collect();
                plugin::order(strategy(choice.strategy), choice.now_ms, &accounts)
            }
        },
    };
    Order {
        ready: order.ready,
        excluded: order
            .excluded
            .into_iter()
            .map(|(index, why)| (index, excluded(why)))
            .collect(),
    }
}

/// Tells through the plugin whether work on `held` may move to `top`. Inputs: the choice
/// and the two candidates. Output: the answer.
pub(crate) fn clearly_before(choice: &Choice, top: &Candidate, held: &Candidate) -> bool {
    plugin::clearly_before(
        strategy(choice.strategy),
        choice.now_ms,
        &account(choice, top),
        &account(choice, held),
    )
}

/// The plugin sort key of one candidate. Inputs: the choice, the candidate and its place
/// in the caller's list. Output: the key.
pub(crate) fn key(choice: &Choice, candidate: &Candidate, index: usize) -> plugin::Key {
    plugin::key(
        strategy(choice.strategy),
        choice.now_ms,
        &account(choice, candidate),
        index,
    )
}

/// Why a ready candidate follows the one above it, through the plugin. Inputs: the
/// strategy, its key and the key above it. Output: the reason.
pub(crate) fn why(chosen: Strategy, key: &plugin::Key, above: Option<&plugin::Key>) -> OrderWhy {
    order_why(plugin::why(strategy(chosen), key, above))
}

/// Where a ready candidate stands, through the plugin. Inputs: the choice, the candidate
/// and why it stands there. Output: the standing.
pub(crate) fn next(choice: &Choice, candidate: &Candidate, why: OrderWhy) -> Standing {
    standing(plugin::next(
        choice.now_ms,
        &account(choice, candidate),
        plugin_why(why),
    ))
}

/// Where a left-out candidate stands, through the plugin. Inputs: the choice, the
/// candidate and why it is left out. Output: the standing.
pub(crate) fn held(choice: &Choice, candidate: &Candidate, why: Excluded) -> Standing {
    standing(plugin::held(
        &account(choice, candidate),
        plugin_excluded(why),
    ))
}

/// One window aged to `now_ms` with its manual reset, through the plugin. Inputs: the
/// window, the manual reset and the clock. Output: the window, or none.
pub(crate) fn window_at(
    observed: Option<LimitWindow>,
    override_ms: Option<i64>,
    now_ms: i64,
) -> Option<LimitWindow> {
    plugin::window_at(observed.map(window), override_ms, now_ms).map(limit_window)
}
