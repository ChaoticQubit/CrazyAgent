import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { folderHistory, get, readFolders, save } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import type { FolderRead, StoredPolicy } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { codeOf, declined, HIDDEN_SAVE_REFUSALS, titled, unread } from "./common.ts";

type Kind = "read" | "hidden";
type Draft = { readonly base: readonly string[]; readonly list: readonly string[] };

const LISTS: readonly {
  readonly kind: Kind; readonly title: string; readonly means: string; readonly none: string; readonly add: string;
  readonly save: string; readonly changed: string;
}[] = [
  {
    kind: "read", title: "Extra read-only folders", means: "Agents can read these folders and never change them.",
    none: "No extra folders.", add: "Add folder", save: "Save folders",
    changed: "These folders changed since you opened them. The list now shows the saved folders; make your change again.",
  },
  {
    kind: "hidden", title: "Folders agents can't open",
    means: "Folders inside this project that Git doesn't track. Agents that start after you save can't open them, here or in any agent's copy. Agents with Full access still can. An agent may be able to open one by moving a copy that was made, or got the folder, after it started. Files Git once saved from one, even if only staged or stashed, can stay readable in the project's Git data.",
    none: "No hidden folders.", add: "Hide folder", save: "Save hidden folders",
    changed: "These hidden folders changed since you opened them. The list now shows the saved folders; make your change again.",
  },
];

const UNHELD = "Hidden folders work only on macOS and Linux for now.";

const FAILURES: { readonly [code: string]: string } = {
  stale_revision: "Agent access changed since you opened it. The page now shows the saved access; make your change again.",
  read_path_not_absolute: "Type the full path of a folder.",
  read_path_missing: "That folder isn't there on this computer.",
  read_path_not_folder: "That path is a file. Add a folder.",
  read_path_holds_home: "Agents can't read your whole home folder. Add a folder inside it.",
  read_path_credentials: "That folder holds or sits in a place for keys or sign-ins, such as .ssh or .aws, so agents can never read it.",
  read_path_engine_data: "That folder holds CrazyAgent's own data, so agents can never read it.",
  read_path_refused: "Each folder must be one plain path of up to 1024 characters, without quotes or backslashes.",
  read_path_owner_unknown: "CrazyAgent couldn't find your home folder, so it can't check that path.",
  read_paths_too_many: "A project can share at most 8 extra folders.",
  hidden_path_not_absolute: "Type the full path of a folder.",
  hidden_path_missing: "That folder isn't there. Pick a folder that exists.",
  hidden_path_not_folder: "That path isn't a folder. Pick a folder.",
  hidden_path_outside_project: "A hidden folder must be inside the project. Pick a folder within it.",
  hidden_path_not_plain: "Each folder must be one plain path of up to 1024 characters, without quotes or backslashes.",
  hidden_path_tracked: "Git tracks files in that folder. Pick a folder Git ignores.",
  hidden_path_unchecked: "CrazyAgent couldn't check that folder against Git. Try again.",
  hidden_path_name_unchecked: "A folder path with non-English letters or symbols can't be checked against Git on this system yet. Pick another.",
  hidden_paths_need_macos: "Hidden folders work only on macOS and Linux for now. Remove them all and save.",
  ...HIDDEN_SAVE_REFUSALS,
  hidden_paths_too_many: "A project can hide at most 8 folders. Remove one and save again.",
};

const LEFT_OUT = "Left out, agents can't read this folder:";

/** What a folder's row says of how agents on Linux read it, null where they read all of it. */
const READS: { readonly [read in FolderRead]: string | null } = {
  whole: null,
  listed: null,
  unlisted: "Agents can open its files by name but can't list it, because it holds a place for keys or sign-ins.",
  too_many: `${LEFT_OUT} it holds more than 32,768 files and folders. Add a smaller folder inside it.`,
  too_deep: `${LEFT_OUT} it holds folders more than 64 levels down. Add a folder inside it.`,
  unreadable: `${LEFT_OUT} CrazyAgent couldn't open it.`,
  needs_landlock: `${LEFT_OUT} Landlock, the part of Linux needed to open one folder safely, is missing or turned off. It needs Linux 6.7 or newer with Landlock turned on. If your Linux is older, install your system's updates or move to a newer version of your system, such as Ubuntu 24.04. If it is new enough, add landlock to the lsm= list in Linux's startup settings to turn Landlock on. Then restart this computer.`,
  missing: `${LEFT_OUT} it isn't there any more.`,
  not_folder: `${LEFT_OUT} it is no longer a folder.`,
  credentials: `${LEFT_OUT} it now holds or sits in a place for keys or sign-ins, such as .ssh or .aws.`,
  refused: `${LEFT_OUT} the sandbox no longer allows it.`,
};

