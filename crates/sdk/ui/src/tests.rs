use serde_json::{Value, json};

use crate::{
    Component, DEPTH_MAX, DESKTOP_ONLY_LINE, Feature, ITEMS_MAX, NODES_MAX, REPLY_BYTES_MAX,
    TEXT_BYTES_MAX, TuiForm, UiRefusal, decode_reply,
};

const SHARED: &str = include_str!("../fixture/replies.json");

/// Decodes one reply value as a client would from a plugin's bytes. Input: the reply as JSON.
/// Output: "ok" or the refusal code.
fn verdict(reply: &Value) -> &'static str {
    let bytes = serde_json::to_vec(reply).expect("a JSON value encodes");
    match decode_reply(&bytes) {
        Ok(_) => "ok",
        Err(UiRefusal { code, .. }) => code,
    }
}

/// A reply around one page. Inputs: the nodes and the root. Output: the reply value.
fn reply(nodes: Vec<Value>, root: usize) -> Value {
    json!({ "page": { "root": root, "nodes": nodes }, "kinds": [] })
}

/// A stack node with the given children. Input: the child indexes. Output: the node value.
fn stack(children: Vec<usize>) -> Value {
    json!({
        "component": { "kind": "stack", "direction": "column", "gap": 0 },
        "children": children,
    })
}

/// A leaf text node. Input: the text. Output: the node value.
fn text(text: &str) -> Value {
    json!({ "component": { "kind": "text", "text": text, "tone": "normal" } })
}

#[test]
fn every_shared_case_gets_its_expected_verdict() {
    let shared: Value = serde_json::from_str(SHARED).expect("the shared fixture parses");
    let cases = shared["cases"].as_array().expect("the fixture lists cases");
    assert!(cases.len() >= 30);
    for case in cases {
        let name = case["name"].as_str().expect("each case is named");
        let expect = case["expect"]
            .as_str()
            .expect("each case names its verdict");
        assert_eq!(verdict(&case["reply"]), expect, "case: {name}");
    }
}

#[test]
fn a_child_index_out_of_range_is_refused_at_its_parent() {
    let refused = decode_reply(&serde_json::to_vec(&reply(vec![stack(vec![1])], 0)).unwrap());
    assert_eq!(
        refused,
        Err(UiRefusal {
            code: "ui_child_out_of_range",
            node: Some(0)
        })
    );
}

#[test]
fn a_cycle_in_child_indexes_is_refused() {
    assert_eq!(
        verdict(&reply(vec![stack(vec![1]), stack(vec![0])], 0)),
        "ui_cycle"
    );
    assert_eq!(
        verdict(&reply(
            vec![stack(vec![]), stack(vec![2]), stack(vec![1])],
            0
        )),
        "ui_orphan_node"
    );
}

#[test]
fn a_page_over_the_node_limit_is_refused() {
    let mut nodes = vec![stack((1..NODES_MAX).collect())];
    nodes.extend((1..NODES_MAX).map(|_| text("")));
    assert_eq!(verdict(&reply(nodes.clone(), 0)), "ok");
    nodes[0] = stack((1..=NODES_MAX).collect());
    nodes.push(text(""));
    assert_eq!(verdict(&reply(nodes, 0)), "ui_too_many_nodes");
}

#[test]
fn a_page_over_the_depth_limit_is_refused() {
    let chain = |depth: usize| -> Vec<Value> {
        let mut nodes: Vec<Value> = (1..depth).map(|below| stack(vec![below])).collect();
        nodes.push(text("deepest"));
        nodes
    };
    assert_eq!(verdict(&reply(chain(DEPTH_MAX), 0)), "ok");
    let deeper = decode_reply(&serde_json::to_vec(&reply(chain(DEPTH_MAX + 1), 0)).unwrap());
    let at = u16::try_from(DEPTH_MAX).unwrap();
    assert_eq!(
        deeper,
        Err(UiRefusal {
            code: "ui_too_deep",
            node: Some(at)
        })
    );
}

#[test]
fn a_text_at_the_byte_limit_passes_and_one_byte_more_is_refused() {
    let at_limit = "é".repeat(TEXT_BYTES_MAX / 2);
    assert_eq!(at_limit.len(), TEXT_BYTES_MAX);
    assert_eq!(verdict(&reply(vec![text(&at_limit)], 0)), "ok");
    let over = format!("{at_limit}a");
    assert_eq!(verdict(&reply(vec![text(&over)], 0)), "ui_text_too_long");
}

#[test]
fn item_lists_and_kinds_over_the_item_limit_are_refused() {
    let rows: Vec<Value> = (0..=ITEMS_MAX)
        .map(|_| json!({ "keys": "k", "meaning": "m" }))
        .collect();
    let keys = json!({ "component": { "kind": "key_list", "title": "", "rows": rows } });
    assert_eq!(verdict(&reply(vec![keys], 0)), "ui_too_many_items");
    let mut kinds = reply(vec![text("")], 0);
    kinds["kinds"] = json!(vec!["a.B"; ITEMS_MAX + 1]);
    assert_eq!(verdict(&kinds), "ui_too_many_items");
}

