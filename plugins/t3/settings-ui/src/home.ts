import type { Host, Refusal } from "../../../../crates/sdk/ts/src/core.ts";
import { home } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { button, clean, list, listRow, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { codeOf, failed, noted, top, unread } from "./common.ts";
import type { Note } from "./common.ts";

const SENTENCES: Readonly<Record<string, string>> = {
  projects_home_set: "Your projects folder is already set. Use Move projects folder to change it.",
  projects_home_unset: "Choose your projects folder first.",
  projects_home_missing: "That folder doesn't exist. Choose another one.",
  projects_home_not_folder: "Choose a folder, not a file or a link.",
  projects_home_unsafe: "Choose a separate folder for your projects, not your home folder or a system folder.",
  home_move_agents_open: "Some agents have work that isn't accepted or discarded yet. Accept or discard it in each project, then move the folder.",
  home_move_terminals_open: "Some projects have open terminals. Close them, those in the editor too, then move the folder.",
  projects_terminals_unended: "A program started in a project's terminal may still be running, so nothing was moved. If CrazyAgent can tell which one, that project's Activity names it: quit it, then try again. If none is named, try again in a moment. If this stays, restart this computer.",
  projects_editor_unended: "The editors were stopped, but a program one of them started may still be running, so nothing was moved. If CrazyAgent can tell which one, that project's Activity names it: quit it, then try again. If none is named, try again in a moment. If this stays, restart this computer.",
  home_move_agents_unknown: "CrazyAgent can't check your agents, so it won't move the folder. Restart CrazyAgent, then try again.",
  home_clone_running: "A repository is being cloned into your projects folder. Try again when it is done.",
  home_move_same: "This is already your projects folder.",
  home_move_nested: "Choose a projects folder that isn't inside the current one.",
  home_destination_exists: "The new folder already has a folder with one of your project names. Rename one of them first.",
  home_move_unreadable: "Your projects folder can't be read. Check its permissions.",
  home_move_too_many: "Your projects folder holds more than 512 folders, more than CrazyAgent moves at once. Move some out, then try again. Nothing was moved.",
  home_move_in_progress: "An earlier move stopped part way. Finish or undo it in Settings, under Projects folder.",
  move_project_in_progress: "A project is being moved. Try again when it is done.",
  home_move_partial: "Some projects were moved and couldn't be moved back. Finish or undo the move in Settings, under Projects folder.",
  home_move_folder_missing: "A project folder is in neither place. Put it back into one of the two folders, then try again.",
  home_copy_unverified: "Two copies of a project differ. Keep the one you want, then try again. Nothing was removed.",
  home_move_failed: "Couldn't move the folder. Nothing was removed. Try again.",
};

let note: Note = null;

/** Asks the owner to choose the first projects folder through the frame's sheet. Input: the
 * bound host. Output: the problem note, or null when it was set or the owner declined. */
export async function chooseFolder(host: Host): Promise<Note> {
  const answer = await host.call("owner.set_projects_folder", {});
  return "ok" in answer ? null : problem("Couldn't set your projects folder.", answer.refused);
}

function problem(what: string, refusal: Refusal): Note {
  return codeOf(refusal) === "owner_declined" ? null : failed(what, refusal, SENTENCES);
}

/** Draws the Projects folder area: whether the folder is set and readable, and the button that
 * sets or moves it. Input: the bound host. Output: the page. */
export async function draw(host: Host): Promise<Tree> {
  const head = top("Projects folder", "CrazyAgent keeps each project in its own folder inside this one.");
  const status = await home(host);
  if (!status.ok) return unread("Couldn't read your projects folder.");
  const { set, readable, unfinished, path } = status.value;
  if (unfinished) {
    return stack(
      head,
      ...noted(note),
      text("A move of your projects folder stopped part way, so projects may be in both folders.", "warning"),
      row(button("Finish moving", "home:finish", [], { look: "primary" }), button("Undo the move", "home:undo")),
    );
  }
  return stack(
    head,
    ...noted(note),
    list(listRow("folder", row(text(!set ? "No projects folder yet. Choose one to start." : readable ? "Your projects folder is set up."
      : "Your projects folder can't be read. Check its permissions.", set && !readable ? "warning" : "normal"),
    set ? button("Move projects folder", "home:move") : button("Choose folder", "home:set")))),
    ...(path === null || path === undefined ? [] : [text(clean(path), "muted")]),
  );
}

/** Sets or moves the projects folder, each through the frame's own sheet. Inputs: the bound
 * host and whether this is a move. Output: none. */
export async function change(host: Host, move: boolean): Promise<void> {
  if (!move) {
    note = await chooseFolder(host);
    return;
  }
  const answer = await host.call("projects.move_home", {});
  note = "ok" in answer
    ? { tone: "success", text: "Your projects moved to the new folder." }
    : problem("Couldn't move your projects folder.", answer.refused);
}

/** Finishes or undoes a move that stopped part way, the frame asking the owner first.
 * Inputs: the bound host and whether to finish it. Output: none. */
export async function end(host: Host, finish: boolean): Promise<void> {
  const answer = await host.call("projects.end_move", { finish });
  note = "ok" in answer
    ? { tone: "success", text: finish ? "Your projects moved to the new folder." : "The move was undone." }
    : problem(finish ? "Couldn't finish the move." : "Couldn't undo the move.", answer.refused);
}

/** Forgets what the last change left to say. */
export function forget(): void {
  note = null;
}
