//! The skills and hooks of one launch: fresh copies of the app's stored folders, skills in
//! the agent's home and hooks in a folder the agent only reads, and the words that name
//! them. Nothing else becomes a hook.

use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use sdk::launch::{FolderId, Hook, Skill};
use serde_json::{Map, Value, json};

use super::{Unapplied, codex_hooks, private};
use crate::agents::briefed::{WORD_BYTES_MAX, toml_text};
use crate::layout::hook_folder;

/// The app's copies of picked folders, under the state folder, which no agent can open.
pub(super) const STORE: &str = "plugin-folders";

/// The plugin folder a Claude Code agent's skills and hooks are in, inside its home.
const CLAUDE_PLUGIN: &str = "crazyagent-plugin";

/// Each event Claude Code 2.1.358 has; it ignores a hook on any other.
const CLAUDE_EVENTS: [&str; 35] = [
    "ConfigChange",
    "CwdChanged",
    "DirectoryAdded",
    "Elicitation",
    "ElicitationResult",
    "FileChanged",
    "InstructionsLoaded",
    "Interrupt",
    "MessageDisplay",
    "Notification",
    "PermissionDenied",
    "PermissionRequest",
    "PostCompact",
    "PostModelSwitch",
    "PostToolBatch",
    "PostToolUse",
    "PostToolUseFailure",
    "PreCompact",
    "PreModelSwitch",
    "PreSkillShellCommand",
    "PreToolUse",
    "SessionEnd",
    "SessionStart",
    "Setup",
    "Stop",
    "StopFailure",
    "SubagentStart",
    "SubagentStop",
    "TaskCompleted",
    "TaskCreated",
    "TeammateIdle",
    "UserPromptExpansion",
    "UserPromptSubmit",
    "WorktreeCreate",
    "WorktreeRemove",
];

/// The manifests that make Codex name a skill's folder a plugin's.
const MANIFEST_FOLDERS: [&str; 2] = [".codex-plugin", ".claude-plugin"];

/// The variable a hook's script finds its own folder by, and the word plugins write for it.
const PLUGIN_ROOT: &str = "${CLAUDE_PLUGIN_ROOT}";

/// The bounds of the copies one launch makes.
const FILES_MAX: usize = 2000;
const BYTES_MAX: u64 = 32 * 1024 * 1024;
const DEPTH_MAX: usize = 8;

const UNREADABLE: &str = "left out, its stored files cannot be copied";

/// The skills and hooks a launch was given, their copies made.
#[derive(Default)]
pub(crate) struct Packs {
    skills: bool,
    /// The hooks in Claude Code's `hooks.json`, by event.
    claude_hooks: Map<String, Value>,
    codex_hooks: Vec<codex_hooks::CodexHook>,
    /// The folder the hooks' own files are in, once this launch has made it.
    hook_files: Option<PathBuf>,
    /// What the owner reads of them.
    pub(super) lines: Vec<String>,
}

/// What is left of the bounds.
struct Budget {
    files: usize,
    bytes: u64,
}

impl Packs {
    /// Copies the stored folders, skills into the agent's home and hooks into
    /// [`hook_folder`]. Inputs: the bundle's skills and
    /// hooks, whether it is Codex, whether Claude Code starts `--bare`, the agent's home and
    /// the host's state folder. Output: what was given and what was left out with why, or
    /// why nothing could be written. A skill's header is written anew from its name and
    /// line, so it can name no hook or tool.
    pub(crate) fn place(
        skills: &[Skill],
        hooks: &[Hook],
        codex: bool,
        bare: bool,
        home: &Path,
        state_root: &Path,
    ) -> Result<Self, Unapplied> {
        let mut packs = Self::default();
        let mut budget = Budget {
            files: FILES_MAX,
            bytes: BYTES_MAX,
        };
        let into = match codex {
            true => home.join("skills"),
            false => home.join(CLAUDE_PLUGIN).join("skills"),
        };
        for skill in skills {
            let target = into.join(&skill.name);
            let copied = stored(state_root, &skill.folder)
                .and_then(|from| copy_skill(skill, &from, &target, &mut budget));
            packs.lines.push(match copied {
                Ok(()) => {
                    packs.skills = true;
                    match bare && !codex {
                        true => format!(
                            "- skill {}: an account with a key does not offer it to the agent",
                            skill.name
                        ),
                        false => format!("- skill {}", skill.name),
                    }
                }
                Err(_) => {
                    let _ = fs::remove_dir_all(&target);
                    format!("- skill {}: {UNREADABLE}", skill.name)
                }
            });
        }
        for hook in hooks {
            let named = match &hook.matcher {
                Some(matcher) => format!("- hook on {} ({matcher})", hook.event),
                None => format!("- hook on {}", hook.event),
            };
            let line = match packs.hook(hook, codex, bare, home, state_root, &mut budget) {
                Ok(()) => named,
                Err(why) => format!("{named}: {why}"),
            };
            packs.lines.push(line);
        }
        Ok(packs)
    }

