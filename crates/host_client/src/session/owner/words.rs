use super::{Phase, Session};
use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use serde_json::{Value, json};

/// The most characters of one value on the sheet.
pub(super) const VALUE_CHARS_MAX: usize = 160;

/// The most projects searched for what an agent or question id belongs to.
const PROJECTS_SEARCHED_MAX: usize = 16;

/// The most pages of projects searched for a name or for what an id belongs to.
const PROJECT_PAGES_MAX: usize = 4;

/// The most projects in one page.
const PROJECT_PAGE: u16 = 32;

/// What the sheet says for one action: what it is, what it changes, and the input fields
/// shown as data, each with its label.
pub(super) struct Action {
    pub(super) capability: &'static str,
    pub(super) action: &'static str,
    pub(super) change: &'static str,
    fields: &'static [(&'static str, &'static str)],
}

macro_rules! actions {
    ($($capability:literal $action:literal $change:literal [$($field:literal $label:literal),*];)*) => {
        &[$(Action {
            capability: $capability,
            action: $action,
            change: $change,
            fields: &[$(($field, $label)),*],
        }),*]
    };
}

/// One row for every capability the shell can raise a sheet for.
pub(super) const ACTIONS: &[Action] = actions![
    "agent_desk.discard" "Discard an agent's changes"
        "The agent is stopped and its copy removed. Its changes are set aside, so you can restore them."
        ["id" "Agent"];
    "agent_desk.remove" "Remove a finished agent's copy"
        "The agent's separate copy of the project and its branch are deleted." ["id" "Agent"];
    "agent_desk.remove_leftover" "Delete a left over agent copy"
        "A copy no agent owns any more is deleted from the project."
        ["project" "Project", "name" "Left over copy"];
    "agent_desk.commit_owner_files" "Commit your own changed files"
        "Your uncommitted files are committed to the project with this message."
        ["project" "Project", "message" "Commit message"];
    "agent_desk.create_repository" "Make this project a git repository"
        "A first commit holds the files to commit. The files to leave out stay out of git."
        ["project" "Project", "commit" "Files to commit", "left_out" "Files to leave out"];
    "agent_desk.save_landing" "Change where accepted agent work goes"
        "Work you accept from now on lands this way." ["project" "Project", "landing" "Landing"];
    "app_settings.remove_plugin" "Remove an outside plugin" "The plugin is removed from the app."
        ["id" "Plugin"];
    "app_settings.set_channel" "Change the update channel"
        "The app takes its updates from this channel." ["channel" "Channel"];
    "app_settings.switch_plugin" "Turn a plugin on or off" "The app changes which plugins run."
        ["id" "Plugin", "on" "Change", "stop_runs" "Running work"];
    "app_settings.trust_plugin" "Trust an outside plugin"
        "The plugin may run with what it asks for, as long as its files stay as they are."
        ["id" "Plugin", "sha256" "Fingerprint"];
    "app_settings.unlock_essential" "Change the lock on essential plugins"
        "Decides whether the plugins the app needs can be turned off." ["on" "Turning them off"];
    "github.publish_approve" "Publish a project to GitHub"
        "The project is sent to this GitHub repository."
        ["project" "Project", "full_name" "Repository", "is_private" "Visibility",
         "lines" "Ignore lines"];
    "harness.sign_in" "Sign an account in" "The account is signed in with its maker."
        ["harness" "Harness", "account" "Account number"];
    "harness.sign_out" "Sign an account out" "The account is signed out."
        ["harness" "Harness", "account" "Account number"];
    "project_policy.save" "Change what this project's agents may reach"
        "The project's sandbox rules are replaced with these."
        ["project" "Project", "policy" "Access", "read_paths" "Extra folders to read",
         "hidden_paths" "Hidden paths"];
    "project_policy.save_full_access" "Give this project's agents Full access, with no sandbox"
        "Read the warning below first." ["project" "Project"];
    "projects.end_move" "Finish or undo a move of your projects folder"
        "A move that stopped part way is ended." ["finish" "What happens"];
    "projects.move_home" "Move your projects folder"
        "Every project moves into the folder you picked, which becomes your projects folder." [];
    "projects.move_project" "Move a project into your projects folder"
        "The project's folder is moved under the new folder name."
        ["project" "Project", "name" "New folder name"];
    "projects.overview_refresh" "Write a project's overview again"
        "An agent run replaces the overview." ["project" "Project"];
    "projects.remove" "Remove a project from CrazyAgent"
        "It leaves the app. Its folder and files stay." ["project" "Project"];
    "projects.roadmap_status_refresh" "Check a project's roadmap again"
        "An agent run updates where the roadmap stands." ["project" "Project"];
    "questions.answer" "Answer an agent's question" "Your answer is sent and the question closes."
        ["id" "Question", "picks" "Chosen option numbers", "comment" "Comment"];
    "questions.dismiss" "Dismiss a question" "The question closes without an answer."
        ["id" "Question"];
    "questions.dismiss_many" "Dismiss several questions" "They close without an answer."
        ["items" "Questions"];
    "sandbox.save_settings" "Change the sandbox settings"
        "Changes what limits what agents can reach." ["settings" "Settings"];
    "service.install" "Set up the login service"
        "The engine starts when you log in to this computer." [];
    "service.repair" "Repair the login service" "The engine's login service is set up again." [];
    "service.uninstall" "Remove the login service"
        "The engine no longer starts when you log in." [];
    "update.install" "Download and install an update" "This version of the app is installed."
        ["version" "Version"];
    "update.link_cli" "Set up the Terminal command"
        "Typing crazyagent in Terminal opens this app's terminal screens." [];
    "update.restart" "Restart into the update" "The app closes and opens the installed update." [];
    "update.restart_engine" "Restart the engine" "The work the engine is running ends." [];
    "workflow.cancel" "Stop a workflow run" "The run ends where it is." ["run" "Run"];
    "workflow.dismiss" "Close a failed workflow run" "The failed run is put away." ["run" "Run"];
    "workflow.retry" "Try a failed workflow run again" "The failed step runs again."
        ["run" "Run"];
    "workflow.start" "Start a workflow on a project" "Agents start working on the project."
        ["project" "Project", "workflow" "Workflow"];
    "secrets.put_from_owner" "Save a key you type"
        "The key is kept and sent only to the addresses listed below." [];
    "owner.set_projects_folder" "Choose your projects folder"
        "The folder you pick holds your projects from now on." [];
    "owner.new_project_folder" "Make a new project folder"
        "An empty folder with this name is made in your projects folder." [];
    "owner.copy_folder_in" "Copy a folder into your projects folder"
        "The folder you pick is copied into your projects folder." [];
    "owner.add_folder_in_place" "Add a folder as a project"
        "The folder you pick becomes a project where it is." [];
    "owner.trash_project" "Move a project's folder to the Trash"
        "The folder below and everything in it goes to the Trash." [];
];

