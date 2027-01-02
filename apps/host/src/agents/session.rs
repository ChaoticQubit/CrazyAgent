//! The one terminal session of a project: found again, started by the host itself, and given
//! up while nobody has typed into it.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crazyagent_plugin_harnesses::spec::{catalog, harness as known_harness};
use kernel_processes::exec::Size;
use sdk::Refusal;
use sdk::launch::Role;

use super::records::{Record, State};
use super::starting::{Asked, Born};
use super::terminal::{Answer, SESSION_TASK};
use super::turn::Turn;
use super::{AgentCaps, Driver, Held, LIVE_MAX, Picked, RUNNING_MAX, failed, rejected};
use crate::sdk_exec::PROGRAM_MISSING;
use crate::start_checks::{PROGRAM_REPLACEABLE, PROGRAM_SECOND_NAME};

/// How long an untouched session runs after its terminal was last read.
const UNSEEN_FOR: Duration = Duration::from_secs(15 * 60);

/// Whether the folder a session works in is still there.
pub(super) fn has_folder(record: &Record) -> bool {
    AgentCaps::worktree(record).join(".git").exists()
}

impl AgentCaps {
    /// A project's session to show or start again: a running one first, else the newest one
    /// of the wanted harness that still has its folder.
    fn session_of(
        held: &Held,
        project: &str,
        root: &Path,
        harness: Option<&str>,
    ) -> Option<Record> {
        held.records
            .all()
            .filter(|record| record.project == project && record.root == root)
            .filter(|record| record.is_session())
            .filter(|record| !matches!(record.state, State::Accepted | State::Discarded))
            .filter(|record| {
                let asked = harness.is_none_or(|named| named == record.harness);
                record.state == State::Running || (asked && has_folder(record))
            })
            .max_by_key(|record| {
                (
                    record.state == State::Running,
                    record.started_ms,
                    &record.id,
                )
            })
            .cloned()
    }

    /// The terminal of a project's session: the running one, else the newest stopped one
    /// started again, else a new one. Inputs: the project, the harness the caller wants, or
    /// none for the host's choice, and the size. Output: [`Answer::Running`] for a session
    /// that already ran, [`Answer::Opened`] for one this call started.
    ///
    /// # Errors
    ///
    /// A refusal with a fixed code, with nothing left behind.
    pub(super) fn project_session(
        &self,
        project: String,
        harness: Option<String>,
        size: Size,
    ) -> Result<Answer, Refusal> {
        if let Some(named) = &harness {
            known_harness(named).map_err(rejected)?;
        }
        let root = self.project_root(&project)?;
        let next = {
            let mut held = self.held.look();
            let next = Self::session_of(&held, &project, &root, harness.as_deref());
            if let Some(record) = next.as_ref().filter(|record| self.shows(&held, record)) {
                return self.seen(&mut held, record.id.clone(), size);
            }
            next
        };
        let waiting = match &next {
            Some(record) if record.state == State::Running => None,
            stopped => {
                let again = stopped.as_ref().map(|record| record.id.as_str());
                Some(self.warmed(&project, again))
            }
        };
        let (mut held, root) = self.held_in(&project)?;
        if waiting.as_ref().is_some_and(|waiting| waiting.given_up()) {
            return Err(rejected("agents_not_running"));
        }
        self.reap(&mut held)?;
        let found = Self::session_of(&held, &project, &root, harness.as_deref());
        match found {
            Some(record) if record.state == State::Running => {
                if has_folder(&record) || !held.records.untouched(&record.id) {
                    return self.seen(&mut held, record.id, size);
                }
                self.halt(&mut held, &record.id)?;
            }
            Some(record) => match self.reopen(&mut held, &record.id, size) {
                Ok(()) => return Ok(Answer::Opened(record.id)),
                Err(Refusal::Failed { code })
                    if harness.is_none()
                        && [PROGRAM_MISSING, PROGRAM_REPLACEABLE, PROGRAM_SECOND_NAME]
                            .contains(&code.as_str()) => {}
                Err(refusal) => return Err(refusal),
            },
            None => {}
        }
        let picked = self.session_account(&mut held, &project, harness)?;
        let account = picked.1.id;
        self.start_in_own_copy(&mut held, project, root, picked, size)
            .inspect_err(|_| self.accounts.release(account))
    }