    /// Copies one hook's folder, once, and records how the harness runs it. The copy's path
    /// is written into the command as it is, so it holds nothing a shell splits or reads.
    fn hook(
        &mut self,
        hook: &Hook,
        codex: bool,
        bare: bool,
        home: &Path,
        state_root: &Path,
        budget: &mut Budget,
    ) -> Result<(), &'static str> {
        if cfg!(windows) {
            return Err("left out, hooks do not run on Windows yet");
        }
        if bare && !codex {
            return Err("not run, Claude Code with an account key runs no hooks");
        }
        if !codex && !CLAUDE_EVENTS.contains(&hook.event.as_str()) {
            return Err("left out, Claude Code has no such event");
        }
        let from = stored(state_root, &hook.folder).map_err(|_| UNREADABLE)?;
        let files = self.hook_files(home).map_err(|_| UNREADABLE)?;
        let target = files.join(&hook.folder.0);
        let root = target
            .to_str()
            .filter(|path| {
                path.bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"/-_".contains(&byte))
            })
            .expect("the host's own folder and a store id are one plain word");
        if !target.is_dir() {
            copy(&from, &target, DEPTH_MAX, budget, &|_| false).map_err(|_| {
                let _ = fs::remove_dir_all(&target);
                UNREADABLE
            })?;
        }
        let command = format!(
            "export CLAUDE_PLUGIN_ROOT={root}; {}",
            hook.command.replace(PLUGIN_ROOT, root)
        );
        if codex {
            let matcher = hook.matcher.as_deref();
            let run = codex_hooks::hook(&hook.event, matcher, command, hook.timeout)
                .ok_or("left out, Codex has no such event")?;
            self.codex_hooks.push(run);
            return Ok(());
        }
        let mut entry = json!({ "type": "command", "command": command });
        if let Some(timeout) = hook.timeout {
            entry["timeout"] = timeout.into();
        }
        let mut group = json!({ "hooks": [entry] });
        if let Some(matcher) = &hook.matcher {
            group["matcher"] = matcher.as_str().into();
        }
        let groups = self
            .claude_hooks
            .entry(hook.event.clone())
            .or_insert_with(|| Value::Array(Vec::new()));
        groups.as_array_mut().expect("a list of groups").push(group);
        Ok(())
    }

    /// Makes the folder of this launch's hook files, only the owner's account's, outside
    /// the agent's home. One already there is refused, so nothing placed in it beforehand
    /// is run. Input: the agent's home. Output: the folder, or the error.
    fn hook_files(&mut self, home: &Path) -> io::Result<PathBuf> {
        if let Some(made) = &self.hook_files {
            return Ok(made.clone());
        }
        let folder = hook_folder(home);
        #[cfg(unix)]
        let builder = {
            let mut builder = fs::DirBuilder::new();
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder
        };
        #[cfg(not(unix))]
        let builder = fs::DirBuilder::new();
        builder.create(&folder)?;
        self.hook_files = Some(folder.clone());
        Ok(folder)
    }

    /// Names the copies to the harness. Claude Code gets the plugin folder, hooks on only
    /// when it has some, and no command run from a skill's text; Codex gets `-c` settings.
    /// Inputs: whether it is Codex, the agent's home and the launch words. Output: nothing,
    /// with nothing given nothing is changed, or why not.
    pub(crate) fn apply(
        &self,
        codex: bool,
        home: &Path,
        words: &mut Vec<String>,
    ) -> Result<(), Unapplied> {
        if codex {
            let at = words
                .iter()
                .rposition(|word| word == "app-server")
                .ok_or(Unapplied::Unnamed)?;
            let mut added = Vec::new();
            for setting in codex_hooks::settings(&self.codex_hooks) {
                if setting.len() > WORD_BYTES_MAX {
                    return Err(Unapplied::TooLong);
                }
                added.extend(["-c".to_owned(), setting]);
            }
            words.splice(at..at, added);
            return Ok(());
        }
        if !self.skills && self.claude_hooks.is_empty() {
            return Ok(());
        }
        let plugin = home.join(CLAUDE_PLUGIN);
        let at = words
            .iter()
            .position(|word| word == "--settings")
            .ok_or(Unapplied::Unnamed)?;
        let settings = words.get_mut(at + 1).ok_or(Unapplied::Unnamed)?;
        let mut read: Map<String, Value> =
            serde_json::from_str(settings).map_err(|_| Unapplied::Unnamed)?;
        if self.skills {
            read.insert("disableSkillShellExecution".to_owned(), true.into());
        }
        if !self.claude_hooks.is_empty() {
            read.remove("disableAllHooks");
            let folder = plugin.join("hooks");
            let hooks = json!({ "hooks": self.claude_hooks }).to_string();
            fs::create_dir_all(&folder)
                .and_then(|()| private(&folder.join("hooks.json"), &hooks))
                .map_err(|_| Unapplied::Unwritten)?;
        }
        *settings = Value::Object(read).to_string();
        let plugin = plugin.to_str().ok_or(Unapplied::Unwritten)?;
        words.extend(["--plugin-dir".to_owned(), plugin.to_owned()]);
        Ok(())
    }
}

