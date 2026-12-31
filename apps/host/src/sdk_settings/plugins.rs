use super::{failed, rejected};
use crate::sdk_storage::HostLog;
use crate::security_caps::absent;
use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use kernel_plugin_host::permission::{BundledGrant, Tier};
use kernel_plugin_host::registry::{self, Engine, Switch};
use kernel_plugin_host::store::Keys;
use kernel_plugin_host::store_log;
use kernel_plugin_host::usage::{TurnOff as Runs, Usage};
use kernel_storage::StorageError;
use sdk::Refusal;
use sdk::generated::settings::{
    PluginOrigin, PluginPage, PluginPermission, PluginRow, PluginState, TurnOff,
};
use std::path::Path;

/// Plugins whose switch stays on: off, nothing could switch `settings-ui` back, and nothing
/// the host runs would change for the other two.
const STAY_ON: [&str; 3] = ["settings-ui", "keys-help", "terminals-ui"];

/// A key store for a switch, which saves no key: every use of it fails.
const NO_KEYS: Keys = Keys {
    saved: |_, _, _| Err(()),
    account: |_, _| Err(()),
    replace: |_, _, _, _| Err(()),
    remove: |_, _, _| Err(()),
    read: |_, _, _| Err(()),
    sweep: |_, _| Err(()),
    new_ref: || Err("app_plugins_unavailable"),
};

fn essential(grant: &BundledGrant) -> bool {
    grant.essential || STAY_ON.contains(&grant.plugin)
}

/// What the owner calls a bundled plugin.
fn name(plugin: &str) -> &str {
    match plugin {
        "agents" => "Agents",
        "agents-ui" => "Agents pages",
        "app-settings" => "Saving your settings",
        "changes-ui" => "Changes page",
        "comms" => "Agent messages",
        "context" => "Context",
        "context-ui" => "Context and Process pages",
        "dashboard-ui" => "Home cards",
        "first-run-ui" => "First set-up",
        "guide-ui" => "Learning guide",
        "github" => "GitHub",
        "github-ui" => "GitHub pages",
        "harnesses" => "Harnesses",
        "installers" => "Tool installs",
        "installers-ui" => "Harnesses page",
        "keys-help" => "Keyboard shortcuts",
        "mcp" => "MCP servers",
        "memory" => "Memory",
        "mcp-ui" => "MCP servers page",
        "memory-ui" => "Memory page",
        "model-access" => "Accounts and models",
        "models-ui" => "Accounts and Pools pages",
        "packs" => "Skills and hooks",
        "packs-ui" => "Skills and hooks page",
        "project-ui" => "Project pages",
        "projects" => "Projects",
        "projects-ui" => "Project list",
        "ide-ui" => "IDE page",
        "questions-ui" => "Questions page",
        "settings-ui" => "Settings pages",
        "terminals-ui" => "Terminals page",
        "usage-ui" => "Metrics page",
        "workflow" => "Research and planning runs",
        other => other,
    }
}

/// What a permission lets a plugin do, in the owner's words; none for one with no words yet.
pub(super) fn words(permission: &str) -> Option<&'static str> {
    Some(match permission {
        "agent_desk.confirm" => "Ask you to approve what happens to an agent's work",
        "agent_desk.events" => "Hear when agents change",
        "agent_desk.read" => "See agents and their work",
        "agent_desk.write" => "Start, message and stop agents",
        "agents.manage" => "Run agent programs",
        "agents.read" => "See running agent programs",
        "app_settings.write" => "Change app settings",
        "context.edit" => "Change what agents are told",
        "context.read" => "See what agents are told",
        "context_rows.read" => "Read saved context",
        "context_rows.write" => "Save context",
        "editor.approve" => "Approve extensions for the code editor",
        "editor.read" => "See the code editor's extensions",
        "folders.read" => "Read the folders it keeps",
        "folders.write" => "Change the folders it keeps",
        "fs.move" => "Move your projects folder",
        "fs.watch" => "Watch your projects folder",
        "git_publish.read" => "See what a publish to GitHub would send",
        "git_publish.write" => "Prepare and send a project you approved to GitHub",
        "git_remote.write" => "Clone repositories",
        "github.account" => "Sign in to GitHub",
        "github.clone" => "Start a clone from GitHub",
        "github.events" => "Hear when GitHub changes",
        "github.publish" => "Prepare a publish to GitHub, which you approve on a sheet",
        "github.read" => "See your GitHub sign-in and repositories",
        "harness.events" => "Hear when harnesses change",
        "harness.read" => "See your harnesses",
        "harness.write" => "Change your harnesses",
        "installer.events" => "Hear when installs change",
        "installer.read" => "See what is installed",
        "installer.settings_write" => "Change how tools are installed",
        "installer.write" => "Install and remove tools",
        "message_rows.read" => "Read agent messages",
        "message_rows.write" => "Save agent messages",
        "mcp.confirm" => "Approve an MCP server",
        "mcp.events" => "Hear when MCP servers change",
        "mcp.read" => "See your MCP servers",
        "mcp.write" => "Add and change MCP servers",
        "memory.events" => "Hear when your notes change",
        "memory.read" => "See your notes",
        "memory.write" => "Add and change your notes",
        "packs.confirm" => "Approve hooks and import skills",
        "packs.events" => "Hear when skills and hooks change",
        "packs.read" => "See your skills and hooks",
        "packs.write" => "Add skills, and switch and remove skills and hooks",
        "model.events" => "Hear when accounts and pools change",
        "model.pick" => "Choose a model for a run",
        "model.read" => "See accounts, pools and usage",
        "model.write" => "Change accounts and pools",
        "model_rows.probe" => "Check that an account works",
        "model_rows.read" => "Read saved accounts and pools",
        "model_rows.write" => "Save accounts and pools",
        "net.request" => "Connect to the internet",
        "process.install" => "Run installers",
        "programs.find" => "Find programs on this computer",
        "project_policy.read" => "See what agents may reach",
        "project_policy.write" => "Change what agents may reach",
        "projects.events" => "Hear when projects change",
        "projects.move" => "Move your projects folder",
        "projects.read" => "See your projects",
        "projects.remove" => "Remove a project",
        "projects.write" => "Create and change projects",
        "questions.answer" => "Answer agents' questions",
        "questions.ask" => "Ask you questions",
        "questions.events" => "Hear when questions change",
        "questions.read" => "See waiting questions",
        "sandbox.settings_read" => "See sandbox settings",
        "sandbox.settings_write" => "Change sandbox settings",
        "secrets.find" => "Use the keys it saved",
        "secrets.forget" => "Delete the keys it saved",
        "secrets.put" => "Save keys",
        "service.read" => "See the background service",
        "service.write" => "Repair the background service",
        "settings.read" => "See your settings",
        "settings.write" => "Save your settings",
        "setup.events" => "Hear when set-up changes",
        "setup.read" => "See the set-up steps",
        "setup.write" => "Run set-up steps",
        "storage.read" => "Read its own saved data",
        "storage.write" => "Save its own data",
        "update.apply" => "Install app updates",
        "update.read" => "See app updates",
        "update.write" => "Check for updates and change the channel",
        "workflow.cancel" => "Cancel a run",
        "workflow.events" => "Hear when runs change",
        "workflow.read" => "See runs",
        "workflow.recover" => "Recover a run",
        "workflow.start" => "Start a run",
        "workflow_graphs.read" => "Read how runs are laid out",
        _ => return None,
    })
}

