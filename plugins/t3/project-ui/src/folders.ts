import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { folderHistory, get, save } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import type { StoredPolicy } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { codeOf, declined, titled, unread } from "./common.ts";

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
  hidden_paths_need_macos: "Hidden folders work only on macOS for now. Remove them all and save.",
  hidden_path_profile_refused: "The sandbox couldn't load the rules for these hidden folders, so nothing was saved. Hide fewer folders, or ones with shorter paths.",
  hidden_path_profile_unchecked: "CrazyAgent couldn't try these hidden folders in the sandbox, so nothing was saved. Try again.",
  hidden_paths_too_many: "A project can hide at most 8 folders. Remove one and save again.",
};

let shown: StoredPolicy | null = null;
let drafts: { [kind in Kind]?: Draft } = {};
let tracked: ReadonlyMap<string, boolean | null> = new Map();
let typed = 0;
let note = "";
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

function folders(held: StoredPolicy, each: (typeof LISTS)[number], means: string): Tree {
  const draft = drafts[each.kind];
  const list = draft?.list ?? stored(held, each.kind);
  const field = `${each.kind}-path.turn${typed}`;
  const kept = each.kind === "hidden" && draft !== undefined
    ? draft.list.filter((path) => !draft.base.includes(path)).flatMap((path) => inHistory(path) ?? [])
    : [];
  return stack(
    heading(each.title),
    text(means, "muted"),
    el(
      { kind: "card" },
      ...(list.length === 0 ? [text(each.none, "muted")] : list.map((path, at) =>
        row(text(clean(path)), button("Remove", `${each.kind}-remove:${at}`)))),
      el({ kind: "field", id: field, label: "Folder path", value: "", multiline: false }),
      row(button(each.add, `${each.kind}-add`, [field])),
    ),
    ...kept.map((line) => el({ kind: "notice", text: line, tone: "warning" })),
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
export async function foldersSection(host: Host, project: string, mac: boolean): Promise<Tree> {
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
      note = each.changed;
    }
  }
  return stack(
    titled("Sandbox", saved),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    folders(read.value, LISTS[0]!, LISTS[0]!.means),
    folders(read.value, LISTS[1]!, mac ? LISTS[1]!.means : "Hidden folders work only on macOS for now."),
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
  note = FAILURES[code] ?? `The folders weren't saved (${clean(code)}).`;
}

/** Carries out one folder action against what the page last drew; a save keeps the stored
 * policy and the other list as they are. Inputs: the host, the project id, the action id and
 * the named inputs. Output: none. */
export async function foldersAct(host: Host, project: string, id: string, inputs: { readonly [key: string]: string }): Promise<void> {
  const kind: Kind | null = id.startsWith("read-") ? "read" : id.startsWith("hidden-") ? "hidden" : null;
  if (kind === null || shown === null) return;
  note = "";
  saved = false;
  const list = drafts[kind]?.list ?? stored(shown, kind);
  if (id === `${kind}-add`) {
    const path = (inputs[`${kind}-path.turn${typed}`] ?? "").trim();
    if (path === "") note = "Type the full path of a folder.";
    else if (list.includes(path)) note = "That folder is already in the list.";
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
