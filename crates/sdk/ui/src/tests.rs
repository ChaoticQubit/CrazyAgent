use serde_json::{Value, json};

use crate::{
    Action, Column, Component, DEPTH_MAX, DESKTOP_ONLY_LINE, DIFF_BYTES_MAX, DIFF_LINES_MAX,
    DiffKind, Direction, Feature, ITEMS_MAX, MARKDOWN_BYTES_MAX, NODES_MAX, REPLY_BYTES_MAX,
    TABLE_COLUMNS_MAX, TEXT_BYTES_MAX, TuiForm, UiRefusal, decode_reply, diff_line, hidden_text,
    is_bidi_control, is_refused_control, plain_text,
};

const SHARED: &str = include_str!("../fixture/replies.json");
const PLAIN: &str = include_str!("../fixture/plain.json");
const DIFF_LINES: &str = include_str!("../fixture/diff_lines.json");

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
            handle: None,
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

/// A TUI render input with these arrows and keys. Inputs: the four arrows and the keys.
/// Output: the input.
fn input(arrows: [&str; 4], keys: Vec<crate::KeyHint>) -> crate::RenderInput {
    let [left, right, up, down] = arrows.map(str::to_owned);
    crate::RenderInput {
        client: crate::Client::Tui,
        keys,
        arrows: crate::Arrows {
            left,
            right,
            up,
            down,
        },
        modifier: crate::Modifier::Ctrl,
        page: crate::PageId::main(),
        target: crate::Target::None,
        keep: None,
    }
}

/// The refusal code of a render input. Input: the input. Output: "ok" or the code.
fn input_verdict(value: &crate::RenderInput) -> &'static str {
    crate::check_input(value).map_or_else(|refusal| refusal.code, |()| "ok")
}

#[test]
fn a_render_input_arrow_that_is_empty_too_long_or_unsafe_is_refused() {
    assert_eq!(
        input_verdict(&input(["←", "→", "↑", "↓"], Vec::new())),
        "ok"
    );
    assert_eq!(
        input_verdict(&input(["<", ">", "^", "v"], Vec::new())),
        "ok"
    );
    assert_eq!(
        input_verdict(&input(["", ">", "^", "v"], Vec::new())),
        "ui_bad_arrow"
    );
    assert_eq!(
        input_verdict(&input(["<", "<<<<<", "^", "v"], Vec::new())),
        "ui_bad_arrow"
    );
    assert_eq!(
        input_verdict(&input(["<", ">", "\u{1b}", "v"], Vec::new())),
        "ui_text_control"
    );
    assert_eq!(
        input_verdict(&input(["<", ">", "^", "\u{202e}"], Vec::new())),
        "ui_text_bidi"
    );
    assert_eq!(crate::ARROW_CHARS_MAX, 4);
}

#[test]
fn a_render_input_key_that_is_unsafe_or_one_too_many_is_refused() {
    let hint = |keys: &str, meaning: &str| crate::KeyHint {
        keys: keys.to_owned(),
        meaning: meaning.to_owned(),
    };
    let arrows = ["<", ">", "^", "v"];
    let bad = input(arrows, vec![hint("q", "Quit \u{9b}")]);
    assert_eq!(input_verdict(&bad), "ui_text_control");
    let long = input(arrows, vec![hint(&"k".repeat(TEXT_BYTES_MAX + 1), "Long")]);
    assert_eq!(input_verdict(&long), "ui_text_too_long");
    let many = input(arrows, (0..=ITEMS_MAX).map(|_| hint("k", "Key")).collect());
    assert_eq!(input_verdict(&many), "ui_too_many_items");
    let full = input(arrows, (0..ITEMS_MAX).map(|_| hint("k", "Key")).collect());
    assert_eq!(input_verdict(&full), "ok");
}

#[test]
fn a_render_input_modifier_other_than_cmd_or_ctrl_does_not_decode() {
    let encoded = |modifier: &str| {
        json!({ "client": "desktop", "keys": [], "modifier": modifier,
            "page": "main", "target": { "kind": "none" },
            "arrows": { "left": "<", "right": ">", "up": "^", "down": "v" } })
    };
    for modifier in ["Cmd", "Ctrl"] {
        assert!(serde_json::from_value::<crate::RenderInput>(encoded(modifier)).is_ok());
    }
    for modifier in ["Alt", "cmd", "Meta", ""] {
        assert!(serde_json::from_value::<crate::RenderInput>(encoded(modifier)).is_err());
    }
}

