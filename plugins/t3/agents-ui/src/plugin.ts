import type { Host, Result } from "../../../../crates/sdk/ts/src/core.ts";
import {
  finished, interrupt, leftovers, list, open, remove, removeLeftover, restart, send, start, stop,
} from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import type { Agent } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { gitStep, makeCommit } from "../../../../crates/sdk/ts/src/git_step.ts";
import { actionable, button, clean, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { save, settingsPage } from "./cleanup.ts";
import { follow, instructions, shown, transcript } from "./output.ts";
import type { Transcript } from "./output.ts";
import { failed, words } from "./words.ts";

const HARNESSES = [
  { value: "claude-code", label: "Claude Code" },
  { value: "codex", label: "Codex" },
] as const;
const STATES: { readonly [state: string]: { readonly word: string; readonly tone: "accent" | "muted" | "success" | "warning" } } = {
  running: { word: "Running", tone: "accent" },
  stopped: { word: "Stopped", tone: "warning" },
  finished: { word: "Finished", tone: "muted" },
  accepted: { word: "Accepted", tone: "success" },
  discarded: { word: "Discarded", tone: "muted" },
};

const page = {
  project: "",
  open: null as string | null,
  screen: null as string | null,
  given: null as string | null,
  problem: "",
  poolless: false,
  turn: 0,
  skip: { open: 0, done: 0, left: 0 },
  unserved: new Set<string>(),
  harnesses: new Map<string, string>(),
  read: new Map<string, Transcript>(),
  desktop: false,
};

const harnessName = (id: string): string => HARNESSES.find((known) => known.value === id)?.label ?? clean(id);

/** The buttons that open a harness's own terminal session on the project, on the desktop
 * only, where the frame draws terminals. */
function sessions(project: string): Tree[] {
  const offered = HARNESSES.filter((harness) => !page.unserved.has(harness.value));
  if (!page.desktop || !actionable(project) || offered.length === 0) return [];
  return [row(...offered.map((harness) => button(`Open ${harness.label} terminal`, `term:session:${harness.value}:${project}`)))];
}

function terminal(id: string): Tree[] {
  return page.desktop ? [button("Open terminal", `term:agent:${id}`)] : [];
}

function startForm(): Tree {
  const offered = HARNESSES.filter((harness) => !page.unserved.has(harness.value));
  if (offered.length === 0) return el({ kind: "notice", text: "No harness can run agents in this build.", tone: "warning" });
  const harness = "harness";
  const task = `task.${page.turn}`;
  return el(
    { kind: "form", id: "start", label: "Start agent", submit: { id: "start", inputs: [harness, task] } },
    el({ kind: "select", id: harness, label: "Harness", choices: [...offered], selected: 0 }),
    el({ kind: "field", id: task, label: "Task", value: "", multiline: true }),
  );
}

function buttons(agent: Agent): Tree[] {
  const id = agent.id;
  if (!actionable(id)) return [];
  page.harnesses.set(id, agent.harness);
  const open = page.open === id;
  const output = button(open ? "Hide output" : "Show output", open ? "hide" : `show:${id}`);
  const given = page.given === id
    ? button("Hide instructions", "hide-given") : button("Show instructions", `given:${id}`);
  if (agent.state === "running" && agent.terminal) {
    return [...(page.desktop ? [button("Show terminal", `screen:${id}`)] : []), given, button("Stop", `stop:${id}`)];
  }
  if (agent.state === "running") return [output, given, button("Interrupt", `interrupt:${id}`), button("Stop", `stop:${id}`)];
  const kept = page.read.has(id) ? [output, given] : [given];
  if (agent.state === "accepted") return [...kept, button("Remove copy", `remove:${id}`)];
  if (agent.state === "discarded" || page.unserved.has(agent.harness)) return kept;
  return [...kept, button("Start again", `restart:${id}`), ...terminal(id)];
}

async function card(host: Host, agent: Agent): Promise<Tree> {
  const state = STATES[agent.state] ?? { word: clean(agent.state), tone: "muted" as const };
  const open = page.open === agent.id;
  const below: Tree[] = [];
  if (open) {
    let held = page.read.get(agent.id);
    if (agent.state === "running") {
      held ??= transcript();
      page.read.set(agent.id, held);
      await follow(host, agent.id, held);
    }
    below.push(shown(held));
    if (agent.state === "running") {
      const field = `message.${page.turn}`;
      below.push(el(
        { kind: "form", id: "send", label: "Send", submit: { id: `send:${agent.id}`, inputs: [field] } },
        el({ kind: "field", id: field, label: "Message to the agent", value: "", multiline: true }),
      ));
    }
  }
  if (page.given === agent.id) below.push(await instructions(host, agent.id));
  return el(
    { kind: "card", action: null },
    heading(clean(agent.task)),
    row(el({ kind: "status_chip", text: state.word, tone: state.tone }),
      text(`${harnessName(agent.harness)} on ${clean(agent.branch)}`, "muted")),
    row(...buttons(agent)),
    ...below,
  );
}

async function section(host: Host, title: string, agents: readonly Agent[]): Promise<Tree[]> {
  if (agents.length === 0) return [];
  const cards: Tree[] = [];
  for (const agent of agents) cards.push(await card(host, agent));
  return [heading(title), ...cards];
}

function copies(names: readonly string[]): Tree[] {
  if (names.length === 0) return [];
  return [
    heading("Left over copies"),
    text("Agent copies of your project that no agent owns any more.", "muted"),
    ...names.map((name) => row(text(clean(name)), ...(actionable(name) ? [button("Remove", `leftover:${name}`)] : []))),
  ];
}

const LIST_PAGE = 64;
type Listed = keyof typeof page.skip;

/** The buttons that move one long list a page on or back. Inputs: which list and whether more
 * follows. Output: the row, or nothing for a list that fits one page. */
function pager(which: Listed, more: boolean): Tree[] {
  const at = page.skip[which];
  const buttons = [
    ...(at > 0 ? [button("Newer", `page:${which}:${Math.max(0, at - LIST_PAGE)}`)] : []),
    ...(more ? [button("Older", `page:${which}:${at + LIST_PAGE}`)] : []),
  ];
  return buttons.length > 0 ? [row(...buttons)] : [];
}

async function agentsPage(host: Host, project: string): Promise<Tree> {
  const all = await list(host, project, page.skip.open);
  if (!all.ok) return failed("agents", all.refusal);
  const done = await finished(host, project, page.skip.done);
  const left = await leftovers(host, project, page.skip.left);
  const open = all.value.items.filter((agent) => agent.state === "running" || agent.state === "stopped");
  const closed = done.ok ? done.value.items : [];
  const empty = open.length + closed.length === 0;
  const shown = all.value.items.find((agent) => agent.id === page.screen && agent.state === "running" && agent.terminal);
  const git = await gitStep(host, project, "git");
  return stack(
    heading("Agents"),
    row(button("Refresh", "refresh"),
      ...(actionable(project) ? [button("Review changes", `go:project:changes:${project}`)] : [])),
    ...(page.problem === "" ? [] : [el({ kind: "notice", text: page.problem, tone: "danger" })]),
    ...(page.problem === "" || !page.poolless ? [] : [row(button("Open pools", "go:settings:pools"),
      ...(actionable(project) ? [button("Open project settings", `go:project:settings:${project}`)] : []))]),
    ...(git.length > 0 ? git : [startForm(), ...sessions(project)]),
    ...(page.desktop ? [el({ kind: "desktop_only", feature: "terminal", title: "Terminal", ...(shown ? { handle: shown.id } : {}) })] : []),
    ...(empty ? [el({ kind: "empty", text: "No agents yet" })] : []),
    ...await section(host, "Agents", open),
    ...pager("open", all.value.more && open.length === LIST_PAGE),
    ...(done.ok ? await section(host, "Finished", closed) : [failed("finished agents", done.refusal)]),
    ...(done.ok ? pager("done", done.value.more) : []),
    ...(left.ok ? [...copies(left.value.items), ...pager("left", left.value.more)] : [failed("left over copies", left.refusal)]),
  );
}

/** Draws the Settings area for finished agents for the page "cleanup", else a project's agents:
 * the start form, the agents at work with their output, the finished ones and the copies
 * nothing owns. Inputs: the bound host and the render input.
 * Output: the reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  page.desktop = input.client === "desktop";
  if (input.page === "cleanup") return reply(await settingsPage(host));
  if (input.target.kind !== "project") return reply(el({ kind: "load_error", text: "No project is open." }));
  if (input.target.id !== page.project) {
    page.project = input.target.id;
    page.open = null;
    page.screen = null;
    page.problem = "";
    page.read.clear();
    page.skip = { open: 0, done: 0, left: 0 };
  }
  return reply(await agentsPage(host, page.project));
}

/** Records how a write ended: its sentence when refused, and a harness the host does not serve.
 * Inputs: the result and the harness the write started, if any. Output: whether it passed. */
function settled(result: Result<unknown>, harness = ""): boolean {
  const declined = !result.ok && "code" in result.refusal && result.refusal.code === "owner_declined";
  page.problem = result.ok || declined ? "" : words(result.refusal);
  page.poolless = !result.ok && "code" in result.refusal && result.refusal.code === "agents_project_no_pool";
  if (!result.ok && "code" in result.refusal && result.refusal.code === "agents_harness_unserved") {
    page.unserved.add(harness);
  }
  return result.ok;
}

async function commitFirst(host: Host): Promise<void> {
  const refusal = await makeCommit(host, page.project);
  const declined = refusal !== null && "code" in refusal && refusal.code === "owner_declined";
  page.problem = refusal === null || declined ? "" : words(refusal);
  page.poolless = false;
}

async function startAgent(host: Host, inputs: { readonly [id: string]: string }): Promise<void> {
  const harness = inputs["harness"] ?? "";
  const task = inputs[`task.${page.turn}`] ?? "";
  if (task.trim() === "") {
    page.poolless = false;
    page.problem = "Write what the agent should do.";
    return;
  }
  const onScreen = page.desktop;
  const started = await (onScreen ? open : start)(host, page.project, harness, task);
  if (settled(started, harness) && started.ok) {
    page.turn += 1;
    if (onScreen) page.screen = started.value.id;
    else page.open = started.value.id;
  }
}

/** Runs one press: start, send, stop, interrupt, restart and the removals, and the output
 * toggle. Removals are confirmed by the shell before they run. Inputs: the bound host and the
 * action. Output: none. */
export async function act(
  host: Host, action: { readonly id: string; readonly inputs?: { readonly [id: string]: string } },
): Promise<void> {
  const [verb = "", ...parts] = action.id.split(":");
  const id = parts.join(":");
  if (verb === "page") {
    const [which = "", at = ""] = parts;
    if (which === "open" || which === "done" || which === "left") page.skip[which] = Number(at) || 0;
  } else if (verb === "show") page.open = id;
  else if (verb === "screen") page.screen = id;
  else if (verb === "hide") page.open = null;
  else if (verb === "given") page.given = id;
  else if (verb === "hide-given") page.given = null;
  else if (verb === "refresh") page.problem = "";
  else if (verb === "cleanup") await save(host, action.inputs ?? {});
  else if (verb === "start") await startAgent(host, action.inputs ?? {});
  else if (verb === "git") await commitFirst(host);
  else if (verb === "send") {
    const message = action.inputs?.[`message.${page.turn}`] ?? "";
    if (message.trim() !== "" && settled(await send(host, id, message))) page.turn += 1;
  } else if (verb === "stop") settled(await stop(host, id));
  else if (verb === "interrupt") settled(await interrupt(host, id));
  else if (verb === "restart") {
    const harness = page.harnesses.get(id) ?? "";
    if (settled(await restart(host, id), harness)) page.read.delete(id);
  } else if (verb === "remove") settled(await remove(host, id));
  else if (verb === "leftover") settled(await removeLeftover(host, page.project, id));
}
