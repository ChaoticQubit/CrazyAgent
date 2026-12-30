import type { Host, Wire } from "../../../../crates/sdk/ts/src/core.ts";
import { counts as running } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { list } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { counts as waiting } from "../../../../crates/sdk/ts/src/generated/questions.ts";
import { actionable, clean, el, reply, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { TICK } from "../../../../crates/sdk/ts/src/tick.ts";
import type { RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";

export const NAV_KINDS = [
  "projects.ProjectsChanged",
  "agent_desk.AgentsChanged",
  "questions.QuestionAsked",
  "questions.QuestionSettled",
];

export const CARDS_PER_PAGE = 32;
const NAV_PAGES = 2;
const COUNT_PAGES = 4;

export type Card = { readonly id: string; readonly name: string; readonly folder: string };
type Cards = { readonly cards: readonly Card[]; readonly more: boolean };
export type Counts = ReadonlyMap<string, number>;

function isCard(value: Wire): value is Card {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    && typeof (value as { id?: Wire }).id === "string" && typeof (value as { name?: Wire }).name === "string"
    && typeof (value as { folder?: Wire }).folder === "string";
}

/** The projects as Home shows them, from `projects.cards` when the bus serves it and from
 * `projects.list` when it refuses. Inputs: the host, the last id already shown and the limit.
 * Output: the cards, or null when neither call answers. */
export async function read(host: Host, from: string | null, limit: number): Promise<Cards | null> {
  const served = await host.call("projects.cards", { after: from, limit });
  if ("ok" in served) {
    const value = served.ok as { readonly cards?: Wire; readonly more?: Wire } | null;
    const cards = value?.cards;
    if (Array.isArray(cards) && cards.every(isCard)) return { cards, more: value?.more === true };
    return null;
  }
  const listed = await list(host, from, limit);
  return listed.ok ? { cards: listed.value.items.map((item) => ({ ...item, folder: item.name })), more: listed.value.more } : null;
}

export const opens = (id: string): string => `go:project:overview:${id}`;

/** The sidebar's projects: the first pages of the list, each at the host's page size. Input: the
 * host. Output: the cards and whether more follow, or null when a read fails. */
async function listed(host: Host): Promise<Cards | null> {
  const cards: Card[] = [];
  let from: string | null = null;
  for (let at = 0; at < NAV_PAGES; at += 1) {
    const page: Cards | null = await read(host, from, CARDS_PER_PAGE);
    if (page === null) return null;
    cards.push(...page.cards);
    const last = page.cards.at(-1);
    if (!page.more || last === undefined) return { cards, more: false };
    from = last.id;
  }
  return { cards, more: true };
}

/** The running agents of each project. Input: the host. Output: the counts, or null when the
 * read is refused. */
export async function agentsRunning(host: Host): Promise<Counts | null> {
  const found = await running(host);
  return found.ok ? new Map(found.value.items.map((item) => [item.project, item.running])) : null;
}

/** The questions that wait in each project, over the first pages of counts. Input: the host.
 * Output: the counts read before the end or the first refusal. */
export async function questionsWaiting(host: Host): Promise<Counts> {
  const found = new Map<string, number>();
  let after: string | null = null;
  for (let page = 0; page < COUNT_PAGES; page += 1) {
    const read: Awaited<ReturnType<typeof waiting>> = await waiting(host, after);
    if (!read.ok) break;
    for (const item of read.value.counts) found.set(item.project, item.pending);
    after = read.value.next;
    if (after === null) break;
  }
  return found;
}

/** A project's running agents, then its waiting questions, each only when there are some.
 * Inputs: the two counts. Output: the parts. */
export function liveParts(working: number, asked: number): Tree[] {
  return [
    ...counted(working, "success", working === 1 ? "agent working" : "agents working"),
    ...counted(asked, "warning", asked === 1 ? "question" : "questions"),
  ];
}

/** A count after a project's name, with the words that say what it counts. Inputs: the count,
 * its tone and the words. Output: the two parts, or none for no count. */
function counted(count: number, tone: "success" | "warning", words: string): Tree[] {
  return count > 0 ? [el({ kind: "status_chip", tone, text: `${count}` }), text(words, "muted")] : [];
}

/** The sidebar's projects, each with its running agents and waiting questions. A list that can't
 * be read says so and is read again every few seconds. Input: the host. Output: the reply. */
export async function navPage(host: Host): Promise<RenderReply> {
  const page = await listed(host);
  if (page === null) return reply(text("Projects unavailable", "muted"), [...NAV_KINDS, TICK]);
  const agents = await agentsRunning(host);
  const questions = await questionsWaiting(host);
  const rows = page.cards.map((project) => {
    return el(
      { kind: "list_row", action: actionable(project.id) ? { id: opens(project.id) } : null, icon: "folder" },
      text(clean(project.name)),
      ...liveParts(agents?.get(project.id) ?? 0, questions.get(project.id) ?? 0),
    );
  });
  return reply(stack(
    text("Projects", "muted"),
    el({ kind: "list", selectable: false }, ...rows),
    ...(page.more ? [text("More projects are on Home", "muted")] : []),
  ), NAV_KINDS);
}
