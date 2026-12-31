import type { Agent } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { actionable, button, clean, el, row, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { refusedWords } from "./words.ts";

/** The task the host records for a project's own terminal session. */
export const SESSION_TASK = "Interactive session";
export const HARNESSES = [
  { value: "claude-code", label: "Claude Code" },
  { value: "codex", label: "Codex" },
] as const;
const STATES: { readonly [state: string]: { readonly word: string; readonly tone: "accent" | "muted" | "success" | "warning" } } = {
  starting: { word: "Starting", tone: "accent" },
  running: { word: "Running", tone: "accent" },
  refused: { word: "Did not start", tone: "warning" },
  stopped: { word: "Stopped", tone: "warning" },
  finished: { word: "Finished", tone: "muted" },
  accepted: { word: "Accepted", tone: "success" },
  discarded: { word: "Discarded", tone: "muted" },
};
const CAN_RUN: readonly string[] = ["running", "stopped", "finished"];
const NAME_CHARS_MAX = 60;
const TASK_CHARS_READ = 400;
const LONE = /\p{Cs}/gu;

/** What a list of agents is drawn with: the id shown beside it, the client, whether every
 * place is taken, and the harnesses this build cannot run. */
export type Drawn = {
  readonly shown: string | null; readonly desktop: boolean; readonly full: boolean;
  readonly unserved: ReadonlySet<string>;
};

export const harnessName = (id: string): string => HARNESSES.find((known) => known.value === id)?.label ?? clean(id);

/** An agent's name: the first line of what it was asked to do, cut short before anything else
 * is done with it. Input: the task. Output: the name. */
export function named(task: string): string {
  const [line = ""] = task.trimStart().slice(0, TASK_CHARS_READ).split("\n", 1);
  const points = [...clean(line.replace(LONE, " ")).trim()];
  if (points.length === 0) return "Agent with no task";
  return points.length > NAME_CHARS_MAX ? `${points.slice(0, NAME_CHARS_MAX - 1).join("").trimEnd()}…` : points.join("");
}

const two = (value: number): string => String(value).padStart(2, "0");

/** The harness and when the last run started, with the day when that was not today. Inputs:
 * the agent and now. Output: the words. */
export function ranWith(agent: Agent, now: number): string {
  if (agent.started_ms === 0n) return harnessName(agent.harness);
  const at = new Date(Number(agent.started_ms));
  const day = at.toDateString() === new Date(now).toDateString() ? "" : `${two(at.getMonth() + 1)}-${two(at.getDate())} `;
  return `${harnessName(agent.harness)}, since ${day}${two(at.getHours())}:${two(at.getMinutes())}`;
}

export function chip(agent: Agent): Tree {
  const { word, tone } = STATES[agent.state] ?? { word: clean(agent.state), tone: "muted" as const };
  return el({ kind: "status_chip", text: word, tone });
}

const again = (agent: Agent, drawn: Drawn): boolean =>
  !(drawn.desktop && agent.terminal) && !agent.session && !drawn.unserved.has(agent.harness);

/** What the owner can do with an agent, behind its row, without what is drawn beside the row
 * or over the shown agent. A desktop agent that ran in a terminal starts again where that
 * terminal is shown. Inputs: the agent and how the list is drawn. Output: the buttons. */
function choices(agent: Agent, drawn: Drawn): Tree[] {
  const { id, state } = agent;
  const shown = drawn.shown === id;
  const instructions = button("Instructions", `given:${id}`);
  if (state === "starting") return shown ? [] : [button("Stop", `stop:${id}`)];
  if (state === "refused") return shown ? [] : [button("Dismiss", `stop:${id}`)];
  if (state === "running") {
    const interrupt = agent.terminal ? [] : [button("Interrupt", `interrupt:${id}`)];
    return [...(shown || drawn.full ? [] : [button("Stop", `stop:${id}`)]), ...interrupt, instructions];
  }
  if (state === "accepted" || (state === "discarded" && agent.copy_left)) return [instructions, button("Remove copy", `remove:${id}`)];
  const restart = state !== "discarded" && !shown && again(agent, drawn);
  return [...(restart ? [button("Start again", `restart:${id}`)] : []), instructions];
}

/** What shows an agent when pressed, marked while it is shown. A menu can't be inside a list,
 * so each one is a list of its own. Inputs: the press, or none, whether it is shown and what
 * it holds. Output: the list. */
const face = (press: string | null, shown: boolean, ...kids: readonly Tree[]): Tree => el(
  { kind: "list", selectable: false },
  el({ kind: "list_row", ...(press === null ? {} : { action: { id: press } }), ...(shown ? { icon: "chevron-right" } : {}) }, ...kids),
);

/** One agent's row: its name, state and harness, which show it when pressed, and its menu.
 * With every place taken a running one has Stop beside it. Inputs: the agent, how the list
 * is drawn and now. Output: the row. */
export function agentRow(agent: Agent, drawn: Drawn, now: number): Tree {
  const usable = actionable(agent.id);
  const name = named(agent.task);
  const shows = face(usable ? `pick:${agent.id}` : null, drawn.shown === agent.id,
    text(name), row(chip(agent), text(ranWith(agent, now), "muted")),
    ...(agent.state === "refused" ? [text(refusedWords(agent.refused ?? ""), "warning")] : []));
  if (!usable) return shows;
  const stop = drawn.full && agent.state === "running" ? [button("Stop", `stop:${agent.id}`)] : [];
  const menu = choices(agent, drawn);
  if (menu.length === 0) return row(shows, ...stop);
  return row(shows, ...stop, el({ kind: "menu", label: `Actions for ${name}` }, ...menu));
}

/** A running agent of another project: its name and state, and Stop. Inputs: the agent and
 * now. Output: the row. */
export const otherRow = (agent: Agent, now: number): Tree => row(
  face(null, false, text(named(agent.task)), row(chip(agent), text(ranWith(agent, now), "muted"))),
  ...(actionable(agent.id) ? [button("Stop", `stop:${agent.id}`)] : []),
);

/** The refusal of a start in a project that has no account pool. */
export const NO_POOL = "agents_project_no_pool";

/** The buttons that answer that refusal: choose a pool for the project, or make one. Input: the
 * project. Output: the row. */
export const poolHelp = (project: string): Tree => row(button("Open pools", "go:settings:pools"),
  ...(actionable(project) ? [button("Open project settings", `go:project:settings-pool:${project}`)] : []));

/** The row of a project's own terminal before the host has started one. Input: whether it is
 * shown. Output: the row. */
export const sessionRow = (shown: boolean): Tree => row(face("pick:", shown, text(SESSION_TASK)));

/** Rows one under another. Input: the rows. Output: them, or nothing when there are none. */
export const listOf = (rows: readonly Tree[]): Tree[] =>
  (rows.length === 0 ? [] : [el({ kind: "stack", direction: "column", gap: 1 }, ...rows)]);

/** The agent whose terminal is the project's own: the running session, else the one that ran
 * last. Input: the project's agents. Output: it, or undefined before the first. */
export function sessionOf(agents: readonly Agent[]): Agent | undefined {
  const sessions = agents.filter((agent) => agent.session && CAN_RUN.includes(agent.state));
  return sessions.find((agent) => agent.state === "running")
    ?? sessions.reduce<Agent | undefined>((last, agent) => (last === undefined || agent.started_ms > last.started_ms ? agent : last), undefined);
}

/** Agents at work first, then the ones that started last. Input: the agents. Output: them. */
export function sorted(agents: readonly Agent[]): Agent[] {
  const running = (agent: Agent): number => Number(agent.state === "running" || agent.state === "starting");
  return [...agents].sort((a, b) => running(b) - running(a) || Number(b.started_ms - a.started_ms));
}

export const copyRow = (name: string): Tree =>
  row(text(clean(name)), ...(actionable(name) ? [button("Remove", `leftover:${name}`)] : []));