#[test]
fn a_table_cell_at_the_byte_limit_passes_and_one_byte_more_is_refused() {
    let page = |cell: String| {
        reply(
            vec![json!({ "component": { "kind": "table",
                "columns": [{ "label": "a", "width": null }],
                "rows": [{ "cells": [cell], "action": null }] } })],
            0,
        )
    };
    assert_eq!(verdict(&page("a".repeat(TEXT_BYTES_MAX))), "ok");
    assert_eq!(
        verdict(&page("a".repeat(TEXT_BYTES_MAX + 1))),
        "ui_text_too_long"
    );
}

#[test]
fn a_table_holds_at_most_eight_columns_and_the_item_limit_of_rows() {
    let table = |columns: usize, rows: usize| {
        let columns: Vec<Value> = (0..columns)
            .map(|at| json!({ "label": at.to_string(), "width": null }))
            .collect();
        let cells: Vec<String> = (0..columns.len()).map(|at| at.to_string()).collect();
        let rows: Vec<Value> = (0..rows)
            .map(|_| json!({ "cells": cells, "action": null }))
            .collect();
        reply(
            vec![json!({ "component": { "kind": "table", "columns": columns, "rows": rows } })],
            0,
        )
    };
    assert_eq!(TABLE_COLUMNS_MAX, 8);
    assert_eq!(verdict(&table(TABLE_COLUMNS_MAX, ITEMS_MAX)), "ok");
    assert_eq!(
        verdict(&table(TABLE_COLUMNS_MAX + 1, 0)),
        "ui_too_many_items"
    );
    assert_eq!(verdict(&table(1, ITEMS_MAX + 1)), "ui_too_many_items");
    assert_eq!(verdict(&table(0, 0)), "ui_no_columns");
}

#[test]
fn a_split_refusal_names_the_split_node() {
    let split = json!({
        "component": { "kind": "split", "direction": "row", "ratio": 50 },
        "children": [1],
    });
    let refused = decode_reply(&serde_json::to_vec(&reply(vec![split, text("a")], 0)).unwrap());
    assert_eq!(
        refused,
        Err(UiRefusal {
            code: "ui_split_children",
            node: Some(0)
        })
    );
}

#[test]
fn a_form_refusal_names_the_form_node_and_a_nested_form_is_found_first() {
    let field = |id: &str| json!({ "component": { "kind": "field", "id": id, "label": id, "value": "", "multiline": false } });
    let form = |id: &str, inputs: Vec<&str>, children: Vec<usize>| {
        json!({
            "component": { "kind": "form", "id": id, "label": "Save",
                "submit": { "id": format!("{id}:save"), "inputs": inputs } },
            "children": children,
        })
    };
    let missing = reply(
        vec![stack(vec![1]), form("add", vec![], vec![2]), field("name")],
        0,
    );
    assert_eq!(
        decode_reply(&serde_json::to_vec(&missing).unwrap()),
        Err(UiRefusal {
            code: "ui_form_inputs",
            node: Some(1)
        })
    );
    let nested = reply(
        vec![
            stack(vec![1]),
            form("outer", vec!["name"], vec![2, 3]),
            field("name"),
            form("inner", vec!["deep"], vec![4]),
            field("deep"),
        ],
        0,
    );
    assert_eq!(
        decode_reply(&serde_json::to_vec(&nested).unwrap()),
        Err(UiRefusal {
            code: "ui_form_in_form",
            node: Some(3)
        })
    );
}

#[test]
fn split_and_form_hold_children_and_table_and_kv_are_leaves_all_drawn_by_the_tui() {
    let submit = Action {
        id: "add:save".into(),
        inputs: vec!["name".into()],
    };
    let kinds = [
        (
            Component::Split {
                direction: Direction::Row,
                ratio: 50,
                fill: None,
            },
            true,
        ),
        (
            Component::Form {
                id: "add".into(),
                label: "Save".into(),
                submit,
            },
            true,
        ),
        (
            Component::Table {
                columns: vec![Column {
                    label: "a".into(),
                    width: None,
                }],
                rows: Vec::new(),
            },
            false,
        ),
        (Component::Kv { rows: Vec::new() }, false),
        (Component::Markdown { text: "a".into() }, false),
        (
            Component::Diff {
                path: "a".into(),
                lines: Vec::new(),
            },
            false,
        ),
    ];
    for (component, container) in kinds {
        assert_eq!(component.is_container(), container, "{component:?}");
        assert_eq!(component.tui_form(), TuiForm::Drawn, "{component:?}");
    }
}

