//! The code graph of a project: built by the app's own graphify from the committed files of
//! the branch agents start from, kept in the host's folder and copied into new worktrees.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use kernel_sandbox::python_tool::PythonTool;
use kernel_storage::folder::{Below, Mark, Stood};
use landing::Verb;
use sdk::Refusal;
use sdk::generated::agents::{Graph, GraphState};

use super::land::steps::at;
use super::records::{Record, Records};
use super::turn::Turn;
use super::{AgentCaps, failed, now_ms, rejected};
use crate::layout::remove_folder;
use crate::sdk_install::uv_tool;
use crate::serving::Serving;
use build::{Build, Limits};
use store::{Basis, Ended, Store};

#[cfg(all(test, target_os = "macos"))]
mod agent_tests;
mod build;
#[cfg(all(test, target_os = "macos"))]
mod copies_tests;
#[cfg(all(test, target_os = "macos"))]
mod hidden_tests;
#[cfg(all(test, target_os = "macos"))]
mod removal_tests;
mod store;
#[cfg(all(test, target_os = "macos"))]
mod tests;

/// The tool that builds a graph, by its id in the app's setup.
const TOOL: &str = "graphify";

/// The folder a graph is in, in a build and in a worktree, as the tool names it.
pub(super) const FOLDER: &str = "graphify-out";

/// The graph itself, without which there is none.
const GRAPH: &str = "graph.json";

/// The files of [`FOLDER`] that are kept, the graph first.
const FILES: [&str; 2] = [GRAPH, "GRAPH_REPORT.md"];

/// The most bytes of one kept file.
const FILE_BYTES_MAX: u64 = 256 << 20;

/// How long the builder rests between two looks at the projects.
const EVERY: Duration = Duration::from_secs(10);

/// How long a project waits after a build that could not even start.
const RETRY_AFTER: Duration = Duration::from_secs(15 * 60);

/// How long a project without a commit is left alone.
const NO_COMMIT_REST: Duration = Duration::from_secs(60);

/// How many times as long as its last build a project rests before the next one, so a project
/// that changes all the time does not keep the computer busy.
const REST: u32 = 4;

/// The failure of a graph that was built and could not be written into the host's folder.
const UNKEPT: &str = "graph_not_kept";

/// Why a project has no graph yet: it has no commit to build one from.
const NO_COMMIT: &str = "graph_no_commit";

/// Why a project's kept graph is not used: the hidden folders changed since it was built.
const HIDDEN_CHANGED: &str = "graph_hidden_changed";

/// What an agent's graph note says while its copy is being made; no digest reads so.
const PLACING: &str = "placing";

/// How long git may take to say which files of an agent's graph folder it tracks. The lock of
/// all agents is held meanwhile.
const TRACKED_WITHIN: Duration = Duration::from_secs(10);

/// The point between the look at an agent's graph folder and the removal of what is in it.
const LOOKED: &str = "graph looked at";

/// The branch agents start from as the last look found it.
struct Looked {
    choice: Option<String>,
    branch: String,
    marks: Marks,
    tip: String,
}

/// What the builder knows between its looks.
#[derive(Default)]
struct Known {
    looked: HashMap<String, Looked>,
    /// When each project may be built again.
    rests: HashMap<String, Instant>,
    /// Why each project could not be built, until a build is tried again.
    kept_from: HashMap<String, &'static str>,
    building: Option<String>,
}

/// The state of the graphs a page is told of, and a count of its changes.
#[derive(Default)]
pub(super) struct Graphs {
    known: Mutex<Known>,
    changes: AtomicU64,
}