/// The sheet's words for a capability. Input: its name. Output: its row, none when the shell
/// has no words for it and so raises no sheet.
pub(super) fn action_of(capability: &str) -> Option<&'static Action> {
    ACTIONS.iter().find(|row| row.capability == capability)
}

/// A supplied text as one line of data: line ends and tabs become spaces, control and format
/// characters are removed and a long text is cut with the number of characters left out.
/// Input: any text. Output: at most [`VALUE_CHARS_MAX`] characters of it and that count.
pub(super) fn data(text: &str) -> String {
    let mut line = text
        .chars()
        .map(|mark| {
            if matches!(mark, '\n' | '\r' | '\t' | '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                mark
            }
        })
        .filter(|mark| !hidden(*mark));
    let kept: String = line.by_ref().take(VALUE_CHARS_MAX).collect();
    match line.count() {
        0 => kept,
        more => format!("{kept} ({more} more characters)"),
    }
}

fn hidden(mark: char) -> bool {
    mark.is_control()
        || matches!(mark,
            '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e007f}')
}

/// Whether a plugin ships with the app.
pub(super) fn bundled(plugin: &str) -> bool {
    BUNDLED_GRANTS.iter().any(|grant| grant.plugin == plugin)
}

/// The words for one input value. Inputs: the field and its value. Output: the words, none
/// for a value that says nothing.
fn spoken(field: &str, value: &Value) -> Option<String> {
    let words = match (field, value) {
        ("on", Value::Bool(on)) => if *on { "Turn on" } else { "Turn off" }.to_owned(),
        ("stop_runs", Value::Bool(stop)) => stop.then(|| "Stop it".to_owned())?,
        ("is_private", Value::Bool(private)) => {
            if *private { "Private" } else { "Public" }.to_owned()
        }
        ("finish", Value::Bool(finish)) => if *finish {
            "Finish the move"
        } else {
            "Undo the move"
        }
        .to_owned(),
        ("items", Value::Array(items)) => items.len().to_string(),
        ("policy", Value::String(text)) => match serde_json::from_str(text) {
            Ok(policy @ Value::Object(_)) => return spoken("", &policy),
            _ => text.clone(),
        },
        ("policy", Value::Null) => "The app's default".to_owned(),
        (_, Value::String(text)) => text.clone(),
        (_, Value::Null) => return None,
        (_, Value::Array(items)) if items.is_empty() => return None,
        (_, Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map_or_else(|| item.to_string(), str::to_owned)
            })
            .collect::<Vec<_>>()
            .join(", "),
        (_, Value::Object(map)) => map
            .iter()
            .filter(|(_, value)| !value.is_null())
            .map(|(name, value)| {
                let value = value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_owned);
                format!("{}: {}", name.replace('_', " "), value.replace('_', " "))
            })
            .collect::<Vec<_>>()
            .join(", "),
        (_, other) => other.to_string(),
    };
    Some(words)
}