/// A component read from its JSON form, as a plugin's reply carries it. Input: the
/// component as JSON. Output: the component.
fn component(value: Value) -> Component {
    serde_json::from_value(value).expect("the component decodes")
}

#[test]
fn a_grid_holds_children_and_a_message_is_a_leaf_both_drawn_by_the_tui() {
    let grid = component(json!({ "kind": "grid", "columns": 2 }));
    let message = component(json!({
        "kind": "message", "author": "Ana", "tone": "accent", "text": "Done", "time": null,
    }));
    assert!(grid.is_container());
    assert!(!message.is_container());
    for each in [grid, message] {
        assert_eq!(each.tui_form(), TuiForm::Drawn, "{each:?}");
    }
}

/// A message node. Inputs: its author, text and time label. Output: the node value.
fn message(author: &str, text: &str, time: Option<&str>) -> Value {
    json!({
        "component": {
            "kind": "message", "author": author, "tone": "normal", "text": text, "time": time,
        },
    })
}

#[test]
fn each_message_text_holds_the_text_cap_and_one_byte_more_is_refused_at_the_message() {
    let full = "a".repeat(TEXT_BYTES_MAX);
    let over = format!("{full}a");
    let at_cap = reply(vec![message(&full, &full, Some(full.as_str()))], 0);
    assert_eq!(verdict(&at_cap), "ok");
    for each in [
        message(&over, "a", None),
        message("a", &over, None),
        message("a", "a", Some(over.as_str())),
    ] {
        let page = serde_json::to_vec(&reply(vec![stack(vec![1]), each], 0)).unwrap();
        assert_eq!(
            decode_reply(&page).map(|_| ()),
            Err(UiRefusal {
                code: "ui_text_too_long",
                node: Some(1)
            })
        );
    }
}

/// A leaf markdown node. Input: the text. Output: the node value.
fn markdown(text: &str) -> Value {
    json!({ "component": { "kind": "markdown", "text": text } })
}

#[test]
fn markdown_is_bounded_by_its_own_cap_and_text_keeps_the_text_cap() {
    let at_cap = "\u{e9}".repeat(MARKDOWN_BYTES_MAX / 2);
    assert_eq!(at_cap.len(), MARKDOWN_BYTES_MAX);
    assert_eq!(verdict(&reply(vec![markdown(&at_cap)], 0)), "ok");
    let over = format!("{at_cap}a");
    let refused = decode_reply(&serde_json::to_vec(&reply(vec![markdown(&over)], 0)).unwrap());
    assert_eq!(
        refused,
        Err(UiRefusal {
            code: "ui_text_too_long",
            node: Some(0)
        })
    );
    let long_text = "a".repeat(TEXT_BYTES_MAX + 1);
    assert_eq!(verdict(&reply(vec![markdown(&long_text)], 0)), "ok");
    assert_eq!(
        verdict(&reply(vec![text(&long_text)], 0)),
        "ui_text_too_long"
    );
}

#[test]
fn the_plain_text_helper_gives_each_shared_output_and_it_passes_the_text_rule() {
    let shared: Value = serde_json::from_str(PLAIN).expect("the plain fixture parses");
    let cases = shared["cases"].as_array().expect("the fixture lists cases");
    assert!(cases.len() >= 15);
    for case in cases {
        let name = case["name"].as_str().expect("each case is named");
        let input = case["input"].as_str().expect("each case has an input");
        let output = case["output"].as_str().expect("each case has an output");
        let plain = plain_text(input);
        assert_eq!(plain, output, "case: {name}");
        assert!(!plain.chars().any(is_refused_control), "case: {name}");
        assert!(!plain.chars().any(is_bidi_control), "case: {name}");
        assert!(!hidden_text(&plain), "case: {name}");
        assert_eq!(plain_text(&plain), plain, "case: {name}");
        assert_eq!(verdict(&reply(vec![text(&plain)], 0)), "ok", "case: {name}");
    }
}

/// A leaf diff node. Inputs: the path and each line's kind and text, none clipped. Output:
/// the node value.
fn diff(path: &str, lines: &[(&str, &str)]) -> Value {
    let lines: Vec<Value> = lines
        .iter()
        .map(|(kind, text)| json!({ "kind": kind, "text": text, "clipped": false }))
        .collect();
    json!({ "component": { "kind": "diff", "path": path, "lines": lines } })
}