impl Graphs {
    fn known(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How often the state of any graph has changed since the host started.
    pub(super) fn changes(&self) -> u64 {
        self.changes.load(Ordering::Acquire)
    }

    /// Counts a change to the state of a graph.
    pub(super) fn changed(&self) {
        self.changes.fetch_add(1, Ordering::AcqRel);
    }

    fn keep_from(&self, project: &str, why: Option<&'static str>) {
        let mut known = self.known();
        let before = known.kept_from.get(project).copied();
        match why {
            Some(why) => known.kept_from.insert(project.to_owned(), why),
            None => known.kept_from.remove(project),
        };
        drop(known);
        if before != why {
            self.changed();
        }
    }
}

/// The mark of each file that names a branch's commit, none for one that is not there.
type Marks = [Option<Mark>; 4];

/// The marks of the files that name a branch's commit. Inputs: the project and the branch,
/// empty for a HEAD on none. Output: them, or none when one of the files cannot be looked at, so
/// that no branch reads as unchanged for it.
fn marks(root: &Path, branch: &str) -> Option<Marks> {
    let git = Below::open(&root.join(".git")).ok()?;
    let own = (!branch.is_empty()).then(|| format!("refs/heads/{branch}"));
    let usual = ["HEAD", "packed-refs", "reftable/tables.list"];
    let mut marks = Marks::default();
    for (mark, name) in marks
        .iter_mut()
        .zip(usual.into_iter().chain(own.as_deref()))
    {
        *mark = match git.stood(name.as_bytes()).ok()? {
            Stood::Thing(found) => Some(found),
            Stood::Nothing | Stood::Folder(_) => None,
        };
    }
    Some(marks)
}

impl AgentCaps {
    /// The app's own graphify, or none while it is not installed or where no graph is built.
    pub(super) fn graph_tool(&self) -> Option<PythonTool> {
        cfg!(target_os = "macos")
            .then(|| uv_tool::installed(&self.layout.setup(), TOOL))
            .flatten()
    }

    /// The graphify an agent of a project may run. Output: none while there is none or the
    /// project's graph is off.
    pub(super) fn graph_tool_for(&self, project: &str) -> Option<PythonTool> {
        Store::of(self.layout.state_root(), project).filter(Store::is_on)?;
        self.graph_tool()
    }

    /// The commit new agents of a project start from, asked of git only when a file that
    /// names it has changed. Output: it, or none for a project without one.
    fn graph_tip(&self, project: &str, root: &Path) -> Option<String> {
        let choice = Self::landing_of(&self.held(), project).ok()?.branch;
        if let Some(looked) = self.graphs.known().looked.get(project)
            && looked.choice == choice
            && marks(root, &looked.branch) == Some(looked.marks)
        {
            return Some(looked.tip.clone());
        }
        if !fs::symlink_metadata(root.join(".git")).is_ok_and(|found| found.is_dir()) {
            return None;
        }
        let git = self.git(root);
        let branch = match &choice {
            Some(branch) => branch.clone(),
            None => git.current_branch().unwrap_or_default(),
        };
        let marks = marks(root, &branch);
        let tip = match &choice {
            Some(branch) => git.id(&Verb::BranchCommit {
                branch: branch.clone(),
            }),
            None => git.id(&Verb::Head),
        }
        .ok()?;
        if let Some(marks) = marks {
            let looked = Looked {
                choice,
                branch,
                marks,
                tip: tip.clone(),
            };
            self.graphs
                .known()
                .looked
                .insert(project.to_owned(), looked);
        }
        Some(tip)
    }

    /// Builds the graph of each project whose graph is missing or was built from something
    /// else than it is now, one after the other. Input: whether the host is stopping.
    pub(super) fn refresh_graphs(&self, stopping: &dyn Fn() -> bool) {
        let Some(projects) = self.projects.all() else {
            return;
        };
        self.forget_graphs(&projects);
        let Some(tool) = self.graph_tool() else {
            return;
        };
        for project in &projects {
            if stopping() {
                return;
            }
            let rests = self.graphs.known().rests.get(project).copied();
            if rests.is_some_and(|until| Instant::now() < until) {
                continue;
            }
            self.refresh_graph(project, &tool, stopping);
        }
    }

