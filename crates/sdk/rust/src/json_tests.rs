use crate::Refusal;
use crate::json::{BYTES_MAX, DEPTH_MAX, Json, read};

const REPLY: &str = r#"{
  "total_count": 2,
  "incomplete_results": false,
  "next": null,
  "items": [
    {"id": 1296269, "full_name": "octocat/Hello-World", "private": false,
     "owner": {"login": "octocat"}, "topics": ["a", "b"],
     "rules": [{"type": "deletion"}, {"type": "pull_request", "parameters": {"count": 1}}]},
    {"id": 2, "full_name": "octocat/Spoon-Knife", "private": true,
     "owner": {"login": "octocat"}, "topics": [], "rules": []}
  ]
}"#;

fn refused(code: &str) -> Result<Json, Refusal> {
    Err(Refusal::Failed { code: code.into() })
}

fn nested(depth: usize) -> Vec<u8> {
    format!("{}{}", "[".repeat(depth), "]".repeat(depth)).into_bytes()
}

#[test]
fn a_reply_with_nested_lists_reads() -> Result<(), Refusal> {
    let reply = read(REPLY.as_bytes())?;
    assert_eq!(
        reply.field("total_count").and_then(Json::as_unsigned),
        Some(2)
    );
    assert_eq!(
        reply.field("incomplete_results").and_then(Json::as_bool),
        Some(false)
    );
    assert_eq!(reply.field("next").map(Json::is_null), Some(true));
    let items = reply.field("items").expect("items");
    assert_eq!(items.length(), Some(2));
    let names: Vec<&str> = items
        .items()
        .expect("a list")
        .filter_map(|item| item.field("full_name")?.as_text())
        .collect();
    assert_eq!(names, ["octocat/Hello-World", "octocat/Spoon-Knife"]);
    let count = items
        .item(0)
        .and_then(|repo| repo.field("rules"))
        .and_then(|rules| rules.item(1))
        .and_then(|rule| rule.field("parameters"))
        .and_then(|parameters| parameters.field("count"));
    assert_eq!(count.and_then(Json::as_signed), Some(1));
    Ok(())
}

#[test]
fn a_missing_or_wrong_typed_field_is_none() -> Result<(), Refusal> {
    let reply = read(REPLY.as_bytes())?;
    assert_eq!(reply.field("absent"), None);
    assert_eq!(reply.item(0), None);
    assert_eq!(reply.length(), None);
    assert!(reply.items().is_none());
    assert_eq!(reply.as_text(), None);
    assert_eq!(reply.as_bool(), None);
    assert_eq!(reply.as_unsigned(), None);
    assert_eq!(reply.as_signed(), None);
    assert!(!reply.is_null());
    let items = reply.field("items").expect("items");
    assert_eq!(items.field("id"), None);
    assert_eq!(items.item(2), None);
    Ok(())
}

#[test]
fn an_object_lists_its_field_names_and_nothing_else_has_any() -> Result<(), Refusal> {
    let value = read(br#"{"b":{"c":1},"a":[]}"#)?;
    assert_eq!(value.names().collect::<Vec<_>>(), ["a", "b"]);
    assert!(value.is_object());
    let list = value.field("a").expect("there");
    assert!(!list.is_object());
    assert_eq!(list.names().count(), 0);
    Ok(())
}

#[test]
fn integers_keep_their_range() -> Result<(), Refusal> {
    let reply = read(
        b"[18446744073709551615, -1, 18446744073709551616, 1.0, -9223372036854775808, \"7\"]",
    )?;
    let got: Vec<(Option<u64>, Option<i64>)> = reply
        .items()
        .expect("a list")
        .map(|item| (item.as_unsigned(), item.as_signed()))
        .collect();
    assert_eq!(
        got,
        [
            (Some(u64::MAX), None),
            (None, Some(-1)),
            (None, None),
            (None, None),
            (None, Some(i64::MIN)),
            (None, None),
        ]
    );
    assert_eq!(read(b"1e400"), refused("json_malformed"));
    Ok(())
}

#[test]
fn a_duplicate_key_keeps_its_last_value() -> Result<(), Refusal> {
    let reply = read(br#"{"a": 1, "a": "two"}"#)?;
    assert_eq!(reply.field("a").and_then(Json::as_text), Some("two"));
    let built = Json::object([("a", Json::number(1)), ("a", Json::number(2))]);
    assert_eq!(built.write(), br#"{"a":2}"#);
    Ok(())
}

#[test]
fn a_reply_over_the_size_limit_is_refused() {
    assert_eq!(BYTES_MAX, 1_048_576);
    let mut bytes = b"1".to_vec();
    bytes.resize(BYTES_MAX, b' ');
    assert!(read(&bytes).is_ok());
    bytes.push(b' ');
    assert_eq!(read(&bytes), refused("json_too_large"));
}

#[test]
fn a_reply_over_the_depth_limit_is_refused() {
    assert_eq!(DEPTH_MAX, 64);
    assert!(read(&nested(DEPTH_MAX)).is_ok());
    for depth in [DEPTH_MAX + 1, 200, 100_000] {
        assert_eq!(read(&nested(depth)), refused("json_too_deep"), "{depth}");
    }
    let objects = format!("{}1{}", r#"{"a":"#.repeat(65), "}".repeat(65));
    assert_eq!(read(objects.as_bytes()), refused("json_too_deep"));
    let siblings = format!("[{}[]]", "[],".repeat(100));
    assert!(read(siblings.as_bytes()).is_ok());
    let quoted = format!(r#"["\"{}", "\\", {{}}]"#, "[{".repeat(100));
    assert!(read(quoted.as_bytes()).is_ok());
}

#[test]
fn bytes_that_are_not_json_are_refused() {
    let cases: [&[u8]; 7] = [
        b"",
        b"<html>",
        b"{\"a\":",
        b"{} {}",
        b"\"\xff\"",
        b"\"\\ud800\"",
        b"\"raw\nnewline\"",
    ];
    for bytes in cases {
        assert_eq!(read(bytes), refused("json_malformed"), "{bytes:?}");
    }
}

#[test]
fn a_built_body_writes_and_reads_back() -> Result<(), Refusal> {
    let text = "say \"hi\"\\\n\r\t\u{0}\u{1f} \u{e9}\u{1F600}";
    let body = Json::object([
        ("name", Json::text(text)),
        (
            "rules",
            Json::list([Json::number(-3), Json::bool(true), Json::null()]),
        ),
        (text, Json::list([])),
    ]);
    let bytes = body.write();
    assert!(bytes.iter().all(|byte| *byte >= 0x20));
    let back = read(&bytes)?;
    assert_eq!(back, body);
    assert_eq!(back.field("name").and_then(Json::as_text), Some(text));
    assert_eq!(back.field(text).and_then(Json::length), Some(0));
    Ok(())
}

#[test]
fn one_field_is_set_and_the_others_stay() {
    let value = read(br#"{"a":1.5,"b":{"c":[true]}}"#).unwrap();
    let set = value
        .clone()
        .with("b", Json::text("x"))
        .with("d", Json::null());
    assert_eq!(set.write(), br#"{"a":1.5,"b":"x","d":null}"#);
    let same = value.clone().with("a", value.field("a").unwrap().clone());
    assert_eq!(same, value);
    let list = Json::list([Json::bool(true)]);
    assert_eq!(list.clone().with("a", Json::null()), list);
}
