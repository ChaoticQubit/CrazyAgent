#[path = "order_tests.rs"]
mod order_tests;
use crate::scheduling::{AccountPlan, Candidate, Choice, Excluded, MOVE_MARGIN_PERMILLE};
use crate::scheduling::{Order, OrderWhy, Pin, Standing, Strategy};
use crate::usage::{AccountLimits, LimitWindow};
use std::collections::BTreeSet;

type SortKey = (bool, bool, (bool, i64, i64), u16, bool, usize, usize);
impl Choice {
    pub fn reference_order(&self, candidates: &[Candidate]) -> Order {
        let mut ready = Vec::new();
        let mut excluded = Vec::new();
        for (index, candidate) in candidates.iter().enumerate() {
            match self.reference_exclusion(candidate) {
                Some(why) => excluded.push((index, why)),
                None => ready.push(index),
            }
        }
        ready.sort_by_key(|index| self.reference_key(&candidates[*index], *index));
        assert_eq!(ready.len() + excluded.len(), candidates.len());
        assert!(
            ready
                .iter()
                .chain(excluded.iter().map(|(index, _)| index))
                .collect::<BTreeSet<_>>()
                .len()
                == candidates.len()
        );
        Order { ready, excluded }
    }

    fn reference_windows(&self, candidate: &Candidate) -> (Option<LimitWindow>, Option<LimitWindow>) {
        let limits = self.limits.get(&candidate.connection);
        (
            limits.and_then(|limits| limits.reference_five_hour_at(self.now_ms)),
            limits.and_then(|limits| limits.reference_weekly_at(self.now_ms)),
        )
    }

    fn reference_polled(&self, candidate: &Candidate) -> (Option<LimitWindow>, Option<LimitWindow>) {
        let limits = self.limits.get(&candidate.connection);
        (
            limits.and_then(|limits| limits.reference_polled_five_hour_at(self.now_ms)),
            limits.and_then(|limits| limits.reference_polled_weekly_at(self.now_ms)),
        )
    }

    fn reference_exclusion(&self, candidate: &Candidate) -> Option<Excluded> {
        let plan = self.schedule.plan(&candidate.connection);
        if plan.pin == Some(Pin::NeverUse) {
            return Some(Excluded::NeverUse);
        }
        reference_limit_reached(plan, self.reference_polled(candidate))
    }

