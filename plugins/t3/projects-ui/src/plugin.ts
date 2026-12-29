import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { actionable, button, clean, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { createAct, createPage, creating } from "./create.ts";
import { adding, existingAct, existingPage } from "./existing.ts";
import { CARDS_PER_PAGE, NAV_KINDS, navPage, opens, read } from "./nav.ts";
import type { Card } from "./nav.ts";
import { runAct, runsSection } from "./runs.ts";

const KINDS = ["projects.ProjectsChanged"];
const RUN_KINDS = [
  "workflow.WorkflowRunStarted",
  "workflow.WorkflowBlockStarted",
  "workflow.WorkflowStepped",
  "workflow.WorkflowRunEnded",
];

const COLUMNS = 3;

let after: string | null = null;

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
  const create = row(button("New project", "new:open"), button("Add an existing folder", "existing:open"));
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

/** Draws the sidebar's project list for the page "nav", a project's open runs for "runs",
 * else Home's project cards. Inputs: the
 * bound host and the render input. Output: the reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  if (input.page === "nav") return reply(await navPage(host), NAV_KINDS);
  if (input.page === "runs") return reply(input.target.kind === "project" ? await runsSection(host, input.target.id) : stack(), RUN_KINDS);
  if (creating()) {
    const { tree, go } = await createPage(host);
    return reply(tree, KINDS, go === null ? {} : { go });
  }
  return reply(adding() ? existingPage() : await grid(host), KINDS);
}

/** Runs New project and turns the pages of the cards; "retry" changes nothing and the redraw
 * reads again. Inputs: the bound host and the action. Output: none. */
export async function act(host: Host, action: { readonly id: string; readonly inputs?: Readonly<Record<string, string>> }): Promise<void> {
  if (action.id.startsWith("new:")) await createAct(host, action.id, action.inputs ?? {});
  else if (action.id.startsWith("existing:")) await existingAct(host, action.id);
  else if (action.id.startsWith("run:")) await runAct(host, action.id);
  else if (action.id === "first") after = null;
  else if (action.id.startsWith("more:")) after = action.id.slice("more:".length);
}
