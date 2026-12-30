import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { choosePath, find, list, refused, versions } from "../../../../crates/sdk/ts/src/generated/harness.ts";
import type { HarnessRow } from "../../../../crates/sdk/ts/src/generated/harness.ts";
import { install, installMany, queued, settings, update } from "../../../../crates/sdk/ts/src/generated/installer.ts";
import type { UpdateSettings } from "../../../../crates/sdk/ts/src/generated/installer.ts";
import { actionable, button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { job, jobLines, marker, refusalWords } from "./jobs.ts";

const chip = (value: string, tone: "success" | "muted" | "danger" | "accent"): Tree =>
  el({ kind: "status_chip", text: value, tone });

/** Why a harness that is on this computer is not used: the file or folder someone else could
 * change, and what to do. Inputs: the bound host and the harness. Output: the lines, none when
 * nothing was passed over. */
async function openLines(host: Host, one: HarnessRow): Promise<Tree[]> {
  if (one.path !== null) return [];
  const part = await refused(host, one.id);
  if (!part.ok || part.value === null) return [];
  return [text(clean(`${one.name} was found, but someone else who uses this computer could change ${part.value}, so CrazyAgent doesn't start it. Let only you and administrators change ${part.value}, or install ${one.name} again with its own installer, then select Check again.`), "warning")];
}

async function pathLines(host: Host, one: HarnessRow): Promise<Tree[]> {
  const found = await find(host, one.id);
  if (!found.ok) return [];
  const { candidates, chosen, path } = found.value;
  const forget = chosen ? [button("Forget the chosen file", `forget:${one.id}`)] : [];
  if (candidates.length < 2) return forget;
  const field = `path-${one.id}`;
  return [
    el({
      kind: "select", id: field, label: `Runs ${clean(one.name)}`,
      choices: candidates.map((candidate, at) => ({ value: String(at), label: clean(candidate) })),
      selected: Math.max(0, candidates.indexOf(path ?? "")),
    }),
    row(button("Use this file", `path:${one.id}`, [field]), ...forget),
  ];
}

async function card(host: Host, one: HarnessRow, waiting: readonly string[], rules: UpdateSettings | null): Promise<Tree> {
  const version = await versions(host, one.id);
  const found = await job(host, one.id, waiting);
  const present = one.path !== null;
  const installed = version.ok ? version.value.installed : one.version;
  const buttons: Tree[] = [];
  if (found.state === "idle" && rules !== null) {
    if (!present && rules.install === "on") buttons.push(button("Install", `install:${one.id}`));
    if (present && rules.mode === "check_and_update") buttons.push(button("Update", `update:${one.id}`));
  }
  return el(
    { kind: "card", action: null },
    row(heading(clean(one.name)), present ? chip("Installed", "success") : chip("Not installed", "muted"), ...buttons),
    ...(present
      ? [el({ kind: "kv", rows: [
        { key: "Version", value: installed === null ? "Unknown" : clean(installed), tone: "normal" },
        { key: "Latest", value: version.ok && version.value.latest !== null ? clean(version.value.latest) : "Not checked", tone: "normal" },
        { key: "Found at", value: clean(one.path ?? ""), tone: "normal" },
      ] })]
      : []),
    ...(one.chosen ? [text(one.gone ? "The file you chose is gone." : "You chose this file.", "muted")] : []),
    ...await openLines(host, one),
    ...jobLines(found),
    ...await pathLines(host, one),
  );
}

/** The harness cards and, when two or more are missing, the install of the picked ones. Input:
 * the bound host. Output: the section. */
export async function harnessSection(host: Host): Promise<Tree> {
  const listed = await list(host);
  if (!listed.ok) return stack(text("Couldn't check harnesses.", "danger"));
  const rules = await settings(host);
  const waiting = await queued(host);
  const known = waiting.ok ? waiting.value : [];
  const usable = listed.value.filter((one) => actionable(one.id));
  const cards: Tree[] = [];
  for (const one of usable) cards.push(await card(host, one, known, rules.ok && waiting.ok ? rules.value : null));
  const missing = usable.filter((one) => one.path === null && !known.includes(one.id));
  const many = rules.ok && rules.value.install === "on" && missing.length > 1
    ? [
      ...missing.map((one) => el({ kind: "switch", id: `pick-${one.id}`, label: clean(one.name), on: false })),
      button("Install picked harnesses", "install-many", missing.map((one) => `pick-${one.id}`)),
    ]
    : [];
  return stack(...cards, ...many);
}

type Inputs = { readonly [name: string]: string };

/** Runs one harness action: install, update, install the picked ones, or choose or forget the
 * file. Inputs: the bound host, the action id and its inputs. Output: what to tell, or "". */
export async function harnessAct(host: Host, id: string, inputs: Inputs): Promise<string> {
  const [verb, name = ""] = id.split(":");
  if (verb === "install" || verb === "update") {
    const keep = await marker(host, [name]);
    const done = await (verb === "install" ? install : update)(host, name);
    if (!done.ok) return refusalWords(done.refusal);
    keep();
  } else if (verb === "install-many") {
    const waiting = await queued(host);
    if (!waiting.ok) return refusalWords(waiting.refusal);
    const picked = Object.keys(inputs)
      .filter((key) => key.startsWith("pick-") && inputs[key] === "true")
      .map((key) => key.slice("pick-".length))
      .filter((one) => !waiting.value.includes(one));
    if (picked.length === 0) return "Pick a harness to install.";
    const keep = await marker(host, picked);
    const done = await installMany(host, picked);
    if (!done.ok) return refusalWords(done.refusal);
    keep();
  } else if (verb === "forget") {
    const done = await choosePath(host, name, null);
    if (!done.ok) return refusalWords(done.refusal);
  } else if (verb === "path") {
    const found = await find(host, name);
    if (!found.ok) return refusalWords(found.refusal);
    const path = found.value.candidates[Number(inputs[`path-${name}`])];
    if (path === undefined) return "That file is no longer there. Choose again.";
    const done = await choosePath(host, name, path);
    if (!done.ok) return refusalWords(done.refusal);
  }
  return "";
}