#[test]
fn a_diff_is_bounded_per_text_per_line_count_and_over_all_its_line_texts() {
    let full = "a".repeat(TEXT_BYTES_MAX);
    let count = DIFF_BYTES_MAX / TEXT_BYTES_MAX;
    assert_eq!(count * TEXT_BYTES_MAX, DIFF_BYTES_MAX);
    assert!(count < DIFF_LINES_MAX);
    let at_cap = vec![("context", full.as_str()); count];
    assert_eq!(verdict(&reply(vec![diff("a.rs", &at_cap)], 0)), "ok");
    let mut over = at_cap.clone();
    over.push(("add", "a"));
    let refused = decode_reply(&serde_json::to_vec(&reply(vec![diff("a.rs", &over)], 0)).unwrap());
    assert_eq!(
        refused,
        Err(UiRefusal {
            code: "ui_text_too_long",
            node: Some(0)
        })
    );
    let long = "a".repeat(TEXT_BYTES_MAX + 1);
    let long_line = reply(vec![diff("a.rs", &[("add", long.as_str())])], 0);
    assert_eq!(verdict(&long_line), "ui_text_too_long");
    let long_path = reply(vec![diff(&long, &[("add", "a")])], 0);
    assert_eq!(verdict(&long_path), "ui_text_too_long");
    let many = vec![("context", ""); DIFF_LINES_MAX + 1];
    assert_eq!(
        verdict(&reply(vec![diff("a.rs", &many)], 0)),
        "ui_too_many_items"
    );
    let most = vec![("context", ""); DIFF_LINES_MAX];
    assert_eq!(verdict(&reply(vec![diff("a.rs", &most)], 0)), "ok");
}

/// The bytes or text a fixture case spells as parts: each part is UTF-8 text repeated
/// `repeat` times (once when absent) or raw bytes in hex. Input: the parts. Output: the bytes.
fn fixture_bytes(parts: &Value) -> Vec<u8> {
    let mut bytes = Vec::new();
    for part in parts.as_array().expect("parts are a list") {
        if let Some(hex) = part["hex"].as_str() {
            assert_eq!(hex.len() % 2, 0, "{hex}");
            for at in (0..hex.len()).step_by(2) {
                bytes.push(u8::from_str_radix(&hex[at..at + 2], 16).expect("hex digits"));
            }
        } else {
            let text = part["utf8"].as_str().expect("a part is utf8 or hex");
            let repeat = part["repeat"].as_u64().unwrap_or(1);
            let repeat = usize::try_from(repeat).expect("a repeat fits");
            bytes.extend(text.repeat(repeat).into_bytes());
        }
    }
    bytes
}

#[test]
fn the_diff_line_builder_gives_each_shared_output_and_it_passes_the_diff_rule() {
    let shared: Value = serde_json::from_str(DIFF_LINES).expect("the diff line fixture parses");
    let cases = shared["cases"].as_array().expect("the fixture lists cases");
    assert!(cases.len() >= 17);
    for case in cases {
        let name = case["name"].as_str().expect("each case is named");
        let kind: DiffKind = serde_json::from_value(case["kind"].clone()).expect("a kind");
        let raw = fixture_bytes(&case["raw"]);
        let clipped_in = case["clipped_in"].as_bool().expect("an input flag");
        let text = String::from_utf8(fixture_bytes(&case["text"])).expect("the output is text");
        let clipped = case["clipped"].as_bool().expect("an output flag");
        let line = diff_line(kind, &raw, clipped_in);
        assert_eq!(line.kind, kind, "case: {name}");
        assert_eq!(line.text, text, "case: {name}");
        assert_eq!(line.clipped, clipped, "case: {name}");
        assert!(line.text.len() <= TEXT_BYTES_MAX, "case: {name}");
        assert!(!line.text.chars().any(is_refused_control), "case: {name}");
        assert!(!line.text.chars().any(is_bidi_control), "case: {name}");
        assert!(!line.text.contains('\n'), "case: {name}");
        let kind_name = case["kind"].as_str().expect("a kind name");
        let page = reply(vec![diff("a.rs", &[(kind_name, line.text.as_str())])], 0);
        assert_eq!(verdict(&page), "ok", "case: {name}");
    }
}

/// A render input value with this page and target. Inputs: the page and the target values.
/// Output: the input as JSON.
fn routed(page: &Value, target: &Value) -> Value {
    json!({ "client": "tui", "keys": [], "modifier": "Ctrl", "page": page, "target": target,
        "arrows": { "left": "<", "right": ">", "up": "^", "down": "v" } })
}

