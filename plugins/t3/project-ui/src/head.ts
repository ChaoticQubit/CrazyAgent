import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { counts as working, list, stop } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { pools } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { choices } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import { setup } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { counts as asked } from "../../../../crates/sdk/ts/src/generated/questions.ts";
import { actionable, button, clean, el, heading, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { TICK } from "../../../../crates/sdk/ts/src/tick.ts";
import { codeOf, projectName, prose } from "./common.ts";

/** What draws the head again. Access and its toolchains have no event, so the head also asks
 * for the clock. */
export const HEAD_KINDS = [
  "projects.ProjectsChanged",
  "agent_desk.AgentsChanged",
  "questions.QuestionAsked",
  "questions.QuestionSettled",
  "model.ModelChanged",
  TICK,
];

const AGENT_PAGES = 16;
const COUNT_PAGES = 16;
const NAME_SHOWN = 48;
const ABOUT_SHOWN = 120;
const FACT_SHOWN = 64;

const LEVELS: { readonly [access: string]: string } = {
  sandboxed: "Sandboxed",
  own_branch: "Own branch",
  full: "Full access",
};

type Running = { readonly ids: readonly string[]; readonly sessions: number; readonly more: boolean };


let project: string | null = null;
let asking = false;
let drawn: readonly string[] = [];
let note = "";

const many = (count: number, one: string): string => `${count} ${one}${count === 1 ? "" : "s"}`;

function short(value: string, max: number): string {
  const chars = [...value];
  return chars.length <= max ? value : `${chars.slice(0, max - 1).join("")}…`;
}

const line = (gap: number, ...kids: readonly Tree[]): Tree => el({ kind: "stack", direction: "row", gap }, ...kids);
const chip = (words: string, tone: "success" | "warning"): Tree => el({ kind: "status_chip", tone, text: words });

async function runningAgents(host: Host, id: string): Promise<Running | null> {
  const ids: string[] = [];
  let sessions = 0;
  let after = 0;
  for (let page = 0; page < AGENT_PAGES; page += 1) {
    const read = await list(host, id, after);
    if (!read.ok) return null;
    const running = read.value.items.filter((agent) => agent.state === "running");
    ids.push(...running.map((agent) => agent.id));
    sessions += running.filter((agent) => agent.session).length;
    after += read.value.items.length;
    if (!read.value.more || read.value.items.length === 0) return { ids, sessions, more: false };
  }
  return { ids, sessions, more: true };
}

async function waitingIn(host: Host, id: string): Promise<number | null> {
  let after: string | null = null;
  for (let page = 0; page < COUNT_PAGES; page += 1) {
    const read: Awaited<ReturnType<typeof asked>> = await asked(host, after);
    if (!read.ok) return null;
    const found = read.value.counts.find((item) => item.project === id);
    if (found !== undefined) return found.pending;
    after = read.value.next;
    if (after === null) return 0;
  }
  return null;
}

async function workingIn(host: Host, id: string): Promise<number | null> {
  const read = await working(host);
  if (!read.ok) return null;
  const found = read.value.items.find((item) => item.project === id);
  if (found !== undefined) return found.running;
  return read.value.more ? null : 0;
}

function title(name: string | null): { readonly shown: Tree; readonly full: readonly Tree[] } {
  if (name === null) return { shown: heading("Project name unavailable"), full: [] };
  const full = clean(name);
  if ([...full].length <= NAME_SHOWN) return { shown: heading(full), full: [] };
  return { shown: heading(short(full, NAME_SHOWN)), full: [el({ kind: "fold", title: "Full name", open: false }, text(full))] };
}

function chips(agents: number | null, waiting: number | null): Tree[] {
  const found: Tree[] = [];
  if (agents === null) found.push(text("Agents unavailable", "muted"));
  else if (agents > 0) found.push(chip(`${many(agents, "agent")} working`, "success"));
  if (waiting === null) found.push(text("Questions unavailable", "muted"));
  else if (waiting > 0) found.push(chip(many(waiting, "question"), "warning"));
  return found;
}

async function description(host: Host, id: string): Promise<Tree[]> {
  const read = await setup(host, id);
  if (!read.ok) return [text("Description unavailable", "muted")];
  const about = prose(read.value.about).trim();
  if (about === "") return [];
  const first = about.split("\n", 1)[0]!;
  if (first === about && [...about].length <= ABOUT_SHOWN) return [text(about)];
  const start = short(first, ABOUT_SHOWN);
  return [el(
    { kind: "fold", title: start.endsWith("…") ? start : `${start} …`, open: false },
    el({ kind: "markdown", text: about }),
  )];
}

/** One fact of the head: a way to the section of Settings that holds it, plain when that section
 * can't be named, folded when it is long. Inputs: the icon, the words, the section and the
 * project id. Output: the fact's tree. */
function fact(icon: string, value: string, section: string, id: string): Tree {
  if ([...value].length > FACT_SHOWN) {
    return line(1, el({ kind: "icon", name: icon }), el({ kind: "fold", title: short(value, FACT_SHOWN), open: false }, text(value, "muted")));
  }
  return actionable(id)
    ? button(value, `go:project:${section}:${id}`, [], { look: "quiet", icon })
    : line(1, el({ kind: "icon", name: icon }), text(value, "muted"));
}

async function accessFact(host: Host, id: string): Promise<Tree> {
  const read = await choices(host, id);
  if (!read.ok) {
    const words = codeOf(read.refusal) === "projects_moving" ? "Move or copy not finished" : "Access unavailable";
    return fact("shield-check", words, "settings-access", id);
  }
  const level = LEVELS[read.value.access] ?? clean(read.value.access);
  const tools = read.value.toolchains.filter((row) => row.allowed).map((row) => clean(row.label));
  return fact("shield-check", `${level} · ${tools.length > 0 ? tools.join(", ") : "no toolchains"}`, "settings-access", id);
}

async function poolFact(host: Host, id: string): Promise<Tree[]> {
  const read = await pools(host);
  if (!read.ok) return [fact("users", "Pool unavailable", "settings-pool", id)];
  const held = read.value.pools.find((pool) => pool.projects.includes(id));
  return held === undefined ? [] : [fact("users", `${clean(held.name)}, ${many(held.members.length, "account")}`, "settings-pool", id)];
}

function menu(id: string, running: Running | null): Tree {
  return el(
    { kind: "menu", label: "Project actions" },
    ...(running !== null && running.ids.length > 0
      ? [button("Stop all", "head:stop-ask", [], { look: "danger", icon: "circle-stop" })]
      : []),
    button("Project settings", `go:project:settings:${id}`, [], { icon: "settings" }),
  );
}

function stopWords(running: Running): { readonly title: string; readonly body: string; readonly confirm: string } {
  const agents = running.ids.length - running.sessions;
  const count = many(agents, "agent");
  if (running.sessions === 0) {
    return {
      title: "Stop all agents?",
      body: `This stops ${count} in this project, open terminal sessions included. Their changes are kept.`,
      confirm: `Stop ${count}`,
    };
  }
  if (agents === 0) {
    return {
      title: "Stop the terminal?",
      body: "This stops the project's terminal session. Its changes are kept.",
      confirm: "Stop terminal",
    };
  }
  return {
    title: "Stop all?",
    body: `This stops ${count} and the project's terminal session. Their changes are kept.`,
    confirm: "Stop all",
  };
}
function question(running: Running): Tree {
  const ask = stopWords(running);
  return el(
    { kind: "dialog", title: ask.title, close: "head:stop-cancel" },
    text(ask.body),
    ...(running.more ? [text("More are running. Choose Stop all again for the rest.", "muted")] : []),
    line(
      2,
      button("Cancel", "head:stop-cancel"),
      button(ask.confirm, "head:stop-confirm", [], { look: "danger" }),
    ),
  );
}

/** The head every tab of a project shows: its name, how many agents work and questions wait,
 * what it is about, the access agents run with, its account pool and the actions menu. A value
 * that cannot be read says so, and one that is not set is left out. Inputs: the host and the
 * project id. Output: the head's tree. */
export async function headPage(host: Host, id: string): Promise<Tree> {
  if (id !== project) {
    project = id;
    asking = false;
    note = "";
  }
  const name = await projectName(host, id);
  const running = await runningAgents(host, id);
  const agents = await workingIn(host, id);
  const waiting = await waitingIn(host, id);
  const about = await description(host, id);
  const facts = [await accessFact(host, id), ...await poolFact(host, id)];
  if (running === null || running.ids.length === 0) asking = false;
  drawn = asking ? running!.ids : [];
  const named = title(name);
  return el(
    { kind: "stack", direction: "column", gap: 1 },
    line(3, named.shown, ...chips(agents, waiting), ...(actionable(id) ? [menu(id, running)] : [])),
    ...named.full,
    ...about,
    line(4, ...facts),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    ...(asking ? [question(running!)] : []),
  );
}

async function stopDrawn(host: Host, id: string): Promise<void> {
  const still = await runningAgents(host, id);
  if (still === null) {
    note = "Couldn't read the agents, so none were stopped. Try again.";
    return;
  }
  const codes: string[] = [];
  for (const agent of drawn.filter((each) => still.ids.includes(each))) {
    const done = await stop(host, agent);
    if (!done.ok) codes.push(codeOf(done.refusal));
  }
  if (codes.length > 0) note = `${many(codes.length, "agent")} couldn't be stopped (${clean(codes[0]!)}).`;
}

/** Carries out one head action: asking to stop every working agent, leaving the question, or
 * stopping the agents the question counted. Inputs: the host and the action id. Output:
 * none. */
export async function headAct(host: Host, action: string): Promise<void> {
  if (project === null) return;
  note = "";
  if (action === "head:stop-ask") asking = true;
  if (action === "head:stop-cancel") asking = false;
  if (action === "head:stop-confirm" && asking) {
    await stopDrawn(host, project);
    asking = false;
  }
}
