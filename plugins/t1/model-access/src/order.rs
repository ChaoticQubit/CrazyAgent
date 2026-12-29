use alloc::collections::BTreeSet;
use alloc::vec::Vec;

use crate::number::{floored_percent, rounded};

/// How much less weekly use, in tenths of a percent, a Balanced pool's top account needs
/// before work that already runs on another account moves to it. Readings closer than
/// this pass each other with every turn, so they move nothing.
pub const MOVE_MARGIN_PERMILLE: i64 = 50;

/// How a pool orders the accounts that can take work: soonest weekly reset first, the
/// owner's rank alone, or least weekly use first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strategy {
    UseItOrLoseIt,
    ManualRank,
    Balanced,
}

/// An owner pin on one account: only after every other account, or never.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pin {
    UseLast,
    NeverUse,
}

/// The owner's choices for one account: its rank (1 first, none after every ranked
/// account), the weekly percent kept back and an optional pin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Plan {
    pub rank: Option<u16>,
    pub reserve_percent: u8,
    pub pin: Option<Pin>,
}

/// One usage window: the percent used, 0 to 100, and when it resets in milliseconds since
/// the epoch, when the provider said.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    pub used_percent: f64,
    pub resets_at_ms: Option<i64>,
}

/// One account's windows as last read, by any reading and by the last poll, with the
/// owner's manual reset of each window kind.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Limits {
    pub five_hour: Option<Window>,
    pub weekly: Option<Window>,
    pub polled_five_hour: Option<Window>,
    pub polled_weekly: Option<Window>,
    pub five_hour_reset_override_ms: Option<i64>,
    pub weekly_reset_override_ms: Option<i64>,
}

/// One account a caller may give work: its plan, its limits when read, its live agents
/// and whether the work already runs on it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Account {
    pub plan: Plan,
    pub limits: Option<Limits>,
    pub load: usize,
    pub current: bool,
}

/// How one ready account sorts: `use_last` pin, a newer reading that reaches a limit the
/// last poll did not, the strategy's own order (unknown last), rank, not the current
/// account, live agents and the caller's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key(
    pub bool,
    pub bool,
    pub (bool, i64, i64),
    pub u16,
    pub bool,
    pub usize,
    pub usize,
);

/// Why an account is left out of the accounts that can take work now, with the reset
/// time that ends it when known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Excluded {
    NeverUse,
    FiveHourCap { resets_ms: Option<i64> },
    WeeklyReserve { resets_ms: Option<i64> },
}

/// The order to try accounts in, as indices into the caller's list, and the accounts
/// left out with why. Every account appears exactly once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order {
    pub ready: Vec<usize>,
    pub excluded: Vec<(usize, Excluded)>,
}

/// Why a ready account stands where it does: the first field of its sort key that sets it
/// apart from the account above it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    UseLast,
    LimitReported,
    NoReading,
    ResetsSoonest { resets_ms: i64 },
    ResetsLater { resets_ms: i64 },
    LeastUsed,
    MoreUsed,
    MoreFiveHourUsed,
    Ranked { rank: u16 },
    Unranked,
    TiedRank { rank: Option<u16> },
    TiedOrder,
}

/// Where one account stands now: next in line with its weekly reset, the weekly percent
/// it may still use before its reserve and why, or held with why and until when.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Next {
        weekly_resets_ms: Option<i64>,
        weekly_left_percent: Option<u8>,
        use_last: bool,
        why: Why,
    },
    NeverUse,
    FiveHourCap {
        until_ms: Option<i64>,
    },
    ReserveReached {
        reserve_percent: u8,
        until_ms: Option<i64>,
    },
}

/// Applies the owner's manual reset to an observed window and ages it to `now_ms`: a
/// manual reset replaces the observed reset time, and a window whose reset has passed
/// counts as unused with its next reset unknown. Inputs: the window, the manual reset and
/// the clock. Output: the window, or none when none was observed.
pub fn window_at(
    observed: Option<Window>,
    override_ms: Option<i64>,
    now_ms: i64,
) -> Option<Window> {
    let observed = observed?;
    assert!((0.0..=100.0).contains(&observed.used_percent));
    let resets_at_ms = override_ms.or(observed.resets_at_ms);
    if resets_at_ms.is_some_and(|at| at <= now_ms) {
        return Some(Window {
            used_percent: 0.0,
            resets_at_ms: None,
        });
    }
    Some(Window {
        used_percent: observed.used_percent,
        resets_at_ms,
    })
}

