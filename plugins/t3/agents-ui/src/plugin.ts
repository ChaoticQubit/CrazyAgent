import type { Host, Result } from "../../../../crates/sdk/ts/src/core.ts";
import {
  finished, interrupt, leftovers, list, open, remove, removeLeftover, restart, send, start, stop,
} from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import type { Agent, AgentList } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { TICK } from "../../../../crates/sdk/ts/src/tick.ts";
import { gitStep, makeCommit } from "../../../../crates/sdk/ts/src/git_step.ts";
import { button, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { save, settingsPage } from "./cleanup.ts";
import { find, finder, forgetFiles, isPath, pathOf, tagged } from "./files.ts";
import { NO_POOL, agentRow, copyRow, listOf, poolHelp, sessionOf, sessionRow, sorted } from "./list.ts";
import type { Drawn } from "./list.ts";
import { instructions } from "./output.ts";
import type { Transcript } from "./output.ts";
import { messageTo, placeOf, told } from "./place.ts";
import { blocker, forget, installedNow, lostNow } from "./ready.ts";
import { pressQuestion, QUESTION_KINDS, waitingQuestion } from "./question.ts";
import { busy, elsewhere, isFull, limitNote, limitPlace, startForm } from "./start.ts";
import { usageCard } from "./usage.ts";
import { failed, words } from "./words.ts";

const KINDS = ["agent_desk.AgentsChanged", "model.ModelChanged", ...QUESTION_KINDS];
const LIST_PAGE = 64;
const ROWS_ABOVE_QUESTION = 4;
const AT_WORK: readonly string[] = ["starting", "running", "stopped", "refused"];
const TYPED_KEPT = 8;
const TERMINAL_SHARE = 66;

const page = {
  project: "",
  picked: "",
  fresh: true,
  started: "",
  agent: undefined as Agent | undefined,
  given: null as string | null,
  problem: "",
  turn: 0,
  sent: new Map<string, number>(),
  task: "",
  drafts: new Map<string, string>(),
  skip: { open: 0, done: 0, left: 0 },
  unserved: new Set<string>(),
  typed: [] as string[],
  read: new Map<string, Transcript>(),
  last: null as AgentList | null,
  desktop: false,
  poolless: false,
};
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

/** Reads back what the page kept: the picked agent, and the ones whose untyped task was dealt
 * with. Text that is not what the page writes counts as nothing kept. Input: the text. */
function recall(kept: string | null | undefined): void {
  page.picked = "";
  page.typed = [];
  try {
    const held: unknown = JSON.parse(kept ?? "[]");
    if (!Array.isArray(held) || !held.every((each) => typeof each === "string")) return;
    [page.picked = "", ...page.typed] = held as string[];
  } catch {
    return;
  }
}

/** The picked agent as the lists have it now, or as last seen while it is on another page of
 * them or was only just started. A remembered one that no longer runs gives way to the project's own terminal.
 * Inputs: the agents read, the session's agent and whether a list has other pages. */
function follow(agents: readonly Agent[], session: Agent | undefined, partial: boolean): void {
  const found = agents.find((agent) => agent.id === page.picked);
  const seen = found ?? (page.agent?.id === page.picked && (partial || page.started === page.picked) ? page.agent : undefined);
  const atWork = seen?.state === "running" || seen?.state === "starting";
  const kept = seen !== undefined && seen.id !== session?.id && !(page.fresh && !atWork);
  page.fresh = false;
  if (found !== undefined) page.started = "";
  page.agent = kept ? seen : undefined;
  if (!kept) page.picked = "";
}

/** The closed and left over part of the list, folded away. Inputs: the host, how the list is
 * drawn, the session's agent and now. Output: the folds. */
async function folds(closed: Awaited<ReturnType<typeof finished>>, left: Awaited<ReturnType<typeof leftovers>>, drawn: Drawn, session: Agent | undefined, now: number): Promise<Tree[]> {
  const over = closed.ok ? closed.value.items.filter((agent) => agent.id !== session?.id) : [];
  const names = left.ok ? left.value.items : [];
  return [
    ...(closed.ok ? [] : [failed("finished agents", closed.refusal)]),
    ...(closed.ok && over.length + page.skip.done > 0 ? [el({ kind: "fold", title: "Finished", open: false },
      ...listOf(over.map((agent) => agentRow(agent, drawn, now))), ...pager("done", closed.value.more))] : []),
    ...(left.ok ? [] : [failed("left over copies", left.refusal)]),
    ...(left.ok && names.length + page.skip.left > 0 ? [el({ kind: "fold", title: "Left over copies", open: false },
      text("Agent copies of your project that no agent owns any more.", "muted"),
      ...listOf(names.map(copyRow)), ...pager("left", left.value.more))] : []),
  ];
}

async function drawer(host: Host, agents: readonly Agent[]): Promise<Tree[]> {
  const agent = agents.find((each) => each.id === page.given);
  if (agent === undefined) return [];
  return [el({ kind: "drawer", title: "Instructions", close: "hide-given" },
    await instructions(host, agent.id, agent.task), button("Close", "hide-given"))];
}

async function agentsPage(host: Host, project: string): Promise<RenderReply> {
  const now = Date.now();
  const read = await list(host, project, page.skip.open);
  if (!read.ok && page.last === null) return reply(failed("agents", read.refusal), KINDS);
  const all = read.ok ? read.value : page.last as AgentList;
  page.last = all;
  const closed = await finished(host, project, page.skip.done);
  const left = await leftovers(host, project, page.skip.left);
  const ended = closed.ok ? closed.value.items : [];
  const session = sessionOf([...all.items, ...ended]);
  follow([...all.items, ...ended], session, all.more || page.skip.open > 0 || (closed.ok && closed.value.more) || page.skip.done > 0);

  const git = await gitStep(host, project, "git");
  const running = await busy(host);
  const full = isFull(running);
  const block = git.length > 0 ? stack(...git) : await blocker(host, project);
  if (page.poolless && block !== null) page.problem = "";
  const stopped = new Set([...all.items, ...ended].filter((agent) => agent.state !== "running").map((agent) => agent.id));
  page.typed = page.typed.filter((id) => !stopped.has(id));
  const shown = page.agent ?? (page.desktop ? session : undefined);
  const drawn: Drawn = { shown: shown?.id ?? null, desktop: page.desktop, full, unserved: page.unserved };
  const own = page.agent === undefined;
  const stops = block ?? (full && session?.state !== "running" ? limitPlace() : null);
  const inPlace = page.desktop && shown?.state !== "running" && (own || shown?.terminal === true);
  const seen = shown === undefined && !page.desktop ? null : {
    agent: shown, session: own, block: own ? stops : block, desktop: page.desktop, full, unserved: page.unserved,
    turn: page.sent.get(shown?.id ?? "") ?? 0, draft: page.drafts.get(shown?.id ?? "") ?? "",
  };
  const place = seen === null ? [] : [await placeOf(host, seen, page.read, now)];
  const form = block === null ? startForm(page.unserved, installedNow(), [...all.items, ...ended], page.turn, page.task) : null;

  const work = sorted(all.items.filter((agent) => agent.id !== session?.id && AT_WORK.includes(agent.state)));
  const inTime = page.problem !== "" && page.poolless;
  const late = inTime || block !== null ? -1 : work.findIndex((agent) => agent.refused === NO_POOL);
  const rows = [
    ...(session === undefined ? (page.desktop ? [sessionRow(own)] : []) : [agentRow(session, drawn, now)]),
    ...work.flatMap((agent, at) => [agentRow(agent, drawn, now), ...(at === late ? [poolHelp(project)] : [])]),
  ];
  const ready = form?.component.kind === "form";
  const begin = [...(form === null ? [] : [form]), ...finder(ready ? `task.turn${page.turn}` : null, seen === null ? null : messageTo(seen))];
  const note = await told(host, shown, shown !== undefined && page.typed.includes(shown.id));
  const question = await waitingQuestion(host, project);
  const beside = stack(
    ...(page.problem === "" ? [] : [el({ kind: "notice", text: page.problem, tone: "danger" })]),
    ...(inTime ? [poolHelp(project)] : []),
    ...(read.ok ? [] : [el({ kind: "notice", text: `The list is not up to date. ${words(read.refusal)}`, tone: "warning" })]),
    ...(note ?? []),
    ...(full ? [limitNote()] : []),
    ...lostNow(),
    ...(form !== null || inPlace ? [] : [block!]),
    ...(page.desktop && ready ? [] : begin),
    ...(question.length > 0 && rows.length > ROWS_ABOVE_QUESTION ? [text("A question waits for you below.", "accent")] : []),
    heading("Agents"),
    ...(rows.length === 0 ? [text("No agents yet", "muted")] : listOf(rows)),
    ...pager("open", all.more && work.length + 1 >= LIST_PAGE),
    ...question,
    ...(full ? await elsewhere(host, project, running, now) : []),
    ...await folds(closed, left, drawn, session, now),
    ...await usageCard(host, project, now),
    ...(page.desktop && ready ? [stack(...begin)] : []),
  );
  const growing = shown?.state === "running" && !shown.terminal;
  const waits = git.length === 0 && block !== null;
  const starting = all.items.some((agent) => agent.state === "starting");
  const over = await drawer(host, [...all.items, ...ended]);
  const body = page.desktop
    ? el({ kind: "split", direction: "row", ratio: TERMINAL_SHARE, fill: true }, ...place, beside)
    : stack(...place, beside);
  return reply(stack(body, ...over), growing || starting || waits || note === null ? [...KINDS, TICK] : KINDS,
    { keep: JSON.stringify([page.picked, ...page.typed]) });
}

/** Draws the Settings area for finished agents for the page "cleanup", else a project's
 * agents: on the desktop the project's live terminal, or the picked agent's, with the start
 * form and the agents beside it, and in the terminal app the picked agent's transcript above
 * them. Inputs: the bound host and the render input. Output: the reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  page.desktop = input.client === "desktop";
  if (input.page === "cleanup") return reply(await settingsPage(host));
  if (input.target.kind !== "project") return reply(el({ kind: "load_error", text: "No project is open." }));
  if (input.target.id !== page.project) {
    page.project = input.target.id;
    page.fresh = true;
    page.agent = undefined;
    page.given = null;
    page.problem = "";
    page.last = null;
    page.read.clear();
    page.task = "";
    page.drafts.clear();
    forgetFiles();
    page.skip = { open: 0, done: 0, left: 0 };
    recall(input.keep);
    forget();
  }
  return agentsPage(host, page.project);
}

/** Records how a write ended: its sentence when refused, and a harness the host does not serve.
 * Inputs: the result and the harness the write started, if any. Output: whether it passed. */
function settled(result: Result<unknown>, harness = ""): boolean {
  const code = !result.ok && "code" in result.refusal ? result.refusal.code : "";
  page.problem = result.ok || code === "owner_declined" ? "" : words(result.refusal);
  page.poolless = code === NO_POOL;
  if (code === "agents_harness_unserved") page.unserved.add(harness);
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
  const task = inputs[`task.turn${page.turn}`] ?? "";
  if (task.trim() === "") {
    page.problem = "Write what the agent should do.";
    page.poolless = false;
    return;
  }
  const started = await (page.desktop ? open : start)(host, page.project, harness, task);
  forget();
  if (!settled(started, harness) || !started.ok) return;
  page.turn += 1;
  page.task = "";
  page.picked = started.value.id;
  page.started = started.value.id;
  page.agent = started.value;
}

/** Puts a found file's tag into the task or one agent's message, after what was typed there,
 * as the field's next turn. Inputs: the parts of the action id and the fields' values. */
function tag(parts: readonly string[], inputs: { readonly [id: string]: string }): void {
  const [to = "", turn = "", at = "", ...rest] = parts;
  if (to === "given") {
    const given = inputs["path"] ?? "";
    if (!isPath(given)) return;
    page.task = tagged(inputs["typed"] ?? "", given);
    page.turn += 1;
    return;
  }
  const path = pathOf(turn, at);
  if (path === undefined) return;
  if (to === "task") {
    page.task = tagged(inputs[`task.turn${page.turn}`] ?? "", path);
    page.turn += 1;
  } else if (to === "message") {
    const id = rest.join(":");
    const sent = page.sent.get(id) ?? 0;
    page.drafts.set(id, tagged(inputs[`message.${id}.turn${sent}`] ?? "", path));
    page.sent.set(id, sent + 1);
  }
}

/** Runs one press: pick, start, send, stop, interrupt, restart, the removals and the
 * instructions. Removals are confirmed by the shell before they run. Inputs: the bound host
 * and the action. Output: none. */
export async function act(
  host: Host, action: { readonly id: string; readonly inputs?: { readonly [id: string]: string } },
): Promise<void> {
  if (await pressQuestion(host, action)) return;
  const [verb = "", ...parts] = action.id.split(":");
  const id = parts.join(":");
  if (verb === "page") {
    const [which = "", at = ""] = parts;
    if (which === "open" || which === "done" || which === "left") page.skip[which] = Number(at) || 0;
  } else if (verb === "pick") {
    page.picked = id;
    page.problem = "";
  } else if (verb === "given") page.given = id;
  else if (verb === "hide-given") page.given = null;
  else if (verb === "typed") page.typed = [id, ...page.typed].slice(0, TYPED_KEPT);
  else if (verb === "cleanup") await save(host, action.inputs ?? {});
  else if (verb === "start") await startAgent(host, action.inputs ?? {});
  else if (verb === "find") await find(host, page.project, action.inputs?.["find.query"] ?? "");
  else if (verb === "tag") tag(parts, action.inputs ?? {});
  else if (verb === "git") await commitFirst(host);
  else if (verb === "send") {
    const turn = page.sent.get(id) ?? 0;
    const message = action.inputs?.[`message.${id}.turn${turn}`] ?? "";
    if (message.trim() !== "" && settled(await send(host, id, message))) {
      page.drafts.delete(id);
      page.sent.set(id, turn + 1);
    }
  } else if (verb === "stop") {
    if (settled(await stop(host, id)) && page.started === id) page.started = page.picked = "";
  }
  else if (verb === "interrupt") settled(await interrupt(host, id));
  else if (verb === "restart") {
    const harness = page.last?.items.find((agent) => agent.id === id)?.harness ?? "";
    if (settled(await restart(host, id), harness)) page.read.delete(id);
  } else if (verb === "remove") settled(await remove(host, id));
  else if (verb === "leftover") settled(await removeLeftover(host, page.project, id));
}
