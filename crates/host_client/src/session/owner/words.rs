use super::parts::{self, Sheet};
use super::{Phase, Session};
use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use kernel_plugin_host::shipped;
use serde_json::{Value, json};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::time::Instant;

/// How long all the lookups that name what a sheet is about may take together.
const NAMING: Duration = Duration::from_secs(2);

/// The input fields with no row: a revision or digest the host checks and writes nowhere, and
/// the warning the sheet shows as its own words.
const ROWLESS: [(&str, &str); 9] = [
    ("agent_desk.create_repository", "digest"),
    ("agent_desk.discard_without", "tree"),
    ("mcp.approve", "version"),
    ("project_policy.save", "version"),
    ("project_policy.save_full_access", "version"),
    ("project_policy.save_full_access", "access_warning"),
    ("questions.answer", "version"),
    ("questions.dismiss", "version"),
    ("sandbox.save_settings", "version"),
];

/// What the row that counts a change's files is called.
pub(super) const FILES: &str = "Changed files";

/// How long the read of what a large change holds may take.
const READING: Duration = Duration::from_secs(20);

/// The host's refusal while it still reads a change, on which it is asked again.
const STILL_READ: &str = "agents_changes_reading";

/// How long after such a refusal it is asked again.
const ASKED_AGAIN: Duration = Duration::from_millis(100);