/// The 5-hour and weekly windows of an account as they stand now, from any reading when
/// `polled` is false and from the last poll when it is true. Inputs: the account, the
/// reading kind and the clock. Output: both windows.
fn windows(account: &Account, polled: bool, now_ms: i64) -> (Option<Window>, Option<Window>) {
    let Some(limits) = account.limits else {
        return (None, None);
    };
    let (five_hour, weekly) = if polled {
        (limits.polled_five_hour, limits.polled_weekly)
    } else {
        (limits.five_hour, limits.weekly)
    };
    (
        window_at(five_hour, limits.five_hour_reset_override_ms, now_ms),
        window_at(weekly, limits.weekly_reset_override_ms, now_ms),
    )
}

/// Why the account is left out now: a `never_use` pin, or a limit the last poll reached.
/// Inputs: the account and the clock. Output: why, or none when it can take work.
fn exclusion(account: &Account, now_ms: i64) -> Option<Excluded> {
    if account.plan.pin == Some(Pin::NeverUse) {
        return Some(Excluded::NeverUse);
    }
    limit_reached(account.plan, windows(account, true, now_ms))
}

/// The limit 5-hour and weekly windows reach under an account's plan: a full 5-hour
/// window, else weekly use at or above 100 minus the reserve. Inputs: the plan and the
/// windows as they stand now. Output: why they would leave the account out, if they would.
fn limit_reached(
    plan: Plan,
    (five_hour, weekly): (Option<Window>, Option<Window>),
) -> Option<Excluded> {
    if let Some(window) = five_hour.filter(|window| window.used_percent >= 100.0) {
        return Some(Excluded::FiveHourCap {
            resets_ms: window.resets_at_ms,
        });
    }
    let ceiling = f64::from(100 - plan.reserve_percent);
    weekly
        .filter(|window| window.used_percent >= ceiling)
        .map(|window| Excluded::WeeklyReserve {
            resets_ms: window.resets_at_ms,
        })
}

/// Orders accounts: a `never_use` pin or a limit the last poll reached leaves one out,
/// the rest sort by `key`. Inputs: the strategy, the clock and the accounts in pool
/// order. Output: the order, every account exactly once.
pub fn order(strategy: Strategy, now_ms: i64, accounts: &[Account]) -> Order {
    match accounts {
        [] => {
            return Order {
                ready: Vec::new(),
                excluded: Vec::new(),
            };
        }
        [only] => {
            return match exclusion(only, now_ms) {
                Some(why) => Order {
                    ready: Vec::new(),
                    excluded: alloc::vec![(0, why)],
                },
                None => Order {
                    ready: alloc::vec![0],
                    excluded: Vec::new(),
                },
            };
        }
        [first, second] => {
            let mut ready = Vec::with_capacity(2);
            let mut excluded = Vec::new();
            for (index, account) in [first, second].into_iter().enumerate() {
                match exclusion(account, now_ms) {
                    Some(why) => excluded.push((index, why)),
                    None => ready.push(index),
                }
            }
            if ready.len() == 2
                && key(strategy, now_ms, second, 1) < key(strategy, now_ms, first, 0)
            {
                ready.swap(0, 1);
            }
            assert_eq!(ready.len() + excluded.len(), 2);
            return Order { ready, excluded };
        }
        _ => {}
    }
    let mut ready = Vec::new();
    let mut excluded = Vec::new();
    for (index, account) in accounts.iter().enumerate() {
        match exclusion(account, now_ms) {
            Some(why) => excluded.push((index, why)),
            None => ready.push(index),
        }
    }
    ready.sort_by_key(|index| key(strategy, now_ms, &accounts[*index], *index));
    assert_eq!(ready.len() + excluded.len(), accounts.len());
    assert!(
        ready
            .iter()
            .chain(excluded.iter().map(|(index, _)| index))
            .collect::<BTreeSet<_>>()
            .len()
            == accounts.len()
    );
    Order { ready, excluded }
}

/// The sort key of one ready account. Inputs: the strategy, the clock, the account and
/// its place in the caller's list. Output: the key.
pub fn key(strategy: Strategy, now_ms: i64, account: &Account, index: usize) -> Key {
    let plan = account.plan;
    let (five_hour, weekly) = windows(account, false, now_ms);
    let doubtful = limit_reached(plan, (five_hour, weekly)).is_some();
    let permille =
        |window: Option<Window>| window.map_or(0, |window| rounded(window.used_percent * 10.0));
    let primary = match strategy {
        Strategy::UseItOrLoseIt => match weekly.and_then(|window| window.resets_at_ms) {
            Some(resets_ms) => (false, resets_ms, 0),
            None => (true, 0, 0),
        },
        Strategy::ManualRank => (false, 0, 0),
        Strategy::Balanced => match weekly {
            Some(window) => (false, permille(Some(window)), permille(five_hour)),
            None => (true, 0, 0),
        },
    };
    Key(
        plan.pin == Some(Pin::UseLast),
        doubtful,
        primary,
        plan.rank.unwrap_or(u16::MAX),
        !account.current,
        account.load,
        index,
    )
}