/// The item of a reply's list with this id, as a number or a text.
fn item<'a>(reply: &'a Value, id: &Value) -> Option<&'a Value> {
    reply["items"]
        .as_array()?
        .iter()
        .find(|item| item["id"] == *id)
}

impl Session {
    /// A read the shell makes for its own words. Inputs: the bundled screen whose reads are
    /// used, the capability and its input. Output: the value, none when the host refused.
    async fn held(&self, screen: &str, capability: &str, input: Value) -> Option<Value> {
        let read = self.call(screen, Phase::Render, capability, &input);
        let mut answer = Box::pin(read).await;
        let value = answer["reply"]["ok"].take();
        (!value.is_null()).then_some(value)
    }

    /// The host's projects as id and name, up to [`PROJECT_PAGES_MAX`] pages.
    async fn projects(&self) -> Vec<(String, String)> {
        let mut found: Vec<(String, String)> = Vec::new();
        for _ in 0..PROJECT_PAGES_MAX {
            let after = found.last().map(|(id, _)| id.as_str());
            let input = json!({ "after": after, "limit": PROJECT_PAGE });
            let Some(page) = self.held("projects-ui", "projects.list", input).await else {
                break;
            };
            let held = page["items"].as_array().into_iter().flatten();
            let before = found.len();
            found.extend(held.filter_map(|project| {
                let id = project["id"].as_str()?.to_owned();
                Some((id, project["name"].as_str()?.to_owned()))
            }));
            if page["more"] != true || found.len() == before {
                break;
            }
        }
        found
    }

    /// The rows for an agent the host holds: its project and task. Inputs: the projects and
    /// the agent's id.
    async fn agent_rows(
        &self,
        projects: &[(String, String)],
        id: &Value,
    ) -> Option<Vec<(&'static str, String)>> {
        for (project, name) in projects.iter().take(PROJECTS_SEARCHED_MAX) {
            for list in ["agent_desk.list", "agent_desk.finished"] {
                let input = json!({ "project": project, "after": 0 });
                let Some(page) = self.held("agents-ui", list, input).await else {
                    continue;
                };
                if let Some(agent) = item(&page, id) {
                    let task = agent["task"].as_str()?.to_owned();
                    return Some(vec![("Project", name.clone()), ("Agent's task", task)]);
                }
            }
        }
        None
    }

