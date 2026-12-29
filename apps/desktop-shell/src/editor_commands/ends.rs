//! The page's calls that end a project's editor, kept from the host until the owner has said
//! that its unsaved files may go.

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{Mutex, MutexGuard, PoisonError};

use host_client::session::{Lost, Phase};
use serde_json::{Value, json};

use super::keeper::all_saved;

/// The most calls the owner's sheet may hold at once.
const HELD_MAX: usize = 8;

/// What one call does to the projects' editors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Change {
    /// Saves a project's policy, which ends its editor when it would run under another.
    Policy {
        project: String,
        policy: Option<String>,
    },
    /// Removes or moves a project, whose editor cannot stay.
    Gone { project: String },
    /// Moves every project.
    Every,
}

/// What a plugin's call would do to the editors, none for a call that leaves them alone.
/// Inputs: the capability and its input.
pub(super) fn change_of(capability: &str, input: &Value) -> Option<Change> {
    let project = || input["project"].as_str().map(str::to_owned);
    match capability {
        "project_policy.save" | "project_policy.save_full_access" => Some(Change::Policy {
            project: project()?,
            policy: input["policy"].as_str().map(str::to_owned),
        }),
        "projects.remove" | "projects.move_project" => Some(Change::Gone {
            project: project()?,
        }),
        "owner.trash_project" | "owner.move_project" | "owner.copy_project" => Some(Change::Gone {
            project: project()?,
        }),
        "projects.move_home" | "projects.end_move" => Some(Change::Every),
        _ => None,
    }
}

/// The calls on the owner's sheet that would end an editor, by the sheet's ticket.
#[derive(Default)]
pub(super) struct Held(Mutex<BTreeMap<u64, Change>>);

impl Held {
    fn held(&self) -> MutexGuard<'_, BTreeMap<u64, Change>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes a call the host put on the owner's sheet. Inputs: the capability, its input and
    /// the answer the page is given.
    pub(super) fn note(&self, capability: &str, input: &Value, answer: &Value) {
        let Some(ticket) = answer["ask"]["ticket"].as_u64() else {
            return;
        };
        let Some(change) = change_of(capability, input) else {
            return;
        };
        let mut held = self.held();
        held.insert(ticket, change);
        while held.len() > HELD_MAX {
            held.pop_first();
        }
    }

    /// What the call of a ticket would do, told once.
    pub(super) fn take(&self, ticket: u64) -> Option<Change> {
        self.held().remove(&ticket)
    }
}

