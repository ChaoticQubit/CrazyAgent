const GONE = "This editor has lost CrazyAgent. Press Close editor above it in CrazyAgent, then open it again.";
const SHAPE = "The message has no text, or more than fits.";

const SENTENCES: Readonly<Record<string, string>> = {
  agents_terminal_asking: "The agent is waiting for a choice in its terminal. Answer that first.",
  agents_terminal_not_ready: "The agent is still starting. Try again in a moment.",
  agents_terminal_draft:
    "The input box in the agent's terminal holds text, yours or a suggestion of the agent's. Send or clear yours first, or type this message there.",
  agents_terminal_unread:
    "CrazyAgent cannot tell whether you have something half typed in the agent's terminal. Type this message there.",
  agents_not_running: "The agent has stopped. Start it again in CrazyAgent.",
  agents_message_invalid: SHAPE,
  agents_message_unconfirmed: "The text is in the agent's terminal, but it may not have been sent.",
  ide_message_invalid: SHAPE,
  ide_messages_too_many:
    "That was many messages in a short time, and each can cost a turn. Wait half a minute and send it again.",
  ide_lists_too_many: "They were asked for too often. They are read again in a few seconds.",
  ide_agent_unknown: "The agent is no longer in this project.",
  ide_agent_files_closed:
    "The project's settings keep agents' folders read only in the editor. Change that in the project's Settings, Agent access.",
  ide_ask_unknown: "CrazyAgent stopped waiting for this.",
  editor_path_invalid: "This is not a file CrazyAgent can name.",
  editor_path_outside: "A link leads out of the folder.",
  editor_path_missing: "The file is no longer there.",
  ide_agents_unavailable: "CrazyAgent could not reach its agents.",
  ide_reply_too_large: "There are more than fit in one answer.",
  ide_request_invalid: "The editor and CrazyAgent do not agree. Restart CrazyAgent.",
  host_reply_unreadable: "CrazyAgent gave an answer the editor could not read.",
  ide_session_taken: GONE,
  ide_session_required: GONE,
  ide_session_unavailable: GONE,
  ide_capability_refused: GONE,
};

/** What a refusal of the host means for the owner. Input: its code. Output: the sentence. */
export function refusal(code: string): string {
  return Object.hasOwn(SENTENCES, code) ? SENTENCES[code] : "Something went wrong in CrazyAgent. Try again.";
}