    /// The terminal of an agent that runs on one. Starts nothing. Inputs: the agent, the
    /// project it must belong to and the size. Output: [`Answer::Running`].
    ///
    /// # Errors
    ///
    /// `agents_unknown`, `agents_not_running`, or `terminal_unknown` for a run with no
    /// terminal.
    pub(super) fn attach(&self, id: String, project: &str, size: Size) -> Result<Answer, Refusal> {
        let mut held = self.held.look_settled(|held| self.reap(held))?;
        let record = Self::record(&held, &id)?;
        if record.project != project {
            return Err(rejected("agents_unknown"));
        }
        if record.state != State::Running {
            return Err(rejected("agents_not_running"));
        }
        self.seen(&mut held, id, size)
    }

    /// Whether a session's terminal can be shown at once, with nothing to settle before it.
    fn shows(&self, held: &Held, record: &Record) -> bool {
        let live = held.live.get(&record.id);
        record.state == State::Running
            && has_folder(record)
            && live.is_some_and(|live| {
                let read = self.runs.read(live.leaves.owner, live.run, live.read_to);
                matches!(live.driver, Driver::Terminal) && read.is_ok_and(|read| !read.ended)
            })
    }

    /// Takes a running terminal as looked at and gives it the looker's size.
    fn seen(&self, held: &mut Held, id: String, size: Size) -> Result<Answer, Refusal> {
        let live = held
            .live
            .get_mut(&id)
            .filter(|live| matches!(live.driver, Driver::Terminal))
            .ok_or_else(|| rejected("terminal_unknown"))?;
        live.read_at = Instant::now();
        self.runs
            .resize(live.leaves.owner, live.run, size.rows, size.cols)
            .map_err(rejected)?;
        Ok(Answer::Running(id))
    }

    /// The harness of a new session and an account for it: the one named, else that of the
    /// project's newest agent, of the newest agent anywhere, or the first in the catalog,
    /// whichever is installed and has an account ready.
    fn session_account(
        &self,
        held: &mut Turn<'_>,
        project: &str,
        named: Option<String>,
    ) -> Result<(String, Picked), Refusal> {
        let newest = |here: bool| {
            held.records
                .all()
                .filter(|record| !here || record.project == project)
                .max_by_key(|record| (record.started_ms, &record.id))
                .map(|record| record.harness.clone())
        };
        let wanted: Vec<String> = match named {
            Some(named) => vec![named],
            None => newest(true)
                .into_iter()
                .chain(newest(false))
                .chain(catalog().iter().map(|harness| harness.id.to_owned()))
                .collect(),
        };
        let mut refused = None;
        for id in wanted {
            let Ok(spec) = known_harness(&id) else {
                continue;
            };
            match self.harness_file(spec) {
                Ok(_) => {}
                Err(code @ (PROGRAM_REPLACEABLE | PROGRAM_SECOND_NAME)) => {
                    refused.get_or_insert(code);
                    continue;
                }
                Err(_) => continue,
            }
            match held.apart(|| self.accounts.pick(&id, project, SESSION_TASK)) {
                Ok(picked) => return Ok((id, picked)),
                Err(code) => {
                    refused.get_or_insert(code);
                }
            }
        }
        Err(failed(refused.unwrap_or(PROGRAM_MISSING)))
    }

    /// Starts a project's new session, untouched. This is the one place that says where a
    /// session the host starts works: a copy of the project of its own.
    fn start_in_own_copy(
        &self,
        held: &mut Turn<'_>,
        project: String,
        root: PathBuf,
        (harness, picked): (String, Picked),
        size: Size,
    ) -> Result<Answer, Refusal> {
        let asked = Asked {
            born: Born::now(),
            project,
            root,
            harness,
            task: SESSION_TASK.to_owned(),
            role: Role::Agent,
            session: true,
        };
        let agent = self.started(held, asked, &picked, Some(size))?;
        held.records
            .set_untouched(&agent.id, true)
            .map_err(|_| failed("agents_record_write_failed"))?;
        Ok(Answer::Opened(agent.id))
    }

    /// Ends the untouched session seen longest ago when every place is taken.
    pub(super) fn make_room(&self, held: &mut super::turn::Turn<'_>) -> Result<(), Refusal> {
        let taken = held.live.values().filter(|live| live.account.is_some());
        if taken.count() < RUNNING_MAX {
            return Ok(());
        }
        let oldest = held
            .live
            .iter()
            .filter(|(id, live)| live.account.is_some() && held.records.untouched(id))
            .min_by_key(|(_, live)| live.read_at)
            .map(|(id, _)| id.clone());
        match oldest {
            Some(id) => self.halt_untouched(held, &id),
            None => Ok(()),
        }
    }

