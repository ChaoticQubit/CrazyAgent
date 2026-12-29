use super::*;

fn window(used_percent: f64, resets_at_ms: Option<i64>) -> Option<Window> {
    Some(Window {
        used_percent,
        resets_at_ms,
    })
}

fn account(five: f64, week: f64, resets: Option<i64>) -> Account {
    let (five_hour, weekly) = (window(five, Some(100)), window(week, resets));
    Account {
        plan: Plan::default(),
        limits: Some(Limits {
            five_hour,
            weekly,
            polled_five_hour: five_hour,
            polled_weekly: weekly,
            ..Limits::default()
        }),
        load: 0,
        current: false,
    }
}

#[test]
fn a_window_ages_out_at_its_reset_and_a_manual_reset_replaces_it() {
    assert_eq!(window_at(None, Some(1), 0), None);
    assert_eq!(
        window_at(window(40.0, Some(9)), None, 8),
        window(40.0, Some(9))
    );
    assert_eq!(window_at(window(40.0, Some(9)), None, 9), window(0.0, None));
    assert_eq!(
        window_at(window(40.0, Some(9)), Some(20), 9),
        window(40.0, Some(20))
    );
    assert_eq!(window_at(window(40.0, None), Some(5), 9), window(0.0, None));
}

#[test]
fn every_account_is_ready_or_left_out_with_why() {
    let mut never = account(0.0, 0.0, None);
    never.plan.pin = Some(Pin::NeverUse);
    let mut reserved = account(0.0, 70.0, Some(50));
    reserved.plan.reserve_percent = 30;
    let accounts = [
        never,
        account(100.0, 100.0, Some(50)),
        reserved,
        account(0.0, 10.0, Some(50)),
    ];
    let got = order(Strategy::ManualRank, 0, &accounts);
    assert_eq!(got.ready, [3]);
    assert_eq!(
        got.excluded,
        [
            (0, Excluded::NeverUse),
            (
                1,
                Excluded::FiveHourCap {
                    resets_ms: Some(100)
                }
            ),
            (
                2,
                Excluded::WeeklyReserve {
                    resets_ms: Some(50)
                }
            ),
        ]
    );
    assert!(order(Strategy::Balanced, 0, &[]).ready.is_empty());
    let standings: Vec<Standing> = got
        .excluded
        .iter()
        .map(|(at, why)| held(&accounts[*at], *why))
        .collect();
    assert_eq!(
        standings,
        [
            Standing::NeverUse,
            Standing::FiveHourCap {
                until_ms: Some(100)
            },
            Standing::ReserveReached {
                reserve_percent: 30,
                until_ms: Some(50)
            },
        ]
    );
}

#[test]
fn each_strategy_sorts_by_its_own_reading_with_unknown_last() {
    let accounts = [
        account(5.0, 50.0, None),
        account(9.0, 20.0, Some(900)),
        account(1.0, 20.0, Some(800)),
    ];
    assert_eq!(
        order(Strategy::UseItOrLoseIt, 0, &accounts).ready,
        [2, 1, 0]
    );
    assert_eq!(order(Strategy::Balanced, 0, &accounts).ready, [2, 1, 0]);
    assert_eq!(order(Strategy::ManualRank, 0, &accounts).ready, [0, 1, 2]);
    assert_eq!(
        key(Strategy::Balanced, 0, &accounts[1], 1),
        Key(false, false, (false, 200, 90), u16::MAX, true, 0, 1)
    );
    let unread = Account {
        limits: None,
        ..accounts[0]
    };
    assert_eq!(key(Strategy::Balanced, 0, &unread, 0).2, (true, 0, 0));
    assert_eq!(
        key(Strategy::UseItOrLoseIt, 0, &accounts[0], 0).2,
        (true, 0, 0)
    );
}

