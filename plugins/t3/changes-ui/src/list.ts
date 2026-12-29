import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { changes } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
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

/** Whether each stopped set has files, kept until the agent runs again or a write lands. */
const known = new Map<string, { readonly run: string; readonly has: boolean }>();

export function forget(): void {
  known.clear();
}

/** The sets that changed a file, and the picked one whatever it holds. A set whose files
 * cannot be read stays listed. Inputs: the host, the agents and the picked id. Output: the
 * agents to list. */
export async function changed(host: Host, agents: readonly Agent[], picked: string): Promise<Agent[]> {
  const listed: Agent[] = [];
  for (const agent of agents) {
    const run = `${agent.state}:${agent.started_ms}`;
    const before = known.get(agent.id);
    let has = before?.run === run && before.has;
    if (agent.id !== picked && before?.run !== run) {
      const read = await changes(host, agent.id, 0);
      has = !read.ok || read.value.total > 0;
      if (read.ok && agent.state !== "running") known.set(agent.id, { run, has });
    }
    if (agent.id === picked || has) listed.push(agent);
  }
  return listed;
}
