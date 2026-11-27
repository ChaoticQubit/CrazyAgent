use super::{SortKey, reference_window_at};
use crate::model_access_plugin::order as adapter;
use crate::protocol::CredentialRef;
use crate::scheduling::{AccountEntry, AccountPlan, Candidate, Choice, Pin, Strategy};
use crate::usage::{AccountLimits, LimitWindow};
use crazyagent_plugin_model_access::number::{floored_percent, rounded};
use crazyagent_plugin_model_access::order::{self as plugin, Key, Window};

const NOW: i64 = 1_800_000_000_000;
const USED: [f64; 14] = [
    0.0, 1.0, 10.0, 12.25, 12.35, 14.9, 15.0, 15.1, 49.95, 50.0, 80.0, 99.0, 99.99, 100.0,
];
const RESETS: [Option<i64>; 6] = [
    None,
    Some(NOW - 1),
    Some(NOW),
    Some(NOW + 1),
    Some(NOW + 3_600_000),
    Some(NOW + 7_200_000),
];
const OVERRIDES: [Option<i64>; 6] = [
    None,
    None,
    Some(NOW - 1),
    Some(NOW),
    Some(NOW + 1),
    Some(NOW + 3_600_000),
];
const RANKS: [Option<u16>; 4] = [None, Some(1), Some(2), Some(999)];
const RESERVES: [u8; 5] = [0, 1, 20, 50, 99];
const PINS: [Option<Pin>; 4] = [None, None, Some(Pin::UseLast), Some(Pin::NeverUse)];
const SIZES: [usize; 3] = [1, 2, 15];
const TRIALS: usize = 200;

/// A fixed-seed draw over the grid values, so every run sees the same accounts.
/// Input: the seed. Output: one grid value per `pick`.
struct Draw(u64);

impl Draw {
    /// Steps the generator and picks one value. Input: the values. Output: one of them.
    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        from[usize::try_from(self.0 >> 33).unwrap() % from.len()]
    }

    /// Draws one window or none. Output: the window.
    fn window(&mut self) -> Option<LimitWindow> {
        self.pick(&[true, true, false]).then(|| LimitWindow {
            used_percent: self.pick(&USED),
            resets_at_ms: self.pick(&RESETS),
        })
    }

    /// Draws one account's limits, all four windows and both manual resets.
    /// Input: the account. Output: the limits.
    fn limits(&mut self, account: &CredentialRef) -> AccountLimits {
        AccountLimits {
            account: account.clone(),
            plan: None,
            five_hour: self.window(),
            weekly: self.window(),
            polled_five_hour: self.window(),
            polled_weekly: self.window(),
            five_hour_reset_override_ms: self.pick(&OVERRIDES),
            weekly_reset_override_ms: self.pick(&OVERRIDES),
            source: None,
            observed_ms: None,
            checked_ms: None,
            failure: None,
            five_hour_left_out: None,
            weekly_left_out: None,
            five_hour_left_out_label: None,
            weekly_left_out_label: None,
        }
    }

    /// Draws one choice under `strategy` with `size` candidates, each with a drawn plan,
    /// limits or none, load and current flag. Output: the choice and its candidates.
    fn choice(&mut self, strategy: Strategy, size: usize) -> (Choice, Vec<Candidate>) {
        let mut choice = Choice {
            strategy,
            now_ms: NOW,
            ..Choice::default()
        };
        let mut candidates = Vec::with_capacity(size);
        for at in 0..size {
            let connection = CredentialRef::new(format!("account-{at}")).unwrap();
            let plan = AccountPlan {
                rank: self.pick(&RANKS),
                reserve_percent: self.pick(&RESERVES),
                pin: self.pick(&PINS),
            };
            if plan != AccountPlan::default() {
                choice.schedule.accounts.push(AccountEntry {
                    connection: connection.clone(),
                    plan,
                });
            }
            if self.pick(&[true, true, false]) {
                let limits = self.limits(&connection);
                choice.limits.insert(connection.clone(), limits);
            }
            candidates.push(Candidate {
                connection,
                load: self.pick(&[0, 1, 2]),
                current: self.pick(&[false, false, true]),
            });
        }
        (choice, candidates)
    }
}

/// Every drawn choice of the grid: each strategy, each size, `TRIALS` times.
/// Output: the choices with their candidates.
fn grid() -> Vec<(Choice, Vec<Candidate>)> {
    let mut draw = Draw(0x5eed);
    let mut out = Vec::new();
    for strategy in Strategy::ALL {
        for size in SIZES {
            for _ in 0..TRIALS {
                out.push(draw.choice(strategy, size));
            }
        }
    }
    out
}

/// The plugin's core-only rounding equals `f64::round` then `as i64` on every value the
/// sort key can see and on the edges. Output: none; a mismatch fails naming the value.
#[test]
fn the_plugin_rounding_matches_std_round() {
    let mut values: Vec<f64> = (-2_000_000..=2_000_000)
        .map(|k| f64::from(k) / 1000.0)
        .collect();
    values.extend([
        0.05,
        0.15,
        0.25,
        0.35,
        0.45,
        0.499_999_999_999_999_94,
        -0.0,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        1e300,
        -1e300,
        4_503_599_627_370_496.0,
        9_007_199_254_740_993.0,
        9_223_372_036_854_775_808.0,
        -9_223_372_036_854_775_808.0,
        f64::MAX,
        f64::MIN,
        f64::MIN_POSITIVE,
        f64::EPSILON,
    ]);
    for value in values {
        assert_eq!(rounded(value), value.round() as i64, "value {value:?}");
    }
}

