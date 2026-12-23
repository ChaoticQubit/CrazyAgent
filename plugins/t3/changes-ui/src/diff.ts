import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { diff } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import type { Diff, DiffFile } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { button, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { DiffKind, DiffLine } from "../../../../crates/sdk/ts/src/ui.ts";
import { failed } from "../../agents-ui/src/words.ts";

const LINES_PER_BLOCK = 512;
const BYTES_PER_BLOCK = 98_304;
const LINE_BYTES_MAX = 8_192;
const PATH_CHARS_MAX = 1_024;
const HIDDEN = /[\p{Cc}\p{Cf}\p{Cs}]/gu;
const KINDS: { readonly [mark: string]: DiffKind } = {
  "@": "hunk", " ": "context", "+": "add", "-": "remove", "\\": "no_newline",
};
const STATUS: { readonly [status: string]: string } = {
  added: "Added", deleted: "Deleted", modified: "Modified", renamed: "Renamed", copied: "Copied",
};
const MOVED = "The agent's files changed, so the diff starts again from its first page.";

/** What the owner has been shown of one change set: whose, the tree it was read at and the
 * page. The tree is the one Accept sends. */
export type Shown = { id: string; tree: string; after: number; moved: boolean };

export const unseen = (id: string): Shown => ({ id, tree: "", after: 0, moved: false });

/** A diff section and whether Accept may be offered beside it. */
export type Section = { readonly tree: Tree; readonly acceptable: boolean };

const utf8 = (value: string): number => new TextEncoder().encode(value).length;

/** Agent text made safe to draw: a tab becomes spaces and any hidden character a mark the
 * owner can see. */
const visible = (value: string): string => value.replaceAll("\t", "    ").replace(HIDDEN, "�");

const path = (value: string | null | undefined): string => {
  const points = [...visible(value ?? "")];
  return points.length > PATH_CHARS_MAX ? `${points.slice(0, PATH_CHARS_MAX - 1).join("")}…` : points.join("");
};

function line(row: string): DiffLine {
  const characters = [...visible(row.slice(2))];
  let clipped = row[1] === "!";
  while (utf8(characters.join("")) > LINE_BYTES_MAX) {
    characters.length = Math.floor(characters.length * 0.9);
    clipped = true;
  }
  return { kind: KINDS[row[0] ?? " "] ?? "context", text: characters.join(""), clipped };
}

/** The page's lines in as many diff blocks as the page bounds need. */
function blocks(name: string, data: Uint8Array): Tree[] {
  const lines = new TextDecoder().decode(data).split("\n").filter((row) => row !== "").map(line);
  const built: Tree[] = [];
  let held: DiffLine[] = [];
  let bytes = 0;
  const close = (): void => {
    if (held.length > 0) built.push(el({ kind: "diff", path: name, lines: held }));
    held = [];
    bytes = 0;
  };
  for (const next of lines) {
    const size = utf8(next.text);
    if (held.length === LINES_PER_BLOCK || bytes + size > BYTES_PER_BLOCK) close();
    held.push(next);
    bytes += size;
  }
  close();
  return built;
}

function kind(mode: number | null | undefined): string {
  return mode === 0o120000 ? "Symbolic link" : mode === 0o160000 ? "Submodule" : "";
}

/** What a file is, beyond its lines: its status, paths, type, mode and whether it has text. */
function about(file: DiffFile): Tree[] {
  const from = path(file.old_path);
  const to = path(file.new_path);
  const moved = file.status === "renamed" || file.status === "copied";
  const name = moved ? `${from} → ${to}` : to || from;
  const notes = [kind(file.new_mode ?? file.old_mode)];
  const modes = file.old_mode != null && file.new_mode != null && file.old_mode !== file.new_mode;
  if (modes) notes.push(`Mode ${file.old_mode?.toString(8)} to ${file.new_mode?.toString(8)}`);
  if (file.binary) notes.push("Binary file, its content is not shown");
  else if (file.hunks === 0) notes.push("No text lines changed");
  return [
    text(`${STATUS[file.status] ?? visible(file.status)}: ${name}`),
    ...notes.filter((note) => note !== "").map((note) => text(note, "muted")),
  ];
}

function body(read: Diff, after: number): Tree[] {
  const file = read.files[0];
  if (read.cut) {
    return [text("These changes are too large to show in full, so they can't be accepted here.", "warning")];
  }
  if (file === undefined) return [text("No changes to show.", "muted")];
  const pager = [
    ...(after > 0 ? [button("Previous part", `part:${after - 1}`)] : []),
    ...(after + 1 < read.pages ? [button("Next part", `part:${after + 1}`)] : []),
  ];
  return [
    text(`Part ${after + 1} of ${read.pages}, ${read.total} changed ${read.total === 1 ? "file" : "files"}`, "muted"),
    ...about(file),
    ...blocks(path(file.new_path ?? file.old_path), read.lines),
    ...(read.continued ? [text("This file continues in the next part.", "muted")] : []),
    ...(pager.length > 0 ? [row(...pager)] : []),
  ];
}

/** Reads the page of the diff the owner is on. A page read from a tree other than the one
 * first shown goes back to the first page and says so. Inputs: the host and what was shown,
 * which is updated. Output: the section. */
export async function review(host: Host, shown: Shown): Promise<Section> {
  let read = await diff(host, shown.id, shown.after);
  if (shown.tree !== "" && (read.ok ? read.value.tree !== shown.tree : shown.after > 0)) {
    shown.moved = true;
    shown.after = 0;
    shown.tree = "";
    read = await diff(host, shown.id, 0);
  }
  if (!read.ok) {
    shown.tree = "";
    return { tree: failed("the diff", read.refusal), acceptable: false };
  }
  shown.tree = read.value.tree;
  return {
    tree: stack(
      heading("Diff"),
      ...(shown.moved ? [el({ kind: "notice", text: MOVED, tone: "warning" })] : []),
      ...body(read.value, shown.after),
    ),
    acceptable: !read.value.cut && read.value.tree !== "",
  };
}
