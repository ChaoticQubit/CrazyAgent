//! The skills and hooks of one launch: fresh copies of the app's stored folders, skills in
//! the agent's home and hooks in a folder the agent only reads, and the words that name
//! them. Nothing else becomes a hook, a hook that could not be approved as it is does not run
//! and the owner reads why, and one that cannot be placed refuses the launch.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use sdk::launch::{FolderId, Hook, Skill, hook_fault, takes_matcher};
use serde_json::{Map, Value, json};

#[cfg(unix)]
use super::private;
use super::{Unapplied, codex_hooks, in_home};
use crate::agents::briefed::{WORD_BYTES_MAX, toml_text};
#[cfg(windows)]
use crate::layout::write_hooks;
use crate::layout::{HostLayout, NoHookFolder};
use crate::sdk_folders::{self, Tree};

/// The plugin folder a Claude Code agent's skills and hooks are in, inside its home.
const CLAUDE_PLUGIN: &str = "crazyagent-plugin";

/// The manifests that make Codex name a skill's folder a plugin's.
const MANIFEST_FOLDERS: [&str; 2] = [".codex-plugin", ".claude-plugin"];

/// The variable a hook's script finds its own folder by, and the word plugins write for it.
const PLUGIN_ROOT: &str = "${CLAUDE_PLUGIN_ROOT}";

/// Gives a hook under Codex the project's folder by the name Claude Code gives it, from the
/// folder Codex starts a hook in.
const CODEX_PROJECT: &str = "export CLAUDE_PROJECT_DIR=\"$PWD\"; ";

/// The bounds of the copies one launch makes.
const FILES_MAX: usize = 2000;
const BYTES_MAX: u64 = 32 * 1024 * 1024;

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

/// Why no hook of a launch runs by rule. Inputs: whether it is Codex and whether Claude
/// Code starts `--bare`. Output: the owner's words, or none.
fn left_out(codex: bool, bare: bool) -> Option<&'static str> {
    if cfg!(windows) {
        return Some("left out, hooks do not run on Windows yet");
    }
    (bare && !codex).then_some("not run, Claude Code with an account key runs no hooks")
}

/// The owner's words for a hook that may not run. Input: it. Output: none when it may.
fn faulty(hook: &Hook) -> Option<String> {
    let matcher = hook.matcher.as_deref();
    let (what, _) = hook_fault(&hook.event, matcher, &hook.command, hook.timeout)?;
    let why = match what {
        "event" => return Some("- hook: left out, no agent has its event".to_owned()),
        "timeout" => "its time is not 1 to 600 seconds",
        "no_command" => "it has no command",
        "long" => "its command or matcher is too long",
        "variable" => "Claude Code would change its command before it runs",
        _ => "it holds characters you could not see as they are",
    };
    Some(format!("- hook on {}: left out, {why}", hook.event))
}

/// What is left of the bounds.
struct Budget {
    files: usize,
    bytes: u64,
}

