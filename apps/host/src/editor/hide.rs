use std::fs;
use std::io::{Read, Write};
use std::path::Path;

/// Where the bundle sits below a build.
pub const BUNDLE: &str = "out/vs/code/browser/workbench/workbench.js";

/// Names the set of edits a build was installed with; a build installed under another is
/// fetched again.
pub const REVISION: &str = "h4";

/// The largest bundle read.
const BUNDLE_BYTES_MAX: u64 = 64 * 1024 * 1024;

/// How many bytes after its anchor an edit's text may start.
const REACH: usize = 32;

/// One edit of the pinned bundle each: the only place that reads the first text, the next
/// text after it and what that becomes. They hide the Remote menu and indicator, remote
/// extension install, accounts, policy sync and diagnostics, inline suggestion snoozing,
/// dynamic authentication providers, Copilot, the Chat settings section and the terminal's
/// default profile choices.
pub(crate) const EDITS: [(&str, &str, &str); 21] = [
    (
        "\"Show Remote Menu\")",
        "f1:!0,keybinding:{weight:200,primary:2605}",
        "f1:!1",
    ),
    (
        "\"Install Remote Development Extensions\")",
        "f1:!0",
        "f1:!1",
    ),
    ("\"Sync Account Policy\")", "f1:!0", "f1:!1"),
    ("\"Snooze Inline Suggestions\")", "f1:!0", "f1:!1"),
    ("\"Manage Accounts\")", "f1:!0", "f1:!1"),
    (
        "\"Manage Trusted Extensions For Account\")",
        "f1:!0",
        "f1:!1",
    ),
    (
        "\"Manage Extension Account Preferences...\")",
        "f1:!0",
        "f1:!1",
    ),
    (
        "\"Manage Trusted MCP Servers For Account\")",
        "f1:!0",
        "f1:!1",
    ),
    ("}renderRemoteStatusIndicator(", "){", "){return;"),
    ("\"Cancel Snooze Inline Suggestions\")", "f1:!0", "f1:!1"),
    (
        "\"Remove Dynamic Authentication Providers\"),category:",
        "f1:!0",
        "f1:!1",
    ),
    ("\"Policy Diagnostics\")", "f1:!0", "f1:!1"),
    ("\"Manage Copilot Settings\")", "f1:!0", "f1:!1"),
    ("\"Show Extensions using Copilot\")", "f1:!0", "f1:!1"),
    ("\"Upgrade to GitHub Copilot Pro\")", "f1:!0", "f1:!1"),
    ("\"Manage GitHub Copilot Budget\")", "f1:!0", "f1:!1"),
    (
        "\"Manage\" can not be hidden')}})]}",
        "{return ",
        "{return!1&&",
    ),
    ("{id:\"chat\",label:", "children:[", "hide:!0,children:["),
    (
        "H(19950,\"Select Default Profile\")",
        "run:o=>",
        "f1:!1,run:o=>",
    ),
    (
        "H(20028,\"Select Default Profile\")",
        "group:\"3_configure\"",
        "when:D.false(),group:\"3_configure\"",
    ),
    (
        "_createProfileQuickPickItem(o){",
        "let e=[{iconClass:J.asClassName(KMn),tooltip:d(20038,null)}],",
        "let e=[],",
    ),
];

/// The bundle's text with every edit made. Input: the text. Output: the new text, or none
/// when an anchor is missing or repeated or its text does not follow it closely.
pub fn hidden(bundle: &str) -> Option<String> {
    let mut text = bundle.to_owned();
    for (anchor, from, to) in EDITS {
        let mut found = text.match_indices(anchor);
        let (at, _) = found.next()?;
        if found.next().is_some() {
            return None;
        }
        let start = at + anchor.len();
        let end = text.len().min(start + REACH + from.len());
        let offset = text.as_bytes()[start..end]
            .windows(from.len())
            .position(|window| window == from.as_bytes())?;
        text.replace_range(start + offset..start + offset + from.len(), to);
    }
    Some(text)
}

/// Rewrites a build's bundle with [`hidden`], into a new file renamed over it, so a link at
/// either name is never written through. Input: the build's root.
///
/// # Errors
///
/// `editor_build_patch_failed`, with the bundle as it was, for a bundle that is no plain file,
/// is too large or lacks an edit's place.
pub fn apply(root: &Path) -> Result<(), &'static str> {
    const FAILED: &str = "editor_build_patch_failed";
    let path = root.join(BUNDLE);
    let found = fs::symlink_metadata(&path).map_err(|_| FAILED)?;
    if !found.is_file() || found.len() > BUNDLE_BYTES_MAX {
        return Err(FAILED);
    }
    let mut text = String::new();
    fs::File::open(&path)
        .and_then(|file| file.take(BUNDLE_BYTES_MAX).read_to_string(&mut text))
        .map_err(|_| FAILED)?;
    let text = hidden(&text).ok_or(FAILED)?;
    let staged = path.with_extension("js.hiding");
    let _ = fs::remove_file(&staged);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .and_then(|()| fs::rename(&staged, &path))
        .map_err(|_| FAILED)
}

#[cfg(test)]
pub(crate) mod tests;
