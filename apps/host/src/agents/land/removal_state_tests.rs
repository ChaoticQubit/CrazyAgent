use std::fs;
use std::time::Duration;

use sdk::generated::agents::{Agent, Provide as _};

use super::super::large::tests::{changed, code, read};
use super::super::putback_tests::put;
use super::super::settle_tests::activity;
use super::tests::{Stuck, Way, gone, killed_at, own_git, ready, stuck};
use crate::agents::AgentCaps;
use crate::agents::records::{Removal, State};
use crate::agents::tests::{Case, PLUGIN, shown};

const CLOSED: &str = "agents_already_closed";

fn removal(case: &Case, agent: &Agent) -> (State, Removal) {
    let record = AgentCaps::record(&case.caps.held(), &agent.id).expect("a record");
    (record.state, record.removal)
}

fn list(case: &Case) {
    case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
}

/// How often Activity says that a copy could not be deleted.
fn told(case: &Case) -> usize {
    let said = activity(case);
    let stays = |(_, text): &&(String, String)| text.contains("could not be deleted");
    said.iter().filter(stays).count()
}

#[test]
fn a_deletion_that_failed_is_said_and_never_goes_on_by_itself() {
    for way in [Way::Days, Way::Accept, Way::Remove, Way::Discard] {
        let label = format!("{way:?}");
        let (mut case, agent, _, copy) = changed();
        let press = ready(&case, &agent, way);
        let refused = stuck(&case, Stuck::Copy, Some("copy goes"), press).is_err();
        let asked = matches!(way, Way::Remove | Way::Discard);
        assert_eq!(refused, asked, "{label}");
        let rows = usize::from(way != Way::Remove);
        assert_eq!(told(&case), rows, "{label}");
        put(&copy, "late.txt", "the owner's\n");
        for _ in 0..2 {
            list(&case);
            case.caps = case.restarted();
            list(&case);
        }
        let left = match way {
            Way::Discard => Removal::Failed,
            _ => Removal::None,
        };
        assert_eq!(removal(&case, &agent).1, left, "{label}");
        assert_eq!(read(&copy.join("late.txt")), "the owner's\n", "{label}");
        assert_eq!(told(&case), rows, "{label}");
        let removed = case.caps.remove(PLUGIN, agent.id.clone());
        removed.expect(&label);
        assert!(gone(&case, &agent, &copy), "{label}");
        assert_eq!(removal(&case, &agent).1, Removal::None, "{label}");
    }
}

/// What the owner presses after a deletion that did not end.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Next {
    Undo,
    Restore,
    Accept,
    Discard,
    Remove,
}

#[test]
fn each_press_after_a_deletion_that_did_not_end_loses_nothing() {
    use Next::{Accept, Discard, Remove, Restore, Undo};
    for way in [Way::Remove, Way::Discard] {
        for cut in [true, false] {
            for next in [Undo, Restore, Accept, Discard, Remove] {
                let label = format!("{way:?} cut {cut} {next:?}");
                let (mut case, agent, tree, copy) = changed();
                case.caps.git_limits.copy_within = Duration::from_secs(60);
                let press = ready(&case, &agent, way);
                own_git(&case, &agent, &copy);
                match cut {
                    true => killed_at("copy removed", press),
                    false => {
                        let refused = stuck(&case, Stuck::Admin, Some("copy goes"), press);
                        assert_eq!(code(refused), "agents_copy_remove_failed", "{label}");
                    }
                }
                case.caps = case.restarted();
                let (state, was) = removal(&case, &agent);
                let begun = if cut { Removal::Going } else { Removal::Failed };
                assert_eq!(was, begun, "{label}");
                let id = || agent.id.clone();
                let undoes = state == State::Accepted;
                let done = match next {
                    Undo => case.caps.undo(PLUGIN, id()),
                    Restore => case.caps.restore(PLUGIN, id()),
                    Accept => {
                        let message = "agent: work".into();
                        let done = case.caps.accept(PLUGIN, id(), tree.clone(), message);
                        done.map(drop)
                    }
                    Discard => case.caps.discard(PLUGIN, id(), tree.clone()),
                    Remove => case.caps.remove(PLUGIN, id()),
                };
                match (next, undoes) {
                    (Accept | Discard, _) => assert_eq!(code(done), CLOSED, "{label}"),
                    (Undo, false) => assert_eq!(code(done), "agents_nothing_to_undo", "{label}"),
                    (Restore, true) => {
                        assert_eq!(code(done), "agents_nothing_to_restore", "{label}");
                    }
                    _ => done.expect(&label),
                }
                if next == Remove {
                    assert!(gone(&case, &agent, &copy), "{label}");
                    assert_eq!(removal(&case, &agent), (state, Removal::None), "{label}");
                    continue;
                }
                if undoes && next != Undo {
                    case.caps.undo(PLUGIN, id()).expect(&label);
                }
                if undoes || next != Restore {
                    assert_eq!(removal(&case, &agent), (State::Discarded, was), "{label}");
                    case.caps.restore(PLUGIN, id()).expect(&label);
                }
                case.caps = case.restarted();
                list(&case);
                assert_eq!(
                    removal(&case, &agent),
                    (State::Stopped, Removal::None),
                    "{label}"
                );
                assert_eq!(shown(&case, &agent), tree, "{label}");
                assert_eq!(read(&copy.join(".git/own")), "mine\n", "{label}");
            }
        }
    }
}