    fn reference_key(&self, candidate: &Candidate, index: usize) -> SortKey {
        let plan = self.schedule.plan(&candidate.connection);
        let (five_hour, weekly) = self.reference_windows(candidate);
        let doubtful = reference_limit_reached(plan, (five_hour, weekly)).is_some();
        let permille = |window: Option<LimitWindow>| {
            window.map_or(0, |window| (window.used_percent * 10.0).round() as i64)
        };
        let primary = match self.strategy {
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
        (
            plan.pin == Some(Pin::UseLast),
            doubtful,
            primary,
            plan.rank.unwrap_or(u16::MAX),
            !candidate.current,
            candidate.load,
            index,
        )
    }

    pub fn reference_clearly_before(&self, top: &Candidate, held: &Candidate) -> bool {
        if self.reference_exclusion(held).is_some() {
            return true;
        }
        let (top, held) = (self.reference_key(top, 0), self.reference_key(held, 0));
        if (top.0, top.1) != (held.0, held.1) {
            return (top.0, top.1) < (held.0, held.1);
        }
        let ((top_unknown, top_use, _), (held_unknown, held_use, _)) = (top.2, held.2);
        match self.strategy {
            Strategy::Balanced if (top_unknown, top_use) != (held_unknown, held_use) => {
                !top_unknown && !held_unknown && held_use - top_use >= MOVE_MARGIN_PERMILLE
            }
            Strategy::UseItOrLoseIt if top.2 != held.2 => top.2 < held.2,
            _ => top.3 < held.3,
        }
    }
}

fn reference_limit_reached(
    plan: AccountPlan,
    (five_hour, weekly): (Option<LimitWindow>, Option<LimitWindow>),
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
impl Choice {
    fn reference_why(&self, key: &SortKey, above: Option<&SortKey>) -> OrderWhy {
        assert!(
            above.is_none_or(|row| row < key),
            "the order sorted by these keys"
        );
        let (use_last, doubtful, primary, rank, ..) = *key;
        if use_last {
            return OrderWhy::UseLast;
        }
        if doubtful {
            return OrderWhy::LimitReported;
        }
        if primary.0 {
            return OrderWhy::NoReading;
        }
        let tie = || match above {
            Some(row) if row.3 != rank => OrderWhy::TiedRank {
                rank: (rank != u16::MAX).then_some(rank),
            },
            _ => OrderWhy::TiedOrder,
        };
        match self.strategy {
            Strategy::ManualRank if rank == u16::MAX => OrderWhy::Unranked,
            Strategy::ManualRank => OrderWhy::Ranked { rank },
            Strategy::UseItOrLoseIt => match above {
                None => OrderWhy::ResetsSoonest {
                    resets_ms: primary.1,
                },
                Some(row) if row.2.1 < primary.1 => OrderWhy::ResetsLater {
                    resets_ms: primary.1,
                },
                Some(_) => tie(),
            },
            Strategy::Balanced => match above {
                None => OrderWhy::LeastUsed,
                Some(row) if row.2.1 < primary.1 => OrderWhy::MoreUsed,
                Some(row) if row.2.2 < primary.2 => OrderWhy::MoreFiveHourUsed,
                Some(_) => tie(),
            },
        }
    }

    fn reference_next(&self, candidate: &Candidate, why: OrderWhy) -> Standing {
        let plan = self.schedule.plan(&candidate.connection);
        let (_, weekly) = self.reference_windows(candidate);
        Standing::Next {
            weekly_resets_ms: weekly.and_then(|window| window.resets_at_ms),
            weekly_left_percent: weekly.map(|window| {
                let room = (f64::from(100 - plan.reserve_percent) - window.used_percent).max(0.0);
                assert!(room <= 100.0);
                room.floor() as u8
            }),
            use_last: plan.pin == Some(Pin::UseLast),
            why,
        }
    }

    fn reference_held(&self, candidate: &Candidate, why: Excluded) -> Standing {
        match why {
            Excluded::NeverUse => Standing::NeverUse,
            Excluded::FiveHourCap { resets_ms } => Standing::FiveHourCap {
                until_ms: resets_ms,
            },
            Excluded::WeeklyReserve { resets_ms } => Standing::ReserveReached {
                reserve_percent: self.schedule.plan(&candidate.connection).reserve_percent,
                until_ms: resets_ms,
            },
        }
    }
}
impl AccountLimits {
    pub fn reference_five_hour_at(&self, now_ms: i64) -> Option<LimitWindow> {
        reference_window_at(self.five_hour, self.five_hour_reset_override_ms, now_ms)
    }

    pub fn reference_weekly_at(&self, now_ms: i64) -> Option<LimitWindow> {
        reference_window_at(self.weekly, self.weekly_reset_override_ms, now_ms)
    }

    pub fn reference_polled_five_hour_at(&self, now_ms: i64) -> Option<LimitWindow> {
        reference_window_at(
            self.polled_five_hour,
            self.five_hour_reset_override_ms,
            now_ms,
        )
    }

    pub fn reference_polled_weekly_at(&self, now_ms: i64) -> Option<LimitWindow> {
        reference_window_at(self.polled_weekly, self.weekly_reset_override_ms, now_ms)
    }
}
pub fn reference_window_at(
    observed: Option<LimitWindow>,
    override_ms: Option<i64>,
    now_ms: i64,
) -> Option<LimitWindow> {
    let observed = observed?;
    assert!((0.0..=100.0).contains(&observed.used_percent));
    let resets_at_ms = override_ms.or(observed.resets_at_ms);
    if resets_at_ms.is_some_and(|at| at <= now_ms) {
        return Some(LimitWindow {
            used_percent: 0.0,
            resets_at_ms: None,
        });
    }
    Some(LimitWindow {
        used_percent: observed.used_percent,
        resets_at_ms,
    })
}

