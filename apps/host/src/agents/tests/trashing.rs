use sdk::Refusal;
use sdk::generated::agents::{Agent, Provide};

use super::{Case, PLUGIN, shown};

fn refused(result: Result<(), Refusal>) {
    let Err(Refusal::Failed { code }) = result else {
        panic!("{result:?}");
    };
    assert_eq!(code, "agents_project_trashing");
}

/// While a project's folder may be on its way to the Trash none of its closed agents comes back, by
/// an undo or a restore, and the projects folder stays; once it is not, each of them works.
#[test]
fn a_folder_on_its_way_to_the_trash_gets_no_agent_back() {
    let case = Case::new();
    let worked = || -> (Agent, String) {
        let agent = case.start().expect("started");
        case.printed(&agent, "ready");
        case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
        let tree = shown(&case, &agent);
        (agent, tree)
    };
    let (gone, tree) = worked();
    case.caps
        .discard(PLUGIN, gone.id.clone(), tree)
        .expect("discarded");
    let (landed, tree) = worked();
    case.caps
        .accept(PLUGIN, landed.id.clone(), tree, "agent: work".into())
        .expect("accepted");
    let undo = || case.caps.undo(PLUGIN, landed.id.clone());
    let restore = || case.caps.restore(PLUGIN, gone.id.clone());

    let taken = case.caps.while_closed("p1", |taken| taken);
    let taken = taken.expect("nothing is at work");
    refused(undo());
    refused(restore());
    assert_eq!(case.caps.all_closed().err(), Some("home_move_trashing"));
    drop(taken);

    assert!(case.caps.all_closed().is_ok(), "no agent was opened again");
    undo().expect("undone");
    restore().expect("restored");
}
