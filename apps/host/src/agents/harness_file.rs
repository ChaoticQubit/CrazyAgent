//! Which file runs a harness: the one place a launch, a session and a sign-in ask. The page
//! decides by the same rule over the same search and the same stored choice.

use std::ffi::OsString;

use crazyagent_plugin_harnesses::spec::{self, Harness};
use kernel_processes::finding::Places;

use super::AgentCaps;
use super::host::chosen_file;
use crate::layout::HostLayout;
use crate::sdk_exec::{PROGRAM_MISSING, start_words};
use crate::sdk_install::programs::Programs;
use crate::start_checks::PROGRAM_REPLACEABLE;

/// How the search for a harness program is made, by its name.
pub(super) type Search = Box<dyn Fn(&str) -> Programs + Send + Sync>;

/// The search over fixed places. Inputs: the layout and the places. Output: the search.
pub(super) fn over(layout: &HostLayout, places: Places) -> Search {
    let layout = layout.clone();
    Box::new(move |_| Programs::over_app_folders(&layout, places.clone()))
}

/// The search over the places of each call, as the page's `programs.find` makes it. Input:
/// the layout. Output: the search.
pub(super) fn afresh(layout: &HostLayout) -> Search {
    let layout = layout.clone();
    Box::new(move |program| Programs::of(&layout, program))
}

impl AgentCaps {
    /// The program and first words that start a harness now: the owner's chosen file while
    /// it is still found and passes the checks of any program the host starts, else the
    /// first found. A link is followed here, at each start. Input: the harness. Output: the
    /// words, `PROGRAM_MISSING`, [`PROGRAM_REPLACEABLE`] when the only files found are ones
    /// someone else could replace, `exec_program_second_name` or `agents_choice_unreadable`.
    pub(super) fn harness_file(
        &self,
        harness: &Harness,
    ) -> Result<(OsString, Vec<OsString>), &'static str> {
        super::land::steps::did("find program");
        let name = harness.programs.first().expect("a harness names a program");
        let search = (self.search)(name);
        let mut found = search.resolved(name);
        let saved = chosen_file(self.layout.state_root(), harness)?;
        let paths: Vec<&str> = found.iter().map(|(path, _)| path.as_str()).collect();
        let running = spec::running(harness, &paths, saved.as_deref())?;
        let runs = running
            .path
            .and_then(|path| paths.iter().position(|one| *one == path))
            .ok_or_else(|| match search.replaceable(name) {
                true => PROGRAM_REPLACEABLE,
                false => PROGRAM_MISSING,
            })?;
        start_words(found.swap_remove(runs).1)
    }
}
