use std::collections::BTreeMap;

/// The most of one project's that are kept, which one is enough to hold the project back.
const PER_PROJECT_MAX: usize = 4;

/// A shell whose run is gone.
struct Gone {
    project: String,
    /// Whether the owner was told that its end is not confirmed.
    told: bool,
}

/// The project shells that were ended while nothing could confirm that what they started ended
/// too. Each counts as open until the owner, told so, closes it again.
#[derive(Default)]
pub(super) struct Unsure(BTreeMap<String, Gone>);

impl Unsure {
    /// Keeps one the owner was not told of, in place of the project's first once it has
    /// [`PER_PROJECT_MAX`]. Inputs: the terminal's id and its project.
    pub(super) fn add(&mut self, id: &str, project: &str) {
        let theirs = || self.0.iter().filter(|(_, gone)| gone.project == project);
        if theirs().count() >= PER_PROJECT_MAX {
            let first = theirs().next().map(|(id, _)| id.clone());
            self.0.remove(&first.expect("there are some"));
        }
        let gone = Gone {
            project: project.to_owned(),
            told: false,
        };
        self.0.insert(id.to_owned(), gone);
    }

    /// Takes the owner's close of one: the first tells, the next takes it off. Input: the
    /// terminal's id. Output: whether it is off, none for an id that is not kept.
    pub(super) fn close(&mut self, id: &str) -> Option<bool> {
        let gone = self.0.get_mut(id)?;
        if !gone.told {
            gone.told = true;
            return Some(false);
        }
        self.0.remove(id);
        Some(true)
    }

    /// Each one's terminal id and project.
    pub(super) fn all(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(id, gone)| (id.as_str(), gone.project.as_str()))
    }
}
