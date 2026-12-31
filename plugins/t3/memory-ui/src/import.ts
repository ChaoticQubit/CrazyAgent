import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { shown } from "./notes.ts";
import type { Imported } from "../../../../crates/sdk/ts/src/generated/memory.ts";

/** Why a pick was refused, in the owner's words; a pick the owner cancels says nothing. */
export const PICK_SENTENCES: Readonly<Record<string, string>> = {
  folders_link: "That folder holds a link, so none of it was read. Remove the link and pick it again.",
  folders_special: "That folder holds something that is not a file, so none of it was read.",
  folders_too_large: "That folder is too big: up to 64 files and 8 MB.",
  folders_changed: "That folder changed while it was read. Pick it again.",
  folders_not_folder: "Pick a folder.",
  folders_empty: "That folder has no files to keep.",
  folders_left_out: "Every file there is hidden, or it or its folder has a name that looks like a key.",
  memory_folder_files: "That folder has more than 64 files. Put your notes in a smaller one.",
  folders_unsupported: "Importing a folder doesn't work on this computer yet.",
  folders_unsafe: "That folder can't be picked. Pick one that holds only your notes.",
};

const WHY: Readonly<Record<string, string>> = {
  too_long: "longer than 2,000 bytes",
  duplicate: "already a note here",
  blank: "empty",
  hidden: "has hidden characters",
  not_text: "not a text file",
  full: "no room left",
};

const cancel = (label: string): Tree => button(label, "cancel", [], { look: "quiet" });

/** One line for each path the app's copy is without because its name looks like a key; hidden
 * ones say nothing. Inputs: the first paths the copy is without and how many there are. */
export function uncopied(named: unknown, count: unknown): readonly string[] {
  const paths = Array.isArray(named) ? named.map(String) : [];
  const more = Number(count ?? 0) - paths.length;
  const lines = paths.filter((path) => !(path.split("/").at(-1) ?? "").startsWith("."))
    .map((path) => `${path}: its name looks like a key, so it was not read`);
  return more > 0 ? [...lines, `and ${more} more that are hidden or look like keys`] : lines;
}

/** What a picked folder would add, before anything is saved. Inputs: the preview, a line for
 * each path that was not read and what to say under it. Output: its card. */
export function foundCard(found: Imported, unread: readonly string[], said: readonly Tree[]): Tree {
  const count = found.notes.length;
  const title = count === 0 ? "No new notes in that folder."
    : count === 1 ? "1 file becomes a note" : `${count} files become notes`;
  const left = [...found.left_out.map((one) => `${one.name}: ${WHY[one.why] ?? "not added"}`), ...unread]
    .map((line) => text(clean(line), "muted"));
  return el(
    { kind: "card" },
    stack(
      heading(title),
      ...found.notes.flatMap((one) => [text(clean(one.name), "muted"), text(shown(one.words))]),
      ...(left.length === 0 ? [] : [heading("Left out"), ...left]),
      ...said,
      count === 0 ? row(cancel("Close")) : row(button("Add the notes", "bring-go", [], { look: "primary" }), cancel("Cancel")),
    ),
  );
}
