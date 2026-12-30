import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { rename } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { codeOf, projectName } from "./common.ts";

const FIELD = "project-name";

let note = { project: "", words: "" };

/** The Name part of General: the name the project is shown by, which the owner can change.
 * Nothing when the project's name can't be read. Inputs: the host and the project id. Output:
 * the part's tree. */
export async function nameSection(host: Host, project: string): Promise<Tree> {
  const name = await projectName(host, project);
  if (name === null) return stack();
  return el(
    { kind: "card" },
    heading("Name"),
    ...(note.project !== project || note.words === "" ? [] : [el({ kind: "notice", text: note.words, tone: "warning" })]),
    el({ kind: "field", id: FIELD, label: "Project name", value: clean(name), multiline: false }),
    text("The project's folder keeps its name.", "muted"),
    row(button("Rename", "rename", [FIELD])),
  );
}

/** Saves the typed name. Inputs: the host, the project id and the named inputs. Output: none. */
export async function renameAct(host: Host, project: string, inputs: { readonly [key: string]: string }): Promise<void> {
  const done = await rename(host, project, (inputs[FIELD] ?? "").trim());
  const code = done.ok ? "" : codeOf(done.refusal);
  const words = done.ok ? "" : code === "projects_name_invalid"
    ? "A name is 1 to 100 characters on one line."
    : `The name wasn't changed (${clean(code)}).`;
  note = { project, words };
}