/** What differs on Linux for every folder agents are given file by file. */
const BY_FILE = "Agents read these folders as they were when the agent started: a file added later can be read after its next start. A folder that holds a place for keys or sign-ins can be read but not listed.";

type Reads = { readonly of: ReadonlyMap<string, FolderRead>; readonly unchecked: string | null };

/** Asks how agents read a project's saved extra folders, which only a host on Linux tells. Inputs:
 * the host, the project id and the saved folders. Output: the answers by path, none elsewhere, and
 * the code when they could not be had. */
async function readsOf(host: Host, project: string, saved: readonly string[]): Promise<Reads> {
  if (saved.length === 0) return { of: new Map(), unchecked: null };
  const told = await readFolders(host, project);
  return told.ok
    ? { of: new Map(told.value.map(({ path, read }) => [path, read])), unchecked: null }
    : { of: new Map(), unchecked: codeOf(told.refusal) };
}

/** The lines below the folders agents may read, for what the host told of them. Input: the answers.
 * Output: the lines. */
function readNotes({ of, unchecked }: Reads): Tree[] {
  if (unchecked !== null) {
    return [text(`CrazyAgent couldn't check whether agents can read these folders (${clean(unchecked)}).`, "muted")];
  }
  const byFile = [...of.values()].some((read) => read === "listed" || read === "unlisted");
  return byFile ? [text(BY_FILE, "muted")] : [];
}

let shown: StoredPolicy | null = null;
let drafts: { [kind in Kind]?: Draft } = {};
let tracked: ReadonlyMap<string, boolean | null> = new Map();
let typed = 0;
let notes: { [kind in Kind]?: string } = {};
let saved = false;

const stored = (held: StoredPolicy, kind: Kind): readonly string[] =>
  kind === "read" ? held.read_paths : held.hidden_paths;

const same = (a: readonly string[], b: readonly string[]): boolean =>
  a.length === b.length && a.every((value, at) => value === b[at]);

/** What agents can still read of a folder about to be hidden. Input: its path. Output: the
 * sentences, or null for a folder that was not looked at. */
function inHistory(path: string): string | null {
  const known = tracked.get(path);
  if (known === undefined) return null;
  if (known === false) {
    return `CrazyAgent found no commit that holds files from ${clean(path)}. Files that Git has staged or stashed from it may still be readable.`;
  }
  return known
    ? `Git tracked files in ${clean(path)} before. Agents can still read those files in the project's Git history. Replace any key that was in them.`
    : `CrazyAgent couldn't tell whether Git ever tracked files in ${clean(path)}. If it did, agents can still read them in the project's Git data. Replace any key that was in them.`;
}