/// The stored folder an id names. An id is the host's own: 64 lowercase hex digits, never a
/// path.
fn stored(state_root: &Path, folder: &FolderId) -> io::Result<PathBuf> {
    let id = &folder.0;
    let shaped = id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let path = state_root.join(STORE).join(id);
    match shaped && fs::symlink_metadata(&path)?.is_dir() {
        true => Ok(path),
        false => Err(io::ErrorKind::InvalidInput.into()),
    }
}

/// Copies a skill's folder and writes its `SKILL.md` anew: the header from the bundle, the
/// stored file's text after its own header. Any other `SKILL.md`, a plugin manifest, which
/// renames the skill, and Codex's `agents/openai.yaml`, which can ask for a server of its
/// own, are not copied.
fn copy_skill(skill: &Skill, from: &Path, to: &Path, budget: &mut Budget) -> io::Result<()> {
    copy(from, to, DEPTH_MAX, budget, &|file| {
        file.file_name().is_some_and(|name| {
            name.eq_ignore_ascii_case("SKILL.md")
                || MANIFEST_FOLDERS
                    .iter()
                    .any(|folder| name.eq_ignore_ascii_case(folder))
        }) || file
            .strip_prefix(from)
            .is_ok_and(|rest| rest.as_os_str().eq_ignore_ascii_case("agents/openai.yaml"))
    })?;
    let text = String::from_utf8(read(&from.join("SKILL.md"), budget)?)
        .map_err(|_| io::ErrorKind::InvalidData)?;
    let text = format!(
        "---\nname: {}\ndescription: {}\n---\n{}",
        toml_text(&skill.name),
        toml_text(&skill.line),
        body(&text)
    );
    private(&to.join("SKILL.md"), &text)
}

/// A skill file's text after its header, all of it when it has none.
fn body(text: &str) -> &str {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let Some(first) = lines.next().filter(|line| line.trim_end() == "---") else {
        return text;
    };
    let mut at = first.len();
    for line in lines {
        at += line.len();
        if line.starts_with("---") {
            return &text[at..];
        }
    }
    text
}

/// Reads one plain file within what is left of the bytes.
fn read(file: &Path, budget: &mut Budget) -> io::Result<Vec<u8>> {
    if !fs::symlink_metadata(file)?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut bytes = Vec::new();
    fs::File::open(file)?
        .take(budget.bytes + 1)
        .read_to_end(&mut bytes)?;
    budget.bytes = budget
        .bytes
        .checked_sub(bytes.len() as u64)
        .ok_or(io::ErrorKind::FileTooLarge)?;
    Ok(bytes)
}

/// Copies a folder of plain files and folders, owner-only, a program staying one. A link or
/// anything else in it refuses the copy.
fn copy(
    from: &Path,
    to: &Path,
    depth: usize,
    budget: &mut Budget,
    skipped: &dyn Fn(&Path) -> bool,
) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        budget.files = budget
            .files
            .checked_sub(1)
            .ok_or(io::ErrorKind::FileTooLarge)?;
        if skipped(&source) {
            continue;
        }
        if entry.file_type()?.is_dir() {
            let deeper = depth.checked_sub(1).ok_or(io::ErrorKind::FileTooLarge)?;
            copy(&source, &target, deeper, budget, skipped)?;
            continue;
        }
        let bytes = read(&source, budget)?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let program = entry.metadata()?.permissions().mode() & 0o100 != 0;
            options.mode(if program { 0o700 } else { 0o600 });
        }
        io::Write::write_all(&mut options.open(&target)?, &bytes)?;
    }
    Ok(())
}
