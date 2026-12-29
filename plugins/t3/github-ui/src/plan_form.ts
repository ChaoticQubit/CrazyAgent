import type { Plan } from "../../../../crates/sdk/ts/src/generated/github.ts";
import { el } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

const NAMES = ["owner", "name", "description", "visibility", "docs"];

/** The inputs a button must send for [`readPlan`]. Input: what the form puts before each id.
 * Output: the ids. */
export const planInputs = (prefix = ""): readonly string[] => NAMES.map((name) => `${prefix}${name}`);

const UNSAFE = /[^A-Za-z0-9_.-]+/gu;
const EDGES = /^[-.]+|[-.]+$/gu;
const VISIBILITY = [{ value: "private", label: "Private" }, { value: "public", label: "Public" }];

/** A repository name made from a project's name. Input: the name. Output: one GitHub takes. */
export const repositoryName = (name: string): string => name.replace(UNSAFE, "-").slice(0, 100).replace(EDGES, "");

/** The plan a new form starts from: private, without the docs folder. Inputs: the account and
 * the project's name. Output: the plan. */
export const startingPlan = (owner: string, project: string): Plan =>
  ({ owner, name: repositoryName(project), description: "", is_private: true, docs: false });

/** The fields of a publish plan. Inputs: the accounts to choose from, the plan shown and what
 * to put before each id. Output: the fields. */
export function planFields(logins: readonly string[], plan: Plan, prefix = ""): readonly Tree[] {
  const offered = logins.includes(plan.owner) ? logins : [plan.owner, ...logins];
  return [
    el({ kind: "select", id: `${prefix}owner`, label: "Account or organization",
      choices: offered.map((login) => ({ value: login, label: login })), selected: offered.indexOf(plan.owner) }),
    el({ kind: "field", id: `${prefix}name`, label: "Repository name", value: plan.name, multiline: false }),
    el({ kind: "field", id: `${prefix}description`, label: "Description (optional)", value: plan.description, multiline: false }),
    el({ kind: "segmented", id: `${prefix}visibility`, label: "Who can see it", choices: VISIBILITY, selected: plan.is_private ? 0 : 1 }),
    el({ kind: "switch", id: `${prefix}docs`, label: "Also publish the docs folder", on: plan.docs }),
  ];
}

/** The plan the fields hold; anything but an explicit Public is private. Inputs: the sent
 * inputs and what was put before each id. Output: the plan. */
export function readPlan(inputs: Readonly<Record<string, string>>, prefix = ""): Plan {
  const sent = (name: string): string => inputs[`${prefix}${name}`] ?? "";
  return {
    owner: sent("owner"),
    name: sent("name").trim(),
    description: sent("description").trim(),
    is_private: sent("visibility") !== "public",
    docs: sent("docs") === "true",
  };
}
