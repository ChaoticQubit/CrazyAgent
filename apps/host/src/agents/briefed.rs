use std::ffi::OsString;
use std::path::{Path, PathBuf};

use kernel_sandbox::policy::AgentPolicy;
use sdk::Refusal;
use sdk::generated::context_rows::Edits;

use super::brief;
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
        })
    }

    /// Adds a line for the owner to what is kept, which the agent is not given. Input: the
    /// line. Output: the same with it.
    pub(super) fn saying(self, note: &'static str) -> Self {
        Self { note, ..self }
    }

    /// What is kept for the owner: the line for them, then the text given. Input: the
    /// owner's instructions. Output: the text.
    fn kept(&self, owner: &str) -> String {
        format!("{}{}", self.note, brief::whole(&self.set, owner))
    }

    /// Puts the text where the harness reads it, by its own mechanism: Claude Code gets one
    /// file appended to its system prompt, Codex gets the set as its developer instructions
    /// and the owner's text as its home's `AGENTS.md`. Inputs: whether it is Codex, the
    /// agent's home and the launch words. Output: nothing, or the refusal of a write.
    pub(super) fn hand_over(
        &self,
        codex: bool,
        home: &Path,
        words: &mut Vec<String>,
    ) -> std::io::Result<()> {
        if !codex {
            let file = home.join(CLAUDE_FILE);
            std::fs::write(&file, brief::whole(&self.set, &self.owner))?;
            let file = OsString::from(file)
                .into_string()
                .map_err(|_| std::io::ErrorKind::InvalidData)?;
            words.extend([CLAUDE_APPEND.to_owned(), file]);
            return Ok(());
        }
        let config = format!("developer_instructions = {}\n", toml_text(&self.set));
        std::fs::write(home.join("config.toml"), config)?;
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
        std::fs::write(file, self.kept(&self.owner))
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
            kept = self.kept(&now.owner);
        }
        std::fs::write(kept_file(state_root, agent), kept).map_err(failed)?;
        self.owner = now.owner;
        Ok(format!("{block}\n{text}"))
    }
}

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

/// A text as a TOML basic string. JSON's escapes are TOML's, and TOML also refuses a bare
/// delete character. Input: the text. Output: the quoted string.
pub(super) fn toml_text(text: &str) -> String {
    serde_json::Value::from(text)
        .to_string()
        .replace('\u{7f}', "\\u007F")
}

#[cfg(test)]
mod tests;
