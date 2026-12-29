//! The page's calls that end a project's editor, kept from the host until the owner has said
//! that its unsaved files may go.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use host_client::session::{Lost, Phase};
use serde_json::{Value, json};

use super::keeper::all_saved;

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

/// A call on the owner's sheet that would end an editor, the name the sheet gives its project,
/// and whether the owner's yes to it is being carried out.
struct Note {
    change: Change,
    name: Option<String>,
    approved: bool,
}

/// The project's name on the owner's sheet: the one the host gave, else that of the folder the
/// call is about. Input: the sheet's rows, each a label and a value.
fn named(rows: &Value) -> Option<String> {
    let row = |wanted: &str| {
        let mut rows = rows.as_array()?.iter();
        rows.find(|row| row[0] == wanted)?[1].as_str()
    };
    let folder = || {
        let path = row("Folder").or_else(|| row("From"))?;
        Path::new(path).file_name()?.to_str()
    };
    row("Project").or_else(folder).map(str::to_owned)
}

/// The calls on the owner's sheet that would end an editor, by the sheet's ticket.
#[derive(Default)]
pub(super) struct Held(Mutex<BTreeMap<u64, Note>>);

impl Held {
    fn held(&self) -> MutexGuard<'_, BTreeMap<u64, Note>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes a call the host put on the owner's sheet and forgets the calls no sheet holds any
    /// more, so no more are kept than sheets can be open. Inputs: the capability, its input,
    /// the answer the page is given and whether the call of a ticket still waits.
    pub(super) fn note(
        &self,
        capability: &str,
        input: &Value,
        answer: &Value,
        open: impl Fn(u64) -> bool,
    ) {
        let Some(ticket) = answer["ask"]["ticket"].as_u64() else {
            return;
        };
        let Some(change) = change_of(capability, input) else {
            return;
        };
        let mut held = self.held();
        held.retain(|ticket, _| open(*ticket));
        let note = Note {
            change,
            name: named(&answer["ask"]["rows"]),
            approved: false,
        };
        held.insert(ticket, note);
    }

