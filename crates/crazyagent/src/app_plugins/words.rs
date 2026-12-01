/// The plain words the owner reads for each permission a plugin may hold, keyed by the
/// permission name, one row per entry of the generated permission table, sent with the
/// plugin listing so every screen shows the same text.
pub const WORDS: [(&str, &str); 34] = [
    (
        "editor.spawn",
        "Open one of your projects in the code editor",
    ),
    ("events.read", "Read its own past events"),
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
];

/// The plain words for one permission. Input: the permission name. Output: the words, or
/// none for a name the table does not hold.
pub fn words(permission: &str) -> Option<&'static str> {
    WORDS
        .iter()
        .find(|(name, _)| *name == permission)
        .map(|(_, words)| *words)
}