#[test]
fn the_held_account_is_passed_only_when_clearly_behind() {
    let held = account(0.0, 30.0, Some(500));
    let near = account(0.0, 25.1, Some(500));
    let far = account(0.0, 25.0, Some(400));
    assert!(!clearly_before(Strategy::Balanced, 0, &near, &held));
    assert!(clearly_before(Strategy::Balanced, 0, &far, &held));
    assert!(clearly_before(Strategy::UseItOrLoseIt, 0, &far, &held));
    assert!(!clearly_before(Strategy::ManualRank, 0, &far, &held));
    let mut ranked = near;
    ranked.plan.rank = Some(1);
    assert!(!clearly_before(Strategy::Balanced, 0, &ranked, &held));
    let level = Account {
        plan: ranked.plan,
        ..held
    };
    assert!(clearly_before(Strategy::Balanced, 0, &level, &held));
    assert!(clearly_before(
        Strategy::Balanced,
        0,
        &held,
        &account(100.0, 0.0, None)
    ));
    let mut last = far;
    last.plan.pin = Some(Pin::UseLast);
    assert!(!clearly_before(Strategy::Balanced, 0, &last, &held));
}

#[test]
fn the_reason_is_the_first_field_that_sets_a_row_apart() {
    let row = |first: i64, second: i64, rank: u16, index: usize| {
        Key(false, false, (false, first, second), rank, true, 0, index)
    };
    let above = row(5, 5, 1, 0);
    let balanced = |key: &Key, above| why(Strategy::Balanced, key, above);
    assert_eq!(balanced(&above, None), Why::LeastUsed);
    assert_eq!(balanced(&row(6, 0, 1, 1), Some(&above)), Why::MoreUsed);
    assert_eq!(
        balanced(&row(5, 6, 1, 1), Some(&above)),
        Why::MoreFiveHourUsed
    );
    assert_eq!(
        balanced(&row(5, 5, 2, 1), Some(&above)),
        Why::TiedRank { rank: Some(2) }
    );
    assert_eq!(
        balanced(&row(5, 5, u16::MAX, 1), Some(&above)),
        Why::TiedRank { rank: None }
    );
    assert_eq!(balanced(&row(5, 5, 1, 1), Some(&above)), Why::TiedOrder);
    let soon = |key: &Key, above| why(Strategy::UseItOrLoseIt, key, above);
    assert_eq!(soon(&above, None), Why::ResetsSoonest { resets_ms: 5 });
    assert_eq!(
        soon(&row(7, 0, 1, 1), Some(&above)),
        Why::ResetsLater { resets_ms: 7 }
    );
    assert_eq!(soon(&row(5, 6, 1, 1), Some(&above)), Why::TiedOrder);
    assert_eq!(
        why(Strategy::ManualRank, &above, None),
        Why::Ranked { rank: 1 }
    );
    assert_eq!(
        why(Strategy::ManualRank, &row(5, 5, u16::MAX, 0), None),
        Why::Unranked
    );
    let unknown = Key(false, false, (true, 0, 0), 1, true, 0, 0);
    assert_eq!(why(Strategy::ManualRank, &unknown, None), Why::NoReading);
    let doubtful = Key(false, true, (true, 0, 0), 1, true, 0, 0);
    assert_eq!(why(Strategy::Balanced, &doubtful, None), Why::LimitReported);
    let last = Key(true, true, (true, 0, 0), 1, true, 0, 0);
    assert_eq!(why(Strategy::Balanced, &last, None), Why::UseLast);
}

#[test]
fn a_ready_account_stands_with_what_its_week_has_left() {
    let mut near = account(0.0, 40.5, Some(700));
    near.plan.reserve_percent = 10;
    near.plan.pin = Some(Pin::UseLast);
    assert_eq!(
        next(0, &near, Why::UseLast),
        Standing::Next {
            weekly_resets_ms: Some(700),
            weekly_left_percent: Some(49),
            use_last: true,
            why: Why::UseLast,
        }
    );
    near.limits = None;
    assert!(matches!(
        next(0, &near, Why::NoReading),
        Standing::Next {
            weekly_resets_ms: None,
            weekly_left_percent: None,
            ..
        }
    ));
}
