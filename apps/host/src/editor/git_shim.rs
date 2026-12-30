use std::fs;
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::replace;

#[cfg(test)]
pub(crate) mod tests;

/// What the host does for the git of a project's editor.
pub(crate) trait OwnGit: Send + Sync {
    /// The git the editor's own program starts, none where the host has none to give.
    fn program(&self) -> Option<PathBuf>;
    /// Holds a project's own index for one command of its editor, as git's own lock does, until
    /// what is returned is dropped. Input: the project. Output: the hold, or the sentence that
    /// says why not.
    fn hold(&self, project: &str) -> Result<Box<dyn Hold>, String>;
    /// Runs one command that reaches a remote, with the owner's own sign-in. Inputs: the project
    /// and what is asked. Output: how it went, or the sentence that says why nothing was done.
    fn reach(&self, project: &str, asked: &Reach<'_>) -> Result<Reached, String>;
}

/// What the editor's git asks of a remote.
pub(crate) struct Reach<'r> {
    /// The words of the command, from its verb on.
    pub words: &'r [String],
    /// The ids the project says it has.
    pub have: &'r [String],
    /// The new folder in which the editor's git finds what a fetch brought.
    pub folder: &'r OwnedFd,
    /// Whether the command was given up.
    pub stop: &'r dyn Fn() -> bool,
    /// Asks the owner whether this may go on, in the app and nowhere else.
    pub confirm: &'r dyn Fn(Question) -> bool,
}

/// What the owner is asked before a project reaches a remote or changes what is there.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Question {
    /// The name of the project's folder.
    pub project: String,
    /// The server that is reached.
    pub server: String,
    /// The whole address, with every rewriting followed.
    pub address: String,
    /// The push that waits, none when the project only wants to reach the address.
    pub push: Option<Sending>,
}

/// What the owner is shown of a push before it goes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Sending {
    pub branch: String,
    pub commit: String,
    /// The first line of the commit's message.
    pub subject: String,
    /// What it changes on the remote, none while the remote was never reached.
    pub change: Option<Change>,
}

/// What a push changes on the remote. One of no commits only has the local branch follow the
/// remote one.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Change {
    /// How many commits the remote gets.
    pub commits: u64,
    /// Whether the remote has no such branch yet.
    pub new: bool,
    /// How many commits of the remote branch go away.
    pub lost: u64,
}

/// How a command that reached a remote went: its exit code and what git said.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Reached {
    pub code: i32,
    pub said: String,
}

/// One command's hold on a project's own index.
pub(crate) trait Hold: Send {
    /// Puts what a private index says differently into the project's own, and lets go. Input:
    /// the private index as the command left it. Output: nothing, or the sentence that says why
    /// the project's own index is as it was.
    fn carry(self: Box<Self>, index: Vec<u8>) -> Result<(), String>;
}

/// The file in the machine settings folder that the editor starts as its git.
const LEAF: &str = "git";
/// The longest path the script holds.
const PATH_BYTES_MAX: usize = 1024;

/// The script without the line that names git. A verb that only reads runs git itself, one that
/// needs git's rebase files stops, since git would report it as done; any other goes to the
/// built-in extension's forwarder, and without one the network verbs stop.
const SCRIPT: &str = r#"verb=
skip=
for word do
  if [ -n "$skip" ]; then
    skip=
    continue
  fi
  case $word in
    -c | -C | --git-dir | --work-tree | --namespace | --config-env) skip=1 ;;
    -v | -h | --version | --help | --exec-path) verb=version; break ;;
    -*) ;;
    *) verb=$word; break ;;
  esac
done
case $verb in
  version | status | diff | log | show | rev-parse | rev-list | ls-files | ls-tree | cat-file | for-each-ref | show-ref | merge-base | blame | config | remote | symbolic-ref | check-ignore | check-attr | describe | grep | name-rev | diff-tree | diff-files | diff-index | hash-object | shortlog | branch | tag)
    unset CRAZYAGENT_IDE_GIT_SECRET
    exec "$git" "$@"
    ;;
  rebase | am)
    echo "fatal: The editor may not write git's rebase files, so git $verb cannot run here. Use your own terminal." >&2
    exit 128
    ;;
esac
if [ -z "$CRAZYAGENT_IDE_GIT_FORWARD" ]; then
  case $verb in
    fetch | pull | push | ls-remote | clone | submodule)
      echo "fatal: The editor is not connected to CrazyAgent, so git $verb cannot run here. Use your own terminal." >&2
      exit 128
      ;;
  esac
  exec "$git" "$@"
fi
CRAZYAGENT_IDE_GIT_REAL=$git
export CRAZYAGENT_IDE_GIT_REAL
exec "$CRAZYAGENT_IDE_GIT_NODE" "$CRAZYAGENT_IDE_GIT_FORWARD" "$@"
"#;

/// The script for one git. Input: git's path. Output: the text, or none for a path a quoted
/// word cannot hold.
fn script(git: &Path) -> Option<String> {
    let git = git.to_str().filter(|path| {
        path.starts_with('/')
            && path.len() <= PATH_BYTES_MAX
            && !path.chars().any(|each| each.is_control() || each == '\'')
    })?;
    Some(format!("#!/bin/sh\ngit='{git}'\n{SCRIPT}"))
}

/// Writes the program a confined editor starts as git into the folder of its machine settings,
/// which its server may read and never write. Inputs: the project's editor folder, the machine
/// settings folder and the git to run. Output: the program.
///
/// # Errors
///
/// `editor_git_unwritable`, on which no server starts.
pub fn write(folder: &Path, machine: &Path, git: &Path) -> Result<PathBuf, &'static str> {
    const UNWRITABLE: &str = "editor_git_unwritable";
    let text = script(git).ok_or(UNWRITABLE)?;
    let shim = machine.join(LEAF);
    replace(folder, &shim, text.as_bytes())
        .and_then(|()| fs::set_permissions(&shim, fs::Permissions::from_mode(0o500)))
        .map_err(|_| UNWRITABLE)?;
    Ok(shim)
}

/// The git settings of a confined editor: the program it starts, no fetch of its own, no
/// repository but the project's, no password box and no signing. Input: the program.
pub fn settings(shim: &Path) -> Map<String, Value> {
    let table = json!({
        "git.path": shim,
        "git.autofetch": false,
        "git.openRepositoryInParentFolders": "never",
        "git.detectSubmodules": false,
        "git.detectWorktrees": false,
        "git.useIntegratedAskPass": false,
        "git.terminalAuthentication": false,
        "git.terminalGitEditor": false,
        "git.enableCommitSigning": false,
        "git.addAICoAuthor": "off",
    });
    match table {
        Value::Object(keys) => keys,
        _ => unreachable!("a settings table is an object"),
    }
}
