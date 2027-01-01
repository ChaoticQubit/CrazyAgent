import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { last, queued } from "../../../../crates/sdk/ts/src/generated/installer.ts";
import { remove, run, status } from "../../../../crates/sdk/ts/src/generated/setup.ts";
import type { Tool } from "../../../../crates/sdk/ts/src/generated/setup.ts";
import { actionable, button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { codeWords, job, jobLines, refusalWords } from "./jobs.ts";
import type { Job } from "./jobs.ts";

const NAMES: ReadonlyMap<string, string> = new Map([["uv", "uv"], ["node", "Node.js"], ["graphify", "graphify"], ["headroom", "headroom"], ["context-mode", "context-mode"], ["git", "git"], ["powershell", "PowerShell 7"]]);
const STATUS_ONLY = "git";
const POWERSHELL = "powershell";
const REMOVABLE: ReadonlySet<string> = new Set(["graphify", "headroom", "context-mode", "powershell"]);

export const toolName = (id: string): string => NAMES.get(id) ?? clean(id);

const STALL_MS = 20 * 60 * 1000;
const ALREADY_UNDER_WAY = "installer_queued";
const IN_USE = ["install_in_use", " because it's in use"] as const;
const CAUSES: ReadonlyMap<string, string> = new Map([
  IN_USE,
  ["install_uv_missing", " because uv isn't installed"],
  ["install_installer_missing", " because Node.js isn't installed"],
  ["install_node_missing", " because Node.js isn't installed"],
  ["install_tarball_mismatch", " because the download isn't the release CrazyAgent checked"],
  ["install_program_mismatch", " because the download isn't the release CrazyAgent checked"],
]);

const POWERSHELL_CAUSES: ReadonlyMap<string, string> = new Map([
  IN_USE,
  ["install_download_failed", " because the download didn't finish"],
  ["install_checksum_mismatch", " because the download isn't the release CrazyAgent checked"],
  ["install_unpack_failed", " because the download couldn't be unpacked"],
  ["install_version_mismatch", " because it didn't start"],
  ["install_store_unavailable", " because CrazyAgent couldn't change its folder"],
]);

const asked = new Map<string, string>();
const leaving = new Map<string, string>();
let recalled = false;
let progressed = Date.now();
let drawing = false;

const endedAt = (ended: { readonly ended_ms: bigint } | null): string => String(ended?.ended_ms ?? "");

/** Takes back the installs asked for before the page was left or the app closed. Input: the
 * text the client kept for this page. Output: none. */
export function recall(kept: string | undefined): void {
  if (recalled) return;
  recalled = true;
  progressed = Date.now();
  let rows: unknown;
  try {
    rows = JSON.parse(kept ?? "[]");
  } catch {
    return;
  }
  if (!Array.isArray(rows)) return;
  for (const one of rows) {
    if (Array.isArray(one) && typeof one[0] === "string" && typeof one[1] === "string") asked.set(one[0], one[1]);
  }
}

/** The installs asked for and not yet seen to end, as text for the client to keep. Output: the
 * text, empty when there are none. */
export function held(): string {
  return asked.size === 0 ? "" : JSON.stringify([...asked]);
}

/** Starts a draw that waits on nothing. */
export function forgetInstalls(): void {
  drawing = false;
}

/** Marks this draw as waiting on something no event tells of. */
export function keepDrawing(): void {
  drawing = true;
}

/** Whether a section drawn since [`forgetInstalls`] waits. Output: the answer. */
export const installing = (): boolean => drawing;

/** Reads how each install last ended, before it is asked for. Inputs: the bound host and the
 * ids. Output: what to call for each id the host accepted. */
export async function ask(host: Host, ids: readonly string[]): Promise<(id: string) => void> {
  const before = new Map<string, string>();
  for (const id of ids) {
    const read = await last(host, id);
    before.set(id, endedAt(read.ok ? read.value : null));
  }
  return (id) => {
    asked.set(id, before.get(id) ?? "");
    progressed = Date.now();
  };
}

/** Where an asked install stands: one that left the queue and has not ended is running. Inputs:
 * the id, what the host reads of it and whether the program is found. Output: the job. */
export function follow(id: string, found: Job, present: boolean): Job {
  const before = asked.get(id);
  if (before === undefined) return found;
  if (present || endedAt(found.ended) !== before) {
    asked.delete(id);
    progressed = Date.now();
    return found;
  }
  return found.state === "idle" ? { state: "installing", ended: found.ended } : found;
}

/** The sentence for an install that ended badly. Inputs: the name and the code. Output: it. */
export function failedWords(name: string, code: string | null): string {
  const causes = name === toolName(POWERSHELL) ? POWERSHELL_CAUSES : CAUSES;
  return `Couldn't install ${name}${causes.get(code ?? "") ?? ""}.`;
}

/** Says an install has not moved for longer than the host lets one run. Inputs: the names still
 * waiting or installing, in queue order, and what else the page offers. Output: the line, or nothing. */
export function stallLines(names: readonly string[], onward: string): Tree[] {
  const first = names[0];
  if (first === undefined) progressed = Date.now();
  if (first === undefined || Date.now() - progressed <= STALL_MS) return [];
  return [text(`${first} is taking longer than usual${onward}.`, "warning")];
}

/** Where the removal of an installed tool stands, from the queue and from what this page asked
 * for. Inputs: the id and the job the host reads of it. Output: the line, or null for none. */
function removalLine(id: string, found: Job): string | null {
  if (found.state === "waiting") return "Waiting to be removed.";
  if (leaving.get(id) === endedAt(found.ended)) return "Removing now.";
  leaving.delete(id);
  return null;
}

function removal(id: string, found: Job): Tree[] {
  const line = removalLine(id, found);
  if (line !== null) {
    keepDrawing();
    return [text(line, "muted")];
  }
  return [
    ...(found.ended?.ok === false
      ? [text(`Couldn't remove ${toolName(id)}${found.ended.code === IN_USE[0] ? IN_USE[1] : ""}.`, "danger")]
      : []),
    row(button("Remove", `remove:${id}`)),
  ];
}

/** What PowerShell 7 is for, and its size before it is downloaded or that the computer already
 * had it. Input: the tool. Output: the lines. */
function powershellLines(one: Tool): Tree[] {
  const lines = ["Agents use it to run commands."];
  if (one.path === null) lines.push("The download is about 110 MB.");
  else if (!one.installable) lines.push("It was already on this computer, so CrazyAgent uses that one.");
  return lines.map((line) => text(line, "muted"));
}

type Drawn = { readonly tree: Tree; readonly busy: string | null; readonly missing: boolean; readonly failed: boolean };

async function card(host: Host, one: Tool, waiting: readonly string[] | null, each: boolean): Promise<Drawn> {
  const present = one.path !== null;
  const found = one.id === STATUS_ONLY ? null : follow(one.id, await job(host, one.id, waiting ?? []), present);
  const busy = !present && found !== null && found.state !== "idle";
  const missing = !present && one.installable && one.id !== STATUS_ONLY;
  const failed = missing && !busy && found?.ended?.ok === false;
  const tree = el(
    { kind: "card", action: null },
    row(heading(toolName(one.id)), el({
      kind: "status_chip", text: present ? "Installed" : "Not installed", tone: present ? "success" : "muted",
    })),
    ...(one.id === POWERSHELL ? powershellLines(one) : []),
    ...(present
      ? [el({ kind: "kv", rows: [
        { key: "Version", value: one.version === null ? "Unknown" : clean(one.version), tone: "normal" },
        { key: "Found at", value: clean(one.path ?? ""), tone: "normal" },
      ] })]
      : []),
    ...(present && each && found !== null && REMOVABLE.has(one.id) && (one.installable || one.id !== POWERSHELL) ? removal(one.id, found) : []),
    ...(!present && one.other !== null
      ? [
        text(`Yours was found at ${clean(one.other)}. CrazyAgent doesn't use it.`, "muted"),
        text("It uses only its own copy, at a version it was tested with. Installing that leaves yours as it is.", "muted"),
      ]
      : []),
    ...(!present && one.id === STATUS_ONLY ? [text("Install git yourself.", "muted")] : []),
    ...(!present && !one.installable && one.id !== STATUS_ONLY ? [text(codeWords("installer_unavailable"), "muted")] : []),
    ...(busy ? jobLines(found) : []),
    ...(failed ? [text(failedWords(toolName(one.id), found?.ended?.code ?? null), "danger")] : []),
    ...(missing && each && waiting !== null && !busy ? [row(button("Install", `tool:${one.id}`))] : []),
  );
  return { tree, busy: busy ? toolName(one.id) : null, missing, failed };
}

/** The tools the agents need, each with where its install stands, and one press that installs
 * every missing one. Inputs: the bound host, what a stalled install's sentence adds and whether
 * each tool can be installed and removed on its own here. Output: the section. */
export async function toolSection(host: Host, onward = "", each = false): Promise<Tree> {
  const read = await status(host);
  if (!read.ok) return stack(heading("Tools"), text("Couldn't check tools.", "danger"));
  const waiting = await queued(host);
  const cards: Drawn[] = [];
  for (const one of read.value.filter((tool) => actionable(tool.id))) {
    cards.push(await card(host, one, waiting.ok ? waiting.value : null, each));
  }
  const busy = cards.flatMap((one) => (one.busy === null ? [] : [one.busy]));
  if (busy.length > 0) keepDrawing();
  const offer = waiting.ok && busy.length === 0 && cards.some((one) => one.missing);
  return stack(
    row(heading("Tools"), ...(offer ? [button(cards.some((one) => one.failed) ? "Try again" : "Set up tools", "tool:all")] : [])),
    ...stallLines(busy, onward),
    ...cards.map((one) => one.tree),
  );
}

/** Queues the install of one missing tool, or of every missing tool the app can install.
 * Inputs: the bound host and the tool's id or "all". Output: what to tell, or "". */
export async function installTool(host: Host, id: string): Promise<string> {
  const read = await status(host);
  if (!read.ok) return "Couldn't check tools.";
  const ids = read.value
    .filter((one) => (id === "all" || one.id === id) && one.installable && one.path === null && one.id !== STATUS_ONLY && actionable(one.id))
    .map((one) => one.id);
  const accepted = await ask(host, ids);
  let note = "";
  for (const each of ids) {
    const done = await run(host, each);
    if (done.ok || ("code" in done.refusal && done.refusal.code === ALREADY_UNDER_WAY)) accepted(each);
    else note ||= refusalWords(done.refusal);
  }
  return note;
}

/** Queues the removal of a tool the app installed. Inputs: the bound host and the id. Output:
 * what to tell, or "". */
export async function removeTool(host: Host, id: string): Promise<string> {
  if (!REMOVABLE.has(id)) return "";
  const read = await last(host, id);
  const done = await remove(host, id);
  if (!done.ok) return refusalWords(done.refusal);
  leaving.set(id, endedAt(read.ok ? read.value : null));
  return "";
}
