use crazyagent_plugin_model_access::request::{
    PATH_MAX_BYTES, PATH_REFUSED, PathRefused, check_path, join,
};

const BASE: &str = "https://api.anthropic.com/v1";

/// Asserts that both the path check and the join refuse a path with one variant.
/// Input: the path and the variant expected. Output: none; a mismatch panics.
/// Also holds the variant's code to the one wire code every refusal carries.
fn refused(path: &str, want: PathRefused) {
    assert_eq!(check_path(path), Err(want), "{path:?}");
    assert_eq!(join(BASE, path), Err(want), "{path:?}");
    assert_eq!(want.code(), PATH_REFUSED);
    assert_eq!(PATH_REFUSED, "model_request_path_refused");
}

/// Expects `PathRefused::Empty` for the empty path.
/// Input: none. Output: none; a mismatch panics.
/// No other rule can match an empty path.
#[test]
fn an_empty_path_is_refused() {
    refused("", PathRefused::Empty);
}

/// Expects `PathRefused::TooLong` for a path one byte over `PATH_MAX_BYTES`.
/// Input: none. Output: none; a mismatch panics.
/// The bound is 2048 bytes and is checked before any scan.
#[test]
fn a_path_over_the_byte_bound_is_refused() {
    assert_eq!(PATH_MAX_BYTES, 2048);
    let path = format!("{}a", "a/".repeat(1024));
    assert_eq!(path.len(), 2049);
    refused(&path, PathRefused::TooLong);
}

/// Expects a path of exactly `PATH_MAX_BYTES` bytes to pass.
/// Input: none. Output: none; a mismatch panics.
/// The path is `a/` repeated, so no other rule applies.
#[test]
fn a_path_at_the_byte_bound_passes() {
    let path = "a/".repeat(1024);
    assert_eq!(path.len(), 2048);
    assert_eq!(check_path(&path), Ok(()));
}

/// Expects `PathRefused::LeadingSlash` for a path that starts with `/`.
/// Input: none. Output: none; a mismatch panics.
/// The path holds no `//`, so the authority rule cannot match it.
#[test]
fn a_path_with_a_leading_slash_is_refused() {
    refused("/v1/messages", PathRefused::LeadingSlash);
}

/// Expects `PathRefused::Scheme` when the first segment starts with a scheme and `:`.
/// Input: none. Output: none; a mismatch panics.
/// Covers a plain scheme and one that uses every allowed scheme character.
#[test]
fn a_path_whose_first_segment_carries_a_scheme_is_refused() {
    refused("https:x", PathRefused::Scheme);
    refused("a+b.c-d:messages/x", PathRefused::Scheme);
}

/// Expects `PathRefused::Authority` for `//` anywhere in the path.
/// Input: none. Output: none; a mismatch panics.
/// Covers `//` in the middle of the path and at its end.
#[test]
fn a_path_with_an_authority_slash_pair_is_refused() {
    refused("v1//messages", PathRefused::Authority);
    refused("v1/messages//", PathRefused::Authority);
}

/// Expects `PathRefused::DotSegment` for a whole segment that is `.` or `..`.
/// Input: none. Output: none; a mismatch panics.
/// Covers each in the middle and `..` as the whole path.
#[test]
fn a_dot_or_dot_dot_segment_is_refused() {
    refused("v1/../messages", PathRefused::DotSegment);
    refused("v1/./messages", PathRefused::DotSegment);
    refused("..", PathRefused::DotSegment);
}

/// Expects `PathRefused::Backslash` for a literal backslash.
/// Input: none. Output: none; a mismatch panics.
/// Some servers read a backslash as a path separator.
#[test]
fn a_backslash_is_refused() {
    refused("v1\\messages", PathRefused::Backslash);
}

/// Expects `PathRefused::Control` for a raw byte from 0x00 to 0x1f, or 0x7f.
/// Input: none. Output: none; a mismatch panics.
/// Covers a newline, NUL and DEL.
#[test]
fn a_control_character_is_refused() {
    refused("v1/mes\nsages", PathRefused::Control);
    refused("v1/\u{0}", PathRefused::Control);
    refused("v1/\u{7f}", PathRefused::Control);
}

/// Expects `PathRefused::EncodedControl` for `%00` to `%1f`, and `%7f`.
/// Input: none. Output: none; a mismatch panics.
/// Covers both hex cases and both ends of the range.
#[test]
fn an_encoded_control_character_is_refused_in_either_hex_case() {
    refused("v1/mes%0Asages", PathRefused::EncodedControl);
    refused("v1/mes%0asages", PathRefused::EncodedControl);
    refused("v1/%00", PathRefused::EncodedControl);
    refused("v1/%1F", PathRefused::EncodedControl);
    refused("v1/%7f", PathRefused::EncodedControl);
    refused("v1/%7F", PathRefused::EncodedControl);
}