/// Decodes a render input as a plugin host would. Input: the input value. Output: the input,
/// or whether it was refused at decode.
fn decoded(value: Value) -> Option<crate::RenderInput> {
    serde_json::from_value(value).ok()
}

#[test]
fn a_render_input_carries_its_page_and_target_through_json() {
    let cases = [
        (
            json!("main"),
            json!({ "kind": "none" }),
            crate::Target::None,
        ),
        (
            json!("project"),
            json!({ "kind": "project", "id": "p-1" }),
            crate::Target::Project {
                id: crate::TargetId::parse("p-1").unwrap(),
            },
        ),
        (
            json!("run"),
            json!({ "kind": "run", "id": "run:7" }),
            crate::Target::Run {
                id: crate::TargetId::parse("run:7").unwrap(),
            },
        ),
    ];
    for (page, target, want) in cases {
        let value = routed(&page, &target);
        let got = decoded(value.clone()).expect("a well-formed route decodes");
        assert_eq!(got.page.as_str(), page.as_str().unwrap());
        assert_eq!(got.target, want);
        assert_eq!(input_verdict(&got), "ok");
        assert_eq!(serde_json::to_value(&got).unwrap(), value);
    }
}

#[test]
fn a_render_input_without_a_page_or_target_does_not_decode() {
    let mut no_page = routed(&json!("main"), &json!({ "kind": "none" }));
    no_page.as_object_mut().unwrap().remove("page");
    assert!(decoded(no_page).is_none());
    let mut no_target = routed(&json!("main"), &json!({ "kind": "none" }));
    no_target.as_object_mut().unwrap().remove("target");
    assert!(decoded(no_target).is_none());
}

#[test]
fn a_page_id_that_is_not_a_route_is_refused_at_decode() {
    let none = json!({ "kind": "none" });
    let long = "a".repeat(crate::PAGE_ID_BYTES_MAX + 1);
    for page in [
        "",
        "Main",
        "a b",
        "pro/ject",
        "-x",
        "x\u{1b}",
        "caf\u{e9}",
        long.as_str(),
    ] {
        assert!(decoded(routed(&json!(page), &none)).is_none(), "{page:?}");
        assert_eq!(crate::PageId::parse(page).unwrap_err().code, "ui_bad_page");
    }
    assert!(decoded(routed(&json!(7), &none)).is_none());
    assert!(decoded(routed(&json!(null), &none)).is_none());
    let longest = "a".repeat(crate::PAGE_ID_BYTES_MAX);
    assert!(decoded(routed(&json!(longest), &none)).is_some());
    for page in ["main", "project", "run-2", "a_b", "9"] {
        assert!(crate::PageId::parse(page).is_ok(), "{page:?}");
    }
}

#[test]
fn a_target_that_is_malformed_is_refused_at_decode() {
    let long = "p".repeat(crate::IDENTITY_BYTES_MAX + 1);
    let bad = [
        json!({ "kind": "none", "id": "p" }),
        json!({ "kind": "project" }),
        json!({ "kind": "project", "id": "" }),
        json!({ "kind": "project", "id": "a b" }),
        json!({ "kind": "project", "id": "x\u{202e}" }),
        json!({ "kind": "project", "id": long }),
        json!({ "kind": "run", "id": 5 }),
        json!({ "kind": "run", "id": "ok", "extra": 1 }),
        json!({ "kind": "agent", "id": "ok" }),
        json!({ "id": "ok" }),
        json!("none"),
        json!(null),
    ];
    for target in bad {
        assert!(
            decoded(routed(&json!("main"), &target)).is_none(),
            "{target}"
        );
    }
    let longest = "p".repeat(crate::IDENTITY_BYTES_MAX);
    let edge = json!({ "kind": "project", "id": longest });
    assert!(decoded(routed(&json!("main"), &edge)).is_some());
    assert_eq!(
        crate::TargetId::parse("").unwrap_err().code,
        "ui_bad_target"
    );
}

#[test]
fn a_menu_holds_at_most_the_item_limit_of_buttons() {
    let buttons = |count: usize| {
        let menu = json!({
            "component": { "kind": "menu", "label": "More" },
            "children": (1..=count).collect::<Vec<_>>(),
        });
        let held = (0..count).map(|at| {
            json!({ "component": {
                "kind": "button", "label": "x", "action": { "id": format!("a{at}") },
            } })
        });
        reply(std::iter::once(menu).chain(held).collect(), 0)
    };
    assert_eq!(verdict(&buttons(crate::ITEMS_MAX)), "ok");
    assert_eq!(verdict(&buttons(crate::ITEMS_MAX + 1)), "ui_too_many_items");
}

