use super::{FILE_BYTES_MAX, bundled, read_graph};
use crate::engine::EngineError;
use crazyagent_plugin_workflow::{
    BlockKind, Delta, Graph, Next, Run, STEPS_DEFAULT, State, Value, decode_graph, merge, step,
};

const FIX: &str = include_str!("graphs/fix.toml");

/// The decoded graph of a TOML text. Input: the text. Output: the graph.
fn graph_of(text: &str) -> Graph {
    decode_graph(&read_graph(text).expect("the graph reads")).expect("the graph decodes")
}

/// The index of a named block or field. Inputs: the graph, the name and whether it is a
/// field. Output: the index.
fn at(graph: &Graph, name: &str, field: bool) -> u8 {
    let found = if field {
        graph.fields.iter().position(|spec| spec.name == name)
    } else {
        graph.blocks.iter().position(|block| block.name == name)
    };
    u8::try_from(found.unwrap_or_else(|| panic!("{name} is in the graph"))).unwrap()
}

/// Writes values into a state. Inputs: the graph, the state and the (field, value) pairs.
/// Output: none.
fn set(graph: &Graph, state: &mut State, sets: &[(&str, Value)]) {
    let sets = sets
        .iter()
        .map(|(name, value)| (at(graph, name, true), value.clone()))
        .collect();
    merge(graph, state, &Delta { sets }).expect("the delta merges");
}

/// The refusal code of a graph text. Input: the text. Output: the code.
fn refused(text: &str) -> String {
    read_graph(text).expect_err("the graph is refused").0
}

#[test]
fn both_bundled_graphs_read_and_validate() {
    for name in ["team", "fix"] {
        let bytes = bundled(name).unwrap_or_else(|| panic!("{name} is bundled"));
        let graph = decode_graph(bytes).expect("the bundled graph decodes");
        assert_eq!(graph.name, name);
    }
    assert!(bundled("other").is_none());
    let fix = decode_graph(bundled("fix").unwrap()).unwrap();
    assert_eq!(fix.blocks.len(), 9);
    assert_eq!(fix.edges.len(), 13);
    assert!(matches!(
        fix.blocks[usize::from(at(&fix, "implement", false))].kind,
        BlockKind::FanOut { .. }
    ));
}

#[test]
fn a_graph_file_over_64_kib_is_refused_before_parse() {
    let text = "=".repeat(FILE_BYTES_MAX + 1);
    assert_eq!(refused(&text), "workflow_file_too_large");
    assert_eq!(refused(&"=".repeat(16)), "workflow_file_toml");
}

#[test]
fn an_unknown_key_is_refused() {
    assert_eq!(
        refused(&format!("color = \"red\"\n{FIX}")),
        "workflow_file_toml"
    );
    let in_block = FIX.replace(
        "plan = { agent = { role = \"master\" } }",
        "plan = { agent = { role = \"master\", model = \"x\" } }",
    );
    assert_ne!(in_block, FIX);
    assert_eq!(refused(&in_block), "workflow_file_toml");
    let kind = FIX.replace("goal = { kind = \"text\" }", "goal = { kind = \"float\" }");
    assert_eq!(refused(&kind), "workflow_file_toml");
}

#[test]
fn an_edge_naming_an_unknown_block_is_refused() {
    let text = FIX.replace(
        "from = \"land\"\nto = \"end\"",
        "from = \"land\"\nto = \"ship\"",
    );
    assert_ne!(text, FIX);
    assert_eq!(refused(&text), "workflow_edge_target");
}

#[test]
fn a_when_on_a_missing_field_is_refused() {
    let text = FIX.replace(
        "when = { is_true = \"approved\" }",
        "when = { is_true = \"approval\" }",
    );
    assert_ne!(text, FIX);
    assert_eq!(refused(&text), "workflow_when_field");
}

#[test]
fn a_block_named_start_or_end_is_refused() {
    for reserved in ["start", "end"] {
        let text = FIX.replace("\nland = {", &format!("\n{reserved} = {{"));
        assert_ne!(text, FIX);
        assert_eq!(refused(&text), "workflow_name_duplicate", "{reserved}");
    }
}

#[test]
fn a_file_without_steps_gets_the_default() {
    let text = FIX.replace("steps = 200\n", "");
    assert_ne!(text, FIX);
    assert_eq!(graph_of(&text).steps, STEPS_DEFAULT);
    let text = FIX.replace("steps = 200", "steps = 7");
    assert_eq!(graph_of(&text).steps, 7);
    let text = FIX.replace("steps = 200", "steps = 0");
    assert_eq!(refused(&text), "workflow_steps_bounds");
}