    /// Lets go of what the agents that ended longest ago printed once [`LIVE_MAX`] are kept. Each is
    /// still read, accepted and discarded as after a host start.
    pub(super) fn make_place(&self, held: &mut super::turn::Turn<'_>) {
        while held.live.len() >= LIVE_MAX {
            let ended = held
                .live
                .iter()
                .filter(|(id, live)| live.account.is_none() && held.deciding.as_ref() != Some(*id))
                .min_by_key(|(_, live)| live.leaves.owner.0)
                .map(|(id, _)| id.clone());
            let Some(id) = ended else {
                return;
            };
            if let Err(refusal) = self.halt_for(held, &id, None) {
                eprintln!("agents_ended_let_go id={id} {refusal:?}");
            }
        }
    }

    /// Ends every untouched session whose terminal nothing has read for [`UNSEEN_FOR`].
    /// Input: the time now.
    pub(super) fn end_unseen(
        &self,
        held: &mut super::turn::Turn<'_>,
        now: Instant,
    ) -> Result<(), Refusal> {
        let unseen: Vec<String> = held
            .live
            .iter()
            .filter(|(id, live)| live.account.is_some() && held.records.untouched(id))
            .filter(|(_, live)| now.saturating_duration_since(live.read_at) >= UNSEEN_FOR)
            .map(|(id, _)| id.clone())
            .collect();
        unseen
            .iter()
            .try_for_each(|id| self.halt_untouched(held, id))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::thread;
    use std::time::Instant;

    use sdk::generated::agents::Provide;

    use super::*;
    use crate::agents::land::removal::tests::{in_the_midst, killed_at};
    use crate::agents::records::State;
    use crate::agents::terminal::Action;
    use crate::agents::tests::{Case, PLUGIN};
    use crate::layout::LayoutScope;
    use crate::poll_support::poll_until;

    /// A harness that waits to be typed to.
    const WAITS: &str = "#!/bin/sh\necho ready\nwhile read -r line; do echo got; done\n";

    fn case() -> Case {
        let case = Case::new();
        case.fake("codex", WAITS);
        case
    }

    fn open(caps: &AgentCaps, harness: Option<&str>) -> Result<Answer, Refusal> {
        caps.terminal(Action::Project {
            project: "p1".into(),
            harness: harness.map(str::to_owned),
            rows: 24,
            cols: 80,
        })
    }

    fn id_of(answer: Result<Answer, Refusal>) -> String {
        match answer.expect("answered") {
            Answer::Opened(id) | Answer::Running(id) => id,
            other => panic!("{other:?}"),
        }
    }

    fn attach(case: &Case, id: &str) -> Result<Answer, Refusal> {
        case.caps.terminal(Action::Attach {
            id: id.to_owned(),
            project: "p1".to_owned(),
            rows: 24,
            cols: 80,
        })
    }

    fn code(result: Result<Answer, Refusal>) -> String {
        match result {
            Err(Refusal::Rejected { code } | Refusal::Failed { code }) => code,
            other => panic!("not refused: {other:?}"),
        }
    }

    fn record(case: &Case, id: &str) -> Record {
        AgentCaps::record(&case.caps.held(), id).expect("a record")
    }

    fn untouched(case: &Case, id: &str) -> bool {
        case.caps.held().records.untouched(id)
    }

    fn typed(case: &Case, id: &str) {
        let answer = case.caps.terminal(Action::Input {
            id: id.to_owned(),
            data_hex: "0d".into(),
        });
        assert_eq!(answer.expect("typed"), Answer::Done);
    }

    fn full_of_real_agents(case: &Case, count: usize) -> Vec<Result<String, Refusal>> {
        (0..count)
            .map(|_| case.start().map(|agent| agent.id))
            .collect()
    }

    #[test]
    fn two_opens_at_once_give_one_id_and_one_worktree() {
        let case = case();
        let caps = &case.caps;
        let layout = &case.caps.layout;
        let (first, second) = thread::scope(|scope| {
            let one = || {
                let _scope = LayoutScope::enter(layout);
                open(caps, None)
            };
            let first = scope.spawn(one);
            let second = scope.spawn(one);
            (first.join().expect("first"), second.join().expect("second"))
        });
        let answers = [first.expect("opened"), second.expect("opened")];
        let opened = answers.iter().filter(|a| matches!(a, Answer::Opened(_)));
        assert_eq!(opened.count(), 1, "{answers:?}");
        let [first, second] = answers.map(|answer| id_of(Ok(answer)));
        assert_eq!(first, second);
        let copies = fs::read_dir(case.project.join(".crazyagent/worktrees")).expect("copies");
        assert_eq!(copies.count(), 1);
        assert_eq!(case.caps.held().records.all().count(), 1);
    }

    #[test]
    fn attach_on_an_agent_that_has_no_running_terminal_starts_nothing() {
        let case = case();
        let id = id_of(open(&case.caps, None));
        assert_eq!(
            attach(&case, &id).expect("seen"),
            Answer::Running(id.clone())
        );
        case.caps.stop(PLUGIN, id.clone()).expect("stopped");
        assert_eq!(code(attach(&case, &id)), "agents_not_running");
        assert!(case.caps.held().live.is_empty());
        assert_eq!(record(&case, &id).state, State::Stopped);
        let headless = case.start().expect("started").id;
        assert_eq!(code(attach(&case, &headless)), "terminal_unknown");
        assert_eq!(code(attach(&case, "ag-none")), "agents_unknown");
        let foreign = case.caps.terminal(Action::Attach {
            id: id.clone(),
            project: "p2".to_owned(),
            rows: 24,
            cols: 80,
        });
        assert_eq!(code(foreign), "agents_unknown");
    }

    #[test]
    fn an_agent_whose_copy_is_gone_is_said_and_starts_nothing() {
        let case = case();
        let id = id_of(open(&case.caps, None));
        case.caps.stop(PLUGIN, id.clone()).expect("stopped");
        let copy = AgentCaps::worktree(&record(&case, &id));
        std::fs::remove_dir_all(copy).expect("removed");
        let again = case.caps.terminal(Action::Agent {
            id,
            rows: 24,
            cols: 80,
        });
        assert_eq!(code(again), "agents_copy_missing");
        assert!(case.caps.held().live.is_empty());
    }

    #[test]
    fn an_untouched_session_gives_its_place_to_a_real_agent() {
        let case = case();
        let id = id_of(open(&case.caps, None));
        let reply = case.caps.terminal(Action::Reply {
            id: id.clone(),
            data_hex: "1b5b303b3052".into(),
        });
        assert_eq!(reply.expect("replied"), Answer::Done);
        assert!(
            untouched(&case, &id),
            "a terminal's own answer is no typing"
        );
        let started = full_of_real_agents(&case, RUNNING_MAX);
        assert!(started.iter().all(Result::is_ok), "{started:?}");
        assert_eq!(record(&case, &id).state, State::Stopped);
        case.caps.close(true).expect("closed");
    }

    #[test]
    fn a_session_typed_in_keeps_its_place() {
        let case = case();
        let id = id_of(open(&case.caps, None));
        typed(&case, &id);
        assert!(!untouched(&case, &id));
        let started = full_of_real_agents(&case, RUNNING_MAX);
        assert!(started.last().expect("the last").is_err(), "{started:?}");
        assert_eq!(record(&case, &id).state, State::Running);
        case.caps.close(true).expect("closed");
    }

    #[test]
    fn a_session_typed_in_is_counted_in_the_places_and_not_as_an_agent() {
        let case = case();
        let id = id_of(open(&case.caps, None));
        let held = |case: &Case| {
            let counts = case.caps.counts(PLUGIN).expect("counts");
            let places = counts.places.iter().map(|each| each.running).sum::<u32>();
            (counts.items.len(), places as usize)
        };
        assert_eq!(held(&case), (0, 0), "an untouched one gives its place up");
        typed(&case, &id);
        assert_eq!(held(&case), (0, 1));
        let started = full_of_real_agents(&case, RUNNING_MAX - 1);
        assert!(started.iter().all(Result::is_ok), "{started:?}");
        assert_eq!(held(&case).1, RUNNING_MAX);
        assert!(case.start().is_err(), "the limit counts the same places");
        case.caps.close(true).expect("closed");
    }

    #[test]
    fn a_session_is_no_agent_and_is_running_work_once_typed_in() {
        let case = case();
        let id = id_of(open(&case.caps, None));
        assert_eq!(case.caps.counts(PLUGIN).expect("counts").items, []);
        assert_eq!(case.caps.running().expect("running"), 0);
        let turned = case.caps.terminal(Action::Input {
            id: id.clone(),
            data_hex: "1b5b3c36343b313b314d".into(),
        });
        assert_eq!(turned.expect("scrolled"), Answer::Done);
        assert_eq!(case.caps.running().expect("running"), 0);
        typed(&case, &id);
        assert_eq!(case.caps.counts(PLUGIN).expect("counts").items, []);
        assert_eq!(case.caps.running().expect("running"), 1);
        assert!(case.caps.close(false).is_err());
        case.start().expect("an agent starts");
        let counts = case.caps.counts(PLUGIN).expect("counts").items;
        assert_eq!(
            counts.iter().map(|each| each.running).collect::<Vec<_>>(),
            [1]
        );
        assert_eq!(case.caps.running().expect("both"), 2);
        case.caps.close(true).expect("closed");
    }

    #[test]
    fn a_stop_of_the_host_needs_no_word_for_an_untouched_session() {
        let case = case();
        let id = id_of(open(&case.caps, None));
        case.caps.close(false).expect("closed");
        assert_eq!(record(&case, &id).state, State::Stopped);
    }

    #[test]
    fn only_an_untouched_session_ends_after_the_time_out_of_sight() {
        let case = case();
        let kept = id_of(open(&case.caps, None));
        typed(&case, &kept);
        let idle = id_of(open(&case.caps, Some("codex")));
        assert_eq!(
            idle, kept,
            "a running session is answered whatever is named"
        );
        case.caps.stop(PLUGIN, kept.clone()).expect("stopped");
        let idle = id_of(open(&case.caps, Some("codex")));
        assert_ne!(idle, kept);
        let soon = Instant::now() + UNSEEN_FOR / 2;
        case.caps
            .end_unseen(&mut case.caps.held(), soon)
            .expect("looked");
        assert_eq!(record(&case, &idle).state, State::Running);
        let typed_in = id_of(open(&case.caps, Some("codex")));
        assert_eq!(typed_in, idle);
        let late = Instant::now() + UNSEEN_FOR;
        case.caps
            .end_unseen(&mut case.caps.held(), late)
            .expect("ended");
        assert_eq!(record(&case, &idle).state, State::Stopped);
        let again = id_of(open(&case.caps, None));
        assert_eq!(again, idle);
        typed(&case, &again);
        let late = Instant::now() + UNSEEN_FOR;
        case.caps
            .end_unseen(&mut case.caps.held(), late)
            .expect("kept");
        assert_eq!(record(&case, &again).state, State::Running);
    }

    #[test]
    fn a_session_that_ends_takes_nothing_typed_and_the_list_goes_on() {
        let case = case();
        let id = id_of(open(&case.caps, None));
        let look = || {
            let agents = case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
            assert_eq!(agents.items[0].state, "running");
            for press in [
                Action::Input {
                    id: id.clone(),
                    data_hex: "0d".into(),
                },
                Action::Read {
                    id: id.clone(),
                    from: 0,
                },
            ] {
                assert_eq!(code(case.caps.terminal(press)), "terminal_unknown");
            }
        };
        let close = || case.caps.terminal(Action::Close { id: id.clone() });
        let open_again = || open(&case.caps, None);
        let (closed, again) = in_the_midst(&case, "run ends", close, look, open_again);
        assert_eq!(closed.expect("closed"), Answer::Done);
        assert_eq!(id_of(again), id, "it waited for the end");
        assert_eq!(record(&case, &id).state, State::Running);
    }

    #[test]
    fn a_session_whose_host_stops_while_it_ends_can_be_opened_again() {
        let mut case = case();
        let id = id_of(open(&case.caps, None));
        killed_at("run ends", || case.caps.stop(PLUGIN, id.clone()));
        case.caps = case.restarted();
        assert_eq!(record(&case, &id).state, State::Stopped);
        assert_eq!(id_of(open(&case.caps, None)), id);
    }

    #[test]
    fn a_restarted_host_opens_the_same_session_and_keeps_what_was_typed_in_it() {
        for touch in [false, true] {
            let case = case();
            let id = id_of(open(&case.caps, None));
            if touch {
                typed(&case, &id);
            }
            let restarted = case.restarted();
            let answer = open(&restarted, None);
            assert_eq!(answer.expect("opened"), Answer::Opened(id.clone()));
            assert_eq!(restarted.held().records.untouched(&id), !touch);
            restarted.close(true).expect("closed");
            case.caps.close(true).expect("closed");
        }
    }

    #[test]
    fn a_session_that_ended_by_itself_opens_again() {
        for exit in [0, 3] {
            let case = case();
            case.fake("claude", &format!("#!/bin/sh\nread -r line\nexit {exit}\n"));
            let id = id_of(open(&case.caps, None));
            typed(&case, &id);
            let ended = poll_until(Instant::now() + Duration::from_secs(60), || {
                let mut held = case.caps.held();
                case.caps.reap(&mut held).expect("reaped");
                AgentCaps::record(&held, &id).expect("a record").state != State::Running
            });
            assert!(ended);
            case.fake("claude", WAITS);
            let answer = open(&case.caps, None);
            assert_eq!(answer.expect("opened"), Answer::Opened(id.clone()));
            case.caps.close(true).expect("closed");
        }
    }

    /// Removes a copy whose session still runs, again while that session writes into it.
    /// Input: the copy.
    fn removed_while_running(copy: &std::path::Path) {
        let gone = poll_until(Instant::now() + Duration::from_secs(10), || {
            fs::remove_dir_all(copy).is_ok() || !copy.exists()
        });
        assert!(gone, "the copy is removed while its session runs");
    }

    #[test]
    fn a_session_whose_copy_was_removed_gives_way_to_a_new_one() {
        let case = case();
        let first = id_of(open(&case.caps, None));
        typed(&case, &first);
        case.caps.stop(PLUGIN, first.clone()).expect("stopped");
        let copies = case.project.join(".crazyagent/worktrees");
        fs::remove_dir_all(copies.join(&first)).expect("removed by hand");
        let second = id_of(open(&case.caps, None));
        assert_ne!(second, first);
        assert!(copies.join(&second).is_dir());
        removed_while_running(&copies.join(&second));
        let third = id_of(open(&case.caps, None));
        assert_ne!(third, second);
        assert_eq!(record(&case, &second).state, State::Stopped);
        typed(&case, &third);
        removed_while_running(&copies.join(&third));
        assert_eq!(id_of(open(&case.caps, None)), third);
        case.caps.close(true).expect("closed");
    }

    #[test]
    fn naming_a_harness_again_opens_the_session_it_already_has() {
        let case = case();
        let mut opened = Vec::new();
        for harness in ["claude-code", "codex", "claude-code", "codex"] {
            let id = id_of(open(&case.caps, Some(harness)));
            case.caps.stop(PLUGIN, id.clone()).expect("stopped");
            opened.push(id);
        }
        assert_ne!(opened[0], opened[1]);
        assert_eq!(opened[2..], opened[..2]);
        assert_eq!(case.caps.held().records.all().count(), 2);
    }

    #[test]
    fn a_harness_someone_else_could_replace_gives_another_or_its_own_refusal() {
        use std::os::unix::fs::PermissionsExt as _;
        let case = case();
        let bin = case.project.with_file_name("home").join(".local/bin");
        let open_to_all = |name: &str| {
            let mode = fs::Permissions::from_mode(0o777);
            fs::set_permissions(bin.join(name), mode).expect("the mode");
        };
        open_to_all("claude");
        let named = open(&case.caps, Some("claude-code"));
        assert_eq!(code(named), "exec_program_replaceable");
        let second = id_of(open(&case.caps, None));
        assert_eq!(record(&case, &second).harness, "codex");
        case.caps.stop(PLUGIN, second).expect("stopped");
        open_to_all("codex");
        assert_eq!(code(open(&case.caps, None)), "exec_program_replaceable");
        assert!(case.caps.held().live.is_empty());
    }

    #[test]
    fn an_uninstalled_harness_gives_another_or_a_refusal() {
        let case = case();
        let bin = case.project.with_file_name("home").join(".local/bin");
        let first = id_of(open(&case.caps, Some("claude-code")));
        case.caps.stop(PLUGIN, first.clone()).expect("stopped");
        fs::remove_file(bin.join("claude")).expect("uninstalled");
        let named = open(&case.caps, Some("claude-code"));
        assert_eq!(code(named), "exec_program_missing");
        let second = id_of(open(&case.caps, None));
        assert_eq!(record(&case, &second).harness, "codex");
        case.caps.stop(PLUGIN, second).expect("stopped");
        fs::remove_file(bin.join("codex")).expect("uninstalled");
        assert_eq!(code(open(&case.caps, None)), "exec_program_missing");
        assert_eq!(case.caps.held().records.all().count(), 2);
        assert!(case.caps.held().live.is_empty());
        assert_eq!(code(open(&case.caps, Some("other"))), "harness_unknown");
    }
}
