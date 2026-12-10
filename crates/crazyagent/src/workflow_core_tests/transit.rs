use super::common::*;
use crazyagent_plugin_workflow::*;

const HASH: [u8; 32] = [5; 32];

/// No input.
fn no_input() -> Delta {
    Delta { sets: vec![] }
}

/// The encoded output of a block that wrote nothing.
fn nothing() -> Vec<u8> {
    encode_delta(&no_input())
}

/// The encoded output setting the spawns list. Input: the items. Output: the bytes.
fn spawns(items: &[&str]) -> Vec<u8> {
    encode_delta(&Delta {
        sets: vec![(
            SPAWNS,
            Value::List(items.iter().map(|item| (*item).into()).collect()),
        )],
    })
}

/// Starts a run of a graph with no input. Input: the graph. Output: the head.
fn started(g: &Graph) -> Head {
    start(g, HASH, "proj".into(), &no_input())
        .unwrap()
        .0
        .unwrap()
}

/// Finishes a block as the engine with Done. Inputs: the graph, the head, the block, the
/// item and the output. Output: the result.
fn done(
    g: &Graph,
    head: &Head,
    block: u8,
    item: Option<u8>,
    output: &[u8],
) -> Result<(Option<Head>, Vec<Event>), &'static str> {
    finish(
        g,
        head,
        head.step,
        block,
        item,
        Outcome::Done,
        output,
        Caller::Engine,
    )
}

/// A graph whose only path goes through a fan-out that steps on to the end, after a
/// master block or straight from the start.
fn straight_fan_out_graph(start_at_fan_out: bool) -> Graph {
    let spawns = vec![field("spawns", Kind::List, Merge::Replace)];
    if start_at_fan_out {
        let fan_out = Block {
            name: "leads".into(),
            kind: BlockKind::FanOut { over: 0, block: 1 },
        };
        return graph(
            spawns,
            vec![fan_out, agent("lead", "lead")],
            vec![edge(START, 0, When::Always), edge(0, END, When::Always)],
        );
    }
    let fan_out = Block {
        name: "leads".into(),
        kind: BlockKind::FanOut { over: 0, block: 2 },
    };
    graph(
        spawns,
        vec![agent("master", "master"), fan_out, agent("lead", "lead")],
        vec![
            edge(START, 0, When::Always),
            edge(0, 1, When::Always),
            edge(1, END, When::Always),
        ],
    )
}

#[test]
fn start_announces_the_first_block_and_holds_the_input() {
    let g = fan_out_graph();
    let input = Delta {
        sets: vec![(SPAWNS, Value::List(vec!["a".into()]))],
    };
    let (head, events) = start(&g, HASH, "proj".into(), &input).unwrap();
    let head = head.unwrap();
    assert_eq!(head.project, "proj");
    assert_eq!(head.workflow, "test");
    assert_eq!(head.graph_hash, HASH);
    assert_eq!(head.step, 0);
    assert_eq!(head.live, Some(MASTER));
    assert_eq!(head.join, None);
    assert_eq!(
        head.state.values[usize::from(SPAWNS)],
        Some(Value::List(vec!["a".into()]))
    );
    assert_eq!(
        events,
        vec![
            Event::RunStarted {
                workflow: "test".into()
            },
            Event::BlockStarted {
                step: 0,
                block: MASTER,
                kind: "agent",
                index: None,
                item: None
            },
        ]
    );
    let bad = Delta {
        sets: vec![(SPAWNS, Value::Bool(true))],
    };
    assert_eq!(
        start(&g, HASH, "proj".into(), &bad).err(),
        Some("workflow_delta_field")
    );
}

#[test]
fn a_block_not_in_the_graph_or_start_or_end_is_refused_before_step() {
    let g = two_block_graph();
    let head = started(&g);
    assert_eq!(head.live, Some(0));
    for block in [2, 9, START, END] {
        assert_eq!(
            done(&g, &head, block, None, &nothing()).err(),
            Some("workflow_block_unknown"),
            "{block}"
        );
    }
    assert_eq!(
        done(&g, &head, 0, Some(0), &nothing()).err(),
        Some("workflow_block_unknown")
    );
    assert_eq!(
        done(&g, &head, 1, None, &nothing()).err(),
        Some("workflow_block_not_live")
    );
}

