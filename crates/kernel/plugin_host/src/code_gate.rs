use std::convert::Infallible;

use crate::manifest::Manifest;
use crate::problem::Problem;

/// The refusal of every code plugin load while code plugins are off.
pub const CODE_OFF: &str = "plugin_code_off";

/// Where a code plugin's files come from: shipped with the app, a folder of the owner's,
/// a git repository, or a project's `.crazyagent` folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeSource {
    Bundled,
    Folder,
    Git,
    Project,
}

/// Whether the owner has turned on Advanced, which code plugins need. Output: false;
/// nothing turns it on yet.
pub fn advanced_enabled() -> bool {
    false
}

/// The one entry that loads a code plugin. Code plugins are off, so it refuses every
/// source. Inputs: a plugin's manifest and where its files come from. Output:
/// `plugin_manifest_invalid` at `kind` for a manifest with no code, else the
/// `plugin_code_off` problem.
pub fn load_code(manifest: &Manifest, source: CodeSource) -> Result<Infallible, Problem> {
    if manifest.code.is_none() {
        return Err(Problem::new("plugin_manifest_invalid", None, Some("kind")));
    }
    match source {
        CodeSource::Bundled | CodeSource::Folder | CodeSource::Git | CodeSource::Project => {
            Err(Problem::new(CODE_OFF, None, None))
        }
    }
}
