use std::io::Read;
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

/// One edit found in a bundle: the byte it starts at, how many it takes out and what it puts
/// there.
struct Cut {
    at: usize,
    out: usize,
    put: &'static str,
}

impl Cut {
    fn find(bundle: &str, (anchor, from, to): (&str, &str, &'static str)) -> Option<Self> {
        let (before, after) = bundle.split_once(anchor)?;
        let gap = after.find(from).filter(|gap| *gap <= REACH)?;
        (!after.contains(anchor)).then_some(Self {
            at: before.len() + anchor.len() + gap,
            out: from.len(),
            put: to,
        })
    }
}

/// The bundle's text with every edit made. Each edit is looked up in the text as given and
/// the pieces between them are joined once. Input: the text. Output: the new text, or none
/// when an anchor is missing or repeated, its text does not follow it closely or two edits
/// meet.
pub fn hidden(bundle: &str) -> Option<String> {
    let cuts: Option<Vec<Cut>> = EDITS.iter().map(|edit| Cut::find(bundle, *edit)).collect();
    let mut cuts = cuts?;
    cuts.sort_by_key(|cut| cut.at);
    let mut pieces = Vec::with_capacity(2 * cuts.len() + 1);
    let mut from = 0;
    for cut in cuts {
        pieces.extend([bundle.get(from..cut.at)?, cut.put]);
        from = cut.at + cut.out;
    }
    pieces.push(&bundle[from..]);
    Some(pieces.concat())
}

/// Replaces a build's bundle with its [`hidden`] text. Input: the build's root.
///
/// # Errors
///
/// `editor_build_patch_failed`, with the bundle as it was, for a bundle that is no plain file,
/// is too large or lacks an edit's place.
pub fn apply(root: &Path) -> Result<(), &'static str> {
    let bundle = root.join(BUNDLE);
    let edited = read(&bundle).and_then(|text| {
        let text = hidden(&text).ok_or(std::io::ErrorKind::InvalidData)?;
        let folder = bundle.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
        super::replace(folder, &bundle, text.as_bytes())
    });
    edited.map_err(|_| "editor_build_patch_failed")
}

/// Reads a bundle through one handle that follows no link.
fn read(bundle: &Path) -> std::io::Result<String> {
    use rustix::fs::{Mode, OFlags};
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let mut file = std::fs::File::from(rustix::fs::open(bundle, flags, Mode::empty())?);
    let about = file.metadata()?;
    if !about.is_file() || about.len() > BUNDLE_BYTES_MAX {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(text)
}

#[cfg(test)]
pub(crate) mod tests;