/// A workflow start input that carries nothing, as it is on the wire.
const NO_START_INPUT: &str = "AAAAAA==";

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
    pub(super) fields: &'static [(&'static str, &'static str)],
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
    "agent_desk.accept_unshown" "Accept changes that are too large to show in full"
        "This change is too large to show in full. All of it lands on your branch."
        ["id" "Agent", "tree" "Changed files", "message" "Commit message"];
    "agent_desk.discard" "Discard an agent's changes"
        "The agent is stopped and its copy removed. Its changes are set aside, so you can restore them, with the files Git ignores, such as .env. Not kept: ignored folders that tools make again, such as installed npm packages, target, dist and build. If anything else cannot be kept, nothing is discarded and you are shown a list of it first."
        ["id" "Agent"];
    "agent_desk.discard_without" "Discard an agent's changes without some files"
        "The agent is stopped and its copy deleted. Its changes are set aside, so you can restore them. What is listed here cannot be set aside. It is deleted and cannot come back. Ignored folders that tools make again, such as installed npm packages, target, dist and build, are deleted too."
        ["id" "Agent", "files" "Lost for good"];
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
    "editor.approve_extension" "Approve an editor extension"
        "This project's editor gets this exact version. An extension reads and changes the files the editor can reach."
        ["project" "Project", "id" "Extension", "version" "Version"];
    "mcp.approve" "Approve an MCP server"
        "Agents you start from now on get this server. A command runs inside their sandbox, which can read the folder its program is in, or with your own permissions in a project with Full access. Agents can read the keys of a command, and never those of an address. Approving an address on this computer opens it to everything the agent runs. With no project named, every project gets it."
        ["id" "Server", "runs" "Command and arguments", "url" "Address", "keys" "Keys it is given",
         "project" "Project"];
    "packs.add_hooks" "Approve hooks"
        "Agents you start from now on run these commands on their own, at the moments named here. A command runs inside the agent's sandbox, or with your own permissions in a project with Full access, and reaches what the agent reaches. Where a command names the plugin's own folder, it gets the app's copy of it, which an agent in a sandbox can't change. With no project named, agents in every project run them."
        ["name" "Hooks of", "project" "Project", "hooks" "Hook",
         "folder" "Fingerprint of the app's copy"];
    "packs.import_skills" "Import skills"
        "The app keeps its own copy of each skill named below and gives it to the agents you start from now on. Only the name and description of each skill are shown here. The rest of its files come along unread. Files and folders with names that look like keys are left out, except Markdown files named for keys or tokens, such as api-keys.md. Hidden files are left out too, except the .claude-plugin and .codex-plugin folders at the top."
        ["project" "Project", "skills" "Skill"];
    "github.clone" "Clone a GitHub repository"
        "The repository is copied from GitHub into your projects folder."
        ["full_name" "Repository"];
    "github.publish_approve" "Publish a project to GitHub"
        "This repository is made on GitHub, what is named here is sent to it, and your rules for new repositories are set on it: the ones you chose are turned on, and the others are turned off."
        ["project" "Project", "account" "GitHub account", "full_name" "Repository",
         "is_private" "Visibility", "description" "Description", "sends" "What is sent",
         "docs" "Also send the docs folder", "older" "App files that only older commits hold",
         "older_count" "How many of those", "lines" "Ignore lines"];
    "github.set_rule" "Change a rule of a GitHub repository"
        "The rule is changed on GitHub for this project's repository."
        ["project" "Project", "rule" "Rule", "on" "Change"];
    "harness.choose_path" "Choose which file runs a harness"
        "Agents and sign-ins of this harness run this file. With no file named, the one the app finds runs."
        ["id" "Harness", "path" "File"];
    "harness.sign_in" "Sign an account in" "The account is signed in with its maker."
        ["harness" "Harness", "account" "Account number", "device_code" "Sign-in"];
    "harness.sign_out" "Sign an account out" "The account is signed out."
        ["harness" "Harness", "account" "Account number"];
    "project_policy.save" "Change what this project's agents may reach"
        "The project's sandbox rules are replaced with these."
        ["project" "Project", "policy" "Access rules", "read_paths" "Extra read-only folders",
         "hidden_paths" "Folders agents can't open"];
    "project_policy.save_full_access" "Give this project's agents Full access, with no sandbox"
        "Agents in this project will run with no sandbox."
        ["project" "Project", "policy" "Access rules", "read_paths" "Extra read-only folders",
         "hidden_paths" "Folders agents can't open"];
    "model.allow_spend" "Let free resets be used with less asking"
        "Free resets can then be used without asking you each time. A used reset can't be taken back."
        ["field" "Setting", "value" "New value"];
    "model.spend_reset" "Use a free reset"
        "One of this account's free resets is used now, so its limits start over. This can't be undone."
        ["account" "Account"];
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
        "It leaves the app and its notes are deleted. Its folder and files stay."
        ["project" "Project"];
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
        ["project" "Project", "workflow" "Workflow", "input" "Workflow input"];
    "mcp.save_secret" "Save a key for an MCP server"
        "A key for a command can be read by the agents that use the server. A key for an address is sent to that address alone, and agents never see it. It is kept in your system's key store."
        ["id" "Server", "name" "Key name", "reaches" "Command or address"];
    "secrets.put_from_owner" "Save a key you type"
        "The key is kept and sent only to the addresses listed below." [];
    "owner.set_projects_folder" "Choose your projects folder"
        "The folder you pick holds your projects from now on." [];
    "owner.new_project_folder" "Make a new project folder"
        "An empty folder with this name is made in your projects folder, with an empty first commit so agents can work in it." [];
    "owner.new_demo_folder" "Make the demo project's folder"
        "A small web page is made in a new folder in your projects folder." [];
    "owner.copy_folder_in" "Copy a folder into your projects folder"
        "The folder you pick is copied into your projects folder." [];
    "owner.add_folder_in_place" "Add a folder as a project"
        "The folder you pick becomes a project where it is." [];
    "owner.keep_folder" "Keep a copy of a folder"
        "The app keeps its own copy of the folder you pick." [];
    "owner.trash_project" "Move a project's folder to the Trash"
        "The folder below and everything in it goes to the Trash." [];
    "owner.move_project" "Move this project into your projects folder"
        "The project's folder moves. Nothing in it is deleted." [];
    "owner.copy_project" "Copy this project into your projects folder"
        "The project's folder is copied, checked against the original." [];
    "owner.choose_project_folder" "Use this folder as the project"
        "The project is this folder from now on. No folder is moved or deleted." [];
];

/// The sheet's words for a capability. Input: its name. Output: its row, none when the shell
/// has no words for it and so raises no sheet.
pub(super) fn action_of(capability: &str) -> Option<&'static Action> {
    ACTIONS.iter().find(|row| row.capability == capability)
}

/// Whether a plugin ships with the app.
pub(super) fn bundled(plugin: &str) -> bool {
    BUNDLED_GRANTS.iter().any(|grant| grant.plugin == plugin)
        || shipped::bundled().iter().any(|(name, _)| *name == plugin)
}

/// The words for a yes or no field.
fn yes_no(capability: &str, field: &str, on: bool) -> &'static str {
    let (yes, no) = match field {
        "on" if capability == "app_settings.unlock_essential" => ("Allowed", "Not allowed"),
        "on" => ("Turn on", "Turn off"),
        "stop_runs" => (
            "Stop it",
            "Not stopped. Its later calls to the plugin are refused",
        ),
        "is_private" => ("Private", "Public"),
        "finish" => ("Finish the move", "Undo the move"),
        "device_code" => ("With a sign-in code", "In the browser"),
        _ => ("Yes", "No"),
    };
    if on { yes } else { no }
}