#[test]
fn a_restore_that_is_cut_short_leaves_the_git_folder_it_gave_back() {
    for way in [Way::Remove, Way::Discard] {
        for cut in [true, false] {
            for stop in ["copy removed", "copy begun", "copy made", "restored"] {
                let label = format!("{way:?} cut {cut} {stop}");
                let (mut case, agent, tree, copy) = changed();
                let press = ready(&case, &agent, way);
                own_git(&case, &agent, &copy);
                match cut {
                    true => killed_at("copy goes", press),
                    false => assert!(
                        stuck(&case, Stuck::Admin, Some("copy goes"), press).is_err(),
                        "{label}"
                    ),
                }
                case.caps = case.restarted();
                let id = || agent.id.clone();
                if way == Way::Remove {
                    case.caps.undo(PLUGIN, id()).expect(&label);
                }
                killed_at(stop, || case.caps.restore(PLUGIN, id()));
                for _ in 0..2 {
                    case.caps = case.restarted();
                    list(&case);
                }
                if stop != "restored" {
                    case.caps.restore(PLUGIN, id()).expect(&label);
                }
                assert_eq!(read(&copy.join(".git/own")), "mine\n", "{label}");
                assert_eq!(shown(&case, &agent), tree, "{label}");
            }
        }
    }
}

#[test]
fn a_restore_whose_removal_fails_is_not_gone_on_with_by_itself() {
    let (mut case, agent, tree, copy) = changed();
    let press = ready(&case, &agent, Way::Discard);
    killed_at("copy goes", press);
    case.caps = case.restarted();
    let id = || agent.id.clone();
    let restored = stuck(&case, Stuck::Copy, None, || case.caps.restore(PLUGIN, id()));
    assert!(restored.is_err());
    put(&copy, "late.txt", "the owner's\n");
    case.caps = case.restarted();
    list(&case);
    assert_eq!(read(&copy.join("late.txt")), "the owner's\n");
    case.caps.restore(PLUGIN, id()).expect("restored");
    assert_eq!(shown(&case, &agent), tree);
}

#[test]
fn a_deletion_an_earlier_build_noted_as_begun_waits_for_the_owner() {
    let (mut case, agent, _, copy) = changed();
    let press = ready(&case, &agent, Way::Remove);
    killed_at("copy goes", press);
    let records = case.caps.held().records.folder().to_path_buf();
    let file = records.join(format!("{}.json", agent.id));
    let text = fs::read_to_string(&file).expect("the record");
    let old = text.replace(r#""removal":"going""#, r#""copy_goes":true"#);
    assert_ne!(old, text);
    fs::write(&file, old).expect("written");
    case.caps = case.restarted();
    list(&case);
    assert!(copy.join("added.txt").exists());
    case.caps.remove(PLUGIN, agent.id.clone()).expect("removed");
    assert!(gone(&case, &agent, &copy));
}