/// The names of the plugins that hold a permission on what this one serves.
fn used_by(served: &BundledGrant) -> Vec<String> {
    let uses = |permission: &&str| {
        let stem = permission.split('.').next();
        served.capabilities.iter().any(|own| stem == Some(*own))
    };
    BUNDLED_GRANTS
        .iter()
        .filter(|other| other.plugin != served.plugin && other.permissions.iter().any(uses))
        .map(|other| name(other.plugin).to_owned())
        .collect()
}

fn row(grant: &BundledGrant, on: bool) -> PluginRow {
    PluginRow {
        id: grant.plugin.to_owned(),
        name: name(grant.plugin).to_owned(),
        tier: match grant.tier {
            Tier::Kernel => "kernel",
            Tier::T1 => "t1",
            Tier::T2 => "t2",
            Tier::T3 => "t3",
        }
        .to_owned(),
        origin: PluginOrigin::Bundled,
        state: if on {
            PluginState::On
        } else {
            PluginState::Off
        },
        essential: essential(grant),
        permissions: grant
            .permissions
            .iter()
            .map(|permission| PluginPermission {
                name: (*permission).to_owned(),
                words: words(permission).unwrap_or(permission).to_owned(),
            })
            .collect(),
        used_by: used_by(grant),
        problem: None,
    }
}

/// The app's own plugins with their switches, by id. Inputs: the request's log and the id to
/// start after. Output: the page.
pub(super) fn page(log: &HostLog<'_, '_>, after: Option<String>) -> Result<PluginPage, Refusal> {
    let off = registry::off_code_plugins(log.tx())
        .map_err(|refused| failed(StorageError(refused.code.to_owned())))?;
    let mut plugins: Vec<PluginRow> = BUNDLED_GRANTS
        .iter()
        .filter(|grant| after.as_deref().is_none_or(|after| grant.plugin > after))
        .map(|grant| row(grant, !off.contains(grant.plugin)))
        .collect();
    plugins.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(PluginPage {
        plugins,
        more: false,
        advanced: false,
        essential_unlocked: false,
        when_off: TurnOff::RefuseCalls,
    })
}

/// Turns one of the app's own plugins on or off in the request's transaction. Off refuses
/// new calls; stopping the runs that use a plugin is not served. Inputs: the request's log,
/// the plugin, the state and whether to stop runs. Output: nothing, `app_plugin_not_found`,
/// `app_plugin_essential`, or the absent refusal.
pub(super) fn switch(
    log: &HostLog<'_, '_>,
    id: &str,
    on: bool,
    stop_runs: bool,
) -> Result<(), Refusal> {
    let grant = BUNDLED_GRANTS
        .iter()
        .find(|grant| grant.plugin == id)
        .ok_or_else(|| rejected("app_plugin_not_found"))?;
    if !on && essential(grant) {
        return Err(rejected("app_plugin_essential"));
    }
    if !on && stop_runs {
        return Err(absent());
    }
    let db = log.tx();
    let engine = Engine {
        root: Path::new(""),
        keys: &NO_KEYS,
        handed_out: None,
    };
    let usage = Usage::default();
    let switch = match on {
        true => Switch::On,
        false => Switch::Off {
            usage: &usage,
            when_off: Runs::RefuseNewCalls,
            essential_unlocked: false,
        },
    };
    let (switched, _) = store_log::capture(db, || {
        registry::set_enabled(db, &engine, grant.plugin, switch)
    });
    switched.map_err(|refused| failed(StorageError(refused.code.to_owned())))
}
