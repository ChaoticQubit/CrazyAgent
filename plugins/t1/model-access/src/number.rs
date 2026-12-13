/// Rounds half away from zero, as `f64::round` followed by `as i64` does, using only
/// `core`: the cast truncates and saturates, and the rest decides one step. Input: the
/// value. Output: the nearest integer, saturated at the `i64` bounds, 0 for NaN.
pub fn rounded(value: f64) -> i64 {
    let whole = value as i64;
    let rest = value - whole as f64;
    if rest >= 0.5 {
        whole.saturating_add(1)
    } else if rest <= -0.5 {
        whole.saturating_sub(1)
    } else {
        whole
    }
}

/// The whole percent below a room between 0 and 100, as `floor` then `as u8` gives it:
/// for a value in that range the cast truncates toward zero, which is the floor. Input:
/// the room. Output: the whole percent.
pub fn floored_percent(room: f64) -> u8 {
    assert!((0.0..=100.0).contains(&room));
    room as u8
}
