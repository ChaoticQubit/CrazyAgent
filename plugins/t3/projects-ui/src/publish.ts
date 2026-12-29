import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { owners, ownersLoad, promptLoad, publishStart, status } from "../../../../crates/sdk/ts/src/generated/github.ts";
import type { Plan, Status } from "../../../../crates/sdk/ts/src/generated/github.ts";
import { button, el, heading, row, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { sentence, codeOf } from "../../github-ui/src/common.ts";
import { planFields, planInputs, readPlan, repositoryName } from "../../github-ui/src/plan_form.ts";

const PREFIX = "repo-";
const WAITS = "Sign in to GitHub, or turn publishing off.";
const HOW = "To publish this project, sign in to GitHub first.";

/** What New project holds about publishing: whether it is on, and the plan typed. */
export type Publishing = { readonly on: boolean; readonly plan: Plan };

export const PUBLISHING: Publishing = {
  on: false,
  plan: { owner: "", name: "", description: "", is_private: true, docs: false },
};

/** What the form sent about publishing. Input: the sent inputs. Output: the choice. */
export const typedPublishing = (inputs: Readonly<Record<string, string>>): Publishing =>
  ({ on: inputs["publish"] === "true", plan: readPlan(inputs, PREFIX) });

/** The sign-in, or nothing where this computer has no GitHub to publish to. */
async function signIn(host: Host): Promise<Status | null> {
  const read = await status(host);
  return read.ok && read.value.problem !== "github_sign_in_unavailable" ? read.value : null;
}

const signedIn = (read: Status): boolean => read.state === "signed_in" && read.login !== null;

/** Reads the accounts the form offers and says how publishing starts: on only when signed in.
 * Input: the bound host. Output: the starting choice. */
export async function openPublishing(host: Host): Promise<Publishing> {
  await ownersLoad(host);
  const read = await signIn(host);
  return { ...PUBLISHING, on: read !== null && signedIn(read) };
}

/** The publishing part of the New project form. Inputs: the bound host and what it holds.
 * Output: the fields and the ids the form sends; nothing where GitHub is off. */
export async function publishingFields(host: Host, held: Publishing): Promise<{ readonly trees: readonly Tree[]; readonly inputs: readonly string[] }> {
  const read = await signIn(host);
  if (read === null) return { trees: [], inputs: [] };
  const toggle = el({ kind: "switch", id: "publish", label: "Publish this project on GitHub", on: held.on });
  const top = [heading("GitHub"), toggle];
  if (!signedIn(read)) {
    return {
      trees: [...top, text(HOW, "muted"), row(button("Open GitHub settings", "go:settings:github", [], { look: "quiet" }))],
      inputs: ["publish"],
    };
  }
  const accounts = await owners(host);
  const plan = { ...held.plan, owner: held.plan.owner === "" ? read.login ?? "" : held.plan.owner };
  return {
    trees: [
      ...top,
      text("Nothing is sent until you have seen it and pressed Publish. Leave the name empty to use the project's.", "muted"),
      ...planFields(accounts.ok ? accounts.value.logins : [], plan, PREFIX),
    ],
    inputs: ["publish", ...planInputs(PREFIX)],
  };
}

/** Why Create must wait. Inputs: the bound host and what the form holds. Output: the sentence,
 * or nothing when it may go on. */
export async function publishingWaits(host: Host, held: Publishing): Promise<string> {
  if (!held.on) return "";
  const read = await signIn(host);
  return read === null || signedIn(read) ? "" : WAITS;
}

/** Starts the publish of a project just created, or has it looked at so its Overview can offer
 * one. Inputs: the bound host, what the form holds and the project. Output: what to tell the
 * owner, and whether a publish started. */
export async function publishCreated(host: Host, held: Publishing, project: { readonly id: string; readonly name: string }): Promise<{ readonly note: string; readonly started: boolean }> {
  if (!held.on) {
    await promptLoad(host, project.id);
    return { note: "", started: false };
  }
  const name = held.plan.name === "" ? repositoryName(project.name) : held.plan.name;
  const done = await publishStart(host, project.id, { ...held.plan, name });
  if (done.ok) return { note: "", started: true };
  return { note: `The project was created, but publishing wasn't started. ${sentence(codeOf(done.refusal))}`, started: false };
}