impl Packs {
    /// Copies the stored folders, skills into the agent's home and hooks into the run's
    /// [`HostLayout::hook_folder`]. Inputs: the bundle's skills and hooks, whether it is
    /// Codex, whether Claude Code starts `--bare`, the agent's home and the layout. Output:
    /// what was given and what was left out by rule, or why the launch is refused. A skill's
    /// header is written anew from its name and line, so it can name no hook or tool. A matcher
    /// the harness ignores on its event is dropped.
    pub(crate) fn place(
        skills: &[Skill],
        hooks: &[Hook],
        codex: bool,
        bare: bool,
        home: &Path,
        layout: &HostLayout,
    ) -> Result<Self, Unapplied> {
        let state_root = layout.state_root();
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
                .and_then(|from| copy_skill(skill, &from, home, &target, &mut budget));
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
            if let Some(line) = faulty(hook) {
                packs.lines.push(line);
                continue;
            }
            let matched = match codex {
                true => codex_hooks::takes_matcher(&hook.event),
                false => takes_matcher(&hook.event),
            };
            let hook = &Hook {
                matcher: hook.matcher.clone().filter(|_| matched),
                ..hook.clone()
            };
            let named = match &hook.matcher {
                Some(matcher) => format!("- hook on {} ({matcher})", hook.event),
                None => format!("- hook on {}", hook.event),
            };
            let line = match left_out(codex, bare) {
                Some(why) => format!("{named}: {why}"),
                None => {
                    packs
                        .hook(hook, codex, home, layout, &mut budget)
                        .inspect_err(|_| {
                            eprintln!(
                                "agents_hook_refused event={} folder={}",
                                hook.event, hook.folder.0
                            );
                        })?;
                    named
                }
            };
            packs.lines.push(line);
        }
        Ok(packs)
    }

    /// The folder the hooks were copied to. Output: it, or none for a launch with no hook.
    pub(crate) fn hook_folder(&self) -> Option<&Path> {
        self.hook_files.as_deref()
    }

    /// The keys Codex lists this launch's hooks by. Output: none for a launch with no hook.
    pub(crate) fn hook_keys(&self) -> Vec<String> {
        codex_hooks::keys(&self.codex_hooks)
    }

    /// Copies one hook's folder, once, and records how the harness runs it.
    fn hook(
        &mut self,
        hook: &Hook,
        codex: bool,
        home: &Path,
        layout: &HostLayout,
        budget: &mut Budget,
    ) -> Result<(), Unapplied> {
        let from =
            stored(layout.state_root(), &hook.folder).map_err(|_| Unapplied::HookUnplaced)?;
        let files = match &self.hook_files {
            Some(made) => made.clone(),
            None => {
                let made = layout.make_hook_folder(home).map_err(|why| match why {
                    NoHookFolder::Path => Unapplied::HooksPath,
                    NoHookFolder::Unsafe => Unapplied::HooksUnsafe,
                })?;
                self.hook_files.insert(made).clone()
            }
        };
        let target = files.join(&hook.folder.0);
        let root = target.to_str().ok_or(Unapplied::HooksPath)?;
        if !target.is_dir() {
            copy(&from, &target, budget, &|_| false).map_err(|_| Unapplied::HookUnplaced)?;
        }
        let project = if codex { CODEX_PROJECT } else { "" };
        let command = format!(
            "export CLAUDE_PLUGIN_ROOT={root}; {project}{}",
            hook.command.replace(PLUGIN_ROOT, root)
        );
        if codex {
            let matcher = hook.matcher.as_deref();
            let run = codex_hooks::hook(&hook.event, matcher, command, hook.timeout)
                .ok_or(Unapplied::HookUnplaced)?;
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
        let at = words
            .iter()
            .position(|word| word == "--settings")
            .ok_or(Unapplied::Unnamed)?;
        let settings = words.get_mut(at + 1).ok_or(Unapplied::Unnamed)?;
        let mut read: Map<String, Value> =
            serde_json::from_str(settings).map_err(|_| Unapplied::Unnamed)?;
        let mut plugins = Vec::new();
        if self.skills {
            read.insert("disableSkillShellExecution".to_owned(), true.into());
            plugins.push(home.join(CLAUDE_PLUGIN));
        }
        if let Some(files) = self.hook_files.as_ref() {
            read.remove("disableAllHooks");
            let hooks = json!({ "hooks": self.claude_hooks }).to_string();
            #[cfg(unix)]
            let written = {
                let folder = files.join("hooks");
                fs::create_dir_all(&folder)
                    .and_then(|()| private(&folder.join("hooks.json"), &hooks))
            };
            #[cfg(windows)]
            let written = write_hooks(files, &hooks);
            written.map_err(|_| Unapplied::Unwritten)?;
            plugins.push(files.clone());
        }
        *settings = Value::Object(read).to_string();
        for plugin in plugins {
            let plugin = plugin.to_str().ok_or(Unapplied::Unwritten)?;
            words.extend(["--plugin-dir".to_owned(), plugin.to_owned()]);
        }
        Ok(())
    }
}

/// The stored folder an id names, read whole and only while it still has the id's content.
fn stored(state_root: &Path, folder: &FolderId) -> io::Result<Tree> {
    sdk_folders::stored(state_root, &folder.0).map_err(|_| io::ErrorKind::InvalidData.into())
}