function folders(held: StoredPolicy, each: (typeof LISTS)[number], means: string, reads?: Reads): Tree {
  const draft = drafts[each.kind];
  const list = draft?.list ?? stored(held, each.kind);
  const field = `${each.kind}-path.turn${typed}`;
  const note = notes[each.kind];
  const kept = each.kind === "hidden" && draft !== undefined
    ? draft.list.filter((path) => !draft.base.includes(path)).flatMap((path) => inHistory(path) ?? [])
    : [];
  return stack(
    heading(each.title),
    text(means, "muted"),
    el(
      { kind: "card" },
      ...(list.length === 0 ? [text(each.none, "muted")] : list.flatMap((path, at) => {
        const read = reads?.of.get(path);
        const said = read === undefined ? null : READS[read];
        return [
          row(text(clean(path)), button("Remove", `${each.kind}-remove:${at}`)),
          ...(said === null ? [] : [text(said, read === "unlisted" ? "muted" : "warning")]),
        ];
      })),
      ...(reads === undefined ? [] : readNotes(reads)),
      el({ kind: "field", id: field, label: "Folder path", value: "", multiline: false }),
      row(button(each.add, `${each.kind}-add`, [field])),
    ),
    ...kept.map((line) => el({ kind: "notice", text: line, tone: "warning" })),
    ...(note === undefined ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    ...(draft === undefined ? [] : [row(
      button(each.save, `${each.kind}-save`, [], { look: "primary" }),
      button("Undo", `${each.kind}-undo`),
      text("Not saved yet.", "muted"),
    )]),
  );
}

/** The Sandbox section: the extra folders agents may read and the folders they may not open,
 * with unsaved changes. Inputs: the host, the project id and whether the client is on macOS.
 * Output: the section's tree. */
export async function foldersSection(host: Host, project: string): Promise<Tree> {
  const read = await get(host, project);
  if (!read.ok) {
    shown = null;
    return stack(heading("Sandbox"), ...unread("agent access", read.refusal));
  }
  shown = read.value;
  for (const each of LISTS) {
    const draft = drafts[each.kind];
    if (draft !== undefined && !same(draft.base, stored(read.value, each.kind))) {
      delete drafts[each.kind];
      notes[each.kind] = each.changed;
    }
  }
  return stack(
    titled("Sandbox", saved),
    folders(read.value, LISTS[0]!, LISTS[0]!.means, await readsOf(host, project, read.value.read_paths)),
    folders(read.value, LISTS[1]!, read.value.hidden_unheld ? UNHELD : LISTS[1]!.means),
  );
}

function change(held: StoredPolicy, kind: Kind, list: readonly string[]): void {
  const base = drafts[kind]?.base ?? stored(held, kind);
  if (same(base, list)) delete drafts[kind];
  else drafts[kind] = { base, list };
}

/** Looks once whether Git ever tracked files in a folder being hidden. A folder a save would
 * refuse is left to the save; any other failure counts as not known. Inputs: the host, the project
 * id and the path. Output: none. */
async function look(host: Host, project: string, path: string): Promise<void> {
  const asked = await folderHistory(host, project, path);
  if (!asked.ok && codeOf(asked.refusal).startsWith("hidden_path")) return;
  tracked = new Map(tracked).set(path, asked.ok ? asked.value : null);
}

async function commit(host: Host, project: string, held: StoredPolicy, kind: Kind): Promise<void> {
  const draft = drafts[kind];
  if (draft === undefined) return;
  const done = await save(
    host,
    project,
    held.policy,
    kind === "read" ? draft.list : held.read_paths,
    kind === "hidden" ? draft.list : held.hidden_paths,
    held.version,
  );
  if (done.ok) {
    delete drafts[kind];
    saved = true;
    return;
  }
  const code = codeOf(done.refusal);
  if (declined(code)) return;
  if (code === "stale_revision") drafts = {};
  notes[kind] = FAILURES[code] ?? `The folders weren't saved (${clean(code)}).`;
}

/** Carries out one folder action against what the page last drew; a save keeps the stored
 * policy and the other list as they are. Inputs: the host, the project id, the action id and
 * the named inputs. Output: none. */
export async function foldersAct(host: Host, project: string, id: string, inputs: { readonly [key: string]: string }): Promise<void> {
  const kind: Kind | null = id.startsWith("read-") ? "read" : id.startsWith("hidden-") ? "hidden" : null;
  if (kind === null || shown === null) return;
  notes = {};
  saved = false;
  const list = drafts[kind]?.list ?? stored(shown, kind);
  if (id === `${kind}-add`) {
    const path = (inputs[`${kind}-path.turn${typed}`] ?? "").trim();
    if (path === "") notes[kind] = "Type the full path of a folder.";
    else if (list.includes(path)) notes[kind] = "That folder is already in the list.";
    else {
      if (kind === "hidden") await look(host, project, path);
      change(shown, kind, [...(drafts[kind]?.list ?? stored(shown, kind)), path]);
      typed += 1;
    }
  }
  if (id.startsWith(`${kind}-remove:`)) {
    const at = Number(id.slice(`${kind}-remove:`.length));
    change(shown, kind, list.filter((_, index) => index !== at));
  }
  if (id === `${kind}-undo`) delete drafts[kind];
  if (id === `${kind}-save`) await commit(host, project, shown, kind);
}
