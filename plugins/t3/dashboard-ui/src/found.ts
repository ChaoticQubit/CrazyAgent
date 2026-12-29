import { promptLoad } from "../../../../crates/sdk/ts/src/generated/github.ts";
import type { Host, Refusal } from "../../../../crates/sdk/ts/src/core.ts";
import { adopt, cards, found, home, list as projects } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { button, clean, heading, list, listRow, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

const NAMES_PAGE = 32;
const NAME_PAGES_MAX = 8;
const FOUND_PAGE = 32;

export const folders: { after: string | null; shown: readonly string[]; next: string | null; note: string } = { after: null, shown: [], next: null, note: "" };

/** Every registered project's name by id, over at most 256 projects. Input: the bound host.
 * Output: the names, or null when a read is refused. */
export async function readNames(host: Host): Promise<ReadonlyMap<string, string> | null> {
  const names = new Map<string, string>();
  let after: string | null = null;
  for (let page = 0; page < NAME_PAGES_MAX; page += 1) {
    const read = await projects(host, after, NAMES_PAGE);
    if (!read.ok) return null;
    for (const item of read.value.items) names.set(item.id, item.name);
    after = read.value.items.at(-1)?.id ?? null;
    if (!read.value.more || after === null) break;
  }
  return names;
}

/** The folder names that are projects already, over at most 256 projects: a renamed project
 * keeps its folder. Input: the bound host. Output: the names, or null when a read is refused. */
async function takenFolders(host: Host): Promise<ReadonlySet<string> | null> {
  const taken = new Set<string>();
  let after: string | null = null;
  for (let page = 0; page < NAME_PAGES_MAX; page += 1) {
    const read = await cards(host, after, NAMES_PAGE);
    if (!read.ok) return null;
    for (const card of read.value.cards) taken.add(card.folder);
    after = read.value.cards.at(-1)?.id ?? null;
    if (!read.value.more || after === null) break;
  }
  return taken;
}

/** The projects folder section: the folders in it that are not projects yet, each with Add
 * project, a page at a time; nothing while no folder is saved, when Home asks for one first.
 * Inputs: the bound host and the project names. Output: the section or nothing. */
export async function foundSection(host: Host, names: ReadonlyMap<string, string> | null): Promise<Tree[]> {
  folders.shown = [];
  const saved = await home(host);
  if (!saved.ok || !saved.value.set) return [];
  const note = folders.note === "" ? [] : [text(folders.note, "accent")];
  const taken = await takenFolders(host);
  const read = await found(host, folders.after, FOUND_PAGE);
  if (!read.ok || !read.value.readable || names === null || taken === null) {
    return [stack(heading("In your projects folder"), ...note, text("Couldn't read your projects folder.", "warning"), button("Try again", "retry"))];
  }
  folders.shown = read.value.folders.filter((folder) => !taken.has(folder));
  const last = read.value.folders.at(-1);
  const pager: Tree[] = [];
  if (folders.after !== null) pager.push(button("First folders", "found:first"));
  if (read.value.more && last !== undefined) pager.push(button("More folders", "found:more"));
  folders.next = last ?? null;
  if (folders.shown.length === 0 && pager.length === 0 && note.length === 0) return [];
  return [stack(
    heading("In your projects folder"),
    ...note,
    ...(folders.shown.length === 0 ? [] : [list(...folders.shown.map((folder, at) =>
      listRow("folder", row(text(clean(folder)), button("Add project", `adopt:${at}`)))))]),
    ...(pager.length > 0 ? [row(...pager)] : []),
  )];
}

const WORDS: Readonly<Record<string, string>> = {
  projects_folder_unknown: "That folder is no longer in your projects folder.",
  fs_scope: "That folder's name can't be used for a project.",
};

/** Makes the folder a shown row names a project. Inputs: the bound host and the row. Output:
 * none; the note says what happened. */
export async function addFolder(host: Host, at: number): Promise<void> {
  const folder = folders.shown[at];
  if (folder === undefined) return;
  const added = await adopt(host, folder);
  if (added.ok) await promptLoad(host, added.value.id);
  folders.note = added.ok ? clean(`${added.value.name} was added.`) : refusal(added.refusal);
}

function refusal(value: Refusal): string {
  const code = "code" in value ? value.code : value.kind;
  return Object.hasOwn(WORDS, code) ? WORDS[code]! : clean(`Couldn't add the folder (${code}).`);
}