    fn refresh_graph(&self, project: &str, tool: &PythonTool, stopping: &dyn Fn() -> bool) {
        let state = self.layout.state_root();
        let Some(store) = Store::of(state, project).filter(Store::is_on) else {
            return;
        };
        let (Ok(root), Ok(paths)) = (
            self.project_root(project),
            self.projects.launch_paths(project),
        ) else {
            return;
        };
        let Some(tip) = self.graph_tip(project, &root) else {
            let again = Instant::now() + NO_COMMIT_REST;
            self.graphs.known().rests.insert(project.to_owned(), again);
            return self.graphs.keep_from(project, Some(NO_COMMIT));
        };
        let basis = Basis {
            tip,
            hidden: store::digest(paths.hidden_folders()),
            tool: tool.program().display().to_string(),
        };
        let known = |ended: Option<Ended>| ended.is_some_and(|ended| ended.basis == basis);
        if known(store.built()) && store.forget_failure() {
            self.graphs.changed();
        }
        if known(store.built()) || known(store.failed()) {
            return self.graphs.keep_from(project, None);
        }
        self.graphs.known().building = Some(project.to_owned());
        self.graphs.changed();
        let since = Instant::now();
        let given_up = || stopping() || !store.is_on();
        let built = Build {
            layout: &self.layout,
            exec: &self.exec,
            root: &root,
            tip: &basis.tip,
            hidden: paths.hidden_folders(),
            tool,
            limits: Limits::USUAL,
            stopping: &given_up,
        }
        .run();
        let mut ended = Ended {
            basis,
            at_ms: now_ms(),
            code: None,
        };
        let kept = built.and_then(|built| match store.keep(&built.folder(), &ended) {
            Ok(true) => Ok(()),
            Ok(false) => Err(build::FAILED),
            Err(error) => {
                eprintln!("graph_not_kept kind={:?}", error.kind());
                Err(UNKEPT)
            }
        });
        let mut rest = since.elapsed().saturating_mul(REST);
        let mut why = None;
        if let Err(code) = kept {
            eprintln!("graph_not_built code={code}");
            if code == build::STOPPED {
                rest = Duration::ZERO;
            } else if build::OF_THE_PROJECT.contains(&code) {
                ended.code = Some(code.to_owned());
                if store.note_failure(&ended).is_err() {
                    (rest, why) = (RETRY_AFTER, Some(code));
                }
            } else {
                (rest, why) = (RETRY_AFTER, Some(code));
            }
        }
        if !store.is_on() {
            let _ = store.turn(false);
        }
        let mut known = self.graphs.known();
        known.building = None;
        known
            .rests
            .insert(project.to_owned(), Instant::now() + rest);
        drop(known);
        self.graphs.keep_from(project, why);
        self.graphs.changed();
    }

    /// Whether a project has a graph, from when, and why not when it has none. Input: the
    /// project's id. Output: the state, with the time and commit of the kept graph when
    /// agents get it, which is not while it was built for other hidden folders.
    pub(super) fn graph_status(&self, project: &str) -> Result<Graph, Refusal> {
        self.project_root(project)?;
        let store = Store::of(self.layout.state_root(), project)
            .ok_or_else(|| rejected("agents_project_unknown"))?;
        let (built, failed) = (store.built(), store.failed());
        let (building, why) = {
            let known = self.graphs.known();
            let why = known.kept_from.get(project).copied().map(str::to_owned);
            (known.building.as_deref() == Some(project), why)
        };
        let newer = failed.filter(|failed| {
            built
                .as_ref()
                .is_none_or(|built| built.at_ms <= failed.at_ms)
        });
        let reason = why.or(newer.and_then(|failed| failed.code));
        let current = self.projects.launch_paths(project);
        let stale = built.as_ref().is_some_and(|built| {
            current
                .as_ref()
                .is_ok_and(|paths| built.basis.hidden != store::digest(paths.hidden_folders()))
        });
        let built = built.filter(|_| !stale);
        let state = if !store.is_on() {
            GraphState::Off
        } else if !cfg!(target_os = "macos") {
            GraphState::Unsupported
        } else if self.graph_tool().is_none() {
            GraphState::NotInstalled
        } else if building {
            GraphState::Building
        } else if reason.is_some() {
            GraphState::Failed
        } else if built.is_some() {
            GraphState::Ready
        } else {
            GraphState::Waiting
        };
        let reason = match state {
            GraphState::Failed => reason,
            GraphState::Waiting | GraphState::Building => stale.then(|| HIDDEN_CHANGED.to_owned()),
            _ => None,
        };
        Ok(Graph {
            reason,
            built_ms: built.as_ref().map(|built| built.at_ms),
            commit: built.map(|built| built.basis.tip),
            state,
        })
    }

