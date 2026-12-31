use std::path::Path;

/// Where the page's bundle sits below a build.
pub const BUNDLE: &str = "out/vs/code/browser/workbench/workbench.js";

/// Where the server's bundle sits below a build.
pub const SERVER: &str = "out/server-main.js";

/// Names the set of edits a build was installed with; a build installed under another is
/// fetched again.
pub const REVISION: &str = "h5";

/// The largest bundle read.
const BUNDLE_BYTES_MAX: u64 = 64 * 1024 * 1024;

/// How many bytes after its anchor an edit's text may start.
const REACH: usize = 32;

/// One edit: the only place that reads the first text, the next text after it and what that
/// becomes.
pub(crate) type Edit = (&'static str, &'static str, &'static str);

/// Every file of the build that is edited, with its edits.
pub(crate) const FILES: [(&str, &[Edit]); 2] = [(BUNDLE, &EDITS), (SERVER, &LOADS)];

/// The edits of the server: it loads the extensions of the folder it was started with, in every
/// profile, and none from a folder the page names or a list kept from an earlier look.
const LOADS: [Edit; 3] = [
    (
        "s=o?o.filter(l=>l.scheme===q.file).map(l=>l.fsPath):void 0;",
        "e=e??this.",
        "e=this.",
    ),
    (
        "this._scanInstalledExtensions(t,e),",
        "this._scanWorkspaceInstalledExtensions(e,n),this._scanDevelopedExtensions(e,o)",
        "[],[]",
    ),
    ("async readExtensionCache(e){", "try{", "return null;try{"),
];

/// The edits of the page. They hide the Remote menu and indicator, remote
/// extension install, accounts, policy sync and diagnostics, inline suggestion snoozing,
/// dynamic authentication providers, Copilot, the Chat settings section, the terminal's default
/// profile choices and the extensions a project's own folder holds, which never load.
const EDITS: [Edit; 22] = [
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
    (
        "async fetchWorkspaceExtensions(){",
        "let e=[];",
        "return[];let e=[];",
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
    fn find(bundle: &str, (anchor, from, to): Edit) -> Option<Self> {
        let (before, after) = bundle.split_once(anchor)?;
        let gap = after.find(from).filter(|gap| *gap <= REACH)?;
        (!after.contains(anchor)).then_some(Self {
            at: before.len() + anchor.len() + gap,
            out: from.len(),
            put: to,
        })
    }
}

/// A bundle's text with its edits made. Each edit is looked up in the text as given and the
/// pieces between them are joined once. Inputs: the text and the edits. Output: the new text, or
/// none when an anchor is missing or repeated, its text does not follow it closely or two edits
/// meet.
fn edited(bundle: &str, edits: &[Edit]) -> Option<String> {
    let cuts: Option<Vec<Cut>> = edits.iter().map(|edit| Cut::find(bundle, *edit)).collect();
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

/// Makes every edit of a build, or none when one has no place. Input: the build's root.
///
/// # Errors
///
/// `editor_build_patch_failed`, with every file as it was, for one that is no plain file, is too
/// large or lacks an edit's place. One that cannot be written fails too, and the build is unfit.
pub fn apply(root: &Path) -> Result<(), &'static str> {
    let read = |(name, edits): (&str, &[Edit])| {
        let file = root.join(name);
        let text = String::from_utf8(super::plain(&file, BUNDLE_BYTES_MAX)?);
        let text = edited(&text.map_err(std::io::Error::other)?, edits);
        Ok((file, text.ok_or(std::io::ErrorKind::InvalidData)?))
    };
    let made: std::io::Result<Vec<_>> = FILES.into_iter().map(read).collect();
    let written = made.and_then(|made| {
        made.iter().try_for_each(|(file, text)| {
            let folder = file.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
            super::replace(folder, file, text.as_bytes())
        })
    });
    written.map_err(|_| "editor_build_patch_failed")
}

#[cfg(test)]
pub(crate) mod tests;
