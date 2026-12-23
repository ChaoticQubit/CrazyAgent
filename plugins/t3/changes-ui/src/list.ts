import type { Agent } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { actionable, clean, el, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

type Tone = "accent" | "muted" | "success" | "warning";

const STATES: { readonly [state: string]: { readonly word: string; readonly tone: Tone } } = {
  running: { word: "Agent is working", tone: "accent" },
  stopped: { word: "Ready to review", tone: "warning" },
  finished: { word: "Ready to review", tone: "warning" },
  accepted: { word: "Accepted", tone: "success" },
  discarded: { word: "Discarded", tone: "muted" },
};

/** An agent's state as its chip shows it. Input: the state word. Output: the chip. */
export function chip(state: string): Tree {
  const known = STATES[state] ?? { word: clean(state), tone: "muted" as const };
  return el({ kind: "status_chip", text: known.word, tone: known.tone });
}

/** The change sets, one row per agent, the picked one marked. Inputs: the agents and the
 * picked id. Output: the list. */
export function sets(agents: readonly Agent[], picked: string): Tree {
  return el({ kind: "list", selectable: true }, ...agents.map((agent) => el(
    { kind: "list_row", action: actionable(agent.id) ? { id: `pick:${agent.id}` } : null },
    text(`${agent.id === picked ? "▸ " : ""}${clean(agent.task)}`),
    chip(agent.state),
  )));
}
