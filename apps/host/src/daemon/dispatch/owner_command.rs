//! The plan of one command of a project's Install and use tab, and the typing of the one
//! the owner confirmed. The host reads the line itself; no client sends a command's text.

use std::path::PathBuf;
use std::sync::Arc;

use crazyagent_plugin_projects as plugin;
use kernel_processes::exec::Size;
use sdk::Refusal;
use sdk::generated::projects::{self, CommandMode};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::Dispatch;
use crate::agents::AgentCaps;
use crate::agents::terminal::{self, Answer, command_keys};
use crate::project_policy::LaunchPaths;
use crate::workflow_host;

/// The two actions of the owner's terminals served here. A line is named by the version of
/// the tab it was listed from and its place in that list.
#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
enum Asked {
    CommandPlan {
        project: String,
        version: u64,
        line: u32,
    },
    Command {
        project: String,
        version: u64,
        line: u32,
        digest: String,
        rows: u16,
        cols: u16,
    },
}

/// The two actions of the owner's editor served here, with the same words for a line.
#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
enum EditorAsked {
    RunPlan {
        project: String,
        version: u64,
        line: u32,
    },
    Run {
        project: String,
        version: u64,
        line: u32,
        digest: String,
    },
}

/// Where a command's terminal is shown.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shown {
    /// The project's Terminals tab.
    Tab,
    /// The project's editor, whose terminals reach no further than it does.
    Editor,
}

/// What the owner is shown, and the place the shell opens at.
struct Planned {
    shown: Value,
    digest: String,
    keys: Vec<u8>,
    root: PathBuf,
    paths: LaunchPaths,
}

impl Planned {
    /// The plan as the owner's app reads it.
    fn told(self) -> Value {
        let mut shown = self.shown;
        shown["digest"] = self.digest.into();
        json!({ "plan": shown })
    }
}

fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

fn changed() -> Refusal {
    rejected("terminal_command_changed")
}

fn answered(served: Result<Value, Refusal>) -> Vec<u8> {
    let reply = served.unwrap_or_else(|refusal| {
        let code = match refusal {
            Refusal::Rejected { code } | Refusal::Failed { code } => code,
            _ => "terminal_refused".to_owned(),
        };
        eprintln!("terminal_command_refusal code={code}");
        json!({ "refused": code })
    });
    reply.to_string().into_bytes()
}

impl Dispatch {
    /// Serves a command action. Input: the terminal action. Output: the reply, or none for
    /// an action that is not one of these.
    pub(super) fn command(&self, action: &Value) -> Option<Vec<u8>> {
        let name = action.get("do").and_then(Value::as_str)?;
        if !matches!(name, "command_plan" | "command") {
            return None;
        }
        Some(answered(self.served(action)))
    }

    /// Serves a command action of the editor. Input: the editor action. Output: the reply, or
    /// none for an action that is not one of these.
    pub(super) fn editor_command(&self, action: &Value) -> Option<Vec<u8>> {
        let name = action.get("do").and_then(Value::as_str)?;
        matches!(name, "run_plan" | "run").then(|| answered(self.editor_served(action)))
    }

    fn editor_served(&self, action: &Value) -> Result<Value, Refusal> {
        let agents = self.running_agents()?;
        let asked =
            EditorAsked::deserialize(action).map_err(|_| rejected("editor_action_invalid"))?;
        match asked {
            EditorAsked::RunPlan {
                project,
                version,
                line,
            } => Ok(self
                .planned(agents, &project, version, line, Shown::Editor)?
                .told()),
            EditorAsked::Run {
                project,
                version,
                line,
                digest,
            } => {
                let planned = self.planned(agents, &project, version, line, Shown::Editor)?;
                if planned.digest != digest {
                    return Err(changed());
                }
                let id = self
                    .editor
                    .run(&project, &planned.paths, &planned.keys)
                    .map_err(|code| Refusal::Rejected { code })?;
                Ok(json!({ "terminal": id }))
            }
        }
    }

    fn running_agents(&self) -> Result<&Arc<AgentCaps>, Refusal> {
        self.agents
            .as_ref()
            .ok_or_else(|| rejected("terminal_unserved"))
    }

    fn served(&self, action: &Value) -> Result<Value, Refusal> {
        let agents = self.running_agents()?;
        let asked = Asked::deserialize(action).map_err(|_| rejected("terminal_action_invalid"))?;
        match asked {
            Asked::CommandPlan {
                project,
                version,
                line,
            } => Ok(self
                .planned(agents, &project, version, line, Shown::Tab)?
                .told()),
            Asked::Command {
                project,
                version,
                line,
                digest,
                rows,
                cols,
            } => {
                let planned = self.planned(agents, &project, version, line, Shown::Tab)?;
                if planned.digest != digest {
                    return Err(changed());
                }
                let size = Size { rows, cols };
                let answer = agents.in_an_opening(None, None, move |caps| {
                    caps.typed_shell(&project, &planned.root, &planned.paths, size, &planned.keys)
                        .map(Answer::Opened)
                })?;
                Ok(terminal::told(Ok(answer)))
            }
        }
    }

    /// Reads the saved tab, applies the rule again and takes one line of that version.
    fn planned(
        &self,
        agents: &AgentCaps,
        project: &str,
        version: u64,
        line: u32,
        place: Shown,
    ) -> Result<Planned, Refusal> {
        let list = {
            let mut db = self
                .writer
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            workflow_host::write_as(
                "projects",
                &mut db,
                &self.switches,
                &self.serving,
                &projects::COMMANDS,
                |host| plugin::commands(host, project.to_owned()),
            )?
        };
        if list.version != version {
            return Err(changed());
        }
        if let Some(code) = crate::layout::shell_unserved() {
            return Err(rejected(code));
        }
        let item = usize::try_from(line)
            .ok()
            .and_then(|at| list.items.get(at))
            .ok_or_else(|| rejected("terminal_command_unknown"))?;
        if item.problem.is_some() {
            return Err(rejected("terminal_command_refused"));
        }
        let keys =
            command_keys(&item.text, list.mode).ok_or_else(|| rejected("terminal_command_off"))?;
        let mode = match list.mode {
            CommandMode::TypeAndRun => "type_and_run",
            CommandMode::TypeOnly => "type_only",
            CommandMode::Off => return Err(rejected("terminal_command_off")),
        };
        let (root, paths) = agents.shell_place(project)?;
        let name = root
            .file_name()
            .ok_or_else(|| rejected("terminal_command_unknown"))?
            .to_string_lossy()
            .into_owned();
        let level = paths.policy().access;
        let (access, paths, place) = match place {
            Shown::Tab => (crate::layout::shell_access(level), paths, "tab"),
            Shown::Editor => {
                let paths = paths.in_editor(level).ok_or_else(changed)?;
                (level, paths, "editor")
            }
        };
        let access = access.id();
        let network = paths.policy().network.id();
        let mut hash = Sha256::new();
        for field in [
            project.as_bytes(),
            &version.to_le_bytes(),
            &line.to_le_bytes(),
            item.text.as_bytes(),
            name.as_bytes(),
            root.as_os_str().as_encoded_bytes(),
            &paths.sealed(),
            mode.as_bytes(),
            place.as_bytes(),
        ] {
            hash.update((field.len() as u64).to_le_bytes());
            hash.update(field);
        }
        let digest = hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let shown = json!({
            "line": item.text,
            "project": name,
            "folder": root.to_string_lossy(),
            "access": access,
            "network": network,
            "mode": mode,
        });
        Ok(Planned {
            shown,
            digest,
            keys,
            root,
            paths,
        })
    }
}