    /// The rows for a question the host holds: its project, its text and the options picked.
    async fn question_rows(
        &self,
        projects: &[(String, String)],
        id: &Value,
        picks: &Value,
    ) -> Option<Vec<(&'static str, String)>> {
        for (project, name) in projects.iter().take(PROJECTS_SEARCHED_MAX) {
            let input = json!({ "project": project, "after": null });
            let Some(page) = self.held("questions-ui", "questions.list", input).await else {
                continue;
            };
            if let Some(question) = item(&page, id) {
                let text = question["question"].as_str()?.to_owned();
                let mut rows = vec![("Project", name.clone()), ("Question", text)];
                for pick in picks.as_array().into_iter().flatten() {
                    let at = usize::try_from(pick.as_u64()?).ok()?;
                    let option = question["options"].get(at)?.as_str()?.to_owned();
                    rows.push(("Chosen answer", option));
                }
                return Some(rows);
            }
        }
        None
    }

    /// The rows for a workflow run the host holds: its project and workflow.
    async fn run_rows(
        &self,
        projects: &[(String, String)],
        run: &Value,
    ) -> Option<Vec<(&'static str, String)>> {
        let input = json!({ "run": run });
        let view = self.held("projects-ui", "workflow.status", input).await?;
        let project = view["project"].as_str()?;
        let name = projects.iter().find(|(id, _)| id == project)?.1.clone();
        let workflow = view["workflow"].as_str()?.to_owned();
        Some(vec![("Project", name), ("Workflow", workflow)])
    }

    /// The sheet's rows for one call, each a label and a value that is data. A project, agent,
    /// question or run is named as the host holds it, and by what the call sent when the host
    /// does not. Inputs: the action and the call's input. Output: the rows.
    pub(super) async fn rows(&self, action: &Action, input: &Value) -> Value {
        let needs_projects = action
            .fields
            .iter()
            .any(|(field, _)| matches!(*field, "project" | "id" | "run"));
        let agent = action.capability.starts_with("agent_desk.");
        let question = action.capability.starts_with("questions.");
        let projects = if needs_projects && !action.capability.starts_with("app_settings.") {
            self.projects().await
        } else {
            Vec::new()
        };
        let mut rows: Vec<(&str, String)> = Vec::new();
        let mut answered_by_text = false;
        for &(field, label) in action.fields {
            if field == "picks" && answered_by_text {
                continue;
            }
            let value = &input[field];
            let held = match field {
                "id" if agent => self.agent_rows(&projects, value).await,
                "id" if question => {
                    let picks = &input["picks"];
                    let held = self.question_rows(&projects, value, picks).await;
                    answered_by_text = held.is_some();
                    held
                }
                "run" => self.run_rows(&projects, value).await,
                _ => None,
            };
            if let Some(held) = held {
                rows.extend(held);
                continue;
            }
            let unlocking = action.capability == "app_settings.unlock_essential";
            let said = match value.as_bool() {
                Some(true) if unlocking => Some("Allowed".to_owned()),
                Some(false) if unlocking => Some("Not allowed".to_owned()),
                _ => spoken(field, value),
            };
            let Some(mut words) = said else {
                continue;
            };
            let mut label = label;
            if field == "project" {
                let name = projects.iter().find(|(id, _)| *id == words);
                if let Some((_, name)) = name {
                    words = name.clone();
                }
            }
            if label == "Plugin" {
                label = if bundled(&words) {
                    "Built-in plugin"
                } else {
                    "Outside plugin"
                };
            }
            rows.push((label, words));
        }
        let rows = rows
            .into_iter()
            .map(|(label, value)| json!([label, data(&value)]));
        Value::Array(rows.collect())
    }
}
