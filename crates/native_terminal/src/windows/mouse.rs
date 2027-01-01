use super::place::SCALE_KEYS;
pub use crate::mouse::{Limits, Mouse, Notch, cursor_point};

/// The lines-per-notch setting that asks for a page a notch (winuser.h `WHEEL_PAGESCROLL`,
/// which windows-sys does not carry).
pub const WHEEL_PAGESCROLL: u32 = u32::MAX;

/// The client pixels a mouse message carries in its lParam, signed as GET_X_LPARAM and
/// GET_Y_LPARAM read them, so a point left of or above the view stays negative. Input: the
/// lParam. Output: x and y.
pub fn client_px(lparam: isize) -> (i32, i32) {
    let x = lparam as u16 as i16;
    let y = (lparam >> 16) as u16 as i16;
    (i32::from(x), i32::from(y))
}

/// Where a pixel sits in the view's own points, as the host reads every view's events:
/// pixels over the scale. Inputs: x and y in pixels and the scale key. Output: the point.
pub fn point(px: (i32, i32), key: u32) -> (f64, f64) {
    assert!(
        SCALE_KEYS.contains(&key),
        "a scale key of 100 to 400, got {key}"
    );
    let scale = f64::from(key) / 100.0;
    (f64::from(px.0) / scale, f64::from(px.1) / scale)
}

/// The signed delta in a WM_MOUSEWHEEL wParam's high word (GET_WHEEL_DELTA_WPARAM); its
/// low word is the key state. Input: the wParam. Output: the delta, positive away from the
/// user, which scrolls up into the history.
pub fn wheel_delta(wparam: usize) -> i16 {
    (wparam >> 16) as u16 as i16
}

/// How far a lines-per-notch setting scrolls. Input: the setting. Output: the notch.
pub fn notch(setting: u32) -> Notch {
    if setting == WHEEL_PAGESCROLL {
        Notch::Page
    } else {
        Notch::Lines(setting)
    }
}

/// Whether a WM_CONTEXTMENU lParam comes from the keyboard (Shift+F10 or the menu key),
/// which sends -1 in place of a screen point. Input: the lParam. Output: the answer.
pub fn keyboard_menu(lparam: isize) -> bool {
    lparam == -1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_pixels_are_signed_and_points_are_pixels_over_the_scale() {
        assert_eq!(client_px(0x0014_000A), (10, 20));
        let packed = ((-7i16 as u16 as isize) << 16) | (-5i16 as u16 as isize);
        assert_eq!(client_px(packed), (-5, -7), "left of and above the view");
        assert_eq!(point((30, 45), 150), (20.0, 30.0));
        assert_eq!(point((10, -20), 100), (10.0, -20.0));
        assert_eq!(wheel_delta(0xFF88_0000), -120, "towards the user");
        assert_eq!(
            wheel_delta(0x0078_0004),
            120,
            "the key state is the low word"
        );
        assert_eq!(notch(3), Notch::Lines(3));
        assert_eq!(notch(WHEEL_PAGESCROLL), Notch::Page);
    }

    #[test]
    #[should_panic(expected = "a scale key of 100 to 400")]
    fn a_point_at_a_scale_key_outside_100_to_400_is_a_bug() {
        let _ = point((1, 1), 99);
    }

    #[test]
    fn a_keyboard_menu_is_no_screen_point() {
        assert!(keyboard_menu(-1));
        assert!(!keyboard_menu(0xFFFF_FFFF), "a screen point of -1, -1");
        assert!(!keyboard_menu(0x0014_000A));
    }
}
