use super::common::*;
use crazyagent_plugin_workflow::*;

#[test]
fn a_block_with_two_in_edges_of_which_one_fires_is_reached() {
    let g = fix_shape_graph();
    assert_eq!(validate(&g), Ok(()));
    let mut s = empty(&g);
    merge(
        &g,
        &mut s,
        &Delta {
            sets: vec![(NEEDS_PROBE, Value::Bool(false))],
        },
    )
    .unwrap();
    let mut r = Run { step: 0 };
    assert_eq!(step(&g, &mut r, &s, DIAGNOSE), Next::Block(PLAN));
    assert_eq!(step(&g, &mut r, &s, PLAN), Next::End);
    merge(
        &g,
        &mut s,
        &Delta {
            sets: vec![(NEEDS_PROBE, Value::Bool(true))],
        },
    )
    .unwrap();
    assert_eq!(step(&g, &mut r, &s, DIAGNOSE), Next::Block(PROBE));
    assert_eq!(step(&g, &mut r, &s, PROBE), Next::Block(PLAN));
    assert_eq!(r.step, 4);
}

#[test]
fn non_empty_routes_on_a_list() {
    let g = fan_out_graph();
    let mut s = empty(&g);
    let mut r = Run { step: 0 };
    assert_eq!(step(&g, &mut r, &s, MASTER), Next::End);
    merge(
        &g,
        &mut s,
        &Delta {
            sets: vec![(SPAWNS, Value::List(vec!["a".into()]))],
        },
    )
    .unwrap();
    assert_eq!(step(&g, &mut r, &s, MASTER), Next::Block(LEADS));
}

#[test]
fn step_takes_the_first_edge_whose_when_holds() {
    let g = check_loop_graph();
    let mut s = empty(&g);
    merge(
        &g,
        &mut s,
        &Delta {
            sets: vec![(PASSED, Value::Bool(false)), (ATTEMPTS, Value::U64(1))],
        },
    )
    .unwrap();
    let mut r = Run { step: 0 };
    assert_eq!(step(&g, &mut r, &s, CHECK), Next::Block(IMPLEMENT));
}

#[test]
fn a_block_with_no_edge_that_holds_gives_no_edge() {
    let g = check_loop_graph();
    let mut s = empty(&g);
    merge(
        &g,
        &mut s,
        &Delta {
            sets: vec![(PASSED, Value::Bool(false)), (ATTEMPTS, Value::U64(3))],
        },
    )
    .unwrap();
    let mut r = Run { step: 0 };
    assert_eq!(step(&g, &mut r, &s, CHECK), Next::NoEdge);
}

#[test]
fn step_cap_stops_the_run() {
    let mut g = check_loop_graph();
    g.steps = 50;
    let s = empty(&g);
    let mut r = Run { step: 49 };
    assert_eq!(step(&g, &mut r, &s, IMPLEMENT), Next::Block(CHECK));
    assert_eq!(step(&g, &mut r, &s, CHECK), Next::StepLimit);
    assert_eq!(r.step, 51);
}

#[test]
#[should_panic]
fn stepping_a_fan_out_child_is_a_broken_invariant() {
    let g = fan_out_graph();
    let s = empty(&g);
    let mut r = Run { step: 0 };
    let _ = step(&g, &mut r, &s, LEAD);
}

#[test]
fn a_run_enters_at_the_first_start_edge_whose_when_holds_without_a_step() {
    let mut g = fix_shape_graph();
    g.edges
        .insert(0, edge(START, PLAN, When::IsTrue(NEEDS_PROBE)));
    let mut s = empty(&g);
    let mut r = Run { step: 0 };
    assert_eq!(step(&g, &mut r, &s, START), Next::Block(DIAGNOSE));
    assert_eq!(r.step, 0);
    merge(
        &g,
        &mut s,
        &Delta {
            sets: vec![(NEEDS_PROBE, Value::Bool(true))],
        },
    )
    .unwrap();
    assert_eq!(step(&g, &mut r, &s, START), Next::Block(PLAN));
    assert_eq!(r.step, 0);
}
