import type { Host, Wire } from "../../../../crates/sdk/ts/src/core.ts";
import { list } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { actionable, button, clean, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { createAct, createPage, creating } from "./create.ts";

const CARDS_PER_PAGE = 32;
const NAV_ROWS = 64;
const COLUMNS = 3;

type Card = { readonly id: string; readonly name: string };
type Cards = { readonly cards: readonly Card[]; readonly more: boolean };

let after: string | null = null;

function isCard(value: Wire): value is Card {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    && typeof (value as { id?: Wire }).id === "string" && typeof (value as { name?: Wire }).name === "string";
}

/** The projects as Home shows them, from `projects.cards` when the bus serves it and from
 * `projects.list` when it refuses. Inputs: the host, the last id already shown and the limit.
 * Output: the cards, or null when neither call answers. */
async function read(host: Host, from: string | null, limit: number): Promise<Cards | null> {
  const served = await host.call("projects.cards", { after: from, limit });
  if ("ok" in served) {
    const value = served.ok as { readonly cards?: Wire; readonly more?: Wire } | null;
    const cards = value?.cards;
    if (Array.isArray(cards) && cards.every(isCard)) return { cards, more: value?.more === true };
    return null;
  }
  const listed = await list(host, from, limit);
  return listed.ok ? { cards: listed.value.items, more: listed.value.more } : null;
}

const opens = (id: string): string => `go:project:overview:${id}`;

function card(project: Card): Tree {
  const name = clean(project.name);
  const action = actionable(project.id) ? { id: opens(project.id) } : null;
  return el({ kind: "card", action }, heading(name), text("Open project", "muted"));
}

function failed(): Tree {
  return stack(el({ kind: "load_error", text: "Couldn't load your projects." }), button("Try again", "retry"));
}

async function grid(host: Host): Promise<Tree> {
  const page = await read(host, after, CARDS_PER_PAGE);
  if (page === null) return failed();
  const create = button("New project", "new:open");
  if (page.cards.length === 0 && after === null) {
    return stack(
      el({ kind: "empty", text: "No projects yet" }),
      text("Create a project, or add a folder from your projects folder.", "muted"),
      create,
    );
  }
  const last = page.cards.at(-1)?.id;
  const pager: Tree[] = [];
  if (after !== null) pager.push(button("First projects", "first"));
  if (page.more && last !== undefined && actionable(last)) pager.push(button("More projects", `more:${last}`));
  return stack(heading("Projects"), create, el({ kind: "grid", columns: COLUMNS }, ...page.cards.map(card)), row(...pager));
}

async function nav(host: Host): Promise<Tree> {
  const page = await read(host, null, NAV_ROWS);
  if (page === null) return text("Projects unavailable", "muted");
  const rows = page.cards.map((project) => el(
    { kind: "list_row", action: actionable(project.id) ? { id: opens(project.id) } : null },
    text(clean(project.name)),
  ));
  return stack(
    text("Projects", "muted"),
    el({ kind: "list", selectable: false }, ...rows),
    ...(page.more ? [text("More projects are on Home", "muted")] : []),
  );
}

/** Draws the sidebar's project list for the page "nav", else Home's project cards. Inputs: the
 * bound host and the render input. Output: the reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  if (input.page === "nav") return reply(await nav(host));
  return reply(creating() ? await createPage(host) : await grid(host));
}

/** Runs New project and turns the pages of the cards; "retry" changes nothing and the redraw
 * reads again. Inputs: the bound host and the action. Output: none. */
export async function act(host: Host, action: { readonly id: string; readonly inputs?: Readonly<Record<string, string>> }): Promise<void> {
  if (action.id.startsWith("new:")) await createAct(host, action.id, action.inputs ?? {});
  else if (action.id === "first") after = null;
  else if (action.id.startsWith("more:")) after = action.id.slice("more:".length);
}