/// Expects `PathRefused::EncodedDotOrSlash` for `%2e`, `%2f` or `%5c`.
/// Input: none. Output: none; a mismatch panics.
/// Covers each one in both hex cases.
#[test]
fn an_encoded_dot_slash_or_backslash_is_refused_in_either_hex_case() {
    refused("v1/%2e%2e/messages", PathRefused::EncodedDotOrSlash);
    refused("v1/%2E", PathRefused::EncodedDotOrSlash);
    refused("v1%2fmessages", PathRefused::EncodedDotOrSlash);
    refused("v1%2Fmessages", PathRefused::EncodedDotOrSlash);
    refused("v1%5cmessages", PathRefused::EncodedDotOrSlash);
    refused("v1%5Cmessages", PathRefused::EncodedDotOrSlash);
}

/// Expects `PathRefused::DoubleEncoded` when one decode creates an encoded control,
/// dot, slash or backslash. Input: none. Output: none; a mismatch panics.
/// Covers `%25` forms and `%2%65`, which holds no `%25` but decodes to `%2e`.
#[test]
fn a_double_encoded_dot_slash_or_control_is_refused() {
    refused("v1/%252e%252e/messages", PathRefused::DoubleEncoded);
    refused("v1/%252F", PathRefused::DoubleEncoded);
    refused("v1/%255c", PathRefused::DoubleEncoded);
    refused("v1/%2500", PathRefused::DoubleEncoded);
    refused("v1/%257f", PathRefused::DoubleEncoded);
    refused("v1/%25252e", PathRefused::DoubleEncoded);
    refused("v1/%2%65", PathRefused::DoubleEncoded);
}

/// Expects `PathRefused::QueryOrFragment` for `?` or `#`.
/// Input: none. Output: none; a mismatch panics.
/// Covers a query and a fragment.
#[test]
fn a_query_or_fragment_is_refused() {
    refused("v1/messages?beta=true", PathRefused::QueryOrFragment);
    refused("v1/messages#top", PathRefused::QueryOrFragment);
}

/// Expects the join to put exactly one `/` between base and path.
/// Input: none. Output: none; a mismatch panics.
/// Covers bases with and without a trailing slash.
#[test]
fn join_puts_exactly_one_slash_between_base_and_path() {
    let want = "https://api.anthropic.com/v1/messages";
    assert_eq!(join(BASE, "messages").as_deref(), Ok(want));
    assert_eq!(
        join("https://api.anthropic.com/v1/", "messages").as_deref(),
        Ok(want)
    );
    assert_eq!(
        join("https://api.anthropic.com", "v1/messages").as_deref(),
        Ok(want)
    );
    assert_eq!(
        join("https://api.anthropic.com/", "v1/messages").as_deref(),
        Ok(want)
    );
}

/// Expects a `:` after the first segment to pass, as Gemini's `:generateContent` needs.
/// Input: none. Output: none; a mismatch panics.
/// The scheme rule looks only at the first segment.
#[test]
fn a_colon_after_the_first_segment_passes() {
    let path = "v1beta/models/gemini-pro:generateContent";
    assert_eq!(check_path(path), Ok(()));
    assert_eq!(
        join("https://generativelanguage.googleapis.com", path).as_deref(),
        Ok("https://generativelanguage.googleapis.com/v1beta/models/gemini-pro:generateContent")
    );
}

/// Expects a `.` inside a segment to pass.
/// Input: none. Output: none; a mismatch panics.
/// Only a whole `.` or `..` segment is refused.
#[test]
fn a_dot_inside_a_segment_passes() {
    assert_eq!(check_path("v1/models/gpt-4.1"), Ok(()));
    assert_eq!(check_path("v1/models/.hidden"), Ok(()));
    assert_eq!(check_path("v1/models/x..y"), Ok(()));
}

/// Expects a percent encoding outside the refused sets to pass.
/// Input: none. Output: none; a mismatch panics.
/// Covers `%2541`, which decodes once to `%41`, a plain letter.
#[test]
fn non_control_percent_encodings_pass() {
    assert_eq!(check_path("v1/models/my%20model"), Ok(()));
    assert_eq!(check_path("v1/a%41b"), Ok(()));
    assert_eq!(check_path("v1/%7e"), Ok(()));
    assert_eq!(check_path("v1/%2541"), Ok(()));
    assert_eq!(check_path("v1/%25"), Ok(()));
}
