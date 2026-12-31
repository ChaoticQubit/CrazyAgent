#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::agent_desk::{
    Accepted, Activity, ActivityList, Agent, AgentCount, AgentCounts, AgentList, AgentOutput,
    BranchList, ChangeList, ChangedFile, CleanupMode, CleanupSettings, Diff, DiffFile, DiffLarge,
    DiffLink, DiffStatus, GivenText, Graph, GraphState, Landing, LandingMode, LeftoverList,
    Repository, Serve, Unkept,
};
use sdk::generated::agents;

mod check;

fn agent(from: agents::Agent) -> Agent {
    Agent {
        id: from.id,
        project: from.project,
        harness: from.harness,
        task: from.task,
        state: from.state,
        branch: from.branch,
        base: from.base,
        target: from.target,
        terminal: from.terminal,
        started_ms: from.started_ms,
        session: from.session,
        refused: from.refused,
        copy_left: from.copy_left,
    }
}

fn row(from: agents::Activity) -> Activity {
    Activity {
        at_ms: from.at_ms,
        agent: from.agent,
        kind: from.kind,
        goal: from.goal,
        text: from.text,
    }
}

fn list(from: agents::AgentList) -> AgentList {
    AgentList {
        items: from.items.into_iter().map(agent).collect(),
        more: from.more,
    }
}

fn accepted(from: agents::Accepted) -> Accepted {
    Accepted {
        commit: from.commit,
    }
}

fn diff_large(from: agents::DiffLarge) -> DiffLarge {
    DiffLarge {
        branch: from.branch,
        links: from.links,
        first_links: from
            .first_links
            .into_iter()
            .map(|link| DiffLink {
                path: link.path,
                leads_to: link.leads_to,
            })
            .collect(),
        programs: from.programs,
        first_programs: from.first_programs,
        submodules: from.submodules,
        first_submodules: from.first_submodules,
    }
}

fn diff_file(from: agents::DiffFile) -> DiffFile {
    DiffFile {
        old_path: from.old_path,
        new_path: from.new_path,
        status: match from.status {
            agents::DiffStatus::Added => DiffStatus::Added,
            agents::DiffStatus::Deleted => DiffStatus::Deleted,
            agents::DiffStatus::Modified => DiffStatus::Modified,
            agents::DiffStatus::Renamed => DiffStatus::Renamed,
            agents::DiffStatus::Copied => DiffStatus::Copied,
        },
        old_mode: from.old_mode,
        new_mode: from.new_mode,
        similarity: from.similarity,
        binary: from.binary,
        hunks: from.hunks,
        leads_to: from.leads_to,
    }
}

const fn mode_out(from: agents::CleanupMode) -> CleanupMode {
    match from {
        agents::CleanupMode::AfterDays => CleanupMode::AfterDays,
        agents::CleanupMode::OnceLanded => CleanupMode::OnceLanded,
        agents::CleanupMode::Manual => CleanupMode::Manual,
    }
}

const fn mode_in(from: CleanupMode) -> agents::CleanupMode {
    match from {
        CleanupMode::AfterDays => agents::CleanupMode::AfterDays,
        CleanupMode::OnceLanded => agents::CleanupMode::OnceLanded,
        CleanupMode::Manual => agents::CleanupMode::Manual,
    }
}

const fn graph_state(from: agents::GraphState) -> GraphState {
    match from {
        agents::GraphState::Off => GraphState::Off,
        agents::GraphState::Unsupported => GraphState::Unsupported,
        agents::GraphState::NotInstalled => GraphState::NotInstalled,
        agents::GraphState::Waiting => GraphState::Waiting,
        agents::GraphState::Building => GraphState::Building,
        agents::GraphState::Ready => GraphState::Ready,
        agents::GraphState::Failed => GraphState::Failed,
    }
}

/// The agent desk's server for the `agent_desk` stem: each verb checks its inputs and calls
/// the kernel's `agents` verb of the same name through the host bound to this plugin.
pub struct AgentDesk;

/// The served provider the host's generated `served()` names for the `agent_desk` stem.
pub static AGENT_DESK: AgentDesk = AgentDesk;

impl Serve for AgentDesk {
    fn start(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: String,
        harness: String,
        task: String,
    ) -> Result<Agent, Refusal> {
        check::project(&project)?;
        check::harness(&harness)?;
        check::task(&task)?;
        agents::start(host, project, harness, task).map(agent)
    }

