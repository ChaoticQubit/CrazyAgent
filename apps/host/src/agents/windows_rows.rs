//! The parts of the agents code that need nothing but the folders of `kernel_storage`, built for
//! their rows on Windows, where the rest of it is not built yet.
#![allow(
    dead_code,
    unused_imports,
    reason = "the rows use a part of what the files hold"
)]

mod clone_git;
mod clone_rows;
mod land {
    pub(crate) mod steps;
}
mod own_branch {
    use std::path::Path;

    use kernel_storage::folder::Below;

    /// Stands for the settings of a new git folder, which no row on Windows comes to.
    pub(super) fn settings(_: &Below, _: &Path, _: &str) -> Result<(), &'static str> {
        Err(super::clone_git::UNSAFE)
    }
}
mod usage {
    mod held_rows;
    mod transcripts;
    mod unread_rows;
}
