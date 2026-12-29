use super::*;

#[test]
fn a_model_name_is_printable_ascii_within_the_bound() {
    let longest = "m".repeat(MODEL_BYTES_MAX);
    for name in ["m", "claude-opus-4[1m]", "!~", longest.as_str()] {
        assert_eq!(model_name(name).as_deref(), Some(name));
    }
    let long = "m".repeat(MODEL_BYTES_MAX + 1);
    for name in ["", "a b", "a\n", "\u{7f}", "\u{e9}", long.as_str()] {
        assert_eq!(model_name(name), None, "{name:?}");
    }
}