    fn open(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: String,
        harness: String,
        task: String,
    ) -> Result<Agent, Refusal> {
        check::project(&project)?;
        check::harness(&harness)?;
        check::task(&task)?;
        agents::open(host, project, harness, task).map(agent)
    }

    fn counts(&self, host: &dyn sdk::Host, _: &'static str) -> Result<AgentCounts, Refusal> {
        let read = agents::counts(host)?;
        let shown = |count: agents::AgentCount| AgentCount {
            project: count.project,
            running: count.running,
        };
        Ok(AgentCounts {
            items: read.items.into_iter().map(shown).collect(),
            places: read.places.into_iter().map(shown).collect(),
            more: read.more,
        })
    }

    fn list(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: String,
        after: u32,
    ) -> Result<AgentList, Refusal> {
        check::project(&project)?;
        agents::list(host, project, after).map(list)
    }

    fn given(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        id: String,
    ) -> Result<GivenText, Refusal> {
        check::agent(&id)?;
        let read = agents::given(host, id)?;
        Ok(GivenText {
            chunks: read.chunks,
            more: read.more,
            unsent: read.unsent,
        })
    }

    fn output(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        id: String,
        from: u64,
    ) -> Result<AgentOutput, Refusal> {
        check::agent(&id)?;
        let read = agents::output(host, id, from)?;
        Ok(AgentOutput {
            data: read.data,
            next: read.next,
            ended: read.ended,
            dropped: read.dropped,
        })
    }

    fn send(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        id: String,
        text: String,
    ) -> Result<(), Refusal> {
        check::agent(&id)?;
        check::message(&text)?;
        agents::send(host, id, text)
    }

    fn stop(&self, host: &dyn sdk::Host, _: &'static str, id: String) -> Result<(), Refusal> {
        check::agent(&id)?;
        agents::stop(host, id)
    }

    fn interrupt(&self, host: &dyn sdk::Host, _: &'static str, id: String) -> Result<(), Refusal> {
        check::agent(&id)?;
        agents::interrupt(host, id)
    }

    fn restart(&self, host: &dyn sdk::Host, _: &'static str, id: String) -> Result<(), Refusal> {
        check::agent(&id)?;
        agents::restart(host, id)
    }

    fn changes(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        id: String,
        after: u32,
    ) -> Result<ChangeList, Refusal> {
        check::agent(&id)?;
        let page = agents::changes(host, id, after)?;
        Ok(ChangeList {
            files: page
                .files
                .into_iter()
                .map(|file| ChangedFile {
                    path: file.path,
                    status: file.status,
                    part: file.part,
                })
                .collect(),
            total: page.total,
            cut: page.cut,
        })
    }

    fn diff(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        id: String,
        after: u32,
    ) -> Result<Diff, Refusal> {
        check::agent(&id)?;
        let page = agents::diff(host, id, after)?;
        Ok(Diff {
            files: page.files.into_iter().map(diff_file).collect(),
            total: page.total,
            cut: page.cut,
            tree: page.tree,
            pages: page.pages,
            continued: page.continued,
            lines: page.lines,
            large: page.large.map(diff_large),
        })
    }

    fn accept(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        id: String,
        tree: String,
        message: String,
    ) -> Result<Accepted, Refusal> {
        check::agent(&id)?;
        check::tree(&tree)?;
        agents::accept(host, id, tree, message).map(accepted)
    }

    fn accept_unshown(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        id: String,
        tree: String,
        message: String,
    ) -> Result<Accepted, Refusal> {
        check::agent(&id)?;
        check::tree(&tree)?;
        agents::accept_unshown(host, id, tree, message).map(accepted)
    }

    fn discard(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        id: String,
        tree: String,
    ) -> Result<(), Refusal> {
        check::agent(&id)?;
        check::tree_or_none(&tree)?;
        agents::discard(host, id, tree)
    }

    fn unkept(&self, host: &dyn sdk::Host, _: &'static str, id: String) -> Result<Unkept, Refusal> {
        check::agent(&id)?;
        let files = agents::unkept(host, id)?.files;
        Ok(Unkept { files })
    }

    fn discard_without(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        id: String,
        tree: String,
        files: Vec<String>,
    ) -> Result<(), Refusal> {
        check::agent(&id)?;
        check::tree_or_none(&tree)?;
        agents::discard_without(host, id, tree, files)
    }

    fn restore(&self, host: &dyn sdk::Host, _: &'static str, id: String) -> Result<(), Refusal> {
        check::agent(&id)?;
        agents::restore(host, id)
    }

