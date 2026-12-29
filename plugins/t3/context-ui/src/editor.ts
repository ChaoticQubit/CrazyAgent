import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { defaultProcess, processText, saveProcessText } from "../../../../crates/sdk/ts/src/generated/context.ts";
import { button, el, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { bytes, failure, parts, shown, size, TEXT_BYTES_MAX } from "./text.ts";

/** A text offered to the editor: its dialog's words, whether it goes after the editor's text
 * or replaces it, and whether the dialog draws it as a document. */
export type Preview = {
  readonly title: string;
  readonly about: string;
  readonly text: string;
  readonly append: boolean;
  readonly formatted?: boolean;
};

/** What the editor of one scope holds between draws. `draft` is the owner's text once an
 * action has taken it, `drawn` what the fields last started from, and `turn` renames the
 * fields so a new text replaces what was typed. */
type Editor = {
  project: string | null;
  draft: string | null;
  drawn: string;
  version: bigint;
  turn: number;
  stale: boolean;
  note: string;
  failed: string;
  preview: Preview | null;
};

const fresh = (project: string | null): Editor => ({
  project, draft: null, drawn: "", version: 0n, turn: 0, stale: false, note: "", failed: "", preview: null,
});

let held = fresh(null);

function field(turn: number, at: number): string {
  return `text-${at}.turn${turn}`;
}

/** The text the owner sees in the fields an action sent, or what was drawn when it sent none. */
function typed(inputs: Readonly<Record<string, string>>): string {
  const found: string[] = [];
  while (inputs[field(held.turn, found.length)] !== undefined) found.push(inputs[field(held.turn, found.length)]);
  return found.length === 0 ? held.draft ?? held.drawn : found.join("");
}

function replace(draft: string | null): void {
  held.draft = draft;
  held.turn += 1;
}

function read(value: string): Tree[] {
  return parts(shown(value)).map((part) => text(part));
}

/** The editor of one scope's instructions: the fields, Save and the seeds, after a stale save
 * the text that landed, and a seed's preview. Inputs: the host, the project, null for the app
 * text, and extra buttons, each given the field ids. Output: the tree. */
export async function editor(host: Host, project: string | null, extra: (ids: readonly string[]) => Tree[] = () => []): Promise<Tree> {
  if (held.project !== project) held = fresh(project);
  const saved = await processText(host, project, null);
  if (!saved.ok) {
    return stack(el({ kind: "load_error", text: failure("Couldn't load the instructions.", saved.refusal) }), button("Try again", "retry"));
  }
  const landed = saved.value.chunks.join("");
  const value = shown(held.draft ?? landed);
  held.drawn = value;
  if (held.draft === null || held.stale) held.version = saved.value.version;
  const drawn = value === "" ? [""] : parts(value);
  const ids = drawn.map((_, at) => field(held.turn, at));
  const tree: Tree[] = [];
  if (held.failed !== "") tree.push(el({ kind: "notice", text: held.failed, tone: "danger" }));
  if (held.note !== "") tree.push(el({ kind: "notice", text: held.note, tone: "success" }));
  if (held.stale) {
    tree.push(el(
      { kind: "card" },
      el({ kind: "notice", text: "These instructions changed since you opened them. Saved now:", tone: "warning" }),
      ...read(landed),
      row(button("Reload", "reload"), button("Keep mine", "save", ids)),
    ));
  }
  if (shown(landed) !== landed) {
    tree.push(text("This text holds tabs or control characters. Saving replaces them with spaces.", "warning"));
  }
  const fields = drawn.map((part, at) => el({
    kind: "field", id: ids[at], multiline: true, value: part,
    label: drawn.length === 1 ? "Instructions for agents" : `Instructions for agents, part ${at + 1} of ${drawn.length}`,
  }));
  tree.push(held.stale ? stack(...fields) : el({ kind: "form", id: "instructions", label: "Save", submit: { id: "save", inputs: ids } }, ...fields));
  if (held.draft !== null) tree.push(text("Not saved yet.", "warning"));
  if (value !== "") tree.push(text(`${size(bytes(value))} of ${size(TEXT_BYTES_MAX)} used`, "muted"));
  const app = project === null
    ? button("Use the CrazyAgent default process", "default", ids)
    : button("Use app default", "clear");
  tree.push(row(app, ...extra(ids), ...(held.stale ? [] : [button("Discard edits", "discard", [], { look: "quiet" })])));
  if (held.preview !== null) {
    tree.push(el(
      { kind: "dialog", title: held.preview.title, close: "cancel" },
      text(held.preview.about, "muted"),
      ...(held.preview.formatted ? [el({ kind: "markdown", text: shown(held.preview.text) })] : read(held.preview.text)),
      row(button("Cancel", "cancel"), button(held.preview.append ? "Add to the editor" : "Put in the editor", "use", ids)),
    ));
  }
  return stack(...tree);
}

async function save(host: Host, inputs: Readonly<Record<string, string>>): Promise<void> {
  const value = typed(inputs);
  if (held.draft === null && value === held.drawn) return;
  const saved = await saveProcessText(host, held.project, null, parts(value), held.version);
  if (saved.ok) {
    held.stale = false;
    held.note = "Instructions saved.";
    replace(null);
    return;
  }
  const code = "code" in saved.refusal ? saved.refusal.code : "";
  held.stale = code === "stale_revision";
  held.failed = held.stale ? "" : failure("Couldn't save.", saved.refusal);
  replace(value);
}

/** Keeps what the owner typed and offers a seed, or says why there is none. Inputs: the
 * fields the action sent, the seed or null, and the failure or "". Output: none. */
export function offer(inputs: Readonly<Record<string, string>>, preview: Preview | null, failed: string): void {
  held.draft = typed(inputs);
  held.preview = preview;
  held.failed = failed;
}

/** Takes the offered text into the editor, after its text and a blank line when it appends. */
function take(inputs: Readonly<Record<string, string>>, preview: Preview): void {
  const before = preview.append ? typed(inputs).replace(/\n+$/u, "") : "";
  replace(before === "" ? preview.text : `${before}\n\n${preview.text}`);
  held.preview = null;
}

/** Runs an editor action: save, reload, discard, clear, default, use or cancel. Inputs: the host, the
 * action id and the fields it sent. Output: none. */
export async function edit(host: Host, id: string, inputs: Readonly<Record<string, string>>): Promise<void> {
  held.note = "";
  held.failed = "";
  if (id === "save") await save(host, inputs);
  else if (id === "reload" || id === "discard") {
    held.stale = false;
    replace(null);
  } else if (id === "clear") replace("");
  else if (id === "default") {
    const found = await defaultProcess(host);
    if (!found.ok) offer(inputs, null, failure("Couldn't read the default process.", found.refusal));
    else {
      offer(inputs, {
        title: "CrazyAgent default process",
        about: "It replaces the editor's text; nothing is saved until you click Save.",
        text: found.value.join(""),
        append: false,
        formatted: true,
      }, "");
    }
  } else if (id === "use" && held.preview !== null) take(inputs, held.preview);
  else if (id === "cancel") held.preview = null;
}
