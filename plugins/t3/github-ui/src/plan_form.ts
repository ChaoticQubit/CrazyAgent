import type { Plan } from "../../../../crates/sdk/ts/src/generated/github.ts";
import { el } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

/** The inputs a button must send for [`readPlan`]. */
export const PLAN_INPUTS: readonly string[] = ["owner", "name", "description", "visibility", "docs"];

const UNSAFE = /[^A-Za-z0-9_.-]+/gu;
const EDGES = /^[-.]+|[-.]+$/gu;
const VISIBILITY = [{ value: "private", label: "Private" }, { value: "public", label: "Public" }];

/** A repository name made from a project's name. Input: the name. Output: one GitHub takes. */
export const repositoryName = (name: string): string => name.replace(UNSAFE, "-").slice(0, 100).replace(EDGES, "");

/** The plan a new form starts from: private, without the docs folder. Inputs: the account and
 * the project's name. Output: the plan. */
export const startingPlan = (owner: string, project: string): Plan =>
  ({ owner, name: repositoryName(project), description: "", is_private: true, docs: false });

/** The fields of a publish plan. Inputs: the accounts to choose from and the plan shown.
 * Output: the fields. */
export function planFields(logins: readonly string[], plan: Plan): readonly Tree[] {
  const offered = logins.includes(plan.owner) ? logins : [plan.owner, ...logins];
  return [
    el({ kind: "select", id: "owner", label: "Account or organization",
      choices: offered.map((login) => ({ value: login, label: login })), selected: offered.indexOf(plan.owner) }),
    el({ kind: "field", id: "name", label: "Repository name", value: plan.name, multiline: false }),
    el({ kind: "field", id: "description", label: "Description (optional)", value: plan.description, multiline: false }),
    el({ kind: "segmented", id: "visibility", label: "Who can see it", choices: VISIBILITY, selected: plan.is_private ? 0 : 1 }),
    el({ kind: "switch", id: "docs", label: "Also publish the docs folder", on: plan.docs }),
  ];
}

/** The plan the fields hold; anything but an explicit Public is private. Input: the sent
 * inputs. Output: the plan. */
export function readPlan(inputs: Readonly<Record<string, string>>): Plan {
  return {
    owner: inputs["owner"] ?? "",
    name: (inputs["name"] ?? "").trim(),
    description: (inputs["description"] ?? "").trim(),
    is_private: inputs["visibility"] !== "public",
    docs: inputs["docs"] === "true",
  };
}