/// Whether a change may go to the host. Inputs: the change, the projects with a loaded editor,
/// how to ask the host and the owner's question, which is told whether it is about every
/// editor. Output: true without a question when no editor that would end can hold an unsaved
/// file, else what the owner says.
pub(super) async fn may<F, Fut, Q>(
    change: &Change,
    loaded: &[String],
    ask: F,
    question: impl FnOnce(bool) -> Q,
) -> bool
where
    F: Fn(Phase, Value) -> Fut,
    Fut: Future<Output = Result<Value, Lost>>,
    Q: Future<Output = bool>,
{
    let ends: Vec<String> = match change {
        Change::Every => loaded.to_vec(),
        Change::Policy { project, .. } | Change::Gone { project } => loaded
            .iter()
            .filter(|held| *held == project)
            .cloned()
            .collect(),
    };
    if all_saved(&ask, &ends).await {
        return true;
    }
    if let Change::Policy { project, policy } = change {
        let keeps = json!({ "do": "keeps", "project": project, "policy": policy });
        if ask(Phase::Render, keeps)
            .await
            .is_ok_and(|reply| reply["keeps"] == true)
        {
            return true;
        }
    }
    question(*change == Change::Every).await
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    fn policy(project: &str) -> Change {
        Change::Policy {
            project: project.to_owned(),
            policy: Some("text".to_owned()),
        }
    }

    fn gone(project: &str) -> Change {
        Change::Gone {
            project: project.to_owned(),
        }
    }

    /// Runs one change past editors of `p1` and `p2`. `said` is what the host says of each
    /// project: whether it holds unsaved files, none for no answer. Output: whether it may go,
    /// and each question put to the owner.
    fn run(change: &Change, said: [Option<bool>; 2], keeps: bool, yes: bool) -> (bool, Vec<bool>) {
        let asked = Mutex::new(Vec::new());
        let loaded = ["p1".to_owned(), "p2".to_owned()];
        let host = |_, action: Value| {
            let at = usize::from(action["project"] == "p2");
            let reply = match action["do"].as_str() {
                Some("touch") => {
                    said[at].map(|unsaved| json!({"running": true, "unsaved": unsaved}))
                }
                Some("keeps") => {
                    assert_eq!(action["policy"], "text");
                    Some(json!({ "keeps": keeps }))
                }
                other => panic!("{other:?}"),
            };
            std::future::ready(reply.ok_or(Lost::Refused("lost".to_owned())))
        };
        let may = tauri::async_runtime::block_on(may(change, &loaded, host, |every| {
            asked.lock().unwrap().push(every);
            std::future::ready(yes)
        }));
        (may, asked.into_inner().unwrap())
    }

    const SAVED: [Option<bool>; 2] = [Some(false), Some(false)];
    const UNSAVED: [Option<bool>; 2] = [Some(true), Some(false)];
    const SILENT: [Option<bool>; 2] = [None, Some(false)];

    #[test]
    fn a_change_that_ends_an_editor_with_unsaved_files_asks_first() {
        for said in [UNSAVED, SILENT] {
            for yes in [false, true] {
                assert_eq!(run(&gone("p1"), said, false, yes), (yes, vec![false]));
                assert_eq!(run(&policy("p1"), said, false, yes), (yes, vec![false]));
                assert_eq!(run(&Change::Every, said, false, yes), (yes, vec![true]));
            }
        }
    }

    #[test]
    fn nothing_is_asked_when_no_editor_that_would_end_can_hold_an_unsaved_file() {
        for change in [gone("p1"), policy("p1"), Change::Every] {
            assert_eq!(run(&change, SAVED, false, false), (true, vec![]));
        }
        assert_eq!(run(&gone("p2"), UNSAVED, false, false), (true, vec![]));
        assert_eq!(run(&gone("p9"), UNSAVED, false, false), (true, vec![]));
        assert_eq!(run(&policy("p1"), UNSAVED, true, false), (true, vec![]));
    }

    #[test]
    fn a_call_on_the_owners_sheet_is_known_by_its_ticket_once() {
        let held = Held::default();
        let sheet = |ticket: u64| json!({ "ask": { "ticket": ticket } });
        let save = json!({"project": "p1", "policy": "text"});
        held.note("project_policy.save", &save, &sheet(1));
        held.note("project_policy.save_full_access", &save, &sheet(2));
        for (ticket, capability) in [
            "projects.remove",
            "owner.trash_project",
            "owner.move_project",
            "owner.copy_project",
            "projects.move_project",
        ]
        .into_iter()
        .enumerate()
        {
            let ticket = 3 + ticket as u64;
            held.note(capability, &json!({"project": "p1"}), &sheet(ticket));
            assert_eq!(held.take(ticket), Some(gone("p1")), "{capability}");
        }
        held.note("projects.move_home", &json!({"target": {}}), &sheet(9));
        held.note("projects.rename", &json!({"project": "p1"}), &sheet(10));
        held.note("projects.remove", &json!({"project": "p1"}), &json!({}));
        assert_eq!(held.take(1), Some(policy("p1")));
        assert_eq!(held.take(1), None);
        assert_eq!(held.take(2), Some(policy("p1")));
        assert_eq!(held.take(9), Some(Change::Every));
        assert_eq!(held.take(10), None);
    }
}