#[test]
fn a_fan_out_child_as_the_stepped_block_is_refused_before_step() {
    let g = fan_out_graph();
    let head = started(&g);
    assert_eq!(
        done(&g, &head, LEAD, None, &nothing()).err(),
        Some("workflow_block_unknown")
    );
    assert_eq!(
        done(&g, &head, LEAD, Some(0), &nothing()).err(),
        Some("workflow_block_not_live")
    );
    let mut child_live = head.clone();
    child_live.live = Some(LEAD);
    assert_eq!(
        done(&g, &child_live, LEAD, None, &nothing()).err(),
        Some("workflow_block_unknown")
    );
    let (head, _) = done(&g, &head, MASTER, None, &spawns(&["a", "b", "c"])).unwrap();
    let head = head.unwrap();
    assert_eq!(head.live, Some(LEADS));
    for (block, item, code) in [
        (LEADS, None, "workflow_block_unknown"),
        (LEADS, Some(0), "workflow_block_unknown"),
        (MASTER, None, "workflow_block_not_live"),
        (LEAD, None, "workflow_block_unknown"),
    ] {
        assert_eq!(
            done(&g, &head, block, item, &nothing()).err(),
            Some(code),
            "{block} {item:?}"
        );
    }
}

#[test]
fn a_plugin_cannot_finish_an_ask_owner_block() {
    let g = approve_graph();
    let head = started(&g);
    let answer = encode_answer(&Answer {
        pick: 0,
        comment: None,
    });
    assert_eq!(
        finish(
            &g,
            &head,
            head.step,
            APPROVE,
            None,
            Outcome::Done,
            &answer,
            Caller::Plugin
        )
        .err(),
        Some("workflow_ask_owner_caller")
    );
}

#[test]
fn an_engine_answer_lands_in_the_into_field_and_steps() {
    let g = approve_graph();
    let head = started(&g);
    assert_eq!(
        start(&g, HASH, "proj".into(), &no_input()).unwrap().1[1],
        Event::BlockStarted {
            step: 0,
            block: APPROVE,
            kind: "ask_owner",
            index: None,
            item: None
        }
    );
    let answer = encode_answer(&Answer {
        pick: 0,
        comment: Some("ship it".into()),
    });
    let (next, events) = done(&g, &head, APPROVE, None, &answer).unwrap();
    assert_eq!(next, None);
    let delta = answer_delta(&g, APPROVE, 0, Some("ship it".into())).unwrap();
    assert_eq!(
        events,
        vec![
            Event::Stepped {
                step: 1,
                block: APPROVE,
                outcome: Outcome::Done,
                item: None,
                delta: encode_delta(&delta)
            },
            Event::RunEnded { reason: "end" },
        ]
    );
    let bad = encode_answer(&Answer {
        pick: 2,
        comment: None,
    });
    assert_eq!(
        done(&g, &head, APPROVE, None, &bad).err(),
        Some("workflow_ask_pick")
    );
    assert_eq!(
        done(&g, &head, APPROVE, None, &answer[..answer.len() - 1]).err(),
        Some("workflow_codec_cut")
    );
}

#[test]
fn a_fan_out_of_3_announces_3_and_steps_once_after_the_third() {
    let g = fan_out_graph();
    let head = started(&g);
    let (head, events) = done(&g, &head, MASTER, None, &spawns(&["a", "b", "c"])).unwrap();
    let mut head = head.unwrap();
    assert_eq!(events.len(), 4);
    assert!(matches!(
        events[0],
        Event::Stepped {
            step: 1,
            block: MASTER,
            ..
        }
    ));
    for (at, item) in ["a", "b", "c"].iter().enumerate() {
        assert_eq!(
            events[at + 1],
            Event::BlockStarted {
                step: 1,
                block: LEAD,
                kind: "agent",
                index: Some(u8::try_from(at).unwrap()),
                item: Some((*item).into())
            }
        );
    }
    assert_eq!(
        head.join,
        Some(Join {
            block: LEADS,
            items: 3,
            done: 0
        })
    );
    for item in [2, 0] {
        let (next, events) = done(&g, &head, LEAD, Some(item), &nothing()).unwrap();
        head = next.unwrap();
        assert_eq!(events.len(), 1);
        assert!(matches!(
            events[0],
            Event::Stepped {
                step: 1,
                block: LEAD,
                ..
            }
        ));
        assert_eq!(head.step, 1);
        assert_eq!(head.live, Some(LEADS));
    }
    assert_eq!(head.join.unwrap().done, 0b101);
    let (next, events) = done(&g, &head, LEAD, Some(1), &nothing()).unwrap();
    let head = next.unwrap();
    assert_eq!(head.step, 2);
    assert_eq!(head.live, Some(MASTER));
    assert_eq!(head.join, None);
    assert_eq!(events.len(), 2);
    assert_eq!(
        events[1],
        Event::BlockStarted {
            step: 2,
            block: MASTER,
            kind: "agent",
            index: None,
            item: None
        }
    );
}

