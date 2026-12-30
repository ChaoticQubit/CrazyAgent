import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { recovery } from "../../../../crates/sdk/ts/src/generated/workflow.ts";
import { reposLoad } from "../../../../crates/sdk/ts/src/generated/github.ts";
import { found, home } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { actionable, button, clean, el, heading, icon, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { createAct, createPage, creating } from "./create.ts";
import { adding, existingAct, existingPage } from "./existing.ts";
import { gotoPage, search } from "./goto.ts";
import { agentsRunning, CARDS_PER_PAGE, liveParts, NAV_KINDS, navPage, opens, questionsWaiting, read } from "./nav.ts";
import type { Card, Counts } from "./nav.ts";
import { runAct, runsSection, title } from "./runs.ts";

const KINDS = ["projects.ProjectsChanged"];
const RUN_KINDS = [
  "workflow.WorkflowRunStarted",
  "workflow.WorkflowBlockStarted",
  "workflow.WorkflowStepped",
  "workflow.WorkflowRunEnded",
  "model.ModelChanged",
];

const HOME_KINDS = [...NAV_KINDS, ...RUN_KINDS, "window.Focused"];

const COLUMNS = 3;
const FOLDERS_PAGE = 64;
const FOLDER_PAGES = 8;
const FOLDERS_LISTED_MAX = 512;

let after: string | null = null;
let cloning = false;

/** The folder names of the cards' projects whose folder is not there. Nothing is claimed unless the
 * whole folder list was read from a saved, readable folder with no move left unfinished.
 * Inputs: the host and the cards. Output: the folder names. */
async function folderless(host: Host, cards: readonly Card[]): Promise<ReadonlySet<string>> {
  const folders = new Set<string>();
  let from: string | null = null;
  let more = true;
  for (let page = 0; more && page < FOLDER_PAGES; page += 1) {
    const listed: Awaited<ReturnType<typeof found>> = await found(host, from, FOLDERS_PAGE);
    if (!listed.ok || !listed.value.readable) return new Set();
    for (const folder of listed.value.folders) folders.add(folder);
    from = listed.value.folders.at(-1) ?? null;
    more = listed.value.more && from !== null;
  }
  if (more || folders.size >= FOLDERS_LISTED_MAX) return new Set();
  const absent = cards.filter((card) => !folders.has(card.folder)).map((card) => card.folder);
  if (absent.length === 0) return new Set();
  const saved = await home(host);
  return new Set(saved.ok && saved.value.set && !saved.value.unfinished ? absent : []);
}

/** Each failed run of a project, named; its Overview says why. Inputs: the host and the project
 * id. Output: the chips, none when the read is refused. */
async function failures(host: Host, project: string): Promise<Tree[]> {
  const read = await recovery(host, project);
  if (!read.ok) return [];
  return read.value.runs.map((run) => el({ kind: "status_chip", tone: "warning", text: `${title(run.workflow)} failed` }));
}

function card(project: Card, agents: Counts | null, asked: number, gone: boolean, stuck: readonly Tree[]): Tree {
  const action = actionable(project.id) ? { id: opens(project.id) } : null;
  const working = agents?.get(project.id) ?? 0;
  const lost = gone
    ? [el({ kind: "status_chip", tone: "warning", text: "Folder missing" }), text("Its folder can't be found.", "warning")]
    : [];
  const live = [liveParts(working, 0), liveParts(0, asked)].filter((parts) => parts.length > 0);
  return el(
    { kind: "card", action },
    row(icon("folder"), heading(clean(project.name))),
    ...lost,
    ...(stuck.length === 0 ? [] : [row(...stuck)]),
    ...(agents !== null && working === 0 ? [text("No agents working", "muted")] : []),
    ...live.map((parts) => row(...parts)),
    row(text("Open project", "muted"), icon("chevron-right")),
  );
}

function failed(): Tree {
  return stack(el({ kind: "load_error", text: "Couldn't load your projects." }), button("Try again", "retry"));
}

async function grid(host: Host): Promise<Tree> {
  const page = await read(host, after, CARDS_PER_PAGE);
  if (page === null) return failed();
  const create = [
    button("New project", "new:open", [], { look: "primary", icon: "plus" }),
    button("Clone from GitHub", "clone:open", [], { icon: "git-branch" }),
    button("Add an existing folder", "existing:open", [], { icon: "folder-input" }),
  ];
  if (page.cards.length === 0 && after === null) {
    return stack(
      el({ kind: "empty", text: "No projects yet" }),
      text("Create a project, or add a folder from your projects folder.", "muted"),
      row(...create),
    );
  }
  const last = page.cards.at(-1)?.id;
  const pager: Tree[] = [];
  if (after !== null) pager.push(button("First projects", "first"));
  if (page.more && last !== undefined && actionable(last)) pager.push(button("More projects", `more:${last}`));
  const agents = await agentsRunning(host);
  const questions = await questionsWaiting(host);
  const gone = await folderless(host, page.cards);
  const cards: Tree[] = [];
  for (const project of page.cards) {
    const stuck = await failures(host, project.id);
    cards.push(card(project, agents, questions.get(project.id) ?? 0, gone.has(project.folder), stuck));
  }
  return stack(row(heading("Projects"), ...create), el({ kind: "grid", columns: COLUMNS }, ...cards), row(...pager));
}

/** Draws the sidebar's project list for the page "nav", a project's open runs for "runs",
 * else Home's project cards. Inputs: the
 * bound host and the render input. Output: the reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  if (input.page === "nav") return reply(await navPage(host), NAV_KINDS);
  if (input.page === "goto") {
    const project = input.target.kind === "project" ? input.target.id : null;
    return reply(await gotoPage(host, project), ["agent_desk.AgentsChanged"]);
  }
  if (input.page === "runs") return reply(input.target.kind === "project" ? await runsSection(host, input.target.id) : stack(), RUN_KINDS);
  if (creating()) {
    const { tree, go } = await createPage(host);
    return reply(tree, KINDS, go === null ? {} : { go });
  }
  if (adding()) return reply(existingPage(), KINDS);
  return reply(await grid(host), HOME_KINDS, cloning ? { go: "go:clone" } : {});
}

/** Opens the clone page with its list being read, runs New project and turns the pages of the cards; "retry" changes nothing and the redraw
 * reads again. Inputs: the bound host and the action. Output: none. */
export async function act(host: Host, action: { readonly id: string; readonly inputs?: Readonly<Record<string, string>> }): Promise<void> {
  if (action.id === "find") return search(action.inputs?.["find.query"] ?? "");
  cloning = action.id === "clone:open";
  if (cloning) await reposLoad(host, 1);
  else if (action.id.startsWith("new:")) await createAct(host, action.id, action.inputs ?? {});
  else if (action.id.startsWith("existing:")) await existingAct(host, action.id);
  else if (action.id.startsWith("run:")) await runAct(host, action.id);
  else if (action.id === "first") after = null;
  else if (action.id.startsWith("more:")) after = action.id.slice("more:".length);
}