#[test]
fn fix_loops_from_check_to_implement_while_attempts_are_under_3_then_ends() {
    let g = decode_graph(bundled("fix").unwrap()).unwrap();
    let (check, implement, approve) = (
        at(&g, "check", false),
        at(&g, "implement", false),
        at(&g, "approve", false),
    );
    let mut s = State {
        values: vec![None; g.fields.len()],
    };
    let mut r = Run { step: 0 };
    assert_eq!(
        step(&g, &mut r, &s, crazyagent_plugin_workflow::START),
        Next::Block(at(&g, "diagnose", false))
    );
    for _ in 0..2 {
        set(
            &g,
            &mut s,
            &[("passed", Value::Bool(false)), ("attempts", Value::U64(1))],
        );
        assert_eq!(step(&g, &mut r, &s, check), Next::Block(implement));
    }
    set(&g, &mut s, &[("attempts", Value::U64(1))]);
    assert_eq!(step(&g, &mut r, &s, check), Next::End);
    set(&g, &mut s, &[("passed", Value::Bool(true))]);
    assert_eq!(step(&g, &mut r, &s, check), Next::Block(approve));
}

#[test]
fn team_routes_spawns_to_its_leads_and_a_done_master_to_approval_or_landing() {
    let g = decode_graph(bundled("team").unwrap()).unwrap();
    let master = at(&g, "master", false);
    let mut s = State {
        values: vec![None; g.fields.len()],
    };
    let mut r = Run { step: 0 };
    assert_eq!(step(&g, &mut r, &s, master), Next::NoEdge);
    set(&g, &mut s, &[("spawns", Value::List(vec!["a".into()]))]);
    assert_eq!(
        step(&g, &mut r, &s, master),
        Next::Block(at(&g, "leads", false))
    );
    set(
        &g,
        &mut s,
        &[
            ("spawns", Value::List(vec![])),
            ("done", Value::Bool(true)),
            ("ask_before_merge", Value::Bool(true)),
        ],
    );
    assert_eq!(
        step(&g, &mut r, &s, master),
        Next::Block(at(&g, "approve", false))
    );
    set(
        &g,
        &mut s,
        &[
            ("ask_before_merge", Value::Bool(false)),
            ("master_lands", Value::Bool(true)),
        ],
    );
    assert_eq!(
        step(&g, &mut r, &s, master),
        Next::Block(at(&g, "land", false))
    );
    set(&g, &mut s, &[("master_lands", Value::Bool(false))]);
    assert_eq!(step(&g, &mut r, &s, master), Next::End);
}

#[test]
fn a_refusal_is_an_engine_error_carrying_the_code() {
    assert_eq!(
        read_graph("workflow = \"x\""),
        Err(EngineError("workflow_file_toml".into()))
    );
}

/// A graph file of owner question blocks in a chain, each with a question of the most
/// bytes. Input: the block count. Output: the file text.
fn questions_file(count: usize) -> String {
    let mut text =
        String::from("workflow = \"big\"\n\n[state]\nok = { kind = \"bool\" }\n\n[blocks]\n");
    let question = "q".repeat(crazyagent_plugin_workflow::QUESTION_BYTES_MAX);
    for at in 0..count {
        text.push_str(&format!(
            "b{at:02} = {{ ask_owner = {{ question = \"{question}\", options = [\"Yes\", \"No\"], into = \"ok\" }} }}\n"
        ));
    }
    text.push_str("\n[[edges]]\nfrom = \"start\"\nto = \"b00\"\n");
    for at in 1..count {
        text.push_str(&format!(
            "\n[[edges]]\nfrom = \"b{:02}\"\nto = \"b{at:02}\"\n",
            at - 1
        ));
    }
    text.push_str(&format!(
        "\n[[edges]]\nfrom = \"b{:02}\"\nto = \"end\"\n",
        count - 1
    ));
    text
}

#[test]
fn an_oversized_graph_file_is_refused_not_panicked() {
    let over = questions_file(crazyagent_plugin_workflow::BLOCKS_MAX);
    assert!(over.len() > FILE_BYTES_MAX);
    assert_eq!(refused(&over), "workflow_file_too_large");
    let near = questions_file(29);
    assert!(near.len() <= FILE_BYTES_MAX);
    match read_graph(&near) {
        Ok(bytes) => assert!(bytes.len() <= crazyagent_plugin_workflow::GRAPH_BYTES_MAX),
        Err(error) => assert_eq!(error.0, "workflow_graph_too_large"),
    }
}