/// Writes a skill's folder and its `SKILL.md` anew: the header from the bundle, the stored
/// file's text after its own header. Any other `SKILL.md`, a plugin manifest, which renames
/// the skill, and Codex's `agents/openai.yaml`, which can ask for a server of its own, are
/// not copied, by any name the disk takes for theirs. A skill marked as started by hand only
/// is marked so for both harnesses.
fn copy_skill(
    skill: &Skill,
    from: &Tree,
    home: &Path,
    to: &Path,
    budget: &mut Budget,
) -> io::Result<()> {
    copy(from, to, budget, &|path| {
        path.split('/').any(|name| {
            name.eq_ignore_ascii_case("SKILL.md")
                || MANIFEST_FOLDERS
                    .iter()
                    .any(|folder| name.eq_ignore_ascii_case(folder))
        }) || path.eq_ignore_ascii_case("agents/openai.yaml")
    })?;
    let file = from
        .entries()
        .iter()
        .find(|entry| entry.path == "SKILL.md")
        .and_then(|entry| entry.file.as_ref())
        .ok_or(io::ErrorKind::NotFound)?;
    spend(budget, file.data.len())?;
    let text = std::str::from_utf8(&file.data).map_err(|_| io::ErrorKind::InvalidData)?;
    let (header, body) = parts(text);
    let by_hand = header.lines().any(by_hand_only);
    let policy = to.join("agents/openai.yaml");
    match fs::remove_file(&policy) {
        Err(why)
            if !matches!(
                why.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Err(why);
        }
        _ => {}
    }
    if by_hand {
        fs::create_dir_all(to.join("agents"))?;
        in_home(
            home,
            &policy,
            "policy:\n  allow_implicit_invocation: false\n",
        )?;
    }
    let text = format!(
        "---\nname: {}\ndescription: {}\n{}---\n{body}",
        toml_text(&skill.name),
        toml_text(&skill.line),
        if by_hand {
            "disable-model-invocation: true\n"
        } else {
            ""
        },
    );
    in_home(home, &to.join("SKILL.md"), &text)
}

/// Whether a header line says the model may not start the skill: the field with any value but
/// a plain `false`.
fn by_hand_only(line: &str) -> bool {
    line.split_once(':').is_some_and(|(name, value)| {
        name.trim().trim_matches(['"', '\'']) == "disable-model-invocation"
            && value.trim() != "false"
    })
}

/// A skill file's header and the text after it, no header and all of the text when it has none.
fn parts(text: &str) -> (&str, &str) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let Some(first) = lines.next().filter(|line| line.trim_end() == "---") else {
        return ("", text);
    };
    let mut at = first.len();
    for line in lines {
        at += line.len();
        if line.starts_with("---") {
            return text.split_at(at);
        }
    }
    ("", text)
}

/// Takes bytes from what is left of the bounds.
fn spend(budget: &mut Budget, bytes: usize) -> io::Result<()> {
    budget.bytes = budget
        .bytes
        .checked_sub(bytes as u64)
        .ok_or(io::ErrorKind::FileTooLarge)?;
    Ok(())
}

/// Writes a stored folder, owner-only, a program staying one, leaving out the paths the
/// caller names.
fn copy(
    from: &Tree,
    to: &Path,
    budget: &mut Budget,
    skipped: &dyn Fn(&str) -> bool,
) -> io::Result<()> {
    for entry in from.entries().iter().filter(|entry| !skipped(&entry.path)) {
        kernel_storage::folder::holds(entry.path.as_bytes())
            .inspect_err(|error| eprintln!("agents_pack_name_unheld {error}"))?;
    }
    fs::create_dir_all(to)?;
    for entry in from.entries() {
        budget.files = budget
            .files
            .checked_sub(1)
            .ok_or(io::ErrorKind::FileTooLarge)?;
        if skipped(&entry.path) {
            continue;
        }
        let target = to.join(&entry.path);
        let Some(file) = &entry.file else {
            fs::create_dir_all(&target)?;
            continue;
        };
        spend(budget, file.data.len())?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(
            &mut options,
            if file.runs { 0o700 } else { 0o600 },
        );
        io::Write::write_all(&mut options.open(&target)?, &file.data)?;
    }
    Ok(())
}