/// The words of the two spend settings a sheet loosens, the sent word for any other.
fn choice_words(word: &str) -> &str {
    match word {
        "spend_confirm" => "Spend confirmation",
        "all_limited" => "When every pool account is limited",
        "one_click" => "One click",
        "auto_spend" => "Spend on its own",
        other => other,
    }
}

/// The rows for one input field the host holds no name for.
fn plain(sheet: &mut Sheet, action: &Action, field: &str, label: &'static str, value: &Value) {
    match (field, value) {
        ("policy", _) => parts::policy(sheet, value),
        ("landing", _) => parts::landing(sheet, value),
        ("settings", _) => parts::sandbox(sheet, value),
        ("hooks", _) => parts::hooks(sheet, label, value),
        ("skills", _) => parts::skills(sheet, label, value),
        ("input", _) => sheet.unnamed |= value != NO_START_INPUT,
        ("field" | "value", Value::String(word)) if action.capability == "model.allow_spend" => {
            sheet.say(label, choice_words(word));
        }
        ("picks", Value::Array(picks)) if !picks.is_empty() => {
            for pick in picks {
                let counted = pick.as_u64().and_then(|at| at.checked_add(1));
                let number = counted.map_or_else(|| pick.to_string(), |at| at.to_string());
                sheet.say(label, number);
            }
        }
        ("project", Value::Null) if action.capability == super::skills::IMPORT => {
            sheet.say(label, "Every project");
        }
        (_, Value::Null) => {}
        (_, Value::Bool(on)) => sheet.say(label, yes_no(action.capability, field, *on)),
        (_, Value::String(text)) if text.is_empty() => sheet.say(label, "None"),
        (_, Value::String(text)) => sheet.say(label, text.as_str()),
        (_, Value::Number(number)) => sheet.say(label, number.to_string()),
        _ => parts::list(sheet, label, value),
    }
}

/// The answers after which a free reset was used.
const RESET_USED: [&str; 2] = ["reset", "already_redeemed"];

/// The answers after which a free reset may have been used.
const RESET_MAYBE_USED: [&str; 2] = ["usage_reset_likely_used", "usage_spend_signed_out_unknown"];

/// What the sheet for a free reset says when the account's last one is under an hour old.
/// Inputs: the account's row of `model.resets` and the time. Output: it, none for an older,
/// open or unused one.
pub(super) fn used_lately(item: &Value, now_ms: u64) -> Option<String> {
    let ended: u64 = item["settled_ms"].as_str()?.parse().ok()?;
    let minutes = now_ms.saturating_sub(ended) / 60_000;
    let outcome = item["outcome"].as_str()?;
    let unsure = RESET_MAYBE_USED.contains(&outcome);
    let spent = unsure || RESET_USED.contains(&outcome);
    if item["state"] != "settled" || !spent || minutes >= 60 {
        return None;
    }
    let when = match minutes {
        0 => "less than a minute".to_owned(),
        1 => "1 minute".to_owned(),
        more => format!("{more} minutes"),
    };
    let own = item["origin"] == "auto";
    Some(match (unsure, own) {
        (false, true) => {
            format!("CrazyAgent used one on its own {when} ago. This would be a second one")
        }
        (false, false) => format!("You used one {when} ago. This would be a second one"),
        (true, true) => {
            format!("CrazyAgent's try {when} ago may have used one. This could be a second one")
        }
        (true, false) => {
            format!("Your try {when} ago may have used one. This could be a second one")
        }
    })
}

/// The item of a reply's list with this id, as a number or a text.
fn item<'a>(reply: &'a Value, id: &Value) -> Option<&'a Value> {
    reply["items"]
        .as_array()?
        .iter()
        .find(|item| item["id"] == *id)
}

impl Session {
    /// A read the shell makes for its own words, asked again while the host still reads a
    /// change. Inputs: when naming ends, the bundled screen whose reads are used, the
    /// capability and its input. Output: the value, none when the host refused or the time ran
    /// out.
    async fn held(
        &self,
        until: Instant,
        screen: &str,
        capability: &str,
        input: Value,
    ) -> Option<Value> {
        loop {
            if Instant::now() >= until {
                return None;
            }
            let read = Box::pin(self.call(screen, Phase::Render, capability, &input));
            let mut answer = tokio::time::timeout_at(until, read).await.ok()?;
            if answer["reply"]["refused"]["code"] == STILL_READ {
                tokio::time::sleep(ASKED_AGAIN).await;
                continue;
            }
            let value = answer["reply"]["ok"].take();
            return (!value.is_null()).then_some(value);
        }
    }

