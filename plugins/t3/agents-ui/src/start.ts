import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { counts, list } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import type { Agent, AgentCount } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { el, heading, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { HARNESSES, agentRow, listOf } from "./list.ts";
import type { Drawn } from "./list.ts";

/** The most agents the host runs at once, over all projects. */
export const RUNNING_MAX = 8;

/** The line an agent is started with: its harness, first the one used last, its task and one
 * button. Inputs: the harnesses this build cannot run, the installed ones as far as known,
 * the project's agents and the number that names this turn's task field. Output: the form. */
export function startForm(unserved: ReadonlySet<string>, installed: readonly string[], agents: readonly Agent[], turn: number): Tree {
  const offered = HARNESSES.filter(({ value }) => !unserved.has(value) && (installed.length === 0 || installed.includes(value)));
  if (offered.length === 0) return el({ kind: "notice", text: "No harness can run agents in this build.", tone: "warning" });
  const last = agents.reduce<Agent | undefined>((newest, agent) => (newest === undefined || agent.started_ms > newest.started_ms ? agent : newest), undefined);
  const task = `task.${turn}`;
  return el(
    { kind: "form", id: "start", label: "Start agent", submit: { id: "start", inputs: ["harness", task] } },
    el({ kind: "select", id: "harness", label: "Harness", choices: [...offered],
      selected: Math.max(0, offered.findIndex(({ value }) => value === last?.harness)) }),
    el({ kind: "field", id: task, label: "Task", value: "", multiline: true }),
  );
}

/** How many agents run in each project. Input: the bound host. Output: the counts, empty when
 * they cannot be read. */
export async function busy(host: Host): Promise<readonly AgentCount[]> {
  const read = await counts(host);
  return read.ok ? read.value.items : [];
}

export const isFull = (running: readonly AgentCount[]): boolean =>
  running.reduce((total, { running: count }) => total + count, 0) >= RUNNING_MAX;

/** The running agents of the other projects, each with Stop. Inputs: the bound host, this
 * project, the counts, how the list is drawn and now. Output: the rows under a heading. */
export async function elsewhere(host: Host, project: string, running: readonly AgentCount[], drawn: Drawn, now: number): Promise<Tree[]> {
  const rows: Tree[] = [];
  for (const other of running.filter((count) => count.project !== project)) {
    const read = await list(host, other.project, 0);
    if (!read.ok) continue;
    rows.push(...read.value.items.filter((agent) => agent.state === "running").map((agent) => agentRow(agent, drawn, now)));
  }
  return rows.length === 0 ? [] : [heading("In other projects"), ...listOf(rows)];
}

export const limitNote = (): Tree =>
  el({ kind: "notice", text: `${RUNNING_MAX} agents are running, the most at once. Stop one to start another.`, tone: "warning" });

export const limitPlace = (): Tree => text("Stop an agent to open this project's terminal.", "warning");
