use super::{BUNDLED, Graphs, read_graph};
use crazyagent_plugin_workflow::{BlockKind, decode_graph};
use sdk::Refusal;
use sdk::generated::workflow_graphs::Provide;

/// The refusal a load gives. Inputs: the caller and the name. Output: its code.
fn refused(caller: &'static str, name: &str) -> String {
    match Graphs.load(caller, name.to_owned()) {
        Err(Refusal::Rejected { code }) => code,
        _ => panic!("{caller} {name:?} is refused"),
    }
}

/// Every bundled file reads, validates and names itself, and loads with a 32-byte hash.
#[test]
fn every_bundled_graph_loads_under_its_own_name() {
    for (name, text) in BUNDLED {
        let graph = decode_graph(&read_graph(text).expect(name)).expect(name);
        assert_eq!(graph.name, name);
        let loaded = Graphs
            .load("workflow", name.to_owned())
            .expect(name)
            .expect(name);
        assert_eq!(loaded.bytes, read_graph(text).expect(name));
        assert_eq!(loaded.hash.len(), 32);
    }
}

/// Research runs one researcher per picked kind, planning runs one planner.
#[test]
fn research_fans_out_and_planning_runs_one_planner() {
    let roles = |name: &str| {
        let text = BUNDLED
            .iter()
            .find(|(known, _)| *known == name)
            .expect("bundled")
            .1;
        decode_graph(&read_graph(text).expect("reads"))
            .expect("decodes")
            .blocks
            .into_iter()
            .map(|block| match block.kind {
                BlockKind::Agent { role } => role,
                BlockKind::FanOut { .. } => "fan_out".to_owned(),
                _ => "other".to_owned(),
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(roles("research"), ["researcher", "fan_out"]);
    assert_eq!(roles("planning"), ["planner"]);
}

/// Another plugin, a path and a long name are refused, and an unknown name answers none.
#[test]
fn a_load_is_by_name_and_only_for_the_workflow_plugin() {
    assert_eq!(refused("projects", "team"), "workflow_graphs_caller");
    for name in ["", "../team", "team.toml", &"a".repeat(65)] {
        assert_eq!(
            refused("workflow", name),
            "workflow_graphs_name",
            "{name:?}"
        );
    }
    assert!(matches!(
        Graphs.load("workflow", "nothing".to_owned()),
        Ok(None)
    ));
}

#[test]
fn a_graph_name_is_plain_ascii_within_the_bound() {
    let longest = "a".repeat(super::HEAD_WORKFLOW_BYTES_MAX);
    for name in ["a", "A_b-9", longest.as_str()] {
        assert!(super::graph_name_ok(name), "{name}");
    }
    let long = "a".repeat(super::HEAD_WORKFLOW_BYTES_MAX + 1);
    for name in ["", "a.b", "a/b", "a b", "a\n", "\u{e9}", long.as_str()] {
        assert!(!super::graph_name_ok(name), "{name:?}");
    }
}