#[test]
fn a_reply_over_the_byte_limit_is_refused_before_decoding() {
    let bytes = vec![b' '; REPLY_BYTES_MAX + 1];
    assert_eq!(
        decode_reply(&bytes),
        Err(UiRefusal {
            code: "ui_reply_too_large",
            node: None
        })
    );
    assert_eq!(
        decode_reply(b"{"),
        Err(UiRefusal {
            code: "ui_malformed",
            node: None
        })
    );
}

#[test]
fn a_duplicated_json_key_is_refused() {
    let doubled = concat!(
        r#"{"page":{"root":0,"nodes":[{"component":"#,
        r#"{"kind":"empty","text":"a","text":"b"}}]},"kinds":[]}"#,
    );
    assert_eq!(
        decode_reply(doubled.as_bytes()),
        Err(UiRefusal {
            code: "ui_malformed",
            node: None
        })
    );
}

#[test]
fn the_reserved_confirmation_role_is_refused() {
    let page = reply(
        vec![
            stack(vec![1]),
            json!({ "component": { "kind": "owner_confirmation" } }),
        ],
        0,
    );
    let refused = decode_reply(&serde_json::to_vec(&page).unwrap());
    assert_eq!(
        refused,
        Err(UiRefusal {
            code: "ui_reserved_component",
            node: Some(1)
        })
    );
}

#[test]
fn the_dropped_components_have_their_fallback_text() {
    assert_eq!(
        Component::Icon {
            name: "folder".into()
        }
        .tui_form(),
        TuiForm::Nothing
    );
    for feature in [Feature::Chart, Feature::Terminal, Feature::Graph] {
        let view = Component::DesktopOnly {
            feature,
            title: "Usage".into(),
        };
        assert_eq!(view.tui_form(), TuiForm::Line(DESKTOP_ONLY_LINE));
    }
    assert_eq!(DESKTOP_ONLY_LINE, "Open in the desktop app");
    assert_eq!(
        Component::Heading { text: "a".into() }.tui_form(),
        TuiForm::Drawn
    );
}

#[test]
#[should_panic(expected = "assertion failed")]
fn a_refusal_code_without_the_ui_prefix_panics() {
    let _ = crate::check::refuse("bad_code", None);
}

#[test]
#[should_panic(expected = "assertion failed")]
fn a_tree_walk_with_the_root_out_of_range_panics() {
    let page = crate::Page {
        nodes: vec![],
        root: 0,
    };
    let _ = crate::check::check_tree(&page);
}

/// The verdict of a page whose one text node holds a value. Input: the text. Output: the
/// verdict code.
fn text_verdict(value: &str) -> &'static str {
    verdict(&reply(vec![text(value)], 0))
}

#[test]
fn a_c0_control_other_than_a_line_feed_is_refused() {
    assert_eq!(text_verdict("two\nlines"), "ok");
    for control in ["\t", "\r", "\u{0}", "\u{7}", "\u{1b}[2J", "\u{1f}"] {
        assert_eq!(text_verdict(control), "ui_text_control", "{control:?}");
    }
}

#[test]
fn a_del_control_is_refused() {
    assert_eq!(text_verdict("a\u{7f}b"), "ui_text_control");
    assert_eq!(text_verdict("~"), "ok");
}

#[test]
fn a_c1_control_is_refused() {
    for control in ["\u{80}", "\u{9b}2J", "\u{9d}52;c;aGk=\u{9c}", "\u{9f}"] {
        assert_eq!(text_verdict(control), "ui_text_control", "{control:?}");
    }
    assert_eq!(text_verdict("\u{a0}caf\u{e9}"), "ok");
}

#[test]
fn the_refused_controls_are_the_unicode_controls_but_a_line_feed() {
    let refused: Vec<char> = (0..=u32::from(char::MAX))
        .filter_map(char::from_u32)
        .filter(|&char| crate::check::is_refused_control(char))
        .collect();
    assert_eq!(refused.len(), 64);
    assert!(
        refused
            .iter()
            .all(|&char| char.is_control() && char != '\n')
    );
}

#[test]
fn check_hands_back_the_page_it_passed_and_nothing_it_refused() {
    let page = crate::Page {
        nodes: vec![crate::Node {
            component: Component::Heading {
                text: "Keys".into(),
            },
            children: Vec::new(),
            width: None,
        }],
        root: 0,
    };
    let passed = crate::check(page.clone()).expect("a heading page passes");
    assert_eq!(passed.page(), &page);
    let mut bad = page;
    bad.nodes[0].component = Component::Heading {
        text: "\u{1b}[2J".into(),
    };
    assert_eq!(
        crate::check(bad),
        Err(UiRefusal {
            code: "ui_text_control",
            node: Some(0)
        })
    );
}

#[test]
fn a_direction_control_is_refused() {
    for control in [
        "\u{202e}gnp.exe",
        "a\u{200f}b",
        "\u{2066}x\u{2069}",
        "\u{61c}",
    ] {
        assert_eq!(text_verdict(control), "ui_text_bidi", "{control:?}");
    }
    assert_eq!(text_verdict("\u{645}\u{631} \u{5e9}\u{5dc}"), "ok");
    let refused = (0..=u32::from(char::MAX))
        .filter_map(char::from_u32)
        .filter(|&char| crate::is_bidi_control(char))
        .count();
    assert_eq!(refused, 12);
}
