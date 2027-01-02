import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { moveState, placedOutside } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { LEFT_RUNNING, codeOf } from "./common.ts";

const UNFINISHED = "projects_move_unfinished";
const UNLINKED = "projects_move_unlinked";
const DONE = "This project is in your projects folder now.";
const WORDS: Readonly<Record<string, string>> = {
  ...LEFT_RUNNING,
  projects_move_copying: "Still copying. The project switches to the copy once it has been checked.",
  projects_move_disk_away: "The disk with this project is not there. Connect it and the move finishes by itself.",
  projects_copy_disk_away: "The disk with your projects folder is not there. Connect it and the copy is finished or cleaned up by itself.",
  projects_move_lost: "This project's folder is neither where it was nor in your projects folder. Put it in your projects folder to finish the move, or put it back where it was to cancel it.",
  projects_move_interrupted: "The copy stopped before it was done. CrazyAgent tidies up within a minute, and the project stays where it was.",
  projects_move_finished: DONE,
  projects_move_inside: DONE,
  [UNLINKED]: "The project uses its new folder now, but Git may not work in some agent copies or other worktrees inside it, because their links to the project could not be changed. Activity names the agents.",
  [UNFINISHED]: "The folder is in its new place, but CrazyAgent couldn't finish switching the project to it. Try again.",
  projects_move_stopped: "CrazyAgent closed before the folder was moved or copied, so the project stays where it was.",
  projects_move_agents: "An agent works in this project, or its work isn't accepted yet. Accept or discard it first.",
  projects_move_agents_unknown: "CrazyAgent can't tell whether agents are working, so nothing was moved.",
  projects_move_trashing: "This project's folder is on its way to the Trash. Try again in a minute.",
  projects_move_terminals: "Close this project's terminals first, those in its editor too.",
  projects_move_exists: "Your projects folder already has a folder with this name. Nothing was moved.",
  projects_move_cross_volume: "This folder is on another disk, so it can't be moved. Use Copy.",
  projects_move_changed: "The folders changed since you were asked. Nothing was moved.",
  projects_move_busy: "Another project is being moved. Try again when it has finished.",
  projects_move_home_moving: "Your projects folder itself is being moved. Try again when that has finished.",
  projects_move_holds_home: "Your projects folder is inside this project's folder, so the project stays where it is.",
  projects_move_missing: "The project's folder isn't there anymore.",
  projects_move_owner: "This folder belongs to another user, so it stays where it is.",
  projects_move_link: "This folder is a link, so it stays where it is.",
  projects_move_failed: "Couldn't move the folder. The project stays where it was.",
  projects_home_unset: "Choose a projects folder first.",
  projects_home_missing: "Your projects folder isn't there. The project stays where it was.",
  home_source_missing: "The project's folder isn't there anymore.",
  home_source_owner: "This folder or your projects folder belongs to another user, so nothing was copied.",
  home_destination_exists: "Your projects folder already has a folder with this name. Nothing was copied.",
  home_copy_linked_checkout: "This folder keeps its git data in another repository, so a copy would still share it. Use Move.",
  home_copy_special_file: "The folder holds a device or pipe file that can't be copied. The project stays where it was.",
  home_copy_too_large: "The folder has too many files or levels to copy. The project stays where it was.",
  home_copy_unverified: "The copy didn't match the original, so the project stays where it was.",
  home_copy_entry_swapped: "Something changed in the folder while it was copied, so the project stays where it was. Try again.",
  home_copy_names_fold: "Two names in the folder are the same in your projects folder, so it can't be copied.",
  home_copy_failed: "Couldn't copy the folder. The project stays where it was. Try again.",
  home_permission_denied: "CrazyAgent may not read or write part of the folder, so it wasn't copied. The project stays where it was.",
  home_icloud_not_downloaded: "Part of the folder is only in iCloud. Download it first, then copy again.",
};
const COPIED: Readonly<Record<string, string>> = {
  projects_move_exists: "Your projects folder already has a folder with this name. Nothing was copied.",
  projects_move_changed: "The folders changed since you were asked. Nothing was copied.",
  projects_move_agents_unknown: "CrazyAgent can't tell whether agents are working, so nothing was copied.",
};
const NO_HOME = "No projects folder can be found, so nothing can be moved into it now. If yours is on a disk, connect the disk. If you have none yet, choose one first.";