#[test]
fn what_a_page_keeps_is_bounded_on_the_way_out_and_on_the_way_back() {
    let held = "k".repeat(crate::KEEP_BYTES_MAX);
    assert_eq!(crate::KEEP_BYTES_MAX, 1_024);
    let mut value = input(["<", ">", "^", "v"], Vec::new());
    let wire = serde_json::to_value(&value).expect("an input encodes");
    assert!(wire.get("keep").is_none(), "old inputs stay as they were");
    value.keep = Some(held.clone());
    assert_eq!(input_verdict(&value), "ok");
    value.keep = Some(format!("{held}k"));
    assert_eq!(input_verdict(&value), "ui_text_too_long");
    value.keep = Some("a\u{1b}".into());
    assert_eq!(input_verdict(&value), "ui_text_control");
    let mut asked = reply(vec![text("x")], 0);
    asked["keep"] = json!(format!("{held}k"));
    let bytes = serde_json::to_vec(&asked).expect("a JSON value encodes");
    let refused = decode_reply(&bytes).expect_err("the kept text is over its limit");
    assert_eq!((refused.code, refused.node), ("ui_text_too_long", None));
}

#[test]
fn a_node_without_the_new_fields_encodes_as_before() {
    for before in [
        json!({ "kind": "button", "label": "x", "action": { "id": "a", "inputs": [] }, "key": null }),
        json!({ "kind": "list_row", "action": null }),
        json!({ "kind": "split", "direction": "row", "ratio": 50 }),
        json!({ "kind": "switch", "id": "s", "label": "S", "on": true }),
    ] {
        let after = serde_json::to_value(component(before.clone())).expect("it encodes");
        assert_eq!(after, before);
    }
}

#[test]
fn both_checkers_name_the_same_icons() {
    let shape = include_str!("../../ts/src/ui_shape.ts");
    let (_, rest) = shape
        .split_once("ICON_NAMES: ReadonlySet<string> = new Set(`")
        .expect("the table");
    let (table, _) = rest.split_once('`').expect("the table ends");
    let named: Vec<&str> = table.split_whitespace().collect();
    assert_eq!(named, crate::ICON_NAMES);
    assert!(crate::ICON_NAMES.is_sorted());
}

#[test]
fn a_meter_is_a_leaf_the_tui_draws_and_holds_a_share_of_at_most_a_hundred() {
    let meter = |percent: u8| {
        component(json!({
            "kind": "meter", "label": "Weekly", "percent": percent, "text": "used", "tone": "warning",
        }))
    };
    assert!(!meter(0).is_container());
    assert_eq!(meter(100).tui_form(), TuiForm::Drawn);
    for (percent, refused) in [(0, false), (100, false), (101, true), (u8::MAX, true)] {
        let reply = json!({ "page": { "root": 0, "nodes": [{ "component": meter(percent) }] }, "kinds": [] });
        let checked = decode_reply(reply.to_string().as_bytes());
        let code = checked.err().map(|refusal| refusal.code);
        assert_eq!(code, refused.then_some("ui_bad_ratio"), "{percent}");
    }
}

#[test]
fn one_selector_or_joiner_inside_an_emoji_is_not_hidden() {
    for (given, visible, kept) in [
        ("\u{263a}\u{fe0f}", "\u{263a}\u{fe0f}", "\u{263a}\u{fe0f}"),
        ("a\u{fe0f}", "a\\ufe0f", "a"),
        (
            "\u{263a}\u{fe0f}\u{fe0f}",
            "\u{263a}\\ufe0f\\ufe0f",
            "\u{263a}",
        ),
        (
            "\u{263a}\u{fe0f}\u{200d}\u{1f525}",
            "\u{263a}\u{fe0f}\u{200d}\u{1f525}",
            "\u{263a}\u{fe0f}\u{200d}\u{1f525}",
        ),
        ("\u{1f468}\u{200d}", "\u{1f468}\\u200d", "\u{1f468}"),
        ("a\r\n\t\u{e0041}", "a\\u000d\n\t\\u{e0041}", "a\n\t"),
    ] {
        assert_eq!(crate::visible_text(given), visible, "{given:?}");
        assert_eq!(crate::without_hidden(given), kept, "{given:?}");
        assert_eq!(hidden_text(given), given != visible, "{given:?}");
    }
}
