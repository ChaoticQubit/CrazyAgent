//! The plan of one command of a project's Install and use tab, and the typing of the one
//! the owner confirmed. The host reads the line itself; no client sends a command's text.

use std::path::PathBuf;

use crazyagent_plugin_projects as plugin;
use kernel_processes::exec::Size;
use sdk::Refusal;
use sdk::generated::projects::{self, CommandMode};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::Dispatch;
use crate::agents::AgentCaps;
use crate::agents::terminal::command_keys;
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

/// What the owner is shown, and the place the shell opens at.
struct Planned {
    shown: Value,
    digest: String,
    keys: Vec<u8>,
    root: PathBuf,
    paths: LaunchPaths,
}

fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

impl Dispatch {
    /// Serves a command action. Input: the terminal action. Output: the reply, or none for
    /// an action that is not one of these.
    pub(super) fn command(&self, action: &Value) -> Option<Vec<u8>> {
        let name = action.get("do").and_then(Value::as_str)?;
        if !matches!(name, "command_plan" | "command") {
            return None;
        }
        let reply = self.served(action).unwrap_or_else(|refusal| {
            let code = match refusal {
                Refusal::Rejected { code } | Refusal::Failed { code } => code,
                _ => "terminal_refused".to_owned(),
            };
            eprintln!("terminal_command_refusal code={code}");
            json!({ "refused": code })
        });
        Some(reply.to_string().into_bytes())
    }

    fn served(&self, action: &Value) -> Result<Value, Refusal> {
        let agents = self
            .agents
            .as_deref()
            .ok_or_else(|| rejected("terminal_unserved"))?;
        let asked = Asked::deserialize(action).map_err(|_| rejected("terminal_action_invalid"))?;
        match asked {
            Asked::CommandPlan {
                project,
                version,
                line,
            } => {
                let planned = self.planned(agents, &project, version, line)?;
                let mut shown = planned.shown;
                shown["digest"] = planned.digest.into();
                Ok(json!({ "plan": shown }))
            }
            Asked::Command {
                project,
                version,
                line,
                digest,
                rows,
                cols,
            } => {
                let planned = self.planned(agents, &project, version, line)?;
                if planned.digest != digest {
                    return Err(rejected("terminal_command_changed"));
                }
                let size = Size { rows, cols };
                let id = agents.typed_shell(
                    &project,
                    &planned.root,
                    planned.paths.policy(),
                    size,
                    &planned.keys,
                )?;
                Ok(json!({ "terminal": id }))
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
            return Err(rejected("terminal_command_changed"));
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
        let access = crate::layout::shell_access(paths.policy().access).id();
        let network = paths.policy().network.id();
        let mut hash = Sha256::new();
        for field in [
            project.as_bytes(),
            &version.to_le_bytes(),
            &line.to_le_bytes(),
            item.text.as_bytes(),
            name.as_bytes(),
            root.as_os_str().as_encoded_bytes(),
            access.as_bytes(),
            network.as_bytes(),
            mode.as_bytes(),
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