/** The states a move can stay in for good, where the owner may say which folder is the project. */
const UNSEEN: readonly string[] = ["projects_move_lost", "projects_move_disk_away", "projects_copy_disk_away"];
const CHOSEN: Readonly<Record<string, string>> = {
  projects_move_settled: "The project's folder was found by itself, so your choice wasn't needed.",
  projects_folder_renamed: "In your projects folder, the folder has to have the project's own folder name. Rename it, then choose it again.",
  projects_move_changed: "The folders changed since you were asked. Choose again.",
  projects_move_agents_unknown: "CrazyAgent can't tell whether agents are working. Try again.",
  home_source_missing: "That folder isn't there anymore. Choose another.",
  home_source_not_folder: "Choose a folder, not a file or a link.",
  home_source_invalid: "Choose a folder, not a file or a link.",
  home_source_unsafe: "This is your home folder, a system folder or the app's data, or holds one, so it can't be a project.",
  home_source_owner: "This folder belongs to another user, so it can't be a project here.",
  home_source_hidden: "Hidden folders can't be projects. Rename the folder so it has a plain name first.",
  home_source_added: "This folder holds, or sits inside, another project's folder.",
};

type Said = { readonly words: string; readonly tone: "success" | "warning" };
let note: (Said & { readonly project: string }) | null = null;

/** What a code of a move, a copy or a choice says. Inputs: the code and what was
 * asked for, or that it tells how something ended. */
function said(code: string, asked: "moved" | "copied" | "chosen" | "ended"): Said {
  const table = asked === "chosen" ? CHOSEN : asked === "copied" ? COPIED : {};
  const own = Object.hasOwn(table, code) ? table[code] : undefined;
  const words = own ?? (Object.hasOwn(WORDS, code) ? WORDS[code]! : `The folder wasn't ${asked === "ended" ? "moved or copied" : asked} (${clean(code)}).`);
  return { words, tone: words === DONE ? "success" : "warning" };
}

/** The Move into your projects folder part of General, drawn for a project whose folder is
 * outside it or whose move has something to say. Inputs: the host and the project id. Output:
 * the part's tree. */
export async function moveSection(host: Host, project: string): Promise<Tree> {
  const [placed, state] = await Promise.all([placedOutside(host, project), moveState(host, project)]);
  const outside = placed.ok && placed.value;
  const code = state.ok ? state.value : null;
  const own = note?.project === project && !(code === UNLINKED && note.tone === "success") ? note : null;
  const line = own !== null ? own : code === null ? null : said(code, "ended");
  const unfinished = code === UNFINISHED;
  if (!placed.ok && line === null && codeOf(placed.refusal) === "fs_home_unset") {
    return stack(heading("Move into your projects folder"), text(NO_HOME, "muted"));
  }
  if (!outside && line === null) return stack();
  return stack(
    heading("Move into your projects folder"),
    ...(line === null ? [] : [el({ kind: "notice", text: line.words, tone: line.tone })]),
    ...(unfinished ? [row(button("Finish the move", "move-project"))] : []),
    ...(code !== null && UNSEEN.includes(code)
      ? [
          text("If it won't come back, or the folder is somewhere else now, choose this project's folder. Nothing is moved or deleted.", "muted"),
          row(button("Choose the folder", "find-folder")),
        ]
      : []),
    ...(outside
      ? [
          text("This project's folder is outside your projects folder. Copy leaves it where it is.", "muted"),
          row(button("Move", "move-project"), button("Copy", "copy-project")),
        ]
      : []),
  );
}

/** Asks the owner which folder a project is whose move lost its own; the shell shows the folder
 * dialog and then both places. Inputs: the host and the project id. Output: none. */
export async function findAct(host: Host, project: string): Promise<void> {
  const answer = await host.call("owner.choose_project_folder", { project });
  note = null;
  if ("ok" in answer) {
    note = { project, tone: "success", words: "This project uses the folder you chose." };
    return;
  }
  const code = codeOf(answer.refused);
  if (code !== "owner_declined" && code !== UNFINISHED) note = { project, ...said(code, "chosen") };
}

/** Asks the host to move or copy the project; the shell shows both folders and asks the owner
 * first. What goes on or is left unfinished is read from the host when the part is drawn.
 * Inputs: the host, the project id and the action id. Output: none. */
export async function moveAct(host: Host, project: string, id: string): Promise<void> {
  const copy = id === "copy-project";
  const answer = await host.call(copy ? "owner.copy_project" : "owner.move_project", { project });
  note = null;
  if ("ok" in answer) {
    const done = answer.ok as { readonly copying?: boolean } | null;
    if (done?.copying === true) return;
    note = { project, tone: "success", words: copy ? "Copied into your projects folder." : "Moved into your projects folder." };
    return;
  }
  const code = codeOf(answer.refused);
  if (code !== "owner_declined" && code !== UNFINISHED) note = { project, ...said(code, copy ? "copied" : "moved") };
}