#[test]
fn a_repeated_fan_out_item_is_refused() {
    let g = fan_out_graph();
    let head = started(&g);
    let head = done(&g, &head, MASTER, None, &spawns(&["a", "b"]))
        .unwrap()
        .0
        .unwrap();
    let head = done(&g, &head, LEAD, Some(0), &nothing())
        .unwrap()
        .0
        .unwrap();
    for item in [0, 2, 64] {
        assert_eq!(
            done(&g, &head, LEAD, Some(item), &nothing()).err(),
            Some("workflow_block_not_live"),
            "{item}"
        );
    }
}

#[test]
fn an_empty_fan_out_steps_on_at_once() {
    let g = straight_fan_out_graph(false);
    assert_eq!(validate(&g), Ok(()));
    let at_start = straight_fan_out_graph(true);
    assert_eq!(validate(&at_start), Ok(()));
    let (head, events) = start(&at_start, HASH, "proj".into(), &no_input()).unwrap();
    assert_eq!(head, None);
    assert_eq!(
        events,
        vec![
            Event::RunStarted {
                workflow: "test".into()
            },
            Event::RunEnded { reason: "end" },
        ]
    );
    let head = started(&g);
    let (next, events) = done(&g, &head, 0, None, &spawns(&[])).unwrap();
    assert_eq!(next, None);
    assert_eq!(events.len(), 2);
    assert!(matches!(
        events[0],
        Event::Stepped {
            step: 1,
            block: 0,
            ..
        }
    ));
    assert_eq!(events[1], Event::RunEnded { reason: "end" });
}

#[test]
fn end_step_limit_and_no_edge_end_the_run_with_their_reason() {
    let g = two_block_graph();
    let head = started(&g);
    let head = done(&g, &head, 0, None, &nothing()).unwrap().0.unwrap();
    let (next, events) = done(&g, &head, 1, None, &nothing()).unwrap();
    assert_eq!(next, None);
    assert_eq!(events.last(), Some(&Event::RunEnded { reason: "end" }));
    let mut short = two_block_graph();
    short.steps = 1;
    let head = started(&short);
    let head = done(&short, &head, 0, None, &nothing()).unwrap().0.unwrap();
    let (next, events) = done(&short, &head, 1, None, &nothing()).unwrap();
    assert_eq!(next, None);
    assert_eq!(
        events.last(),
        Some(&Event::RunEnded {
            reason: "workflow_step_limit"
        })
    );
    let g = check_loop_graph();
    let head = started(&g);
    let head = done(&g, &head, IMPLEMENT, None, &nothing())
        .unwrap()
        .0
        .unwrap();
    let failed = encode_delta(&Delta {
        sets: vec![(PASSED, Value::Bool(false)), (ATTEMPTS, Value::U64(5))],
    });
    let (next, events) = done(&g, &head, CHECK, None, &failed).unwrap();
    assert_eq!(next, None);
    assert_eq!(
        events.last(),
        Some(&Event::RunEnded {
            reason: "workflow_no_edge"
        })
    );
}

#[test]
fn a_paused_run_refuses_finish() {
    let g = two_block_graph();
    let mut head = started(&g);
    head.paused = Some("capability_emit_budget".into());
    assert_eq!(
        done(&g, &head, 0, None, &nothing()).err(),
        Some("workflow_run_paused")
    );
}

#[test]
fn one_call_returns_at_most_66_events() {
    let item = "x".repeat(100);
    let items: Vec<&str> = (0..LIST_ITEMS_MAX).map(|_| item.as_str()).collect();
    let g = straight_fan_out_graph(true);
    assert_eq!(validate(&g), Ok(()));
    let input = Delta {
        sets: vec![(
            0,
            Value::List(items.iter().map(|item| (*item).into()).collect()),
        )],
    };
    let (head, events) = start(&g, HASH, "proj".into(), &input).unwrap();
    assert_eq!(events.len(), 1 + LIST_ITEMS_MAX);
    assert!(events.len() <= EVENTS_MAX);
    assert_eq!(head.unwrap().join.unwrap().items, 64);
    let g = straight_fan_out_graph(false);
    let head = started(&g);
    let (_, events) = done(&g, &head, 0, None, &spawns(&items)).unwrap();
    assert_eq!(events.len(), 1 + LIST_ITEMS_MAX);
    assert!(events.len() <= EVENTS_MAX);
    let long = "x".repeat(FAN_OUT_ITEM_BYTES_MAX + 1);
    assert_eq!(
        done(&g, &head, 0, None, &spawns(&[&long])).err(),
        Some("workflow_item_too_large")
    );
}

