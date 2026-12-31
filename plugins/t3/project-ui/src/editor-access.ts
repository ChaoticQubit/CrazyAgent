import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { get, save } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import type { StoredPolicy } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import { el, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { ELSEWHERE, UNWRITTEN, picks } from "../../../../crates/sdk/ts/src/picks.ts";
import { codeOf, declined, HIDDEN_SAVE_REFUSALS, titled } from "./common.ts";

type Files = "allow_all" | "no_delete_or_rename" | "read_only";
type Stored = { readonly [key: string]: unknown; readonly access?: unknown; readonly ide_git_hooks?: unknown; readonly ide_agent_files?: unknown };

const FILES: readonly { readonly value: Files; readonly label: string; readonly means: string }[] = [
  { value: "allow_all", label: "Allow all changes", means: "The editor, its terminals and its tasks may edit, delete and rename files in agent folders." },
  { value: "no_delete_or_rename", label: "No delete or rename", means: "Files in agent folders can be edited, with Edit anyway too, but not deleted or renamed. Tools that delete as they go fail there." },
  { value: "read_only", label: "Read only", means: "Nothing in the editor may write in agent folders, and Edit anyway is refused." },
];
const FULL = "Full access runs the editor without a sandbox, so this choice doesn't apply.";
const HOOKS_HELP = "On, a commit made in the editor runs the scripts the project has as git hooks. Off, it runs none.";
const RESTART = "A change closes this project's open editor. It takes effect when you open it again.";
const WAITS = "Save or undo your change above first. Then you can change what the editor may do.";
const UNSAVED = { access: "sandboxed", toolchains: [] };

let note = "";
let saved = false;
const made = picks();

const policyOf = (held: StoredPolicy): Stored => (held.policy === null ? UNSAVED : JSON.parse(held.policy)) as Stored;
const filesOf = (policy: Stored): Files => FILES.find((each) => each.value === policy.ide_agent_files)?.value ?? "allow_all";
const hooksOf = (policy: Stored): string => String(policy.ide_git_hooks === true);

/** The two choices about the project's editor. Inputs: the stored policy and whether a pick
 * above waits to be saved, which one saved here would drop. Output: the trees. */
export function editorChoices(held: StoredPolicy, waiting: boolean): Tree[] {
  if (waiting) return [titled("IDE", false), text(WAITS, "muted")];
  const policy = policyOf(held);
  const [files, hooks] = [filesOf(policy), hooksOf(policy)];
  made.drawn("files", files);
  made.drawn("hooks", hooks);
  const selected = FILES.findIndex((each) => each.value === files);
  return [
    titled("IDE", saved),
    el({
      kind: "segmented", id: "editor-files", label: "IDE changes in agent folders", choices: FILES.map(({ value, label }) => ({ value, label })),
      selected, change: { id: `editor:files:${files}`, inputs: ["editor-files"] },
    }),
    text(policy.access === "full" ? FULL : FILES[selected].means, "muted"),
    el({
      kind: "switch", id: "editor-hooks", label: "IDE git runs the project's hooks", on: hooks === "true",
      change: { id: `editor:hooks:${hooks}`, inputs: ["editor-hooks"] },
    }),
    text(HOOKS_HELP, "muted"),
    text(RESTART, "muted"),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
  ];
}

/** Stores one pick over what is stored now. Output: why it was not saved, or "". */
async function store(host: Host, project: string, which: "files" | "hooks", seen: string | undefined, wanted: string): Promise<string> {
  const held = await get(host, project);
  if (!held.ok) return UNWRITTEN;
  const policy = policyOf(held.value);
  const now = which === "files" ? filesOf(policy) : hooksOf(policy);
  if (wanted === now) return "";
  if (made.older(which, seen, now)) return ELSEWHERE;
  const next = which === "files" ? { ide_agent_files: wanted } : { ide_git_hooks: wanted === "true" };
  const { read_paths, hidden_paths, version } = held.value;
  const done = await save(host, project, JSON.stringify({ ...policy, ...next }), read_paths, hidden_paths, version);
  if (!done.ok) return declined(codeOf(done.refusal)) ? "" : HIDDEN_SAVE_REFUSALS[codeOf(done.refusal)] ?? UNWRITTEN;
  made.wrote(which, wanted);
  saved = true;
  return "";
}

/** Carries out a pick of the two choices, saved on the click with every other stored setting
 * kept. Inputs: the host, the project id, the action id, the named inputs and whether a pick
 * above waits to be saved, on which nothing is saved here. Output: whether the action was one of
 * these. */
export async function editorAct(
  host: Host,
  project: string,
  id: string,
  inputs: { readonly [key: string]: string },
  waiting: boolean,
): Promise<boolean> {
  const [own, which, seen] = id.split(":");
  note = "";
  saved = false;
  if (own !== "editor") return false;
  const wanted = inputs[`editor-${which}`];
  const offered = which === "files" ? FILES.some((each) => each.value === wanted) : which === "hooks" && ["true", "false"].includes(wanted);
  if (offered && !waiting) note = await store(host, project, which as "files" | "hooks", seen, wanted);
  return true;
}
