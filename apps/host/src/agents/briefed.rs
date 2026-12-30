use std::ffi::OsString;
use std::path::{Path, PathBuf};

use kernel_sandbox::policy::AgentPolicy;
use sdk::Refusal;
use sdk::generated::context_rows::Edits;
use sdk::launch::Section;

use super::brief;
use super::codex::Heard;
use super::desk::Desk;

/// The folder under the host's state folder that keeps what each agent was given.
const GIVEN_FOLDER: &str = "agent-given";

/// The file in a Claude Code agent's home its whole text is passed from.
const CLAUDE_FILE: &str = "crazyagent-instructions.md";

/// The Claude Code flag that adds a file's text to the system prompt.
const CLAUDE_APPEND: &str = "--append-system-prompt-file";

/// What the owner reads first when Read-write opened no folder because the search for the
/// files git runs could not finish.
pub(super) const HELD_READ_ONLY_LINE: &str = "Shared folders are read-only for this agent, not \
    Read-write: CrazyAgent could not check every file Git runs in this project.\n\n";

/// What one launch gives an agent, and what its follow-ups are compared with.
pub(super) struct Given {
    note: &'static str,
    set: String,
    pub(super) owner: String,
    /// The plugins' sections, which follow the app's own text.
    added: String,
    /// The list of what the launch gave, which only the owner reads.
    listed: String,
}

impl Given {
    /// Reads what an agent of a project is given. Inputs: the desk, the project, its folder,
    /// the launch's policy and the asking rule. Output: it, or the refusal.
    pub(super) fn read(
        desk: &dyn Desk,
        project: &str,
        root: &Path,
        policy: &AgentPolicy,
        ask_rule: &str,
    ) -> Result<Self, Refusal> {
        Ok(Self {
            note: "",
            set: brief::instruction_set(root, policy.access, &policy.shared_folders, ask_rule),
            owner: desk.briefing(project)?.owner,
            added: String::new(),
            listed: String::new(),
        })
    }

    /// Adds a line for the owner to what is kept, which the agent is not given. Input: the
    /// line. Output: the same with it.
    pub(super) fn saying(self, note: &'static str) -> Self {
        Self { note, ..self }
    }

    /// Adds what a launch's bundle gives. Inputs: its sections, which the agent is told,
    /// and the list of what was given, which is only kept.
    pub(super) fn add(&mut self, sections: &[Section], listed: String) {
        self.added = sections
            .iter()
            .map(|section| format!("\n## {}\n\n{}\n", section.title, section.text))
            .collect();
        self.listed = listed;
    }

    /// The text kept for the owner under the given owner's text, the line for them first.
    /// Input: that text.
    fn record(&self, owner: &str) -> String {
        format!(
            "{}{}{}{}",
            self.note,
            brief::whole(&self.set, owner),
            self.added,
            self.listed
        )
    }

    /// Puts the text where the harness reads it, by its own mechanism: Claude Code gets one
    /// file appended to its system prompt, Codex gets the set as the developer instructions
    /// a `-c` word sets, which a project's settings cannot replace, and the owner's text as
    /// its home's `AGENTS.md`. Inputs: whether it is Codex, the agent's home and the launch
    /// words. Output: nothing, or the refusal of a write; `ArgumentListTooLong` for
    /// instructions past [`WORD_BYTES_MAX`], which are never cut.
    pub(super) fn hand_over(
        &self,
        codex: bool,
        home: &Path,
        words: &mut Vec<String>,
    ) -> std::io::Result<()> {
        if !codex {
            let file = home.join(CLAUDE_FILE);
            let text = brief::whole(&self.set, &self.owner) + &self.added;
            std::fs::write(&file, text)?;
            let file = OsString::from(file)
                .into_string()
                .map_err(|_| std::io::ErrorKind::InvalidData)?;
            words.extend([CLAUDE_APPEND.to_owned(), file]);
            return Ok(());
        }
        let set = format!("{}{}", self.set, self.added);
        let setting = format!("developer_instructions={}", toml_text(&set));
        if setting.len() > WORD_BYTES_MAX {
            return Err(std::io::ErrorKind::ArgumentListTooLong.into());
        }
        let server = words
            .iter()
            .rposition(|word| word == CODEX_SERVER_WORD)
            .ok_or(std::io::ErrorKind::InvalidData)?;
        words.splice(server..server, ["-c".to_owned(), setting]);
        if !self.owner.is_empty() {
            std::fs::write(home.join("AGENTS.md"), &self.owner)?;
        }
        Ok(())
    }