    /// The host's projects as id and name, up to [`PROJECT_PAGES_MAX`] pages.
    async fn projects(&self, until: Instant) -> Vec<(String, String)> {
        let mut found: Vec<(String, String)> = Vec::new();
        for _ in 0..PROJECT_PAGES_MAX {
            let after = found.last().map(|(id, _)| id.as_str());
            let input = json!({ "after": after, "limit": PROJECT_PAGE });
            let held = self
                .held(until, "projects-ui", "projects.list", input)
                .await;
            let Some(page) = held else {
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

    /// The rows for an agent the host holds: its project and task. Inputs: when naming ends,
    /// the projects and the agent's id.
    async fn agent_rows(
        &self,
        until: Instant,
        projects: &[(String, String)],
        id: &Value,
    ) -> Option<Vec<(&'static str, String)>> {
        for (project, name) in projects.iter().take(PROJECTS_SEARCHED_MAX) {
            for list in ["agent_desk.list", "agent_desk.finished"] {
                let input = json!({ "project": project, "after": 0 });
                let Some(page) = self.held(until, "agents-ui", list, input).await else {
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

    /// The questions of each project the host holds, with the project's name.
    async fn question_pages(
        &self,
        until: Instant,
        projects: &[(String, String)],
        wanted: &[&Value],
    ) -> Vec<(String, Value)> {
        let mut pages: Vec<(String, Value)> = Vec::new();
        for (project, name) in projects.iter().take(PROJECTS_SEARCHED_MAX) {
            let found = |id: &&Value| pages.iter().any(|(_, page)| item(page, id).is_some());
            if wanted.iter().all(found) {
                break;
            }
            let input = json!({ "project": project, "after": null });
            let held = self.held(until, "questions-ui", "questions.list", input);
            if let Some(page) = held.await {
                pages.push((name.clone(), page));
            }
        }
        pages
    }

    /// The rows for a question the host holds: its project, its text and the options picked.
    async fn question_rows(
        &self,
        until: Instant,
        projects: &[(String, String)],
        id: &Value,
        picks: &Value,
    ) -> Option<Vec<(&'static str, String)>> {
        let pages = self.question_pages(until, projects, &[id]).await;
        let (name, question) = pages
            .iter()
            .find_map(|(name, page)| Some((name, item(page, id)?)))?;
        let text = question["question"].as_str()?.to_owned();
        let mut rows = vec![("Project", name.clone()), ("Question", text)];
        for pick in picks.as_array().into_iter().flatten() {
            let at = usize::try_from(pick.as_u64()?).ok()?;
            let option = question["options"].get(at)?.as_str()?.to_owned();
            rows.push(("Chosen answer", option));
        }
        Some(rows)
    }

    /// One row for each question of a list, by its text when the host holds it.
    async fn listed_questions(
        &self,
        sheet: &mut Sheet,
        until: Instant,
        projects: &[(String, String)],
        items: &[Value],
    ) {
        let wanted: Vec<&Value> = items.iter().map(|entry| &entry["id"]).collect();
        let pages = self.question_pages(until, projects, &wanted).await;
        for entry in items {
            let keys = entry.as_object().into_iter().flatten();
            sheet.unnamed |= keys
                .into_iter()
                .any(|(key, _)| !["id", "version"].contains(&key.as_str()));
            let text = pages
                .iter()
                .find_map(|(_, page)| item(page, &entry["id"])?["question"].as_str());
            match text {
                Some(text) => sheet.say("Question", text),
                None => sheet.say("Question", format!("Number {}", entry["id"])),
            }
        }
    }

    /// The rows for a workflow run the host holds: its project and workflow.
    async fn run_rows(
        &self,
        until: Instant,
        projects: &[(String, String)],
        run: &Value,
    ) -> Option<Vec<(&'static str, String)>> {
        let input = json!({ "run": run });
        let held = self.held(until, "projects-ui", "workflow.status", input);
        let view = held.await?;
        let project = view["project"].as_str()?;
        let name = projects.iter().find(|(id, _)| id == project)?.1.clone();
        let workflow = view["workflow"].as_str()?.to_owned();
        Some(vec![("Project", name), ("Workflow", workflow)])
    }

    /// The rows for a change too large to show: the branch it goes to, how many files it
    /// changes and its links, programs and submodules. Inputs: the agent's id and the tree
    /// the owner accepts. Output: the rows, or one that says why there are none.
    async fn large_rows(&self, id: &Value, tree: &Value) -> Vec<(&'static str, String)> {
        let until = Instant::now() + READING;
        let input = json!({ "id": id, "after": 0 });
        let read = self.held(until, "changes-ui", "agent_desk.diff", input);
        let Some(read) = read.await else {
            return vec![(FILES, "They could not be read".to_owned())];
        };
        if read["tree"] != *tree {
            let moved = "They are no longer the ones you read. Nothing will be accepted";
            return vec![(FILES, moved.to_owned())];
        }
        parts::large(&read).unwrap_or_else(|| vec![(FILES, "They could not be read".to_owned())])
    }

    /// The rows for a free reset: the account by the name the host holds, how many resets it
    /// holds and whether one was used within the hour. Inputs: when naming ends and the account.
    async fn reset_rows(&self, until: Instant, account: &Value) -> Vec<(&'static str, String)> {
        let named = json!({ "account": account });
        let profile = self.held(until, "usage-ui", "model.profile", named).await;
        let name = profile.and_then(|profile| {
            let name = profile["name"].as_str()?;
            let provider = profile["provider_name"].as_str()?;
            Some(format!("{name} ({provider})"))
        });
        let number = account.as_str().unwrap_or_default();
        let resets = self
            .held(until, "usage-ui", "model.resets", json!({}))
            .await;
        let held = resets.as_ref().and_then(|list| {
            let items = list["items"].as_array()?;
            items.iter().find(|item| item["account"] == *account)
        });
        let count = held.and_then(|item| item["count"].as_u64());
        let used = match count {
            Some(count) => format!("1 free reset of the {count} this account holds"),
            None => "1 free reset. How many it holds is not known".to_owned(),
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now_ms = now.map_or(0, |since| since.as_millis() as u64);
        let before = held.and_then(|item| used_lately(item, now_ms));
        let name = name.unwrap_or_else(|| format!("Account number {number}"));
        let mut rows = vec![("Account", name), ("What is used", used)];
        rows.extend(before.map(|words| ("Just used", words)));
        rows
    }

    /// The sheet's rows for one call. A project, agent, question or run is named as the host
    /// holds it, and by what the call sent when the host does not or takes longer than
    /// [`NAMING`]. Inputs: the action and the call's input. Output: the rows, and whether the
    /// input holds anything no row names.
    pub(super) async fn rows(&self, action: &Action, input: &Value) -> Sheet {
        let until = Instant::now() + NAMING;
        let needs_projects = action
            .fields
            .iter()
            .any(|(field, _)| matches!(*field, "project" | "id" | "run" | "items"));
        let agent = action.capability.starts_with("agent_desk.");
        let question = action.capability.starts_with("questions.");
        let projects = if needs_projects && !action.capability.starts_with("app_settings.") {
            self.projects(until).await
        } else {
            Vec::new()
        };
        let mut sheet = Sheet::default();
        let sent = input.as_object().into_iter().flatten();
        sheet.unnamed = sent.into_iter().any(|(key, _)| {
            !action.fields.iter().any(|(field, _)| field == key)
                && !ROWLESS.contains(&(action.capability, key.as_str()))
        });
        let mut answered_by_text = false;
        for &(field, label) in action.fields {
            let Some(value) = input.get(field) else {
                continue;
            };
            if field == "picks" && answered_by_text {
                continue;
            }
            let held = match field {
                "id" if agent => self.agent_rows(until, &projects, value).await,
                "id" if question => {
                    let picks = &input["picks"];
                    let held = self.question_rows(until, &projects, value, picks).await;
                    answered_by_text = held.is_some();
                    held
                }
                "tree" if agent => Some(self.large_rows(&input["id"], value).await),
                "run" => self.run_rows(until, &projects, value).await,
                "account" if action.capability == "model.spend_reset" => {
                    Some(self.reset_rows(until, value).await)
                }
                _ => None,
            };
            if let Some(held) = held {
                sheet.rows.extend(held);
                continue;
            }
            if let ("items", Some(items)) = (field, value.as_array()) {
                self.listed_questions(&mut sheet, until, &projects, items)
                    .await;
                continue;
            }
            if field == "project"
                && let Some((_, name)) = projects.iter().find(|(id, _)| value == id.as_str())
            {
                sheet.say(label, name.as_str());
                continue;
            }
            let label = match (label, value.as_str()) {
                ("Plugin", Some(name)) if bundled(name) => "Built-in plugin",
                ("Plugin", _) => "Outside plugin",
                _ => label,
            };
            if field == "stop_runs" && input["on"] == true && value == false {
                continue;
            }
            plain(&mut sheet, action, field, label, value);
        }
        sheet
    }
}