/// Tells whether `top` is clearly ahead of `held`, the account work already runs on: the
/// held account is left out; a Use last pin or a reached limit puts it behind; the
/// strategy's order does, which under Balanced needs weekly use lower by
/// `MOVE_MARGIN_PERMILLE`; or rank does once the strategy sees them level. Output: the answer.
pub fn clearly_before(strategy: Strategy, now_ms: i64, top: &Account, held: &Account) -> bool {
    if exclusion(held, now_ms).is_some() {
        return true;
    }
    let (top, held) = (
        key(strategy, now_ms, top, 0),
        key(strategy, now_ms, held, 0),
    );
    if (top.0, top.1) != (held.0, held.1) {
        return (top.0, top.1) < (held.0, held.1);
    }
    let ((top_unknown, top_use, _), (held_unknown, held_use, _)) = (top.2, held.2);
    match strategy {
        Strategy::Balanced if (top_unknown, top_use) != (held_unknown, held_use) => {
            !top_unknown && !held_unknown && held_use - top_use >= MOVE_MARGIN_PERMILLE
        }
        Strategy::UseItOrLoseIt if top.2 != held.2 => top.2 < held.2,
        _ => top.3 < held.3,
    }
}

/// Says why a ready account follows the one above it: the first field of its sort key
/// that sets it apart. Inputs: the strategy, its key and the key above it, if any.
/// Output: the reason.
pub fn why(strategy: Strategy, key: &Key, above: Option<&Key>) -> Why {
    assert!(
        above.is_none_or(|row| row < key),
        "the order sorted by these keys"
    );
    let Key(use_last, doubtful, primary, rank, ..) = *key;
    if use_last {
        return Why::UseLast;
    }
    if doubtful {
        return Why::LimitReported;
    }
    if primary.0 {
        return Why::NoReading;
    }
    let tie = || match above {
        Some(row) if row.3 != rank => Why::TiedRank {
            rank: (rank != u16::MAX).then_some(rank),
        },
        _ => Why::TiedOrder,
    };
    match strategy {
        Strategy::ManualRank if rank == u16::MAX => Why::Unranked,
        Strategy::ManualRank => Why::Ranked { rank },
        Strategy::UseItOrLoseIt => match above {
            None => Why::ResetsSoonest {
                resets_ms: primary.1,
            },
            Some(row) if row.2.1 < primary.1 => Why::ResetsLater {
                resets_ms: primary.1,
            },
            Some(_) => tie(),
        },
        Strategy::Balanced => match above {
            None => Why::LeastUsed,
            Some(row) if row.2.1 < primary.1 => Why::MoreUsed,
            Some(row) if row.2.2 < primary.2 => Why::MoreFiveHourUsed,
            Some(_) => tie(),
        },
    }
}

/// Where a ready account stands: next, with its weekly reset, the weekly percent left
/// before its reserve and its pin. Inputs: the clock, the account and why it stands
/// there. Output: the standing.
pub fn next(now_ms: i64, account: &Account, why: Why) -> Standing {
    let plan = account.plan;
    let (_, weekly) = windows(account, false, now_ms);
    Standing::Next {
        weekly_resets_ms: weekly.and_then(|window| window.resets_at_ms),
        weekly_left_percent: weekly.map(|window| {
            let room = (f64::from(100 - plan.reserve_percent) - window.used_percent).max(0.0);
            assert!(room <= 100.0);
            floored_percent(room)
        }),
        use_last: plan.pin == Some(Pin::UseLast),
        why,
    }
}

/// Where a left-out account stands: held by its pin, its 5-hour window or its weekly
/// reserve, until the reset when known. Inputs: the account and why it is left out.
/// Output: the standing.
pub fn held(account: &Account, why: Excluded) -> Standing {
    match why {
        Excluded::NeverUse => Standing::NeverUse,
        Excluded::FiveHourCap { resets_ms } => Standing::FiveHourCap {
            until_ms: resets_ms,
        },
        Excluded::WeeklyReserve { resets_ms } => Standing::ReserveReached {
            reserve_percent: account.plan.reserve_percent,
            until_ms: resets_ms,
        },
    }
}

#[cfg(test)]
mod tests;
