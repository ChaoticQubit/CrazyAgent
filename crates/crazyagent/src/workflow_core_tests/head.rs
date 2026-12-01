use super::common::*;
use crazyagent_plugin_workflow::*;

/// A graph of one agent block and one text field.
fn text_field_graph() -> Graph {
    graph(
        vec![field("t", Kind::Text, Merge::Replace)],
        vec![agent("a", "lead")],
        vec![edge(START, 0, When::Always), edge(0, END, When::Always)],
    )
}

/// A head with every optional part set, on the check loop graph.
fn full_head() -> Head {
    let g = check_loop_graph();
    let mut state = empty(&g);
    state.values[usize::from(PASSED)] = Some(Value::Bool(true));
    Head {
        project: "proj".into(),
        workflow: "fix".into(),
        graph_hash: [7; 32],
        step: 3,
        live: Some(CHECK),
        join: Some(Join {
            block: IMPLEMENT,
            items: 3,
            done: 0b101,
        }),
        parent: Some((9, 2)),
        depth: 1,
        paused: Some("owner".into()),
        unsent: vec![1, 2, 3],
        state,
    }
}

/// A head with no optional part set, on a graph.
fn bare_head(g: &Graph) -> Head {
    Head {
        project: "p".into(),
        workflow: "w".into(),
        graph_hash: [0; 32],
        step: 0,
        live: None,
        join: None,
        parent: None,
        depth: 0,
        paused: None,
        unsent: vec![],
        state: empty(g),
    }
}

/// The offset of the live tag in a head whose project is `proj` and workflow is `fix`.
const LIVE_AT: usize = 4 + 4 + 4 + 3 + 32 + 4;

#[test]
fn a_head_round_trips() {
    let g = check_loop_graph();
    let head = full_head();
    let bytes = encode_head(&head).unwrap();
    assert_eq!(decode_head(&g, &bytes), Ok(head));
    let bare = bare_head(&g);
    assert_eq!(decode_head(&g, &encode_head(&bare).unwrap()), Ok(bare));
}

#[test]
fn a_cut_or_trailing_head_is_refused() {
    let g = check_loop_graph();
    let bytes = encode_head(&full_head()).unwrap();
    assert_eq!(
        decode_head(&g, &bytes[..bytes.len() - 1]),
        Err("workflow_codec_cut")
    );
    assert_eq!(decode_head(&g, &bytes[..10]), Err("workflow_codec_cut"));
    let mut long = bytes.clone();
    long.push(0);
    assert_eq!(decode_head(&g, &long), Err("workflow_codec_trailing"));
    let mut tag = bytes.clone();
    assert_eq!(tag[LIVE_AT], 1);
    tag[LIVE_AT] = 2;
    assert_eq!(decode_head(&g, &tag), Err("workflow_codec_tag"));
    let over = vec![0; VALUE_BYTES_MAX + 1];
    assert_eq!(decode_head(&g, &over), Err("workflow_codec_bounds"));
}

#[test]
fn a_head_whose_parts_pass_the_value_bound_is_refused() {
    let g = text_field_graph();
    let mut head = bare_head(&g);
    head.state.values[0] = Some(Value::Text("s".repeat(STATE_BYTES_MAX - 10)));
    let fits = encode_head(&head).unwrap();
    assert!(fits.len() <= VALUE_BYTES_MAX);
    head.unsent = vec![0; UNSENT_BYTES_MAX];
    assert_eq!(encode_head(&head), Err("workflow_state_too_large"));
    head.unsent = vec![0; UNSENT_BYTES_MAX + 1];
    head.state = empty(&g);
    assert_eq!(encode_head(&head), Err("workflow_head_bounds"));
}

#[test]
fn a_join_bit_past_its_items_is_refused() {
    let g = check_loop_graph();
    let mut head = full_head();
    head.join = Some(Join {
        block: IMPLEMENT,
        items: 3,
        done: 0b1000,
    });
    assert_eq!(encode_head(&head), Err("workflow_head_bounds"));
    head.join = Some(Join {
        block: IMPLEMENT,
        items: 65,
        done: 0,
    });
    assert_eq!(encode_head(&head), Err("workflow_head_bounds"));
    head.join = Some(Join {
        block: IMPLEMENT,
        items: 64,
        done: u64::MAX,
    });
    let all = encode_head(&head).unwrap();
    assert_eq!(decode_head(&g, &all), Ok(head));
    let mut bytes = encode_head(&full_head()).unwrap();
    let done_at = LIVE_AT + 2 + 1 + 1 + 1;
    assert_eq!(bytes[done_at], 0b101);
    bytes[done_at] |= 0b1000;
    assert_eq!(decode_head(&g, &bytes), Err("workflow_codec_bounds"));
}

#[test]
fn a_paused_reason_over_64_bytes_is_refused() {
    let g = check_loop_graph();
    let mut head = full_head();
    head.paused = Some("x".repeat(PAUSED_BYTES_MAX));
    let bytes = encode_head(&head).unwrap();
    assert_eq!(decode_head(&g, &bytes), Ok(head.clone()));
    head.paused = Some("x".repeat(PAUSED_BYTES_MAX + 1));
    assert_eq!(encode_head(&head), Err("workflow_head_bounds"));
}

#[test]
fn a_head_naming_a_block_off_its_graph_or_too_deep_is_refused() {
    let g = check_loop_graph();
    let mut head = full_head();
    head.live = Some(2);
    let bytes = encode_head(&head).unwrap();
    assert_eq!(decode_head(&g, &bytes), Err("workflow_codec_bounds"));
    let mut head = full_head();
    head.join = Some(Join {
        block: 7,
        items: 1,
        done: 0,
    });
    let bytes = encode_head(&head).unwrap();
    assert_eq!(decode_head(&g, &bytes), Err("workflow_codec_bounds"));
    let mut head = full_head();
    head.depth = SUB_DEPTH_MAX + 1;
    assert_eq!(encode_head(&head), Err("workflow_head_bounds"));
    head.depth = SUB_DEPTH_MAX;
    head.project = "p".repeat(PROJECT_BYTES_MAX + 1);
    assert_eq!(encode_head(&head), Err("workflow_head_bounds"));
    head.project = "p".into();
    head.workflow = "w".repeat(HEAD_WORKFLOW_BYTES_MAX + 1);
    assert_eq!(encode_head(&head), Err("workflow_head_bounds"));
}

#[test]
fn head_len_equals_the_encoded_length() {
    let g = text_field_graph();
    let mut big = bare_head(&g);
    big.state.values[0] = Some(Value::Text("s".repeat(1000)));
    big.unsent = vec![9; UNSENT_BYTES_MAX];
    for head in [full_head(), bare_head(&check_loop_graph()), big] {
        assert_eq!(encode_head(&head).unwrap().len(), head_len(&head));
    }
}
