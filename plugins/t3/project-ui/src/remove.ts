import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { remove } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { button, clean, el, heading, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { LEFT_RUNNING, codeOf } from "./common.ts";

const TRASH: Readonly<Record<string, string>> = {
  ...LEFT_RUNNING,
  projects_trash_agents: "An agent works in this project, or its work isn't accepted yet. Accept or discard it first.",
  projects_trash_terminals: "Close this project's terminals first, those in its editor too.",
  projects_trash_outside: "This folder is outside your projects folder, so CrazyAgent leaves it where it is.",
  projects_trash_not_folder: "The project's folder is a link or a file, so it stays where it is.",
  projects_trash_missing: "The project's folder isn't there anymore.",
  projects_trash_owner: "This folder belongs to another user, so it stays where it is.",
  projects_trash_unsupported: "Moving a folder to the Trash isn't available on this computer. Remove the project and delete the folder yourself.",
  projects_trash_changed: "The folder changed since you were asked. Nothing was moved.",
  projects_trash_unfinished: "The folder isn't in the Trash yet. The move goes on by itself, and nothing starts in this project until it ends. Look again in a minute.",
  projects_trash_failed: "The folder couldn't be moved to the Trash. It is still where it was.",
};

let removed = false;
let trashed = false;
let note = "";

function gone(): Tree {
  const left = trashed ? "Its folder is in the Trash." : "Its folder stays on disk.";
  return stack(el({ kind: "empty", text: `Project removed. ${left}` }), button("Back to Home", "go:home"));
}

/** The Remove project section, or what is left to say once the project is removed. Input: none.
 * Output: the section's tree. */
export async function removeSection(): Promise<Tree> {
  if (removed) return gone();
  return stack(
    heading("Remove project"),
    text("CrazyAgent forgets this project, its setup, its notes and its Overview tabs.", "muted"),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    el(
      { kind: "card" },
      text("The project folder stays on disk, with every file in it."),
      button("Remove from dashboard (keep files)", "remove"),
    ),
    el(
      { kind: "card" },
      text("The project folder goes too. You can put it back from the Trash."),
      button("Move folder to Trash", "trash", [], { look: "danger" }),
    ),
  );
}

/** Removes the project; the shell asks the owner before the call runs. Inputs: the host, the
 * project id and the action id. Output: none. */
export async function removeAct(host: Host, project: string, id: string): Promise<void> {
  if ((id !== "remove" && id !== "trash") || removed) return;
  note = "";
  if (id === "trash") {
    const answer = await host.call("owner.trash_project", { project });
    if (!("ok" in answer)) {
      const code = codeOf(answer.refused);
      if (code !== "owner_declined") note = Object.hasOwn(TRASH, code) ? TRASH[code]! : `The folder wasn't moved (${clean(code)}).`;
      return;
    }
    trashed = true;
  }
  const done = await remove(host, project);
  if (done.ok) removed = true;
  else {
    const moved = trashed ? "The folder is in the Trash, but the" : "The";
    note = `${moved} project wasn't removed (${clean(codeOf(done.refusal))}).`;
  }
}
