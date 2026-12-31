import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { changes } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import type { Agent, ChangeList } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { actionable, clean, el, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { reading } from "./diff.ts";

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
    { kind: "list_row", action: actionable(agent.id) ? { id: `pick:${agent.id}` } : null, current: agent.id === picked },
    text(clean(agent.task)),
    chip(agent.state),
  )));
}

/** Whether each set had files when it was last read. A stopped one is not read again until
 * its agent runs or a write lands. */
const known = new Map<string, { readonly run: string; readonly has: boolean; readonly stopped: boolean }>();

export function forget(): void {
  known.clear();
}

/** The sets to list, the files read of each on the way, and whether any set is still read. */
export type Sets = {
  readonly listed: readonly Agent[]; readonly read: ReadonlyMap<string, ChangeList>; readonly reading: boolean;
};

/** The sets that changed a file, and the picked one whatever it holds. All are asked at
 * once. A set whose files cannot be read stays listed; one still being read is as it was
 * last known, and listed when nothing is known of it and its agent has stopped. Inputs: the host, the agents and the picked id. Output: the sets. */
export async function changed(host: Host, agents: readonly Agent[], picked: string): Promise<Sets> {
  const read = new Map<string, ChangeList>();
  let late = false;
  const has = await Promise.all(agents.map(async (agent) => {
    const run = `${agent.state}:${agent.started_ms}`;
    const before = known.get(agent.id);
    if (agent.id === picked) return true;
    if (before?.run === run && before.stopped) return before.has;
    const files = await changes(host, agent.id, 0);
    if (!files.ok) {
      if (!reading(files.refusal)) return true;
      late = true;
      return before?.has ?? (agent.state === "stopped" || agent.state === "finished");
    }
    read.set(agent.id, files.value);
    known.set(agent.id, { run, has: files.value.total > 0, stopped: agent.state !== "running" });
    return files.value.total > 0;
  }));
  return { listed: agents.filter((_, at) => has[at]), read, reading: late };
}