#[test]
fn a_failed_or_refused_block_merges_nothing() {
    let g = check_loop_graph();
    let head = started(&g);
    let passed = encode_delta(&Delta {
        sets: vec![(PASSED, Value::Bool(true))],
    });
    for outcome in [Outcome::Failed, Outcome::Refused] {
        let (next, events) = finish(
            &g,
            &head,
            head.step,
            IMPLEMENT,
            None,
            outcome,
            &passed,
            Caller::Plugin,
        )
        .unwrap();
        let next = next.unwrap();
        assert_eq!(next.state, head.state);
        assert_eq!(next.live, Some(CHECK));
        assert_eq!(
            events[0],
            Event::Stepped {
                step: 1,
                block: IMPLEMENT,
                outcome,
                item: None,
                delta: nothing()
            }
        );
    }
}

#[test]
fn a_fan_out_announce_carries_each_items_index_in_order() {
    let g = fan_out_graph();
    let head = started(&g);
    let (_, events) = done(&g, &head, MASTER, None, &spawns(&["a", "b", "c"])).unwrap();
    let announced: Vec<(Option<u8>, Option<String>)> = events[1..]
        .iter()
        .map(|event| match event {
            Event::BlockStarted { index, item, .. } => (*index, item.clone()),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        announced,
        vec![
            (Some(0), Some("a".into())),
            (Some(1), Some("b".into())),
            (Some(2), Some("c".into())),
        ]
    );
}

#[test]
fn a_childs_stepped_names_its_item() {
    let g = fan_out_graph();
    let head = started(&g);
    let (head, events) = done(&g, &head, MASTER, None, &spawns(&["a", "b", "c"])).unwrap();
    assert!(matches!(events[0], Event::Stepped { item: None, .. }));
    let (_, events) = done(&g, &head.unwrap(), LEAD, Some(2), &nothing()).unwrap();
    assert_eq!(
        events,
        vec![Event::Stepped {
            step: 1,
            block: LEAD,
            outcome: Outcome::Done,
            item: Some(2),
            delta: nothing()
        }]
    );
}

#[test]
fn two_equal_item_texts_are_told_apart_by_index() {
    let g = fan_out_graph();
    let head = started(&g);
    let (head, events) = done(&g, &head, MASTER, None, &spawns(&["x", "x"])).unwrap();
    let indexes: Vec<Option<u8>> = events[1..]
        .iter()
        .map(|event| match event {
            Event::BlockStarted { index, .. } => *index,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(indexes, vec![Some(0), Some(1)]);
    let (head, _) = done(&g, &head.unwrap(), LEAD, Some(1), &nothing()).unwrap();
    let head = head.unwrap();
    assert_eq!(
        done(&g, &head, LEAD, Some(1), &nothing()).err(),
        Some("workflow_block_not_live")
    );
    let (head, events) = done(&g, &head, LEAD, Some(0), &nothing()).unwrap();
    assert_eq!(head.unwrap().live, Some(MASTER));
    assert!(matches!(events[0], Event::Stepped { item: Some(0), .. }));
}

#[test]
fn announces_rebuild_the_live_block_of_a_head() {
    let g = fan_out_graph();
    let head = started(&g);
    let (_, events) = start(&g, HASH, "proj".into(), &no_input()).unwrap();
    assert_eq!(announces(&g, &head), Ok(events[1..].to_vec()));
}

#[test]
fn resume_re_announces_the_unset_items_of_a_pending_join() {
    let g = fan_out_graph();
    let head = started(&g);
    let (head, fanned) = done(&g, &head, MASTER, None, &spawns(&["a", "b", "c"])).unwrap();
    let head = head.unwrap();
    let (head, _) = done(&g, &head, LEAD, Some(1), &nothing()).unwrap();
    let head = head.unwrap();
    let rebuilt = announces(&g, &head).unwrap();
    let wanted: Vec<Event> = fanned
        .into_iter()
        .filter(|event| {
            matches!(
                event,
                Event::BlockStarted {
                    index: Some(0 | 2),
                    ..
                }
            )
        })
        .collect();
    assert_eq!(rebuilt, wanted);
}

#[test]
fn an_ended_head_has_no_announces() {
    let g = fan_out_graph();
    let mut head = started(&g);
    head.live = None;
    assert_eq!(announces(&g, &head), Ok(Vec::new()));
}
