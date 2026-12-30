"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.refusal = refusal;
const GONE = "This editor has lost CrazyAgent. Press Close editor above it in CrazyAgent, then open it again.";
const NO_SHELL = "CrazyAgent could not start a shell for this project.";
const NO_NETWORK = "The project's network limit could not be set up, so no terminal was opened.";
const RESTART = "CrazyAgent is stopping. Open it again.";
const SHAPE = "The message has no text, or more than fits.";
const SENTENCES = {
    agents_terminal_asking: "The agent is waiting for a choice in its terminal. Answer that first.",
    agents_terminal_unjudged: "CrazyAgent cannot tell whether the agent is asking something in its terminal. Answer or type there.",
    agents_terminal_not_ready: "The agent is still starting. Try again in a moment.",
    agents_terminal_draft: "The input box in the agent's terminal holds text, yours or a suggestion of the agent's. Send or clear yours first, or type this message there.",
    agents_terminal_unread: "CrazyAgent cannot tell whether you have something half typed in the agent's terminal. Type this message there.",
    agents_not_running: "The agent has stopped. Start it again in CrazyAgent.",
    agents_message_invalid: SHAPE,
    agents_message_held: "The text was pasted into the agent's terminal, but Enter was not pressed, because the agent may be asking something. Look there before you send it again.",
    agents_message_unconfirmed: "The text is in the agent's terminal, but it may not have been sent.",
    ide_message_invalid: SHAPE,
    ide_messages_too_many: "That was many messages in a short time, and each can cost a turn. Wait half a minute and send it again.",
    ide_lists_too_many: "They were asked for too often. They are read again in a few seconds.",
    ide_agent_unknown: "The agent is no longer in this project.",
    ide_agent_files_closed: "The project's settings keep agents' folders read only in the editor. Change that in the project's Settings, Agent access.",
    ide_ask_unknown: "CrazyAgent stopped waiting for this.",
    editor_path_invalid: "This is not a file CrazyAgent can name.",
    editor_path_outside: "A link leads out of the folder.",
    editor_path_missing: "The file is no longer there.",
    ide_terminal_unknown: "CrazyAgent ended this terminal.",
    ide_terminal_unserved: NO_SHELL,
    ide_terminals_too_many: "That was many terminals in a short time. Wait a few seconds.",
    terminal_level_above: "Raise project access to use this level: open the project's Settings, Agent access.",
    terminal_unknown: "CrazyAgent ended this terminal. That happens when the project's access is lowered.",
    terminal_shells_full: "Too many terminals of CrazyAgent are open. Close one first.",
    terminal_command_changed: "The project's settings changed meanwhile. Open the terminal again.",
    terminal_home_unwritable: NO_SHELL,
    terminal_refused: NO_SHELL,
    terminal_shell_refused: NO_SHELL,
    terminal_shell_unserved: NO_SHELL,
    terminal_unserved: NO_SHELL,
    terminal_input_invalid: "CrazyAgent could not read what was typed.",
    agents_project_unknown: "The project's folder could not be found.",
    agents_project_missing: "The project's folder is missing. Put it back, then try again.",
    agents_network_unavailable: NO_NETWORK,
    agents_proxy_unavailable: NO_NETWORK,
    agents_endpoint_refused: NO_NETWORK,
    agents_host_stopping: RESTART,
    agents_record_write_failed: "CrazyAgent could not save its record, so no terminal was opened. Check that the disk has room, then try again.",
    agents_stop_unconfirmed: "The terminal did not start, and CrazyAgent could not confirm that everything it started has ended. Try again in a moment.",
    ide_agents_unavailable: "CrazyAgent could not reach its agents.",
    ide_reply_too_large: "There are more than fit in one answer.",
    ide_request_invalid: "The editor and CrazyAgent do not agree. Restart CrazyAgent.",
    host_reply_unreadable: "CrazyAgent gave an answer the editor could not read.",
    ide_session_taken: GONE,
    ide_session_required: GONE,
    ide_session_unavailable: GONE,
    ide_capability_refused: GONE,
};
function refusal(code) {
    return Object.hasOwn(SENTENCES, code) ? SENTENCES[code] : "Something went wrong in CrazyAgent. Try again.";
}
