import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { placedOutside } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { codeOf } from "./common.ts";

const HOLDING: Readonly<Record<string, string>> = {
  projects_move_agents: "An agent works in this project, or its work isn't accepted yet. Accept or discard it first.",
  projects_move_agents_unknown: "CrazyAgent can't tell whether agents are working, so nothing was moved.",
  projects_move_terminals: "Close this project's terminals first.",
  projects_move_exists: "Your projects folder already has a folder with this name. Nothing was moved.",
  projects_move_cross_volume: "This folder is on another disk, so it can't be moved. Use Copy.",
  home_copy_linked_checkout: "This folder is a git worktree of another repository, so a copy would still share it. Use Move.",
  projects_move_changed: "The folders changed since you were asked. Nothing was moved.",
  projects_move_busy: "Another project is being moved. Try again when it has finished.",
  projects_move_missing: "The project's folder isn't there anymore.",
  projects_move_owner: "This folder belongs to another user, so it stays where it is.",
  projects_move_link: "This folder is a link, so it stays where it is.",
};

let note: { readonly project: string; readonly words: string; readonly tone: "success" | "warning" } | null = null;

/** The Move into your projects folder part of General, drawn only for a project whose folder
 * is outside it. Inputs: the host and the project id. Output: the part's tree. */
export async function moveSection(host: Host, project: string): Promise<Tree> {
  const placed = await placedOutside(host, project);
  const outside = placed.ok && placed.value;
  const said = note?.project === project && note.words !== "" ? note : null;
  if (!outside && said === null) return stack();
  return stack(
    heading("Move into your projects folder"),
    ...(said === null ? [] : [el({ kind: "notice", text: said.words, tone: said.tone })]),
    ...(outside
      ? [
          text("This project's folder is outside your projects folder. Copy leaves it where it is.", "muted"),
          row(button("Move", "move-project"), button("Copy", "copy-project")),
        ]
      : []),
  );
}

/** Asks the host to move or copy the project; the shell shows both folders and asks the owner
 * first. Inputs: the host, the project id and the action id. Output: none. */
export async function moveAct(host: Host, project: string, id: string): Promise<void> {
  const copy = id === "copy-project";
  const answer = await host.call(copy ? "owner.copy_project" : "owner.move_project", { project });
  if ("ok" in answer) {
    const done = answer.ok as { readonly copying?: boolean } | null;
    note = done?.copying === true
      ? { project, tone: "warning", words: "Still copying. The project switches to the copy once it has been checked." }
      : { project, tone: "success", words: copy ? "Copied into your projects folder." : "Moved into your projects folder." };
    return;
  }
  const code = codeOf(answer.refused);
  const words = code === "owner_declined" ? ""
    : Object.hasOwn(HOLDING, code) ? HOLDING[code]! : `The folder wasn't moved (${clean(code)}).`;
  note = { project, tone: "warning", words };
}
