use super::{BUNDLED, Graphs, read_graph};
use crazyagent_plugin_workflow::decode_graph;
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
