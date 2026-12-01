use super::common::*;
use crazyagent_plugin_workflow::*;

#[test]
fn every_codec_round_trips_and_a_cut_input_is_refused() {
    let g = check_loop_graph();
    let bytes = encode_graph(&g);
    assert_eq!(decode_graph(&bytes).unwrap(), g);
    assert_eq!(
        decode_graph(&bytes[..bytes.len() - 1]),
        Err("workflow_codec_cut")
    );
    let mut long = bytes.clone();
    long.push(0);
    assert_eq!(decode_graph(&long), Err("workflow_codec_trailing"));
}

#[test]
fn every_fixture_graph_round_trips() {
    for g in [
        two_block_graph(),
        fix_shape_graph(),
        fan_out_graph(),
        approve_graph(),
        list_graph(),
        text_graph(),
    ] {
        assert_eq!(decode_graph(&encode_graph(&g)).unwrap(), g, "{}", g.name);
    }
}

#[test]
fn state_and_delta_round_trip_against_their_graph() {
    let g = approve_graph();
    let d = answer_delta(&g, APPROVE, 0, Some("ok".into())).unwrap();
    assert_eq!(decode_delta(&g, &encode_delta(&d)).unwrap(), d);
    let mut s = empty(&g);
    assert_eq!(decode_state(&g, &encode_state(&s)).unwrap(), s);
    merge(&g, &mut s, &d).unwrap();
    assert_eq!(decode_state(&g, &encode_state(&s)).unwrap(), s);
}

#[test]
fn a_state_of_another_shape_is_refused() {
    let g = approve_graph();
    let s = empty(&check_loop_graph());
    assert_eq!(
        decode_state(&g, &encode_state(&State { values: vec![None] })),
        Err("workflow_codec_bounds")
    );
    let mut s2 = s;
    s2.values[0] = Some(Value::U64(1));
    assert_eq!(
        decode_state(&g, &encode_state(&s2)),
        Err("workflow_codec_tag")
    );
}

#[test]
fn a_delta_naming_a_field_the_graph_lacks_is_refused() {
    let g = approve_graph();
    let d = Delta {
        sets: vec![(9, Value::Bool(true))],
    };
    assert_eq!(
        decode_delta(&g, &encode_delta(&d)),
        Err("workflow_delta_field")
    );
}

#[test]
fn an_unknown_tag_is_refused() {
    let g = two_block_graph();
    let mut bytes = encode_graph(&g);
    let tag_at = 4 + g.name.len() + 2 + 4 + 4 + 1 + 4;
    assert_eq!(bytes[tag_at], 0, "the first block's kind tag is Agent");
    bytes[tag_at] = 200;
    assert_eq!(decode_graph(&bytes), Err("workflow_codec_tag"));
}

#[test]
fn a_length_past_its_bound_is_refused_before_it_allocates() {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(decode_graph(&bytes), Err("workflow_codec_bounds"));
    let g = approve_graph();
    let mut state = Vec::new();
    state.extend_from_slice(&2u32.to_le_bytes());
    state.push(0);
    state.push(1);
    state.push(0);
    state.extend_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(decode_state(&g, &state), Err("workflow_codec_bounds"));
}

#[test]
fn a_decoded_graph_is_validated() {
    let mut g = two_block_graph();
    g.edges.retain(|e| e.to != 1);
    assert_eq!(decode_graph(&encode_graph(&g)), Err("workflow_unreachable"));
}