    /// Keeps what the agent was given for the owner to read. Inputs: the host's state folder
    /// and the agent id. Output: nothing, or the write's error.
    pub(super) fn keep(&self, state_root: &Path, agent: &str) -> std::io::Result<()> {
        let file = kept_file(state_root, agent);
        std::fs::create_dir_all(state_root.join(GIVEN_FOLDER))?;
        gone(&hooks_file(state_root, agent))?;
        std::fs::write(file, self.record(&self.owner))
    }

    /// The message a follow-up is sent as: the changed parts of the owner's instructions
    /// first when the project delivers edits with the next message. Inputs: the desk, the
    /// project, the host's state folder, the agent and the owner's message. Output: the
    /// message, or the refusal.
    pub(super) fn follow_up(
        &mut self,
        desk: &dyn Desk,
        project: &str,
        state_root: &Path,
        agent: &str,
        text: String,
    ) -> Result<String, Refusal> {
        let now = desk.briefing(project)?;
        if now.edits != Edits::NextMessage {
            return Ok(text);
        }
        let Some(block) = brief::edited(&self.owner, &now.owner) else {
            return Ok(text);
        };
        let failed = |_| Refusal::Failed {
            code: "agents_given_unwritten".to_owned(),
        };
        let mut kept = std::fs::read_to_string(kept_file(state_root, agent)).map_err(failed)?;
        kept.push('\n');
        kept.push_str(&block);
        if kept.len() > KEPT_BYTES_MAX {
            kept = self.record(&now.owner);
        }
        std::fs::write(kept_file(state_root, agent), kept).map_err(failed)?;
        self.owner = now.owner;
        Ok(format!("{block}\n{text}"))
    }
}

/// The most bytes of one launch word: Linux takes 128 KiB in one argument, and Windows
/// 32,767 characters in the whole command line.
pub(super) const WORD_BYTES_MAX: usize = if cfg!(windows) { 30_000 } else { 131_000 };

/// The word every Codex launch's app server words start with.
const CODEX_SERVER_WORD: &str = "app-server";

/// The most bytes kept of what one agent was given; past it the record starts again from the
/// set and the owner's current text.
const KEPT_BYTES_MAX: usize = 256 * 1024;

/// The file that keeps what an agent was given. Inputs: the state folder and the agent id,
/// which the host made. Output: the path.
pub(super) fn kept_file(state_root: &Path, agent: &str) -> PathBuf {
    assert!(
        agent
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'),
        "an agent id is the host's own"
    );
    state_root.join(GIVEN_FOLDER).join(format!("{agent}.md"))
}

/// The file that keeps what the owner is told of an agent's hooks. It is not in the kept text,
/// which a message of the owner may rewrite at the same moment.
fn hooks_file(state_root: &Path, agent: &str) -> PathBuf {
    kept_file(state_root, agent).with_extension("hooks.md")
}

/// Removes a file that may not be there.
fn gone(file: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(file) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Keeps for the owner what Codex said of an agent's hooks; hooks it took need no word. Inputs:
/// the state folder, the agent id and what was said. Output: nothing, or the write's error.
pub(super) fn keep_heard(state_root: &Path, agent: &str, heard: Heard) -> std::io::Result<()> {
    let file = hooks_file(state_root, agent);
    let line = match heard {
        Heard::Taken => return gone(&file),
        Heard::Left(1) => {
            "Codex did not take one of this agent's hooks, so it does not run.".to_owned()
        }
        Heard::Left(left) => {
            format!("Codex did not take {left} of this agent's hooks, so they do not run.")
        }
        Heard::Unsaid => {
            "Codex did not say whether it took this agent's hooks, so they may not run.".to_owned()
        }
    };
    std::fs::write(file, line + "\n\n")
}

/// What an owner reads of an agent: what was said of its hooks, then what it was given. Inputs:
/// the state folder and the agent id. Output: the text, empty when nothing was kept.
pub(super) fn kept_text(state_root: &Path, agent: &str) -> std::io::Result<String> {
    let mut text = String::new();
    for file in [hooks_file(state_root, agent), kept_file(state_root, agent)] {
        match std::fs::read_to_string(file) {
            Ok(kept) => text += &kept,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(text)
}

/// Deletes what is kept of an agent. Inputs: the state folder and the agent id.
pub(super) fn forget(state_root: &Path, agent: &str) {
    for file in [hooks_file(state_root, agent), kept_file(state_root, agent)] {
        let _ = std::fs::remove_file(file);
    }
}

/// A text as a TOML basic string. JSON's escapes are TOML's, and TOML also refuses a bare
/// delete character. Input: the text. Output: the quoted string.
pub(super) fn toml_text(text: &str) -> String {
    serde_json::Value::from(text)
        .to_string()
        .replace('\u{7f}', "\\u007F")
}

#[cfg(test)]
mod tests;
