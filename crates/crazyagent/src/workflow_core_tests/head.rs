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
        gaps: 5,
        pending: Some(Pending::Announce),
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
        gaps: 0,
        pending: None,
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
fn a_pause_with_a_full_state_still_fits_one_value() {
    let g = text_field_graph();
    let mut state = empty(&g);
    state.values[0] = Some(Value::Text(String::new()));
    let overhead = encode_state(&state).len();
    state.values[0] = Some(Value::Text("s".repeat(STATE_BYTES_MAX - overhead)));
    assert_eq!(encode_state(&state).len(), STATE_BYTES_MAX);
    let mut head = Head {
        project: "p".repeat(PROJECT_BYTES_MAX),
        workflow: "w".repeat(HEAD_WORKFLOW_BYTES_MAX),
        graph_hash: [1; 32],
        step: u32::MAX,
        live: Some(0),
        join: Some(Join {
            block: 0,
            items: 64,
            done: u64::MAX,
        }),
        parent: Some((u64::MAX, 0)),
        depth: SUB_DEPTH_MAX,
        paused: Some("x".repeat(PAUSED_BYTES_MAX)),
        gaps: u32::MAX,
        pending: Some(Pending::End(EndReason::StepLimit)),
        state,
    };
    let bytes = encode_head(&head).unwrap();
    assert!(bytes.len() <= VALUE_BYTES_MAX);
    head.state.values[0] = Some(Value::Text("s".repeat(STATE_BYTES_MAX - overhead + 1)));
    assert_eq!(encode_head(&head), Err("workflow_state_too_large"));
}

#[test]
fn a_pending_tag_past_end_is_refused() {
    let g = check_loop_graph();
    let mut head = full_head();
    for pending in [
        None,
        Some(Pending::Announce),
        Some(Pending::End(EndReason::End)),
        Some(Pending::End(EndReason::StepLimit)),
        Some(Pending::End(EndReason::NoEdge)),
    ] {
        head.pending = pending;
        assert_eq!(
            decode_head(&g, &encode_head(&head).unwrap()),
            Ok(head.clone())
        );
    }
    head.paused = None;
    head.pending = Some(Pending::End(EndReason::NoEdge));
    let mut bytes = encode_head(&head).unwrap();
    let state_at = bytes.len() - encode_state(&head.state).len();
    assert_eq!(bytes[state_at - 1], 4);
    bytes[state_at - 1] = 5;
    assert_eq!(decode_head(&g, &bytes), Err("workflow_codec_tag"));
}

#[test]
fn a_heads_identity_reads_without_its_graph() {
    let head = full_head();
    let bytes = encode_head(&head).unwrap();
    let identity = Identity {
        project: head.project.clone(),
        workflow: "fix".into(),
        graph_hash: head.graph_hash,
        step: 3,
        gaps: 5,
        pending: Some(Pending::Announce),
        paused: Some("owner".into()),
    };
    assert_eq!(head_identity(&bytes), Ok(identity));
    assert_eq!(head_identity(&bytes[..20]), Err("workflow_codec_cut"));
}

#[test]
fn pausing_encoded_head_bytes_sets_only_the_reason() {
    let g = check_loop_graph();
    let mut head = full_head();
    head.paused = None;
    let bytes = encode_head(&head).unwrap();
    let paused = pause_encoded(&bytes, "workflow_graph_changed").unwrap();
    head.paused = Some("workflow_graph_changed".into());
    assert_eq!(decode_head(&g, &paused), Ok(head.clone()));
    let off_graph = text_field_graph();
    assert!(decode_head(&off_graph, &bytes).is_err());
    let again = pause_encoded(&paused, "workflow_graph_changed").unwrap();
    assert_eq!(again, paused);
    let long = "x".repeat(PAUSED_BYTES_MAX + 1);
    assert_eq!(pause_encoded(&bytes, &long), Err("workflow_head_bounds"));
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
    big.gaps = 7;
    big.pending = Some(Pending::End(EndReason::NoEdge));
    for head in [full_head(), bare_head(&check_loop_graph()), big] {
        assert_eq!(encode_head(&head).unwrap().len(), head_len(&head));
    }
}

#[test]
fn an_end_reason_round_trips_through_its_code() {
    for reason in [EndReason::End, EndReason::StepLimit, EndReason::NoEdge] {
        assert_eq!(EndReason::of_code(reason.code()), Some(reason));
    }
    assert_eq!(EndReason::StepLimit.code(), "workflow_step_limit");
    assert_eq!(EndReason::of_code("owner"), None);
}