    /// Carries the owner's answer to the call of a ticket on, and forgets the call once it has
    /// been answered. Inputs: the ticket, whether they approved, what says whether a change
    /// that would end an editor of a project of that name may go on, and what gives the call
    /// its answer. Output: what the call answered, none for a second yes while the first is
    /// still carried out.
    pub(super) async fn settle<May, Settled>(
        &self,
        ticket: u64,
        approve: bool,
        may: impl FnOnce(Change, Option<String>) -> May,
        settle: impl FnOnce(bool) -> Settled,
    ) -> Option<Settled::Output>
    where
        May: Future<Output = bool>,
        Settled: Future,
    {
        let change = match self.held().get_mut(&ticket) {
            Some(note) if approve && note.approved => return None,
            Some(note) if approve => {
                note.approved = true;
                Some((note.change.clone(), note.name.clone()))
            }
            _ => None,
        };
        let approve = match change {
            Some((change, name)) => may(change, name).await,
            None => approve,
        };
        let answer = settle(approve).await;
        self.held().remove(&ticket);
        Some(answer)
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

    fn sheet(ticket: u64) -> Value {
        json!({ "ask": { "ticket": ticket } })
    }

    /// Answers one call's sheet. Output: what would happen to an editor, if the owner is asked
    /// about it, and whether the call was carried out.
    fn answer(held: &Held, ticket: u64, approve: bool, yes: bool) -> (Option<Change>, bool) {
        let mut asked = None;
        let may = |change, _| {
            asked = Some(change);
            std::future::ready(yes)
        };
        let done = held.settle(ticket, approve, may, std::future::ready);
        let done = tauri::async_runtime::block_on(done);
        (asked, done.expect("answered"))
    }

    #[test]
    fn a_call_on_the_owners_sheet_is_known_by_its_ticket_until_it_is_answered() {
        let held = Held::default();
        let note = |ticket, capability: &str, input: &Value| {
            held.note(capability, input, &sheet(ticket), |_| true);
        };
        let save = json!({"project": "p1", "policy": "text"});
        note(1, "project_policy.save", &save);
        note(2, "project_policy.save_full_access", &save);
        for capability in [
            "projects.remove",
            "owner.trash_project",
            "owner.move_project",
            "owner.copy_project",
            "projects.move_project",
        ] {
            note(3, capability, &json!({"project": "p1"}));
            let asked = answer(&held, 3, true, true);
            assert_eq!(asked, (Some(gone("p1")), true), "{capability}");
        }
        note(4, "projects.move_home", &json!({"target": {}}));
        note(5, "projects.rename", &json!({"project": "p1"}));
        held.note("projects.remove", &save, &json!({}), |_| true);
        assert_eq!(answer(&held, 1, true, false), (Some(policy("p1")), false));
        assert_eq!(answer(&held, 1, true, true), (None, true));
        assert_eq!(answer(&held, 2, true, true), (Some(policy("p1")), true));
        assert_eq!(answer(&held, 4, true, true), (Some(Change::Every), true));
        assert_eq!(answer(&held, 5, true, true), (None, true));
    }

    #[test]
    fn the_owner_is_asked_by_the_name_their_sheet_gave_the_project() {
        for (rows, name) in [
            (
                json!([["Project", "Shop"], ["New folder name", "x"]]),
                Some("Shop"),
            ),
            (json!([["Folder", "/Users/a/My shop"]]), Some("My shop")),
            (
                json!([["From", "/Users/a/shop"], ["To", "/Users/a/P/other"]]),
                Some("shop"),
            ),
            (json!([["To", "/Users/a/P/other"]]), None),
            (json!([["Folder", "/"], [1, 2], "Project"]), None),
            (Value::Null, None),
        ] {
            let held = Held::default();
            let answer = json!({ "ask": { "ticket": 1, "rows": rows } });
            held.note(
                "projects.remove",
                &json!({"project": "p1"}),
                &answer,
                |_| true,
            );
            let may = |_, seen: Option<String>| {
                assert_eq!(seen.as_deref(), name, "{rows}");
                std::future::ready(true)
            };
            let done = held.settle(1, true, may, std::future::ready);
            assert_eq!(tauri::async_runtime::block_on(done), Some(true));
        }
    }

    #[test]
    fn calls_that_ended_never_push_out_the_note_of_an_open_one() {
        let held = Held::default();
        let remove = json!({"project": "p1"});
        held.note("projects.remove", &remove, &sheet(1), |_| true);
        for ticket in 2..40 {
            held.note("projects.remove", &remove, &sheet(ticket), |_| true);
            assert_eq!(answer(&held, ticket, false, true), (None, false));
        }
        assert_eq!(held.held().len(), 1);
        for ticket in 40..80 {
            let open = |other| other == 1 || other == ticket;
            held.note("projects.remove", &remove, &sheet(ticket), open);
        }
        assert_eq!(held.held().len(), 2);
        assert_eq!(answer(&held, 1, true, false), (Some(gone("p1")), false));
    }

    #[test]
    fn a_second_yes_is_refused_while_the_first_is_carried_out() {
        for yes in [false, true] {
            let held = Held::default();
            let remove = json!({"project": "p1"});
            held.note("projects.remove", &remove, &sheet(1), |_| true);
            let sent = Mutex::new(Vec::new());
            let send = |approve| {
                sent.lock().unwrap().push(approve);
                std::future::ready(())
            };
            let again = || async {
                let second = held.settle(1, true, |_, _| async { panic!("asked twice") }, send);
                assert_eq!(second.await, None);
            };
            let first = held.settle(
                1,
                true,
                |_, _| async {
                    again().await;
                    yes
                },
                |approve| async move {
                    again().await;
                    send(approve).await;
                },
            );
            tauri::async_runtime::block_on(first).expect("the first answer goes on");
            assert_eq!(*sent.lock().unwrap(), [yes]);
        }
    }

    #[test]
    fn a_no_ends_a_call_even_while_the_owner_is_asked_about_its_editor() {
        let held = Held::default();
        held.note(
            "projects.remove",
            &json!({"project": "p1"}),
            &sheet(1),
            |_| true,
        );
        let declined = || {
            held.settle(
                1,
                false,
                |_, _| async { panic!("asked") },
                std::future::ready,
            )
        };
        let first = held.settle(
            1,
            true,
            |_, _| async {
                assert_eq!(declined().await, Some(false));
                true
            },
            std::future::ready,
        );
        assert_eq!(tauri::async_runtime::block_on(first), Some(true));
    }
}