    /// Turns a project's graph on or off. Off ends a build, removes the kept graph and gives
    /// new runs neither a copy nor the tool. Inputs: the project's id and the choice.
    pub(super) fn turn_graph(&self, project: &str, on: bool) -> Result<(), Refusal> {
        self.project_root(project)?;
        Store::of(self.layout.state_root(), project)
            .ok_or_else(|| rejected("agents_project_unknown"))?
            .turn(on)
            .map_err(|_| failed("agents_graph_write_failed"))?;
        let mut known = self.graphs.known();
        known.rests.remove(project);
        known.kept_from.remove(project);
        drop(known);
        self.graphs.changed();
        Ok(())
    }

    /// Removes the kept graph of every project the host no longer has. A folder with none of the
    /// files of a graph stays. Input: the projects it has.
    fn forget_graphs(&self, projects: &[String]) {
        let gone = |project: &String| !projects.contains(project);
        let mut known = self.graphs.known();
        known.looked.retain(|project, _| !gone(project));
        known.rests.retain(|project, _| !gone(project));
        known.kept_from.retain(|project, _| !gone(project));
        drop(known);
        let folder = self.layout.state_root().join(store::GRAPHS);
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let project = entry.file_name().to_string_lossy().into_owned();
            let store = Store::of(self.layout.state_root(), &project);
            if !store.is_some_and(|store| store.is_made()) {
                continue;
            }
            let still_gone = || {
                self.projects
                    .all()
                    .is_some_and(|now| !now.contains(&project))
            };
            if gone(&project) && still_gone() {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }

    /// Has a new agent owed a copy of its project's graph, and keeps that folder out of its
    /// changes before the agent's own git folder is made. Inputs: the records and the
    /// agent's record.
    pub(super) fn owe_graph(&self, records: &Records, record: &Record) {
        let on = Store::of(self.layout.state_root(), &record.project).is_some_and(|s| s.is_on());
        if self.graph_tool().is_none() || !on {
            return;
        }
        let owed = self
            .git(&record.root)
            .exclude(&format!("/{FOLDER}/"))
            .map_err(|_| ErrorKind::Other.into())
            .and_then(|()| records.note_graph(&record.id, ""));
        if let Err(error) = owed {
            eprintln!("graph_not_copied kind={:?}", error.kind());
        }
    }

    /// Leaves an agent about to run with a graph copy that lists none of the folders now
    /// hidden from it: a copy made for other folders is removed, and an agent owed one gets
    /// the kept graph when that was built without these, beside whatever else is in its folder.
    /// Every agent can be looked at while files are removed and copied, and what goes on is noted
    /// before it. Inputs: the turn, the agent's record and the hidden folders its run is kept out
    /// of. Output: done, or why the agent must not start.
    pub(super) fn place_graph(
        &self,
        held: &mut Turn<'_>,
        record: &Record,
        hidden: &[String],
    ) -> Result<(), &'static str> {
        let note = held
            .records
            .graph_note(&record.id)
            .map_err(|_| "agents_record_unreadable")?;
        let Some(made_for) = note else {
            return Ok(());
        };
        let current = store::digest(hidden);
        if made_for == current {
            return Ok(());
        }
        let noted = |held: &Turn<'_>, made_for: &str| {
            let records = &held.records;
            records
                .note_graph(&record.id, made_for)
                .map_err(|_| "agents_record_write_failed")
        };
        let worktree = Self::worktree(record);
        if !made_for.is_empty() {
            held.apart(|| self.cleared(record))
                .inspect_err(|error| eprintln!("graph_not_removed {error}"))
                .map_err(|_| "agents_graph_copy_stays")?;
            noted(held, "")?;
        }
        let Some(store) = Store::of(self.layout.state_root(), &record.project) else {
            return Ok(());
        };
        let ready = held.apart(|| {
            let room = || Below::open(&worktree).and_then(|copy| store::has_room(&copy));
            self.graph_tool().is_some()
                && store
                    .built()
                    .is_some_and(|ended| ended.basis.hidden == current)
                && room().unwrap_or(false)
        });
        if !ready {
            return Ok(());
        }
        noted(held, PLACING)?;
        match held.apart(|| store.place(&worktree, &current)) {
            Ok(true) => noted(held, &current),
            Ok(false) => noted(held, ""),
            Err(unplaced) => {
                eprintln!("graph_not_copied kind={:?}", unplaced.error.kind());
                if unplaced.stays {
                    return Err("agents_graph_copy_stays");
                }
                noted(held, "")
            }
        }
    }

