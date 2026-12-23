import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { get, save } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import type { StoredPolicy } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { choicesSection, forgetChoices, saveChoices } from "./choices.ts";
import { codeOf } from "./common.ts";

type Kind = "read" | "hidden";
type Draft = { readonly base: readonly string[]; readonly list: readonly string[] };

const LISTS: readonly {
  readonly kind: Kind; readonly title: string; readonly none: string; readonly add: string;
  readonly save: string; readonly changed: string;
}[] = [
  {
    kind: "read", title: "Extra read-only folders", none: "No extra folders.", add: "Add folder", save: "Save folders",
    changed: "These folders changed since you opened them. The list now shows the saved folders; make your change again.",
  },
  {
    kind: "hidden", title: "Folders agents can't open", none: "No hidden folders.", add: "Hide folder", save: "Save hidden folders",
    changed: "These hidden folders changed since you opened them. The list now shows the saved folders; make your change again.",
  },
];

const FAILURES: { readonly [code: string]: string } = {
  stale_revision: "Agent access changed since you opened it. The page now shows the saved access; make your change again.",
  read_path_refused: "Each folder must be one plain path of up to 1024 characters, without quotes or backslashes.",
  hidden_path_not_plain: "Each folder must be one plain path of up to 1024 characters, without quotes or backslashes.",
  hidden_paths_too_many: "That list holds too many folders. Remove one and save again.",
};

let shown: StoredPolicy | null = null;
let drafts: { [kind in Kind]?: Draft } = {};
let typed = 0;
let note = "";

/** Drops every unsaved folder change. Input: none. Output: none. */
export function forgetAccess(): void {
  shown = null;
  drafts = {};
  note = "";
  forgetChoices();
}

const stored = (held: StoredPolicy, kind: Kind): readonly string[] =>
  kind === "read" ? held.read_paths : held.hidden_paths;

const same = (a: readonly string[], b: readonly string[]): boolean =>
  a.length === b.length && a.every((value, at) => value === b[at]);

function folders(held: StoredPolicy, each: (typeof LISTS)[number]): Tree {
  const draft = drafts[each.kind];
  const list = draft?.list ?? stored(held, each.kind);
  const field = `${each.kind}-path-${typed}`;
  return stack(
    heading(each.title),
    ...(list.length === 0 ? [text(each.none, "muted")] : list.map((path, at) =>
      row(text(clean(path)), button("Remove", `${each.kind}-remove:${at}`)))),
    el({ kind: "field", id: field, label: "Folder path", value: "", multiline: false }),
    row(
      button(each.add, `${each.kind}-add`, [field]),
      ...(draft === undefined ? [] : [button(each.save, `${each.kind}-save`)]),
    ),
  );
}

/** The agent access section: the extra folders agents may read and the folders they may not
 * open, with unsaved changes. Inputs: the host, the project id and whether the client is on
 * macOS. Output: the section's tree. */
export async function accessSection(host: Host, project: string, mac: boolean): Promise<Tree> {
  const read = await get(host, project);
  if (!read.ok) {
    shown = null;
    return stack(
      heading("Agent access"),
      el({ kind: "load_error", text: `Couldn't load agent access. (${clean(codeOf(read.refusal))})` }),
      button("Try again", "retry"),
    );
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
    heading("Agent access"),
    await choicesSection(host, project),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    folders(read.value, LISTS[0]!),
    folders(read.value, LISTS[1]!),
    ...(mac ? [] : [text("Hidden folders work only on macOS for now.", "muted")]),
  );
}

function change(held: StoredPolicy, kind: Kind, list: readonly string[]): void {
  const base = drafts[kind]?.base ?? stored(held, kind);
  if (same(base, list)) delete drafts[kind];
  else drafts[kind] = { base, list };
}

async function commit(host: Host, project: string, held: StoredPolicy, kind: Kind): Promise<void> {
  const draft = drafts[kind];
  if (draft === undefined) return;
  const saved = await save(
    host,
    project,
    held.policy,
    kind === "read" ? draft.list : held.read_paths,
    kind === "hidden" ? draft.list : held.hidden_paths,
    held.version,
  );
  if (saved.ok) {
    delete drafts[kind];
    return;
  }
  const code = codeOf(saved.refusal);
  if (code === "stale_revision") drafts = {};
  note = FAILURES[code] ?? `The folders weren't saved (${clean(code)}).`;
}

/** Carries out one folder action against what the page last drew; a save keeps the stored
 * policy and the other list as they are. Inputs: the host, the project id, the action id and
 * the named inputs. Output: none. */
export async function accessAct(host: Host, project: string, id: string, inputs: { readonly [key: string]: string }): Promise<void> {
  if (id === "access-save" && shown !== null) await saveChoices(host, project, shown, inputs);
  const kind: Kind | null = id.startsWith("read-") ? "read" : id.startsWith("hidden-") ? "hidden" : null;
  if (kind === null || shown === null) return;
  note = "";
  const list = drafts[kind]?.list ?? stored(shown, kind);
  if (id === `${kind}-add`) {
    const path = (inputs[`${kind}-path-${typed}`] ?? "").trim();
    if (path === "") note = "Type the full path of a folder.";
    else if (list.includes(path)) note = "That folder is already in the list.";
    else {
      change(shown, kind, [...list, path]);
      typed += 1;
    }
  }
  if (id.startsWith(`${kind}-remove:`)) {
    const at = Number(id.slice(`${kind}-remove:`.length));
    change(shown, kind, list.filter((_, index) => index !== at));
  }
  if (id === `${kind}-save`) await commit(host, project, shown, kind);
}
