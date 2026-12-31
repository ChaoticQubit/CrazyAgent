import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import type { Agent } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { given } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { actionable, button, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { SESSION_TASK, chip, named, ranWith } from "./list.ts";
import { follow, shown, transcript } from "./output.ts";
import type { Transcript } from "./output.ts";

/** What is shown beside the list: the agent, or none before the project's own terminal ever
 * ran, whether it is that terminal, what stops one from starting, and whether every
 * place is taken, when Stop is on the rows. */
export type Shown = {
  readonly agent: Agent | undefined; readonly session: boolean; readonly block: Tree | null;
  readonly desktop: boolean; readonly full: boolean; readonly unserved: ReadonlySet<string>; readonly turn: number;
  readonly draft: string;
};
import type { Message } from "./files.ts";
import { STARTING_WORDS, refusedWords } from "./words.ts";

const CLOSED: { readonly [state: string]: string } = {
  accepted: "Its changes were accepted.",
  discarded: "Its changes were discarded.",
  starting: STARTING_WORDS,
};

/** The line shown in place of an agent that has no run to show, or none for one that has. */
function closedWords(agent: Agent): string | undefined {
  return agent.state === "refused" ? refusedWords(agent.refused ?? "") : CLOSED[agent.state];
}
const UNDRAWABLE = /(?!\n)[\p{Cc}\p{Cf}\p{Cs}]/gu;

const box = (handle: string, title: string): Tree =>
  el({ kind: "desktop_only", feature: "terminal", title, handle });

const blank = (): Tree => text("");

/** The line over what is shown: the agent's name, its state, what it runs with and one button.
 * It always holds four parts, so the terminal after it keeps its place in the page and is not
 * drawn anew. Inputs: the agent, or none, whether every place is taken and now. Output: the
 * line. */
function head(agent: Agent | undefined, full: boolean, now: number): Tree {
  if (agent === undefined) return row(heading(SESSION_TASK), blank(), blank(), blank());
  const over = agent.state === "stopped" || agent.state === "finished";
  const unrun = agent.state === "starting" ? "Stop" : agent.state === "refused" ? "Dismiss" : null;
  const offered = unrun !== null && actionable(agent.id) ? button(unrun, `stop:${agent.id}`)
    : agent.state === "running" && actionable(agent.id) && !full ? button("Stop", `stop:${agent.id}`)
    : over && !agent.session && actionable(agent.project)
      ? button("Review changes", `go:project:changes:${agent.project}`) : blank();
  return row(heading(named(agent.task)), chip(agent), text(ranWith(agent, now), "muted"), offered);
}

const messageField = (id: string, turn: number): string => `message.${id}.turn${turn}`;

/** Where a tagged file goes as a message to what `placeOf` shows: the box under the terminal,
 * the field of an agent with no screen, or nowhere. */
export function messageTo(place: Shown): Message | null {
  const { agent } = place;
  if (agent !== undefined && closedWords(agent) !== undefined) return null;
  if (agent !== undefined && !agent.terminal) {
    return agent.state === "running" && actionable(agent.id)
      ? { terminal: false, agent: agent.id, field: messageField(agent.id, place.turn) } : null;
  }
  return !place.desktop || (agent?.state !== "running" && place.block !== null) ? null : { terminal: true };
}

/** The transcript of an agent with no screen, read on while it runs, and the way to write to
 * it. Inputs: the host, the agent, what is shown and the transcripts read so far. */
async function printed(host: Host, agent: Agent, place: Shown, read: Map<string, Transcript>): Promise<Tree[]> {
  const held = read.get(agent.id) ?? transcript();
  if (agent.state !== "running") {
    const start = place.unserved.has(agent.harness) || !actionable(agent.id) ? [] : [row(button("Start again", `restart:${agent.id}`))];
    return [...start, ...(held.entries.length === 0 ? [] : [shown(held)])];
  }
  read.set(agent.id, held);
  await follow(host, agent.id, held);
  if (!actionable(agent.id)) return [shown(held)];
  const field = messageField(agent.id, place.turn);
  return [shown(held), el(
    { kind: "form", id: "send", label: "Send", submit: { id: `send:${agent.id}`, inputs: [field] } },
    el({ kind: "field", id: field, label: "Message to the agent", value: place.draft, multiline: true }),
  )];
}

/** Draws the picked agent: its live terminal on the desktop, its transcript when it has no
 * screen, how it ended, or what stops the project's terminal from starting. Inputs: the
 * bound host, what is shown, the transcripts read so far and now. Output: the tree. */
export async function placeOf(host: Host, place: Shown, read: Map<string, Transcript>, now: number): Promise<Tree> {
  const { agent, session, block, desktop } = place;
  const top = head(agent, place.full, now);
  const closed = agent === undefined ? undefined : closedWords(agent);
  if (closed !== undefined) return stack(top, text(closed, "muted"));
  if (agent !== undefined && !agent.terminal) return stack(top, ...await printed(host, agent, place, read));
  if (!desktop) return stack(top, text("This agent works in a terminal. Open the desktop app to see it.", "muted"));
  if (agent?.state !== "running" && block !== null) return stack(top, block);
  const handle = session || agent === undefined ? "session" : agent.id;
  return stack(top, box(handle, agent === undefined ? SESSION_TASK : named(agent.task)));
}

/** How the text an agent was given starts. The host puts its own lines for the owner before it. */
const GIVEN = "# Project context from CrazyAgent";

/** What the owner is told of the shown agent: the host's lines, such as that Codex did not take
 * its hooks, and the task its program did not get whole and sent, to copy into its terminal.
 * Inputs: the bound host, the shown agent and whether that task was dealt with. Output: the
 * notes or nothing, and null when the host would not say whether there are any. */
export async function told(host: Host, agent: Agent | undefined, typed: boolean): Promise<Tree[] | null> {
  if (agent === undefined || agent.session || closedWords(agent) !== undefined || !actionable(agent.id)) return [];
  if (agent.terminal && agent.state !== "running") return [];
  const read = await given(host, agent.id);
  if (!read.ok) return null;
  const first = read.value.chunks[0] ?? "";
  const lines = first.slice(0, Math.max(0, first.indexOf(GIVEN))).split("\n").filter((line) => line.trim() !== "");
  const notes = lines.map((line) => el({ kind: "notice", text: line.replace(UNDRAWABLE, " "), tone: "warning" }));
  if (!agent.terminal || typed || !read.value.unsent) return notes;
  return [...notes, stack(
    el({ kind: "notice", text: "The task may not have been sent. If it is in the terminal's input box, press Enter there, else copy it in.", tone: "warning" }),
    el({ kind: "field", id: `untyped.${agent.id}`, label: "Task to copy", value: agent.task.replace(UNDRAWABLE, " "), multiline: true }),
    row(button("Done", `typed:${agent.id}`)),
  )];
}
