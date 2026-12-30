const GONE = "This editor has lost CrazyAgent. Press Close editor above it in CrazyAgent, then open it again.";
const SHAPE = "The message has no text, or more than fits.";

const SENTENCES: Readonly<Record<string, string>> = {
  agents_terminal_asking: "The agent is waiting for a choice in its terminal. Answer that first.",
  agents_terminal_unjudged:
    "CrazyAgent cannot tell whether the agent is asking something in its terminal. Answer or type there.",
  agents_terminal_not_ready: "The agent is still starting. Try again in a moment.",
  agents_terminal_draft:
    "The input box in the agent's terminal holds text, yours or a suggestion of the agent's. Send or clear yours first, or type this message there.",
  agents_terminal_unread:
    "CrazyAgent cannot tell whether you have something half typed in the agent's terminal. Type this message there.",
  agents_not_running: "The agent has stopped. Start it again in CrazyAgent.",
  agents_message_invalid: SHAPE,
  agents_message_held:
    "The text was pasted into the agent's terminal, but Enter was not pressed, because the agent may be asking something. Look there before you send it again.",
  agents_message_unconfirmed: "The text is in the agent's terminal, but it may not have been sent.",
  ide_message_invalid: SHAPE,
  ide_messages_too_many:
    "That was many messages in a short time, and each can cost a turn. Wait half a minute and send it again.",
  ide_lists_too_many: "They were asked for too often. They are read again in a few seconds.",
  ide_agent_unknown: "The agent is no longer in this project.",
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
