import type { Host, Refusal, Result } from "../../../../crates/sdk/ts/src/core.ts";
import { createRepository, repository } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { pools } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { adopt, home, saveSetup } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import type { SetupFields } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { assignPool } from "../../project-ui/src/pool.ts";
import { actionable, button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { PLATFORMS, codeOf, prose } from "../../project-ui/src/common.ts";
import { chooseFolder } from "../../settings-ui/src/home.ts";
import { blocker } from "./reasons.ts";
import { startInput } from "./runs.ts";
import { PUBLISHING, openPublishing, publishCreated, publishingFields, publishingWaits, typedPublishing } from "./publish.ts";
import type { Publishing } from "./publish.ts";
import { start } from "../../../../crates/sdk/ts/src/generated/workflow.ts";

const RESEARCH: readonly { readonly value: string; readonly label: string }[] = [
  { value: "market_research", label: "Market research" },
  { value: "competitor_research", label: "Competitor research" },
  { value: "design_research", label: "Design research" },
  { value: "front_end_design", label: "Front-end design" },
  { value: "tech_stack_research", label: "Tech stack research" },
];
const POOL_LATER = ":default";
const RESEARCH_ON: readonly string[] = ["market_research", "competitor_research", "design_research"];
const INPUTS: readonly string[] = [
  "name", "about", "tech",
  ...PLATFORMS.map((each) => `platform-${each.value}`),
  ...RESEARCH.map((each) => `research-${each.value}`),
];
const SENTENCES: Readonly<Record<string, string>> = {
  home_folder_name: "Give the project a name without slashes or colons that doesn't start or end with a dot.",
  home_folder_exists: "Your projects folder already has a folder with this name. Choose another project name, or add that folder from Home.",
  home_folder_failed: "Couldn't make the project's folder. Check your projects folder.",
  projects_home_unset: "Choose your projects folder first.",
  projects_folder_unknown: "Your projects folder can't be read. Check its permissions.",
  project_about_invalid: "The description is too long or has characters that can't be saved.",
  tech_stack_too_long: "Pick at most 32 tech stack items.",
  tech_stack_entry_invalid: "Each tech stack item must be unique and at most 64 characters.",
};

type Draft = {
  readonly name: string;
  readonly about: string;
  readonly tech: string;
  readonly platforms: readonly string[];
  readonly research: readonly string[];
  readonly pool: string;
  readonly publishing: Publishing;
};

const EMPTY: Draft = { name: "", about: "", tech: "", platforms: [], research: RESEARCH_ON, pool: "", publishing: PUBLISHING };

type Added = { readonly id: string; readonly name: string };

type Flow =
  | { readonly step: "closed" }
  | { readonly step: "form"; readonly draft: Draft; readonly made: string | null; readonly added: Added | null; readonly note: string }
  | { readonly step: "creating" }
  | { readonly step: "created"; readonly id: string; readonly name: string; readonly missed: readonly string[]; readonly note: string; readonly published: boolean; readonly open: boolean };

let flow: Flow = { step: "closed" };

/** Whether New project is showing its form or its result in place of the project list. */
export const creating = (): boolean => flow.step !== "closed";

const openAction = (id: string): string => `go:project:overview:${id}`;

async function poolFields(host: Host, chosen: string): Promise<{ readonly above: Tree[]; readonly within: Tree[] }> {
  const listed = await pools(host);
  if (!listed.ok) return { above: [text("Couldn't read your pools, so research won't start.", "warning")], within: [] };
  const offered = listed.value.pools.filter((pool) => actionable(pool.id));
  if (offered.length === 0) {
    return {
      above: [
        text("Create a pool first: agents and research can't start without one.", "warning"),
        row(button("Create a pool", "go:settings:pools")),
      ],
      within: [],
    };
  }
  const choices = [...offered.map((pool) => ({ value: pool.id, label: clean(pool.name) })), { value: POOL_LATER, label: "Choose later" }];
  const selected = Math.max(0, choices.findIndex((each) => each.value === chosen));
  return {
    above: [],
    within: [heading("Which accounts should this project use?"), el({ kind: "select", id: "pool", label: "Account pool", choices, selected })],
  };
}

const sentence = (missed: readonly string[]): string => `Did not run: ${missed.join(" and ")}.`;

/** The New project page: one form, a note while it works, or what was created with the way to
 * it. While no projects folder is set it says to choose one. Input: the bound host. Output:
 * the tree, and the `go` that opens a created project, given once. */
export async function createPage(host: Host): Promise<{ readonly tree: Tree; readonly go: string | null }> {
  if (flow.step === "created") {
    const { id, name, missed, note, published, open } = flow;
    flow = { ...flow, open: false };
    const tree = stack(
      heading(clean(`Created ${name}`)),
      ...[note, missed.length === 0 ? "" : sentence(missed)].filter((each) => each !== "")
        .map((each) => el({ kind: "notice", text: each, tone: "warning" })),
      ...(published ? [text("Open the project to check what will be sent to GitHub, then press Publish.")] : []),
      row(...(actionable(id) ? [button("Open project", openAction(id))] : []), button("Back to projects", "new:cancel")),
    );
    return { tree, go: open && actionable(id) ? openAction(id) : null };
  }
  return { tree: await formPage(host), go: null };
}

async function formPage(host: Host): Promise<Tree> {
  if (flow.step !== "form") return stack(heading("New project"), text("Creating your project.", "muted"));
  const { draft, note, added } = flow;
  const status = await home(host);
  const cancel = button("Cancel", "new:cancel");
  if (!status.ok) return stack(el({ kind: "load_error", text: "Couldn't read your projects folder." }), button("Try again", "retry"), cancel);
  if (!status.value.set) {
    return stack(
      heading("New project"),
      text("Choose your projects folder first."),
      ...(note !== "" ? [el({ kind: "notice", text: note, tone: "warning" })] : []),
      row(button("Choose folder", "new:folder"), cancel),
    );
  }
  const pool = await poolFields(host, draft.pool);
  const publishing = await publishingFields(host, draft.publishing);
  const inputs = [...INPUTS, ...(pool.within.length > 0 ? ["pool"] : []), ...publishing.inputs];
  return stack(
    heading("New project"),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    ...pool.above,
    el(
      { kind: "form", id: "new-project", label: "Create project", submit: { id: "new:create", inputs: [...inputs] } },
      heading("Basics"),
      el({ kind: "field", id: "name", label: "Name", value: clean(draft.name), multiline: false, focus: true }),
      el({ kind: "field", id: "about", label: "What is it about?", value: prose(draft.about), multiline: true }),
      el({ kind: "field", id: "tech", label: "Tech stack, one item per line", value: prose(draft.tech), multiline: true }),
      text("Platforms", "muted"),
      ...PLATFORMS.map((each) => el({ kind: "switch", id: `platform-${each.value}`, label: each.label, on: draft.platforms.includes(each.value) })),
      heading("What should agents start on?"),
      text("Research left on starts when you press Create project and spends your accounts' tokens.", "muted"),
      ...RESEARCH.map((each) => el({ kind: "switch", id: `research-${each.value}`, label: each.label, on: draft.research.includes(each.value) })),
      ...pool.within,
      ...publishing.trees,
    ),
    row(cancel, ...(added !== null && actionable(added.id) ? [button("Open project", openAction(added.id))] : [])),
  );
}

function drafted(inputs: Readonly<Record<string, string>>): Draft {
  const on = (prefix: string, each: { readonly value: string }) => inputs[`${prefix}-${each.value}`] === "true";
  return {
    name: (inputs.name ?? "").trim(),
    about: inputs.about ?? "",
    tech: inputs.tech ?? "",
    platforms: PLATFORMS.filter((each) => on("platform", each)).map((each) => each.value),
    research: RESEARCH.filter((each) => on("research", each)).map((each) => each.value),
    pool: inputs.pool ?? "",
    publishing: typedPublishing(inputs),
  };
}

const chosenPool = (draft: Draft): string | null => (draft.pool === "" || draft.pool === POOL_LATER ? null : draft.pool);

function fields(draft: Draft): SetupFields {
  return {
    about: draft.about,
    tech_stack: draft.tech.split("\n").map((line) => line.trim()).filter((line) => line !== ""),
    platforms: PLATFORMS.filter((each) => draft.platforms.includes(each.value)).map((each) => each.value),
    research: [...draft.research],
    pool: chosenPool(draft),
  };
}

function problem(what: string, refusal: Refusal): string {
  const code = codeOf(refusal);
  if (code === "owner_declined") return "";
  return Object.hasOwn(SENTENCES, code) ? SENTENCES[code]! : clean(`${what} (${code})`);
}

async function firstCommit(host: Host, project: string): Promise<boolean> {
  const read = await repository(host, project);
  if (!read.ok) return false;
  const { state, commit, left_out, digest } = read.value;
  return state === "ready" || (await createRepository(host, project, commit, left_out, digest)).ok;
}

async function finish(host: Host, draft: Draft, project: Added, pooled: Result<unknown> | null): Promise<Flow> {
  const note = pooled === null || pooled.ok ? "" : problem("The project was added, but its pool wasn't saved.", pooled.refusal);
  const committed = await firstCommit(host, project.id);
  const wanted = draft.research.length > 0;
  const ready = wanted && committed && chosenPool(draft) !== null && pooled?.ok === true
    && await blocker(host, project.id) === null;
  const researched = ready && (await start(host, project.id, "research", startInput(draft.research))).ok;
  const missed = [...(committed ? [] : ["the first commit"]), ...(wanted && !researched ? ["research"] : [])];
  const sent = await publishCreated(host, draft.publishing, project);
  const said = [note, sent.note].filter((each) => each !== "").join(" ");
  return { step: "created", id: project.id, name: project.name, missed, note: said, published: sent.started, open: said === "" && committed && researched === ready };
}

async function create(host: Host, draft: Draft, made: string | null, added: Added | null): Promise<Flow> {
  const back = (note: string, folder: string | null, held: Added | null): Flow =>
    ({ step: "form", draft, made: folder, added: held, note });
  let project = added;
  const waits = await publishingWaits(host, draft.publishing);
  if (waits !== "") return back(waits, made, added);
  if (project === null) {
    if (draft.name === "") return back("Give the project a name.", made, null);
    if (made !== draft.name) {
      const folder = await host.call("owner.new_project_folder", { name: draft.name });
      if (!("ok" in folder)) return back(problem("Couldn't make the project's folder.", folder.refused), made, null);
    }
    const adopted = await adopt(host, draft.name);
    if (!adopted.ok) return back(problem("Couldn't add the project.", adopted.refusal), draft.name, null);
    project = { id: adopted.value.id, name: adopted.value.name };
  }
  const pooled = draft.pool === "" ? null : await assignPool(host, project.id, chosenPool(draft));
  const saved = await saveSetup(host, project.id, fields(draft));
  if (!saved.ok) {
    const why = problem("", saved.refusal);
    return back(clean(`${project.name} was added, but its details weren't saved. ${why}`.trim()), made, project);
  }
  return finish(host, draft, project, pooled);
}

/** Opens, closes or submits New project. One submit makes the folder through the frame's own
 * sheet, adds it as a project, puts it in the chosen pool or, with Choose later, in none, saves
 * its setup, asks for its first commit and starts the research left on. The first submit that adds the project is
 * the only one that can: later ones go on with it. Inputs: the bound host, the action id and
 * the named inputs. Output: none. */
export async function createAct(host: Host, id: string, inputs: Readonly<Record<string, string>>): Promise<void> {
  if (id === "new:open") {
    flow = { step: "form", draft: { ...EMPTY, publishing: await openPublishing(host) }, made: null, added: null, note: "" };
  }
  else if (id === "new:cancel") flow = { step: "closed" };
  else if (id === "new:folder" && flow.step === "form") flow = { ...flow, note: (await chooseFolder(host))?.text ?? "" };
  else if (id === "new:create" && flow.step === "form") {
    const { made, added } = flow;
    flow = { step: "creating" };
    flow = await create(host, drafted(inputs), made, added);
  }
}
