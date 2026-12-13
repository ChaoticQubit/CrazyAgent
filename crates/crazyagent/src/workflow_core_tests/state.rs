use super::common::*;
use crazyagent_plugin_workflow::*;

#[test]
fn append_merges_and_refuses_past_64_items() {
    let g = list_graph();
    let mut s = empty(&g);
    let one = Delta {
        sets: vec![(0, Value::List(vec!["a".into()]))],
    };
    for _ in 0..LIST_ITEMS_MAX {
        merge(&g, &mut s, &one).unwrap();
    }
    let before = s.clone();
    assert_eq!(merge(&g, &mut s, &one), Err("workflow_list_full"));
    assert_eq!(s, before);
}

#[test]
fn sum_adds_and_refuses_overflow() {
    let g = check_loop_graph();
    let mut s = empty(&g);
    let add = |n| Delta {
        sets: vec![(ATTEMPTS, Value::U64(n))],
    };
    merge(&g, &mut s, &add(2)).unwrap();
    merge(&g, &mut s, &add(3)).unwrap();
    assert_eq!(s.values[ATTEMPTS as usize], Some(Value::U64(5)));
    assert_eq!(
        merge(&g, &mut s, &add(u64::MAX)),
        Err("workflow_sum_overflow")
    );
    assert_eq!(s.values[ATTEMPTS as usize], Some(Value::U64(5)));
}

#[test]
fn a_delta_on_an_unknown_field_a_wrong_kind_or_twice_is_refused() {
    let g = check_loop_graph();
    let mut s = empty(&g);
    for sets in [
        vec![(9, Value::Bool(true))],
        vec![(PASSED, Value::U64(1))],
        vec![(PASSED, Value::Bool(true)), (PASSED, Value::Bool(false))],
    ] {
        assert_eq!(
            merge(&g, &mut s, &Delta { sets }),
            Err("workflow_delta_field")
        );
    }
    assert_eq!(s, empty(&g));
}

#[test]
fn a_delta_over_its_bound_is_refused() {
    let g = text_graph();
    let mut s = empty(&g);
    let d = Delta {
        sets: vec![(0, Value::Text("x".repeat(DELTA_BYTES_MAX)))],
    };
    assert_eq!(merge(&g, &mut s, &d), Err("workflow_delta_too_large"));
}

#[test]
fn state_over_its_bound_is_refused_and_left_unchanged() {
    let g = text_graph();
    let mut s = empty(&g);
    let text = "x".repeat(DELTA_BYTES_MAX - 64);
    for i in 0..g.fields.len() as u8 {
        let d = Delta {
            sets: vec![(i, Value::Text(text.clone()))],
        };
        let before = encode_state(&s);
        if let Err(code) = merge(&g, &mut s, &d) {
            assert_eq!(code, "workflow_state_too_large");
            assert_eq!(encode_state(&s), before);
            assert!(before.len() <= STATE_BYTES_MAX);
            return;
        }
    }
    panic!("the state bound was never reached");
}

#[test]
fn an_ask_owner_answer_lands_in_its_into_field() {
    let g = approve_graph();
    let d = answer_delta(&g, APPROVE, 0, Some("ok".into())).unwrap();
    let mut s = empty(&g);
    merge(&g, &mut s, &d).unwrap();
    assert_eq!(s.values[APPROVED as usize], Some(Value::Bool(true)));
    assert_eq!(s.values[NOTE as usize], Some(Value::Text("ok".into())));
    let hold = answer_delta(&g, APPROVE, 1, None).unwrap();
    merge(&g, &mut s, &hold).unwrap();
    assert_eq!(s.values[APPROVED as usize], Some(Value::Bool(false)));
    assert_eq!(answer_delta(&g, APPROVE, 2, None), Err("workflow_ask_pick"));
}

#[test]
fn an_answer_into_a_text_or_u64_field_writes_the_option_or_its_index() {
    let mut g = approve_graph();
    g.fields.push(field("pick", Kind::U64, Merge::Replace));
    let options: Vec<String> = vec!["Land".into(), "Hold".into(), "Later".into()];
    g.blocks[0].kind = BlockKind::AskOwner {
        question: "When?".into(),
        options: options.clone(),
        into: NOTE,
        comment_into: None,
    };
    assert_eq!(
        answer_delta(&g, APPROVE, 2, Some("dropped".into())).unwrap(),
        Delta {
            sets: vec![(NOTE, Value::Text("Later".into()))]
        }
    );
    g.blocks[0].kind = BlockKind::AskOwner {
        question: "When?".into(),
        options,
        into: 2,
        comment_into: None,
    };
    assert_eq!(
        answer_delta(&g, APPROVE, 1, None).unwrap(),
        Delta {
            sets: vec![(2, Value::U64(1))]
        }
    );
    let loop_graph = check_loop_graph();
    assert_eq!(
        answer_delta(&loop_graph, CHECK, 0, None),
        Err("workflow_ask_block")
    );
}
