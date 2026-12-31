use sdk::generated::agents::Provide as _;

use super::super::large::tests::changed;
use super::super::steps::while_others_wait;
use crate::agents::tests::PLUGIN;

#[test]
fn the_file_work_a_press_does_while_others_wait_is_counted() {
    let (case, agent, tree, _) = changed();
    let (done, calls) = while_others_wait(|| case.caps.discard(PLUGIN, agent.id.clone(), tree));
    done.expect("discarded");
    for work in ["git", "open", "move"] {
        assert!(
            calls.get(work).is_some_and(|times| *times > 0),
            "{work} {calls:?}"
        );
    }
    let (_, calls) = while_others_wait(|| case.caps.git(&case.project).may_write());
    assert!(calls.is_empty(), "{calls:?}");
}
