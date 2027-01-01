import { lossyUtf8 } from "../../../../crates/sdk/ts/src/utf8.ts";
import type { Host, Refusal } from "../../../../crates/sdk/ts/src/core.ts";
import { last } from "../../../../crates/sdk/ts/src/generated/installer.ts";
import type { Ended } from "../../../../crates/sdk/ts/src/generated/installer.ts";
import { clean, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

const OUTPUT_SHOWN = 240;

const WORDS: ReadonlyMap<string, string> = new Map([
  ["curl_missing", "CrazyAgent needs curl and this computer doesn't have it, so install curl and try again."],
  ["tar_missing", "CrazyAgent needs tar and this computer doesn't have it, so install tar and try again."],
  ["installer_queued", "An install of this one is already waiting or running."],
  ["installer_install_off", "Install from the app is off in settings."],
  ["installer_update_off", "Updates are set to Check only or Off."],
  ["installer_unavailable", "CrazyAgent can't install this one on this computer."],
  ["install_installer_missing", "CrazyAgent has nothing to install this one with yet. Install Node.js first."],
  ["setup_no_installer", "Install this one yourself."],
  ["install_uv_missing", "Install uv from this page first."],
  ["install_node_missing", "Install Node.js from this page first."],
  ["install_in_use", "It's in use right now, so CrazyAgent kept the one you have. Close it and try again."],
]);

const started = new Map<string, bigint | null>();

/** What a refusal or an ended install's code says, in words. Input: the code. Output: the line. */
export function codeWords(code: string): string {
  return WORDS.get(code) ?? clean(`The request didn't finish (${code}).`);
}

export function refusalWords(refusal: Refusal): string {
  return codeWords("code" in refusal ? refusal.code : refusal.kind);
}

/** Remembers that installs were just asked for, so a taken one still shows as running. Inputs:
 * the bound host and the ids, read before they are queued. Output: what to keep once queued. */
export async function marker(host: Host, ids: readonly string[]): Promise<() => void> {
  const before: (readonly [string, bigint | null])[] = [];
  for (const id of ids) {
    const ended = await last(host, id);
    before.push([id, ended.ok ? ended.value?.ended_ms ?? null : null]);
  }
  return () => before.forEach(([id, at]) => started.set(id, at));
}

export type Job = {
  readonly state: "waiting" | "installing" | "idle";
  readonly ended: Ended | null;
};

/** Where one install stands. Waiting comes from the queue. Installing is an install this page
 * asked for that left the queue and has not ended: no capability reads the running one.
 * Inputs: the bound host, the id and the queued ids. Output: the state and the last end. */
export async function job(host: Host, id: string, queued: readonly string[]): Promise<Job> {
  const read = await last(host, id);
  const ended = read.ok ? read.value : null;
  if (queued.includes(id)) return { state: "waiting", ended };
  if (!started.has(id)) return { state: "idle", ended };
  if (started.get(id) === (ended?.ended_ms ?? null)) return { state: "installing", ended };
  started.delete(id);
  return { state: "idle", ended };
}

export function jobLines(found: Job): Tree[] {
  if (found.state === "waiting") return [text("Waiting to install.", "muted")];
  if (found.state === "installing") return [text("Installing now.", "muted")];
  const ended = found.ended;
  if (ended === null) return [];
  if (ended.ok) return [text("The last install finished.", "success")];
  const output = lossyUtf8(ended.output).trim();
  return [
    text(codeWords(ended.code ?? "install_failed"), "danger"),
    ...(output === "" ? [] : [text(clean(output.slice(-OUTPUT_SHOWN)), "muted")]),
  ];
}
