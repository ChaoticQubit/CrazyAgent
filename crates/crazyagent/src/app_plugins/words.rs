/// The plain words the owner reads for each permission a plugin may hold, keyed by the
/// permission name, one row per entry of the generated permission table, sent with the
/// plugin listing so every screen shows the same text.
pub const WORDS: [(&str, &str); 60] = [
    (
        "context.bundle",
        "Read the instructions an agent of your project is given",
    ),
    (
        "context.save_settings",
        "Change your project's instruction settings",
    ),
    (
        "context_rows.save_settings",
        "Save your project's instruction settings",
    ),
    (
        "context_rows.settings",
        "Read your project's instruction settings",
    ),
    (
        "context_rows.texts",
        "Read your app and project instructions",
    ),
    (
        "editor.spawn",
        "Open one of your projects in the code editor",
    ),
    ("events.read", "Read its own past events"),
    ("exec.read", "Read what the programs it runs print"),
    ("exec.resize", "Resize the terminal of the programs it runs"),
    (
        "exec.start",
        "Run programs and git in your project, inside the agent sandbox",
    ),
    ("exec.stop", "Stop the programs it runs"),
    ("exec.write", "Type into the programs it runs"),
    (
        "fs.move_project",
        "Move a project into your projects folder",
    ),
    (
        "fs.move_home",
        "Move your projects folder to a place you pick",
    ),
    ("fs.watch_home", "See the folders in your projects folder"),
    (
        "message_rows.delivered_into",
        "Record which turn an agent's messages arrived in",
    ),
    (
        "message_rows.mark",
        "Mark a message as delivered, read or answered",
    ),
    ("message_rows.message", "Read one of your agents' messages"),
    ("message_rows.outbox", "Read the messages an agent has sent"),
    (
        "message_rows.pending",
        "See which messages are not yet handed to an agent",
    ),
    ("message_rows.reply", "Reply to a message"),
    (
        "message_rows.requeue_aborted",
        "Put a message back in line when its turn was cut short",
    ),
    (
        "message_rows.requeue_dead",
        "Put a stopped agent's unread messages back in line",
    ),
    ("message_rows.send", "Send a message to an agent or to you"),
    (
        "message_rows.unread",
        "Read the messages waiting for an agent",
    ),
    (
        "message_rows.unseen",
        "See which messages an agent has not looked at yet",
    ),
    ("message_rows.withdraw", "Take back a message it sent"),
    (
        "model.accounts",
        "See your model accounts and whether each is at a limit",
    ),
    ("model.pick", "Choose the model account a task runs on"),
    ("model.usage", "See how much one model account has used"),
    (
        "model_rows.accounts",
        "Read your saved model accounts and their limits",
    ),
    (
        "model_rows.choice",
        "Read the account schedule for a project's pools",
    ),
    (
        "model_rows.usage",
        "Read the token and cost totals of one model account",
    ),
    (
        "net.request",
        "Send requests to the internet addresses it lists",
    ),
    (
        "process.install",
        "Install or update a tool on this computer",
    ),
    ("project_rows.page", "Read the list of your projects"),
    ("projects.list", "See the list of your projects"),
    (
        "sandbox.save_settings",
        "Change the sandbox settings that limit what agents can reach",
    ),
    (
        "sandbox.settings",
        "Read the sandbox settings that limit what agents can reach",
    ),
    ("secrets.find", "Look up a key it saved before"),
    ("secrets.forget", "Delete a key it saved"),
    ("secrets.put_from_owner", "Ask you for a key and keep it"),
    (
        "service.install",
        "Set up the service that starts the engine when you log in",
    ),
    ("service.repair", "Repair the engine's login service"),
    (
        "service.status",
        "Check whether the engine's login service is set up and running",
    ),
    ("service.uninstall", "Remove the engine's login service"),
    (
        "settings.save_quit",
        "Save what the agents were doing when the app quits",
    ),
    ("storage.get", "Read the data it saved"),
    ("storage.keys", "List the data it saved"),
    ("storage.put", "Save its own data"),
    ("storage.remove", "Delete the data it saved"),
    (
        "update.set_channel",
        "Change which update channel the app follows",
    ),
    (
        "workflow.block_done",
        "Report that a step of a workflow run finished",
    ),
    ("workflow.cancel", "Stop a workflow run"),
    ("workflow.events", "Follow your workflows as they run"),
    (
        "workflow.resume",
        "Send workflow updates that were held back",
    ),
    ("workflow.runs", "List your workflow runs"),
    ("workflow.start", "Start a workflow on one of your projects"),
    ("workflow.status", "See where a workflow run stands"),
    (
        "workflow_graphs.load",
        "Read the workflows the app ships with",
    ),
];

/// The plain words for one permission. Input: the permission name. Output: the words, or
/// none for a name the table does not hold.
pub fn words(permission: &str) -> Option<&'static str> {
    WORDS
        .iter()
        .find(|(name, _)| *name == permission)
        .map(|(_, words)| *words)
}
