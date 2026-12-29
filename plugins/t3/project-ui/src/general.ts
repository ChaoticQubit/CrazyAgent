import type { Host, Result } from "../../../../crates/sdk/ts/src/core.ts";
import { saveSetup, setup } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import type { SetupFields } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { button, clean, el, heading, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { PLATFORMS, codeOf, prose, unread } from "./common.ts";
import { landingAct, landingSection } from "./landing.ts";

const FAILURES: { readonly [code: string]: string } = {
  project_about_invalid: "The description is too long or has characters that can't be saved.",
  tech_stack_too_long: "Pick at most 32 tech stack items.",
  tech_stack_entry_invalid: "Each tech stack item must be unique and at most 64 characters.",
};

let note = "";

const failed = (result: Result<unknown>): string => {
  if (result.ok) return "";
  const code = codeOf(result.refusal);
  return FAILURES[code] ?? `That wasn't saved (${clean(code)}). Try again.`;
};

function details(fields: SetupFields): Tree[] {
  return [
    el({ kind: "field", id: "about", label: "What is it about?", value: prose(fields.about), multiline: true }),
    el({ kind: "field", id: "tech", label: "Tech stack, one item per line", value: prose(fields.tech_stack.join("\n")), multiline: true }),
    text("Platforms", "muted"),
    ...PLATFORMS.map((each) => el({ kind: "switch", id: `platform-${each.value}`, label: each.label, on: fields.platforms.includes(each.value) })),
    button("Save changes", "save-setup", ["about", "tech", ...PLATFORMS.map((each) => `platform-${each.value}`)]),
  ];
}

/** The General section: what the project is and where its accepted work lands. Inputs: the
 * host and the project id. Output: the section's tree. */
export async function generalSection(host: Host, project: string): Promise<Tree> {
  const read = await setup(host, project);
  return stack(
    heading("General"),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    ...(read.ok ? details(read.value) : unread("project details", read.refusal)),
    await landingSection(host, project),
    text(`Project id for support: ${clean(project)}`, "muted"),
  );
}

async function saveDetails(host: Host, project: string, inputs: { readonly [key: string]: string }): Promise<void> {
  const held = await setup(host, project);
  if (!held.ok) {
    note = failed(held);
    return;
  }
  const tech = (inputs.tech ?? "").split("\n").map((line) => line.trim()).filter((line) => line !== "");
  note = failed(await saveSetup(host, project, {
    ...held.value,
    about: inputs.about ?? held.value.about,
    tech_stack: tech,
    platforms: PLATFORMS.filter((each) => inputs[`platform-${each.value}`] === "true").map((each) => each.value),
  }));
}

/** Carries out one action of the section. Inputs: the host, the project id, the action id and
 * the named inputs. Output: none. */
export async function generalAct(host: Host, project: string, id: string, inputs: { readonly [key: string]: string }): Promise<void> {
  note = "";
  if (id === "save-setup") await saveDetails(host, project, inputs);
  await landingAct(host, project, id, inputs);
}
