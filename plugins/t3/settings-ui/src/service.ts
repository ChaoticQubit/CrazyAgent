import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { repair, status } from "../../../../crates/sdk/ts/src/generated/service.ts";
import { button, el, stack } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { failed, noted, top, unread } from "./common.ts";
import type { Note } from "./common.ts";

const SENTENCES: Readonly<Record<string, string>> = {
  host_app_not_installed: "CrazyAgent isn't installed on this computer, so the service can't be repaired.",
  host_newer_than_app: "The engine is newer than this app. Update CrazyAgent first.",
  service_runs_this_host: "The service is running this engine, so it can't replace itself.",
};

let note: Note = null;

const yes = (value: boolean): string => (value ? "Yes" : "No");

/** The Service page: what the engine's login service is, with Repair. Input: the bound host.
 * Output: the page. */
export async function draw(host: Host): Promise<Tree> {
  const title = top("Service", "The login service that starts the engine when you log in.");
  const read = await status(host);
  if (!read.ok) return stack(title, unread("Couldn't load the service state."));
  const { installed, running, current } = read.value;
  return stack(
    title,
    el({ kind: "card" }, el({ kind: "kv", rows: [
      { key: "Set up", value: yes(installed), tone: "normal" },
      { key: "Running", value: yes(running), tone: "normal" },
      { key: "Up to date", value: yes(current), tone: "normal" },
    ] }), button("Repair service", "service:repair", [], { icon: "wrench" })),
    ...noted(note),
  );
}

/** Repairs the login service; the owner confirms it. Input: the bound host. Output: none. */
export async function fix(host: Host): Promise<void> {
  const done = await repair(host);
  note = done.ok
    ? { tone: "success", text: "The service was repaired." }
    : failed("Couldn't repair the service.", done.refusal, SENTENCES);
}

/** Drops what the last act said. */
export function forget(): void {
  note = null;
}