    /// Removes the files the host's graph copy is made of, and what the tool made beside them,
    /// from an agent's worktree, and their folder once it is empty. Only the names of these go,
    /// on whichever branch the agent is, and whatever else is in the folder stays. A file that
    /// the project's git tracks in the worktree stays too. That git knows nothing of commits an agent made in a git folder of its
    /// own, so there a file by one of the names goes although the agent committed it. Input: the
    /// record. Output: neither is there but as a tracked file, or an error: something else than a
    /// folder has the folder's name, a folder has a file's, git gave no answer within
    /// [`TRACKED_WITHIN`], or the disk's.
    fn cleared(&self, record: &Record) -> std::io::Result<()> {
        let worktree = match Below::open(&Self::worktree(record)) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            opened => opened?,
        };
        if worktree.stood(FOLDER.as_bytes())? == Stood::Nothing {
            return Ok(());
        }
        let copy = worktree.below(FOLDER.as_bytes())?;
        let copy = copy.ok_or(ErrorKind::NotADirectory)?;
        let any_case = in_any_case(&worktree, &copy);
        let listed = self
            .git(&record.root)
            .until(Instant::now() + TRACKED_WITHIN)
            .output(&Verb::TrackedUnder {
                lease: Self::lease(record),
                name: FOLDER.to_owned(),
                any_case,
            })
            .map_err(std::io::Error::other)?;
        let folded = |mut path: Vec<u8>| {
            if any_case {
                path.make_ascii_lowercase();
            }
            path
        };
        let listed = listed.split(|byte| *byte == 0);
        let listed: HashSet<Vec<u8>> = listed.map(|path| folded(path.to_vec())).collect();
        let tracked =
            |name: &[u8]| listed.contains(&folded([FOLDER.as_bytes(), b"/", name].concat()));
        at(LOOKED);
        store::emptied(&worktree, &copy, &tracked)
    }
}

/// Whether the disk finds the graph's folder by its name in any letter case. Inputs: the
/// worktree and that folder in it.
fn in_any_case(worktree: &Below, copy: &Below) -> bool {
    let other = worktree.below(FOLDER.to_ascii_uppercase().as_bytes());
    matches!(other, Ok(Some(other)) if copy.same_folder(&other).unwrap_or(false))
}

/// Builds the projects' graphs on a thread of its own until the host stops. Inputs: the agents
/// and the serving flag. Output: the thread, or none when it could not start.
pub(crate) fn spawn(agents: Arc<AgentCaps>, serving: &Arc<Serving>) -> Option<JoinHandle<()>> {
    let serving = Arc::clone(serving);
    let left = agents.layout.state_root().join(build::SCRATCH);
    std::thread::Builder::new()
        .name("project-graphs".to_owned())
        .spawn(move || {
            let _ = remove_folder(&left);
            while serving.wait(EVERY) {
                agents.refresh_graphs(&|| !serving.is_on());
            }
        })
        .inspect_err(|error| eprintln!("host_graph_builder_unavailable {error}"))
        .ok()
}
