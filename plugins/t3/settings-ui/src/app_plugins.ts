import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { plugins } from "../../../../crates/sdk/ts/src/generated/settings.ts";
import type { PluginRow } from "../../../../crates/sdk/ts/src/generated/settings.ts";
import { switchPlugin } from "../../../../crates/sdk/ts/src/generated/app_settings.ts";
import { actionable, button, clean, el, heading, list, listRow, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { codeOf, failed, noted, top, unread } from "./common.ts";
import type { Note } from "./common.ts";

const UNANSWERED: readonly string[] = ["owner_declined", "confirm_refused"];
const REFUSALS = { app_plugin_essential: "The app needs this one, so it stays on." };

let note: Note = null;

const named = (one: PluginRow): string => clean(one.name);

/** What a plugin may do and what uses it, folded away until asked. */
const allowed = (one: PluginRow): Tree[] => [
  ...(one.used_by.length > 0 ? [text(clean(`Used by ${one.used_by.join(", ")}.`), "muted")] : []),
  ...(one.permissions.length > 0
    ? [el({ kind: "fold", title: "What it may do", open: false },
        stack(...one.permissions.map((each) => text(clean(each.words), "muted"))))]
    : []),
];

function switchable(one: PluginRow): Tree {
  const on = one.state === "on";
  const press = `plugins:${on ? "off" : "on"}:${one.id}`;
  return listRow(null,
    row(text(named(one)), el({ kind: "status_chip", text: on ? "On" : "Off", tone: on ? "success" : "muted" })),
    ...(actionable(one.id) ? [button(on ? "Turn off" : "Turn on", press)] : []),
    ...allowed(one));
}

const needed = (one: PluginRow): Tree => listRow(null, text(named(one)), ...allowed(one));

const card = (title: string, line: string, rows: readonly Tree[]): Tree[] =>
  rows.length === 0 ? []
    : [el({ kind: "card", action: null }, stack(heading(title), text(line, "muted"), list(...rows)))];

/** The App plugins page: the app's own plugins, those the owner may switch first. Input: the
 * bound host. Output: the page. */
export async function draw(host: Host): Promise<Tree> {
  const title = top("App plugins", "The parts CrazyAgent is made of.");
  const read = await plugins(host, null);
  if (!read.ok) return stack(title, unread("Couldn't load the app's plugins."));
  const all = [...read.value.plugins].sort((left, right) => left.name.localeCompare(right.name));
  return stack(
    title,
    ...noted(note),
    ...card("Yours to switch", "Off, its page or work stops until you turn it on again.",
      all.filter((one) => !one.essential).map(switchable)),
    ...card("Always on", "CrazyAgent needs these.", all.filter((one) => one.essential).map(needed)),
  );
}

/** Turns the pressed plugin on or off; the owner confirms it. Inputs: the bound host and the
 * action id. Output: none. */
export async function change(host: Host, id: string): Promise<void> {
  const [, way, plugin] = id.split(":");
  const read = await plugins(host, null);
  const found = read.ok ? read.value.plugins.find((one) => one.id === plugin) : undefined;
  if (found === undefined || (way !== "on" && way !== "off")) return;
  const saved = await switchPlugin(host, found.id, way === "on", false);
  if (saved.ok) note = { tone: "success", text: `${named(found)} is ${way}.` };
  else if (!UNANSWERED.includes(codeOf(saved.refusal))) {
    note = failed(`Couldn't turn ${named(found)} ${way}.`, saved.refusal, REFUSALS);
  }
}

/** Drops what the last act said. */
export function forget(): void {
  note = null;
}
