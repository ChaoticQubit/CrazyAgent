//! What keeps editors closed while the folder they would open changes its place.

use std::sync::Arc;

use super::{Servers, locked};

/// The refusal of an open meanwhile, which every start in a project that moves gets.
pub(super) const MOVING: &str = "projects_moving";

/// Keeps the editor of a project, or of every one for none, from opening until this is dropped.
pub(crate) struct Kept {
    servers: Arc<Servers>,
    project: Option<String>,
}

impl Drop for Kept {
    fn drop(&mut self) {
        let mut kept = locked(&self.servers.kept);
        let found = kept.iter().position(|one| *one == self.project);
        kept.swap_remove(found.expect("each hold is on the list until it is dropped"));
    }
}

impl Servers {
    /// Refuses every open of a project's editor, or of any for none, until the answer is dropped. One
    /// that runs or starts already goes on, so a caller that wants none stops it after this.
    pub(crate) fn keep_closed(self: &Arc<Self>, project: Option<&str>) -> Kept {
        let project = project.map(str::to_owned);
        locked(&self.kept).push(project.clone());
        Kept {
            servers: Arc::clone(self),
            project,
        }
    }

    /// Whether a project's editor is kept closed now.
    pub(crate) fn kept_closed(&self, project: &str) -> bool {
        let kept = locked(&self.kept);
        kept.iter()
            .any(|one| one.as_deref().is_none_or(|one| one == project))
    }
}
