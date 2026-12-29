import type { Host, Refusal } from "../../../../crates/sdk/ts/src/core.ts";
import { pools } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { gitStep, makeCommit } from "../../../../crates/sdk/ts/src/git_step.ts";
import { adopt, home, saveSetup } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import type { SetupFields } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { assignPool } from "../../project-ui/src/pool.ts";
import { actionable, button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { PLATFORMS, codeOf, prose } from "../../project-ui/src/common.ts";
import { chooseFolder } from "../../settings-ui/src/home.ts";
import { runsSection } from "./runs.ts";

const RESEARCH: readonly { readonly value: string; readonly label: string }[] = [
  { value: "market_research", label: "Market research" },
  { value: "competitor_research", label: "Competitor research" },
  { value: "design_research", label: "Design research" },
  { value: "front_end_design", label: "Front-end design" },
  { value: "tech_stack_research", label: "Tech stack research" },
];
const NO_POOL = ":default";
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
};

const EMPTY: Draft = { name: "", about: "", tech: "", platforms: [], research: [], pool: "" };

type Flow =
  | { readonly step: "closed" }
  | { readonly step: "form"; readonly draft: Draft; readonly made: string | null; readonly note: string }
  | { readonly step: "created"; readonly id: string; readonly name: string; readonly note: string };

let flow: Flow = { step: "closed" };

/** Whether New project is showing its form or its result in place of the project list. */
export const creating = (): boolean => flow.step !== "closed";

async function poolChoice(host: Host, chosen: string): Promise<Tree[]> {
  const listed = await pools(host);
  if (!listed.ok || listed.value.pools.length === 0) return [];
  const choices = [
    { value: NO_POOL, label: "Default" },
    ...listed.value.pools.filter((pool) => actionable(pool.id)).map((pool) => ({ value: pool.id, label: clean(pool.name) })),
  ];
  const selected = Math.max(0, choices.findIndex((each) => each.value === chosen));
  return [
    heading("Which accounts should this project use?"),
    el({ kind: "select", id: "pool", label: "Account pool", choices, selected }),
  ];
}

/** The New project page: the form, or what was created with the way to it. While no projects
 * folder is set it says to choose one. Input: the bound host. Output: the tree. */
export async function createPage(host: Host): Promise<Tree> {
  if (flow.step === "created") {
    return stack(
      heading(clean(`Created ${flow.name}`)),
      ...(flow.note === "" ? [] : [el({ kind: "notice", text: flow.note, tone: "warning" })]),
      ...await gitStep(host, flow.id, "new:git"),
      await runsSection(host, flow.id),
      row(
        ...(actionable(flow.id) ? [button("Open project", `go:project:overview:${flow.id}`)] : []),
        button("Back to projects", "new:cancel"),
      ),
    );
  }
  const status = await home(host);
  const cancel = button("Cancel", "new:cancel");
  if (!status.ok) return stack(el({ kind: "load_error", text: "Couldn't read your projects folder." }), button("Try again", "retry"), cancel);
  if (!status.value.set) {
    return stack(
      heading("New project"),
      text("Choose your projects folder first."),
      ...(flow.step === "form" && flow.note !== "" ? [el({ kind: "notice", text: flow.note, tone: "warning" })] : []),
      row(button("Choose folder", "new:folder"), cancel),
    );
  }
  if (flow.step !== "form") return stack(cancel);
  const { draft, note } = flow;
  const pool = await poolChoice(host, draft.pool);
  return stack(
    heading("New project"),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    el({ kind: "field", id: "name", label: "Name", value: clean(draft.name), multiline: false }),
    el({ kind: "field", id: "about", label: "What is it about?", value: prose(draft.about), multiline: true }),
    el({ kind: "field", id: "tech", label: "Tech stack, one item per line", value: prose(draft.tech), multiline: true }),
    text("Platforms", "muted"),
    ...PLATFORMS.map((each) => el({ kind: "switch", id: `platform-${each.value}`, label: each.label, on: draft.platforms.includes(each.value) })),
    heading("What should agents start on?"),
    text("Your picks are saved with the project. You can start research once it is created.", "muted"),
    ...RESEARCH.map((each) => el({ kind: "switch", id: `research-${each.value}`, label: each.label, on: draft.research.includes(each.value) })),
    ...pool,
    row(button("Create project", "new:create", pool.length > 0 ? [...INPUTS, "pool"] : INPUTS), cancel),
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
    pool: inputs.pool === undefined || inputs.pool === NO_POOL ? "" : inputs.pool,
  };
}

function fields(draft: Draft): SetupFields {
  return {
    about: draft.about,
    tech_stack: draft.tech.split("\n").map((line) => line.trim()).filter((line) => line !== ""),
    platforms: PLATFORMS.filter((each) => draft.platforms.includes(each.value)).map((each) => each.value),
    research: [...draft.research],
    pool: draft.pool === "" ? null : draft.pool,
  };
}

function problem(what: string, refusal: Refusal): string {
  const code = codeOf(refusal);
  if (code === "owner_declined") return "";
  return Object.hasOwn(SENTENCES, code) ? SENTENCES[code]! : clean(`${what} (${code})`);
}

async function create(host: Host, draft: Draft, made: string | null): Promise<Flow> {
  const back = (note: string, folder: string | null): Flow => ({ step: "form", draft, made: folder, note });
  if (draft.name === "") return back("Give the project a name.", made);
  if (made !== draft.name) {
    const folder = await host.call("owner.new_project_folder", { name: draft.name });
    if (!("ok" in folder)) return back(problem("Couldn't make the project's folder.", folder.refused), made);
  }
  const added = await adopt(host, draft.name);
  if (!added.ok) return back(problem("Couldn't add the project.", added.refusal), draft.name);
  const saved = await saveSetup(host, added.value.id, fields(draft));
  if (!saved.ok) return back(problem("The project was added, but its details weren't saved.", saved.refusal), draft.name);
  if (draft.pool !== "") {
    const pooled = await assignPool(host, added.value.id, draft.pool);
    if (!pooled.ok) return back(problem("The project was added, but its pool wasn't saved.", pooled.refusal), draft.name);
  }
  return { step: "created", id: added.value.id, name: added.value.name, note: "" };
}

/** Opens, closes or submits New project. A submit makes the folder through the frame's own
 * sheet, adds it as a project and saves its setup; after a failed step a second submit under
 * the same name goes on from there. Inputs: the bound host, the action id and the named
 * inputs. Output: none. */
export async function createAct(host: Host, id: string, inputs: Readonly<Record<string, string>>): Promise<void> {
  if (id === "new:open") flow = { step: "form", draft: EMPTY, made: null, note: "" };
  else if (id === "new:cancel") flow = { step: "closed" };
  else if (id === "new:folder" && flow.step === "form") flow = { ...flow, note: (await chooseFolder(host))?.text ?? "" };
  else if (id === "new:git" && flow.step === "created") {
    const refusal = await makeCommit(host, flow.id);
    flow = { ...flow, note: refusal === null ? "" : problem("Couldn't make the first commit.", refusal) };
  } else if (id === "new:create" && flow.step === "form") flow = await create(host, drafted(inputs), flow.made);
}
