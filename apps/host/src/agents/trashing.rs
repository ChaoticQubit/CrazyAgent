use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The projects whose folder a Trash command may move now, in none of which anything starts.
#[derive(Clone, Default)]
pub(super) struct Trashing(Arc<Mutex<BTreeSet<String>>>);

/// Keeps one project among them until it is dropped.
pub(crate) struct Taken {
    all: Trashing,
    project: String,
}

impl Trashing {
    fn all(&self) -> MutexGuard<'_, BTreeSet<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds a project that is not among them. Input: its id. Output: what keeps it there.
    pub(super) fn take(&self, project: &str) -> Taken {
        let new = self.all().insert(project.to_owned());
        assert!(new, "one command at a time moves a project's folder");
        Taken {
            all: self.clone(),
            project: project.to_owned(),
        }
    }

    pub(super) fn has(&self, project: &str) -> bool {
        self.all().contains(project)
    }

    pub(super) fn has_any(&self) -> bool {
        !self.all().is_empty()
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        self.all.all().remove(&self.project);
    }
}
