import type { Host, Refusal } from "../../../../crates/sdk/ts/src/core.ts";
import { diff } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import type { Diff, DiffFile } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { button, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { lossyUtf8 } from "../../../../crates/sdk/ts/src/utf8.ts";
import { utf8Bytes } from "../../../../crates/sdk/ts/src/ui_shape.ts";
import type { DiffKind, DiffLine } from "../../../../crates/sdk/ts/src/ui.ts";
import { failed } from "../../agents-ui/src/words.ts";
import { blocked, lost } from "./unkept.ts";
import { visible } from "./visible.ts";

const LINES_PER_BLOCK = 512;
const BYTES_PER_BLOCK = 98_304;
const LINE_BYTES_MAX = 8_192;
const PATH_CHARS_MAX = 1_024;
const KINDS: { readonly [mark: string]: DiffKind } = {
  "@": "hunk", " ": "context", "+": "add", "-": "remove", "\\": "no_newline",
};
const STATUS: { readonly [status: string]: string } = {
  added: "Added", deleted: "Deleted", modified: "Modified", renamed: "Renamed", copied: "Copied",
};

/** What the owner is reading of one change set: whose, the part and the page read there,
 * whose tree Accept sends. `newer` says the agent's files have changed since, `turned` that
 * the part was just read, and whether the host still reads it or cannot. */
export type Shown = { id: string; part: number; read: Diff | null; newer: boolean; turned: boolean; unread: boolean };

export const unseen = (id: string): Shown => ({ id, part: 0, read: null, newer: false, turned: false, unread: false });

/** A diff section, whether Accept may be offered beside it, whether it names files whose
 * content it cannot show, and whether the host still reads the change. */
export type Section = {
  readonly tree: Tree; readonly acceptable: boolean; readonly unshown: boolean; readonly reading: boolean;
};

/** Whether a refusal says that the host still reads the change. Input: the refusal. */
export const reading = (refusal: Refusal): boolean => "code" in refusal && refusal.code === "agents_changes_reading";

/** Whether a refusal says that Git cannot read the agent's copy. Input: the refusal. */
export const unreadable = (refusal: Refusal): boolean => "code" in refusal && refusal.code === "agents_copy_unread";

/** Whether a refusal says that a git command holds the agent's copy. Input: the refusal. */
const locked = (refusal: Refusal): boolean => "code" in refusal && refusal.code === "agents_copy_locked";

/** What stands where a change that is still read will be. Output: the line. */
export const wait = (): Tree => el({ kind: "loading", text: "Reading the changes..." });

const path = (value: string | null | undefined): string => {
  const points = [...visible(value ?? "")];
  return points.length > PATH_CHARS_MAX ? `${points.slice(0, PATH_CHARS_MAX - 1).join("")}…` : points.join("");
};

function line(row: string): DiffLine {
  const characters = [...visible(row.slice(2))];
  let clipped = row[1] === "!";
  while (utf8Bytes(characters.join("")) > LINE_BYTES_MAX) {
    characters.length = Math.floor(characters.length * 0.9);
    clipped = true;
  }
  return { kind: KINDS[row[0] ?? " "] ?? "context", text: characters.join(""), clipped };
}

/** The page's lines in as many diff blocks as the page bounds need. */
function blocks(name: string, data: Uint8Array): Tree[] {
  const lines = lossyUtf8(data).split("\n").filter((row) => row !== "").map(line);
  const built: Tree[] = [];
  let held: DiffLine[] = [];
  let bytes = 0;
  const close = (): void => {
    if (held.length > 0) built.push(el({ kind: "diff", path: name, lines: held }));
    held = [];
    bytes = 0;
  };
  for (const next of lines) {
    const size = utf8Bytes(next.text);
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

/** One file of a diff that shows names only: its status, path, and what kind of file it is
 * when that is not a plain one, with where a link leads. */
function named(file: DiffFile): Tree {
  const now = file.new_mode ?? file.old_mode;
  const made = file.new_mode === 0o100755 && file.old_mode == null ? "Executable" : "";
  const moved = file.old_mode != null && file.new_mode != null && file.old_mode !== file.new_mode
    ? `Mode ${file.old_mode.toString(8)} to ${file.new_mode.toString(8)}` : "";
  const link = file.new_mode === 0o120000
    ? file.leads_to == null ? "Symbolic link, where it leads could not be read" : `Symbolic link to ${path(file.leads_to)}`
    : kind(now);
  const notes = [link, made, moved].filter((note) => note !== "");
  const suffix = notes.length > 0 ? ` (${notes.join(", ")})` : "";
  return text(`${STATUS[file.status] ?? visible(file.status)}: ${path(file.new_path ?? file.old_path)}${suffix}`);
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

/** The line a diff's first change starts at in the file as it is now, 0 when none is named. */
function firstLine(data: Uint8Array): number {
  const found = /^@.[^\n]*?\+([0-9]{1,9})/mu.exec(lossyUtf8(data));
  return found === null ? 0 : Number(found[1]);
}

/** Whether the editor can show a file of a diff at the path written on screen: one that is
 * still there, a plain file, and named by exactly the characters drawn. */
function showable(file: DiffFile): boolean {
  const name = file.new_path ?? "";
  const mode = file.new_mode ?? file.old_mode;
  return file.status !== "deleted" && name !== "" && path(name) === name && kind(mode) === "";
}

/** What a file is, with its name beside the press that opens it in the editor, for the set
 * of the agent named. */
function opened(file: DiffFile, agent: string, line: number): Tree[] {
  const [first, ...notes] = about(file);
  const moved = file.status === "renamed" || file.status === "copied";
  const status = STATUS[file.status] ?? visible(file.status);
  const said = moved ? `${status}: ${path(file.old_path)} →` : `${status}:`;
  return first === undefined ? [] : [
    row(text(said), text(file.new_path ?? ""), button("Open in editor", `editor:show:${agent}:${line}`, [], { look: "quiet" })),
    ...notes,
  ];
}

function body(read: Diff, after: number, lines: number, agent: string | null): Tree[] {
  const file = read.files[0];
  const count = `${read.total} changed ${read.total === 1 ? "file" : "files"}`;
  const pager = [
    ...(after > 0 ? [button("Previous part", `part:${after - 1}`)] : []),
    ...(after + 1 < read.pages ? [button("Next part", `part:${after + 1}`)] : []),
  ];
  const turns = pager.length > 0 ? [row(...pager)] : [];
  if (read.cut) {
    return [
      text("These changes are too large to show in full. Only the file names are shown. Read the files in the agent's folder first.", "warning"),
      text(count, "muted"),
      ...read.files.map(named),
      ...turns,
    ];
  }
  if (file === undefined) return [text("No changes to show.", "muted")];
  return [
    text(`Part ${after + 1} of ${read.pages}, ${count}`, "muted"),
    ...(agent !== null && showable(file) ? opened(file, agent, lines) : about(file)),
    ...blocks(path(file.new_path ?? file.old_path), read.lines),
    ...(read.continued ? [text("This file continues in the next part.", "muted")] : []),
    ...turns,
  ];
}

/** Tells whether the files still are as the owner read them, marking newer changes when
 * they are not. The first part is asked for: the host reads the files anew only for that one.
 * Inputs: the host and what is shown. Output: whether they are, and whether the host still
 * reads them. */
export async function unchanged(host: Host, shown: Shown): Promise<{ readonly same: boolean; readonly reading: boolean }> {
  if (shown.read === null) return { same: true, reading: false };
  const latest = await diff(host, shown.id, 0);
  if (!latest.ok) return { same: false, reading: reading(latest.refusal) };
  shown.newer = latest.value.tree !== shown.read.tree;
  return { same: !shown.newer, reading: false };
}

/** Turns to another part of the same diff. A part read from changed files is not taken:
 * the shown one stays and newer changes are marked. Inputs: the host, what is shown and the
 * part. Output: the refusal of the read, or null. */
export async function turn(host: Host, shown: Shown, part: number): Promise<Refusal | null> {
  const next = await diff(host, shown.id, part);
  if (!next.ok) return next.refusal;
  if (shown.read === null || next.value.tree === shown.read.tree) {
    shown.part = part;
    shown.read = next.value;
    shown.turned = true;
  } else shown.newer = true;
  return null;
}

/** The diff the owner is reading. It is read once and held: a later draw only finds out
 * whether newer changes exist, except the one that shows a part just turned to. Inputs: the
 * host, what is shown, which is updated, and the agent whose copy the file can be opened from,
 * or null to offer no such press.
 * Output: the section. */
export async function review(host: Host, shown: Shown, agent: string | null): Promise<Section> {
  let late = false;
  if (shown.read === null) {
    const first = await diff(host, shown.id, shown.part);
    if (!first.ok) {
      late = reading(first.refusal);
      const held = locked(first.refusal);
      shown.unread = late || held || unreadable(first.refusal);
      if (unreadable(first.refusal)) {
        const tree = blocked((await lost(host, shown.id)).files);
        return { tree, acceptable: false, unshown: true, reading: false };
      }
      return { tree: late ? wait() : failed("the diff", first.refusal), acceptable: false, unshown: held, reading: late || held };
    }
    shown.read = first.value;
    shown.newer = false;
    shown.unread = false;
  } else if (!shown.turned) late = (await unchanged(host, shown)).reading;
  shown.turned = false;
  return {
    tree: stack(heading("Diff"), ...body(shown.read, shown.part, firstLine(shown.read.lines), agent)),
    acceptable: !shown.newer && shown.read.tree !== "",
    unshown: shown.read.cut,
    reading: late,
  };
}
