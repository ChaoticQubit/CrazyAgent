use super::*;

fn asked(arguments: Value) -> Option<NewQuestion> {
    question(&arguments, "p", "k".to_owned())
}

#[test]
fn an_ask_is_read_field_by_field_under_the_runs_project_and_key() {
    let full = asked(json!({
        "question": "Which?", "kind": "multi", "options": ["a", "b"],
        "recommended": "a", "context": "c",
    }))
    .expect("a question");
    assert_eq!(full.project, "p");
    assert_eq!(full.key, "k");
    assert_eq!(full.question, "Which?");
    assert_eq!(full.kind, Kind::Multi);
    assert_eq!(full.options, ["a", "b"]);
    assert_eq!(full.recommended.as_deref(), Some("a"));
    assert_eq!(full.context.as_deref(), Some("c"));
    let bare = asked(json!({
        "question": "", "kind": null, "options": null, "recommended": null, "context": null,
    }))
    .expect("the store judges the texts");
    assert_eq!(bare.kind, Kind::Text);
    assert!(bare.options.is_empty());
    assert_eq!((bare.recommended, bare.context), (None, None));
}

#[test]
fn the_kind_follows_the_options_when_none_is_named() {
    let kind = |arguments: Value| asked(arguments).map(|question| question.kind);
    assert_eq!(kind(json!({"question": "q"})), Some(Kind::Text));
    assert_eq!(
        kind(json!({"question": "q", "options": []})),
        Some(Kind::Text)
    );
    assert_eq!(
        kind(json!({"question": "q", "options": ["a"]})),
        Some(Kind::Single)
    );
    assert_eq!(
        kind(json!({"question": "q", "kind": "single"})),
        Some(Kind::Single)
    );
    assert_eq!(
        kind(json!({"question": "q", "kind": "text", "options": ["a"]})),
        Some(Kind::Text)
    );
}

#[test]
fn an_ask_with_an_unknown_key_or_a_wrong_type_is_no_question() {
    let many: Vec<String> = (0..=OPTIONS_MAX).map(|n| n.to_string()).collect();
    for bad in [
        json!(null),
        json!("q"),
        json!(["q"]),
        json!({}),
        json!({"question": null}),
        json!({"question": 1}),
        json!({"question": "q", "project": "other"}),
        json!({"question": "q", "kind": "Single"}),
        json!({"question": "q", "kind": 1}),
        json!({"question": "q", "options": "a"}),
        json!({"question": "q", "options": ["a", 1]}),
        json!({"question": "q", "options": [null]}),
        json!({"question": "q", "options": many}),
        json!({"question": "q", "recommended": 1}),
        json!({"question": "q", "context": []}),
    ] {
        assert!(asked(bad.clone()).is_none(), "{bad}");
    }
    let most: Vec<String> = (0..OPTIONS_MAX).map(|n| n.to_string()).collect();
    assert!(asked(json!({"question": "q", "options": most})).is_some());
}
