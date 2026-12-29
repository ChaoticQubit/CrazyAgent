use sdk::generated::model::WindowUse;

use super::window_use;
use crate::order::Window;

const NOW: i64 = 1_000_000;

fn read(used_percent: f64, resets_at_ms: Option<i64>) -> Option<Window> {
    Some(Window {
        used_percent,
        resets_at_ms,
    })
}

fn shown(percent: Option<u16>, resets_at_ms: Option<u64>) -> Option<WindowUse> {
    Some(WindowUse {
        percent,
        resets_at_ms,
    })
}

#[test]
fn a_reading_before_its_reset_keeps_its_share_rounded_down() {
    let later = Some(NOW + 1);
    let at = Some(1_000_001);
    assert_eq!(
        window_use(read(62.9, later), None, NOW),
        shown(Some(62), at)
    );
    assert_eq!(
        window_use(read(0.29 * 100.0, later), None, NOW),
        shown(Some(29), at)
    );
    assert_eq!(
        window_use(read(99.99, later), None, NOW),
        shown(Some(99), at)
    );
    assert_eq!(
        window_use(read(40.0, None), None, NOW),
        shown(Some(40), None)
    );
}

#[test]
fn no_reading_gives_no_window() {
    assert_eq!(window_use(None, None, NOW), None);
    assert_eq!(window_use(None, Some(NOW + 5), NOW), None);
}

#[test]
fn a_reading_whose_reset_has_passed_has_no_share() {
    assert_eq!(
        window_use(read(100.0, Some(NOW)), None, NOW),
        shown(None, Some(1_000_000))
    );
}

#[test]
fn the_owners_reset_time_replaces_the_read_one() {
    assert_eq!(
        window_use(read(50.0, Some(NOW - 1)), Some(NOW + 2), NOW),
        shown(Some(50), Some(1_000_002))
    );
    assert_eq!(
        window_use(read(50.0, Some(NOW + 9)), Some(NOW - 2), NOW),
        shown(None, Some(999_998))
    );
}
