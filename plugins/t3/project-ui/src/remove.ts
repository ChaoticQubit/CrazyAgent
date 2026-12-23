import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { remove } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { button, clean, el, heading, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { codeOf } from "./common.ts";

let removed = false;
let note = "";

/** Forgets what the last removal left. Input: none. Output: none. */
export function forgetRemove(): void {
  removed = false;
  note = "";
}

/** The page in place of a removed project's settings, or null while the project is there.
 * Input: none. Output: the tree or null. */
export function removedPage(): Tree | null {
  if (!removed) return null;
  return stack(el({ kind: "empty", text: "Project removed. Its folder stays on disk." }), button("Back to Home", "go:home"));
}

/** The remove section of the settings. Input: none. Output: the section's tree. */
export function removeSection(): Tree {
  return stack(
    heading("Remove project"),
    text("CrazyAgent forgets this project, its setup and its Overview tabs.", "muted"),
    text("The project folder stays on disk, with every file in it.", "muted"),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    button("Remove from dashboard (keep files)", "remove"),
  );
}

/** Removes the project; the shell asks the owner before the call runs. Inputs: the host, the
 * project id and the action id. Output: none. */
export async function removeAct(host: Host, project: string, id: string): Promise<void> {
  if (id !== "remove" || removed) return;
  note = "";
  const done = await remove(host, project);
  if (done.ok) removed = true;
  else note = `The project wasn't removed (${clean(codeOf(done.refusal))}).`;
}