/// The plugin's weekly room equals `floor` then `as u8` on every room `next` can see: the
/// reserve ceiling minus a used share in 0..=100, clamped at 0. Output: none.
#[test]
fn the_plugin_weekly_room_matches_std_floor() {
    for reserve in 0..=99u8 {
        for k in 0..=100_000 {
            let used = f64::from(k) / 1000.0;
            let room = (f64::from(100 - reserve) - used).max(0.0);
            assert_eq!(
                floored_percent(room),
                room.floor() as u8,
                "reserve {reserve} used {used}"
            );
        }
    }
}

/// A room above 100 percent is refused, since no reserve and used share can make one.
/// Output: none; the call panics.
#[test]
#[should_panic]
fn a_weekly_room_above_a_whole_window_is_refused() {
    floored_percent(100.5);
}

/// The reference copies are the base bodies with `reference_` added, line for line, so
/// the rows below compare against the order as it was. Output: none.
#[test]
fn the_reference_copies_are_byte_equal_to_the_base() {
    let file = include_str!("order_reference_tests.rs");
    let (_, body) = file
        .split_once("\n\n")
        .expect("the prelude ends at the first blank line");
    let body = body.replace("reference_", "");
    let base = include_str!("order_tests_base.txt");
    assert_eq!(body.lines().count(), base.lines().count());
    for (at, (copied, original)) in body.lines().zip(base.lines()).enumerate() {
        assert_eq!(copied, original, "line {}", at + 1);
    }
}

/// The plugin order equals the reference order on every drawn choice: each strategy,
/// pins, reserves, ranks, limits and manual resets, with 1, 2 and 15 candidates.
/// Output: none.
#[test]
fn the_plugin_order_equals_the_reference_for_every_strategy() {
    for (choice, candidates) in grid() {
        assert_eq!(
            choice.order(&candidates),
            choice.reference_order(&candidates)
        );
    }
}

/// The plugin's move test equals the reference on every (top, held) pair of every drawn
/// choice, which covers Balanced weekly gaps below, at and above the margin. Output: none.
#[test]
fn the_plugin_clearly_before_equals_the_reference() {
    for (choice, candidates) in grid() {
        for top in &candidates {
            for held in &candidates {
                assert_eq!(
                    choice.clearly_before(top, held),
                    choice.reference_clearly_before(top, held)
                );
            }
        }
    }
}

/// The plugin's key, why, next and held equal the reference for every account of every
/// drawn choice, walked in the reference order as the ranking walks it. Output: none.
#[test]
fn the_plugin_ranking_equals_the_reference_ranking() {
    for (choice, candidates) in grid() {
        let order = choice.reference_order(&candidates);
        let mut above: Option<SortKey> = None;
        let mut above_plugin: Option<Key> = None;
        for &at in &order.ready {
            let key = choice.reference_key(&candidates[at], at);
            let plugin_key = adapter::key(&choice, &candidates[at], at);
            let Key(use_last, doubtful, primary, rank, other, load, index) = plugin_key;
            assert_eq!((use_last, doubtful, primary, rank, other, load, index), key);
            let why = choice.reference_why(&key, above.as_ref());
            assert_eq!(
                adapter::why(choice.strategy, &plugin_key, above_plugin.as_ref()),
                why
            );
            assert_eq!(
                adapter::next(&choice, &candidates[at], why),
                choice.reference_next(&candidates[at], why)
            );
            above = Some(key);
            above_plugin = Some(plugin_key);
        }
        for &(at, why) in &order.excluded {
            assert_eq!(
                adapter::held(&choice, &candidates[at], why),
                choice.reference_held(&candidates[at], why)
            );
        }
    }
}

/// The engine's `window_at` equals the reference on every used share, reset and manual
/// reset of the grid, and on no window. Output: none.
#[test]
fn the_plugin_window_at_equals_the_reference() {
    let mut observed = vec![None];
    for used_percent in USED {
        for resets_at_ms in RESETS {
            observed.push(Some(LimitWindow {
                used_percent,
                resets_at_ms,
            }));
        }
    }
    for window in observed {
        for override_ms in OVERRIDES {
            assert_eq!(
                crate::usage::window_at(window, override_ms, NOW),
                reference_window_at(window, override_ms, NOW)
            );
        }
    }
}

/// A window whose reset has passed reads as unused with no reset, and a manual reset in
/// the future replaces the observed one. Output: none.
#[test]
fn a_window_past_its_reset_reads_as_reset_in_the_plugin() {
    let observed = Window {
        used_percent: 40.0,
        resets_at_ms: Some(NOW),
    };
    let reset = Window {
        used_percent: 0.0,
        resets_at_ms: None,
    };
    assert_eq!(plugin::window_at(Some(observed), None, NOW), Some(reset));
    assert_eq!(
        plugin::window_at(Some(observed), Some(NOW + 1), NOW),
        Some(Window {
            used_percent: 40.0,
            resets_at_ms: Some(NOW + 1),
        })
    );
    assert_eq!(plugin::window_at(None, Some(NOW + 1), NOW), None);
}

/// A used share above 100 percent is refused, since no provider reports one.
/// Output: none; the call panics.
#[test]
#[should_panic]
fn a_window_above_a_whole_window_is_refused() {
    plugin::window_at(
        Some(Window {
            used_percent: 100.5,
            resets_at_ms: None,
        }),
        None,
        NOW,
    );
}
