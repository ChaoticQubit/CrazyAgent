//! What a step's agent is told from the owner's project, and where its reply is kept.

use crazyagent_plugin_projects as plugin;
use crazyagent_plugin_workflow::AgentStep;
use sdk::Refusal;
use sdk::generated::projects;

use super::Store;
use super::bindings::Binding;
use super::roles::{self, Brief, Reply};
use crate::workflow_host;

pub(super) const PROJECTS_PLUGIN: &str = "projects";

impl Store<'_> {
    /// One short write as the projects plugin.
    pub(super) fn projects<T>(
        &self,
        capability: &'static sdk::Capability,
        request: impl FnOnce(&sdk_host::Bound<'_, '_>) -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        let mut db = self
            .db
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        workflow_host::write_as(
            PROJECTS_PLUGIN,
            &mut db,
            self.switches,
            self.serving,
            capability,
            request,
        )
    }
}

fn brief(store: &Store<'_>, project: &str) -> Result<Brief, Refusal> {
    store.projects(&projects::OVERVIEW_SAVE, |host| {
        let setup = plugin::setup(host, project.to_owned())?;
        let mut reports = Vec::new();
        for kind in roles::kinds() {
            if let Some(report) = plugin::report(host, project, kind)? {
                reports.push((kind.to_owned(), report));
            }
        }
        let tabs = plugin::overview(host, project.to_owned())?
            .tabs
            .into_iter()
            .filter(|tab| !tab.text.is_empty())
            .map(|tab| {
                let text = String::from_utf8_lossy(&tab.text).into_owned();
                (tab.tab, text, tab.edited)
            })
            .collect();
        Ok(Brief {
            about: setup.about,
            tech_stack: setup.tech_stack,
            platforms: setup
                .platforms
                .iter()
                .map(|platform| format!("{platform:?}"))
                .collect(),
            reports,
            tabs,
        })
    })
}

/// The prompt of a step's agent.
pub(super) fn task(store: &Store<'_>, step: &AgentStep) -> Result<String, Refusal> {
    let brief = brief(store, &step.project)?;
    roles::prompt(&step.role, step.item_text.as_deref(), &brief).map_err(|code| Refusal::Rejected {
        code: code.to_owned(),
    })
}

/// Keeps a reply as the text its role writes, before the step finishes; keeping the same
/// reply again changes nothing. Output: none for a step that is done, the code for one that
/// failed on a reply without its role's shape or a project that refuses it, or the store's
/// refusal, to try again.
pub(super) fn keep(
    store: &Store<'_>,
    binding: &Binding,
    reply: &str,
) -> Result<Option<String>, Refusal> {
    let shaped = match roles::parse(&binding.role, binding.item_text.as_deref(), reply) {
        Ok(shaped) => shaped,
        Err(code) => {
            eprintln!("workflow_reply_refused run={} {code}", binding.run);
            return Ok(Some(code.to_owned()));
        }
    };
    let project = binding.project.as_str();
    let kept = store.projects(&projects::OVERVIEW_SAVE, |host| match shaped {
        Reply::Report { kind, text } => plugin::report_save(host, project, &kind, text),
        Reply::Tabs(tabs) => tabs
            .into_iter()
            .try_for_each(|(tab, text)| plugin::overview_propose(host, project, tab, text)),
        Reply::Roadmap(text) => plugin::roadmap_propose(host, project, text),
    });
    match kept {
        Ok(()) => Ok(None),
        Err(Refusal::Rejected { code }) => {
            eprintln!("workflow_reply_refused run={} {code}", binding.run);
            Ok(Some(code))
        }
        Err(refusal) => Err(refusal),
    }
}