    fn undo(&self, host: &dyn sdk::Host, _: &'static str, id: String) -> Result<(), Refusal> {
        check::agent(&id)?;
        agents::undo(host, id)
    }

    fn update(&self, host: &dyn sdk::Host, _: &'static str, id: String) -> Result<(), Refusal> {
        check::agent(&id)?;
        agents::update(host, id)
    }

    fn branches(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: String,
    ) -> Result<BranchList, Refusal> {
        check::project(&project)?;
        let found = agents::branches(host, project)?;
        Ok(BranchList { items: found.items })
    }

    fn repository(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: String,
    ) -> Result<Repository, Refusal> {
        check::project(&project)?;
        let found = agents::repository(host, project)?;
        Ok(Repository {
            state: found.state,
            files: found.files,
            commit: found.commit,
            left_out: found.left_out,
            digest: found.digest,
        })
    }

    fn create_repository(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: String,
        commit: alloc::vec::Vec<String>,
        left_out: alloc::vec::Vec<String>,
        digest: String,
    ) -> Result<Accepted, Refusal> {
        check::project(&project)?;
        agents::create_repository(host, project, commit, left_out, digest).map(accepted)
    }

    fn commit_owner_files(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: String,
        message: String,
    ) -> Result<Accepted, Refusal> {
        check::project(&project)?;
        check::commit_message(&message)?;
        agents::commit_owner_files(host, project, message).map(accepted)
    }

    fn finished(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: String,
        after: u32,
    ) -> Result<AgentList, Refusal> {
        check::project(&project)?;
        agents::finished(host, project, after).map(list)
    }

    fn activity(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: String,
        after: u32,
    ) -> Result<ActivityList, Refusal> {
        check::project(&project)?;
        let from = agents::activity(host, project, after)?;
        Ok(ActivityList {
            items: from.items.into_iter().map(row).collect(),
            more: from.more,
        })
    }

    fn remove(&self, host: &dyn sdk::Host, _: &'static str, id: String) -> Result<(), Refusal> {
        check::agent(&id)?;
        agents::remove(host, id)
    }

    fn landing(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: String,
    ) -> Result<Landing, Refusal> {
        check::project(&project)?;
        let saved = agents::landing(host, project)?;
        Ok(Landing {
            branch: saved.branch,
            mode: match saved.mode {
                agents::LandingMode::Squash => LandingMode::Squash,
                agents::LandingMode::Merge => LandingMode::Merge,
            },
        })
    }

    fn save_landing(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: String,
        landing: Landing,
    ) -> Result<(), Refusal> {
        check::project(&project)?;
        if let Some(branch) = &landing.branch {
            check::branch(branch)?;
        }
        let mode = match landing.mode {
            LandingMode::Squash => agents::LandingMode::Squash,
            LandingMode::Merge => agents::LandingMode::Merge,
        };
        agents::save_landing(
            host,
            project,
            agents::Landing {
                branch: landing.branch,
                mode,
            },
        )
    }

    fn graph(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: String,
    ) -> Result<Graph, Refusal> {
        check::project(&project)?;
        let found = agents::graph(host, project)?;
        Ok(Graph {
            state: graph_state(found.state),
            built_ms: found.built_ms,
            commit: found.commit,
            reason: found.reason,
        })
    }

    fn save_graph(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: String,
        on: bool,
    ) -> Result<(), Refusal> {
        check::project(&project)?;
        agents::save_graph(host, project, on)
    }

    fn cleanup(&self, host: &dyn sdk::Host, _: &'static str) -> Result<CleanupSettings, Refusal> {
        let saved = agents::cleanup(host)?;
        Ok(CleanupSettings {
            mode: mode_out(saved.mode),
            days: saved.days,
        })
    }

    fn save_cleanup(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        settings: CleanupSettings,
    ) -> Result<(), Refusal> {
        check::days(settings.days)?;
        agents::save_cleanup(
            host,
            agents::CleanupSettings {
                mode: mode_in(settings.mode),
                days: settings.days,
            },
        )
    }

    fn leftovers(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: String,
        after: u32,
    ) -> Result<LeftoverList, Refusal> {
        check::project(&project)?;
        let found = agents::leftovers(host, project, after)?;
        Ok(LeftoverList {
            items: found.items,
            more: found.more,
        })
    }

    fn remove_leftover(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: String,
        name: String,
    ) -> Result<(), Refusal> {
        check::project(&project)?;
        check::agent(&name)?;
        agents::remove_leftover(host, project, name)
    }
}

#[cfg(test)]
mod tests;
