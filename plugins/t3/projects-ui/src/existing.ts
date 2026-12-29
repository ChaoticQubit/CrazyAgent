import type { Host, Wire } from "../../../../crates/sdk/ts/src/core.ts";
import { promptLoad } from "../../../../crates/sdk/ts/src/generated/github.ts";
import { adopt } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

const SENTENCES: Readonly<Record<string, string>> = {
  projects_home_unset: "Choose your projects folder first, on Home.",
  home_source_missing: "That folder isn't there anymore. Choose it again.",
  home_source_not_folder: "Choose a folder, not a file or a link.",
  home_source_invalid: "Choose a folder, not a file or a link.",
  home_source_in_home: "This folder is already in your projects folder. Add it from New project by its name.",
  home_source_unsafe: "This is your home folder, a system folder or the app's data, or holds one, so it can't be added.",
  home_source_owner: "This folder belongs to another user, so it can't be added.",
  home_source_hidden: "Hidden folders can't be added. Rename the folder so it has a plain name first.",
  home_source_name: "Rename the folder so it has a plain name first.",
  home_source_added: "This folder holds, or sits inside, a folder you already added.",
  home_destination_exists: "You already have a folder with this name. Rename one of them first.",
  home_places_full: "No more folders can be added where they are. Copy it in instead.",
  home_copy_linked_checkout: "This folder is a git worktree or submodule of another repository, so a copy would still share it. Use it where it is instead.",
  home_copy_special_file: "The folder holds a device or pipe file that can't be copied.",
  home_copy_too_large: "The folder has too many files or levels to copy. Use it where it is instead.",
  home_copy_unverified: "The copy didn't match the original, so only the original was kept.",
  home_copy_failed: "Couldn't copy the folder. The original is untouched. Try again.",
  folder_dialog_failed: "The folder window couldn't open.",
  projects_folder_unknown: "The copy isn't there yet. Try Add project again in a moment. If it never appears, the copy failed and the original is untouched.",
  projects_exists: "Another project already uses that name. Rename the folder first.",
};

type Flow =
  | { readonly step: "closed" }
  | { readonly step: "open"; readonly note: string }
  | { readonly step: "copying"; readonly folder: string; readonly note: string }
  | { readonly step: "added"; readonly id: string; readonly name: string };

let flow: Flow = { step: "closed" };

/** Whether "Add an existing folder" is open. Input: none. Output: true while it is. */
export const adding = (): boolean => flow.step !== "closed";

function said(code: string): string {
  if (code === "owner_declined") return "";
  return Object.hasOwn(SENTENCES, code) ? SENTENCES[code]! : `That didn't work (${code.replace(/[^a-z0-9_]/gu, "").slice(0, 64)}).`;
}

/** The section that adds a folder from outside the projects folder, at its current step.
 * Input: none. Output: the tree. */
export function existingPage(): Tree {
  const title = heading("Add an existing folder");
  if (flow.step === "added") {
    return stack(title, text(`${clean(flow.name)} is added.`),
      row(button("Open project", `go:project:overview:${flow.id}`), button("Done", "existing:close")));
  }
  const note = flow.step !== "closed" && flow.note !== "" ? [el({ kind: "notice", text: flow.note, tone: "warning" })] : [];
  if (flow.step === "copying") {
    return stack(title, text(`${clean(flow.folder)} is still copying into your projects folder.`), ...note,
      row(button("Add project", "existing:adopt"), button("Close", "existing:close")));
  }
  return stack(title,
    text("Set up a project you already have where it is, or copy it into your projects folder. The original is never changed by a copy.", "muted"),
    ...note,
    row(button("Use where it is", "existing:here"), button("Copy it in", "existing:copy"), button("Cancel", "existing:close")));
}

async function add(host: Host, folder: string, copying: boolean): Promise<Flow> {
  const added = await adopt(host, folder);
  if (added.ok) {
    await promptLoad(host, added.value.id);
    return { step: "added", id: added.value.id, name: added.value.name };
  }
  const refusal = added.refusal;
  const note = said("code" in refusal ? refusal.code : refusal.kind);
  return copying ? { step: "copying", folder, note } : { step: "open", note };
}

async function pick(host: Host, capability: string): Promise<Flow> {
  const answer = await host.call(capability, {});
  if (!("ok" in answer)) {
    const refusal = answer.refused;
    return { step: "open", note: said("code" in refusal ? refusal.code : refusal.kind) };
  }
  const { folder, copying } = (answer.ok ?? {}) as { readonly folder?: Wire; readonly copying?: Wire };
  if (typeof folder !== "string") return { step: "open", note: said("sdk_reply_invalid") };
  return copying === true ? { step: "copying", folder, note: "" } : add(host, folder, false);
}

/** Carries out one "existing:" action. A pick goes through the frame's own sheet and the
 * system's folder window, so no path passes through the page. Inputs: the bound host and the
 * action id. Output: none. */
export async function existingAct(host: Host, id: string): Promise<void> {
  if (id === "existing:open") flow = { step: "open", note: "" };
  else if (id === "existing:close") flow = { step: "closed" };
  else if (id === "existing:here") flow = await pick(host, "owner.add_folder_in_place");
  else if (id === "existing:copy") flow = await pick(host, "owner.copy_folder_in");
  else if (id === "existing:adopt" && flow.step === "copying") flow = await add(host, flow.folder, true);
}
