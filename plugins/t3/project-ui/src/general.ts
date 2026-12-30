import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { saveSetup, setup } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import type { SetupFields } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { PLATFORMS, codeOf, prose, titled, unread } from "./common.ts";
import { graphAct, graphSection } from "./graph.ts";
import { landingAct, landingSection } from "./landing.ts";

type Part = "details" | "platforms";

const FAILURES: { readonly [code: string]: string } = {
  project_about_invalid: "The description is too long or has characters that can't be saved.",
  tech_stack_too_long: "Pick at most 32 tech stack items.",
  tech_stack_entry_invalid: "Each tech stack item must be unique and at most 64 characters.",
};

let last: { readonly part: Part; readonly refused: string } | null = null;

const refusal = (part: Part): Tree[] =>
  (last?.part === part && last.refused !== "" ? [el({ kind: "notice", text: last.refused, tone: "warning" })] : []);
const isSaved = (part: Part): boolean => last?.part === part && last.refused === "";

function details(fields: SetupFields): Tree[] {
  return [
    el(
      { kind: "card" },
      titled("About", isSaved("details")),
      ...refusal("details"),
      el({ kind: "field", id: "about", label: "What is it about?", value: prose(fields.about), multiline: true }),
      el({ kind: "field", id: "tech", label: "Tech stack, one item per line", value: prose(fields.tech_stack.join("\n")), multiline: true }),
      row(button("Save changes", "save-setup", ["about", "tech"])),
    ),
    titled("Platforms", isSaved("platforms")),
    ...refusal("platforms"),
    el({ kind: "card" }, ...PLATFORMS.map((each) => el({
      kind: "switch", id: `platform-${each.value}`, label: each.label, on: fields.platforms.includes(each.value),
      change: { id: `platform:${each.value}`, inputs: [`platform-${each.value}`] },
    }))),
  ];
}

/** The General section: what the project is, its platforms, where its accepted work lands and
 * its code graph.
 * Inputs: the host and the project id. Output: the section's tree. */
export async function generalSection(host: Host, project: string): Promise<Tree> {
  const read = await setup(host, project);
  return stack(
    ...(read.ok ? details(read.value) : [heading("About"), ...unread("project details", read.refusal)]),
    await landingSection(host, project),
    await graphSection(host, project),
    text(`Project id for support: ${clean(project)}`, "muted"),
  );
}

/** Saves one part of the setup over what is stored now. Inputs: the host, the project id, the
 * part and what it changes in the stored setup. Output: none. */
async function store(host: Host, project: string, part: Part, change: (held: SetupFields) => Partial<SetupFields>): Promise<void> {
  const held = await setup(host, project);
  const done = held.ok ? await saveSetup(host, project, { ...held.value, ...change(held.value) }) : held;
  const code = done.ok ? "" : codeOf(done.refusal);
  last = { part, refused: done.ok ? "" : FAILURES[code] ?? `That wasn't saved (${clean(code)}). Try again.` };
}

/** Carries out one action of the section. Inputs: the host, the project id, the action id and
 * the named inputs. Output: none. */
export async function generalAct(host: Host, project: string, id: string, inputs: { readonly [key: string]: string }): Promise<void> {
  last = null;
  if (id === "save-setup") {
    await store(host, project, "details", (held) => ({
      about: inputs.about ?? held.about,
      tech_stack: (inputs.tech ?? "").split("\n").map((line) => line.trim()).filter((line) => line !== ""),
    }));
  }
  const platform = PLATFORMS.find((each) => id === `platform:${each.value}`)?.value;
  if (platform !== undefined) {
    const on = inputs[`platform-${platform}`] === "true";
    await store(host, project, "platforms", ({ platforms }) => ({
      platforms: on ? [...platforms.filter((each) => each !== platform), platform] : platforms.filter((each) => each !== platform),
    }));
  }
  await landingAct(host, project, id, inputs);
  await graphAct(host, project, id, inputs);
}
