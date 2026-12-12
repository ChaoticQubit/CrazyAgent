use super::common::*;
use crazyagent_plugin_workflow::*;

#[test]
fn a_graph_with_a_block_no_edge_reaches_is_refused() {
    let mut g = two_block_graph();
    g.edges.retain(|e| e.to != 1);
    assert_eq!(validate(&g), Err("workflow_unreachable"));
}

#[test]
fn a_loop_with_an_exit_is_accepted() {
    assert_eq!(validate(&check_loop_graph()), Ok(()));
}

#[test]
fn every_fixture_graph_is_valid() {
    for g in [
        two_block_graph(),
        fix_shape_graph(),
        fan_out_graph(),
        approve_graph(),
        list_graph(),
        text_graph(),
    ] {
        assert_eq!(validate(&g), Ok(()), "{}", g.name);
    }
}

#[test]
fn a_fan_out_child_with_no_edges_is_valid_and_with_an_edge_is_refused() {
    let mut g = fan_out_graph();
    assert_eq!(validate(&g), Ok(()));
    g.edges.push(edge(LEAD, END, When::Always));
    assert_eq!(validate(&g), Err("workflow_fan_out_child_edges"));
}

#[test]
fn a_fan_out_over_a_non_list_or_onto_itself_is_refused() {
    let mut g = fan_out_graph();
    g.fields[SPAWNS as usize].kind = Kind::Text;
    assert_eq!(validate(&g), Err("workflow_fan_out_field"));
    let mut g = fan_out_graph();
    g.blocks[LEADS as usize].kind = BlockKind::FanOut {
        over: SPAWNS,
        block: LEADS,
    };
    assert_eq!(validate(&g), Err("workflow_fan_out_block"));
}

#[test]
fn a_fan_out_onto_an_ask_owner_block_is_refused() {
    let mut g = fan_out_graph();
    g.fields.push(field("answer", Kind::Text, Merge::Replace));
    g.blocks[LEAD as usize].kind = BlockKind::AskOwner {
        question: "Which?".into(),
        options: vec!["a".into(), "b".into()],
        into: 1,
        comment_into: None,
    };
    assert_eq!(validate(&g), Err("workflow_fan_out_block"));
}

#[test]
fn sum_on_a_text_field_is_refused() {
    let mut g = two_block_graph();
    g.fields.push(field("n", Kind::Text, Merge::Sum));
    assert_eq!(validate(&g), Err("workflow_merge_kind"));
}

#[test]
fn a_block_with_no_path_to_end_is_refused() {
    let mut g = two_block_graph();
    g.edges.retain(|e| e.to != END);
    assert_eq!(validate(&g), Err("workflow_no_end"));
}

#[test]
fn edges_from_end_or_to_start_or_past_the_blocks_are_refused() {
    for bad in [
        edge(END, 0, When::Always),
        edge(0, START, When::Always),
        edge(0, 9, When::Always),
    ] {
        let mut g = two_block_graph();
        g.edges.push(bad);
        assert_eq!(validate(&g), Err("workflow_edge_target"));
    }
}

#[test]
fn a_when_on_the_wrong_kind_is_refused() {
    let mut g = check_loop_graph();
    g.edges[3].when = When::IsTrue(ATTEMPTS);
    assert_eq!(validate(&g), Err("workflow_when_field"));
    let mut g = check_loop_graph();
    g.edges[3].when = When::NonEmpty(PASSED);
    assert_eq!(validate(&g), Err("workflow_when_field"));
}

#[test]
fn a_when_nested_past_its_depth_or_an_empty_and_is_refused() {
    let mut deep = When::IsTrue(PASSED);
    for _ in 0..WHEN_DEPTH_MAX {
        deep = When::And(vec![deep]);
    }
    let mut g = check_loop_graph();
    g.edges[3].when = deep;
    assert_eq!(validate(&g), Err("workflow_when_bounds"));
    let mut g = check_loop_graph();
    g.edges[3].when = When::And(vec![]);
    assert_eq!(validate(&g), Err("workflow_when_bounds"));
}

#[test]
fn names_out_of_bounds_or_shared_are_refused() {
    let mut g = two_block_graph();
    g.blocks[1].name = "a".into();
    assert_eq!(validate(&g), Err("workflow_name_duplicate"));
    for name in ["", "has space", &"x".repeat(NAME_BYTES_MAX + 1)] {
        let mut g = two_block_graph();
        g.blocks[0].name = name.into();
        assert_eq!(validate(&g), Err("workflow_name_bounds"), "{name:?}");
    }
}

#[test]
fn a_step_cap_of_zero_or_over_the_max_is_refused() {
    for steps in [0, STEPS_MAX + 1] {
        let mut g = two_block_graph();
        g.steps = steps;
        assert_eq!(validate(&g), Err("workflow_steps_bounds"));
    }
    let mut g = two_block_graph();
    g.steps = STEPS_MAX;
    assert_eq!(validate(&g), Ok(()));
}

#[test]
fn ask_owner_options_and_into_are_checked() {
    let set = |options: Vec<&str>, into: u8, comment_into: Option<u8>| {
        let mut g = approve_graph();
        g.blocks[0].kind = BlockKind::AskOwner {
            question: "Land these changes?".into(),
            options: options.into_iter().map(Into::into).collect(),
            into,
            comment_into,
        };
        validate(&g)
    };
    assert_eq!(
        set(vec!["Land"], APPROVED, None),
        Err("workflow_ask_options")
    );
    assert_eq!(
        set(vec!["Land", ""], APPROVED, None),
        Err("workflow_ask_options")
    );
    assert_eq!(
        set(vec!["a"; ASK_OPTIONS_MAX + 1], NOTE, None),
        Err("workflow_ask_options")
    );
    assert_eq!(
        set(vec!["Land", "Hold", "Later"], APPROVED, None),
        Err("workflow_ask_into")
    );
    assert_eq!(set(vec!["Land", "Hold"], 9, None), Err("workflow_ask_into"));
    assert_eq!(
        set(vec!["Land", "Hold"], APPROVED, Some(APPROVED)),
        Err("workflow_ask_into")
    );
    assert_eq!(set(vec!["Land", "Hold", "Later"], NOTE, None), Ok(()));
}

#[test]
fn an_empty_or_oversized_graph_is_refused() {
    let mut g = two_block_graph();
    g.blocks.clear();
    assert_eq!(validate(&g), Err("workflow_graph_empty"));
    let mut g = two_block_graph();
    g.blocks = (0..=BLOCKS_MAX)
        .map(|i| agent(&format!("b{i}"), "lead"))
        .collect();
    assert_eq!(validate(&g), Err("workflow_graph_too_large"));
    let mut g = two_block_graph();
    g.fields = (0..=FIELDS_MAX)
        .map(|i| field(&format!("f{i}"), Kind::Bool, Merge::Replace))
        .collect();
    assert_eq!(validate(&g), Err("workflow_field_count"));
}
