import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import type { HarnessRow } from "../../../../crates/sdk/ts/src/generated/harness.ts";
import { install, installMany, queued, settings } from "../../../../crates/sdk/ts/src/generated/installer.ts";
import { actionable, button, clean, el, heading, row, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { job, jobLines, marker, refusalWords } from "../../installers-ui/src/jobs.ts";

/** The harnesses to pick from, each with where its install stands. Inputs: the bound host and
 * the listed harnesses. Output: the rows and the install button. */
export async function harnessStep(host: Host, listed: readonly HarnessRow[]): Promise<Tree[]> {
  const rules = await settings(host);
  const waiting = await queued(host);
  const offered = rules.ok && waiting.ok && rules.value.install === "on";
  const picks: string[] = [];
  const cards: Tree[] = [];
  for (const one of listed.filter((each) => actionable(each.id))) {
    const present = one.path !== null;
    const found = await job(host, one.id, waiting.ok ? waiting.value : []);
    const offer = offered && !present && found.state === "idle";
    const failed = found.ended !== null && !found.ended.ok;
    if (offer && !failed) picks.push(one.id);
    cards.push(el(
      { kind: "card", action: null },
      row(heading(clean(one.name)), el({
        kind: "status_chip", text: present ? "Installed" : "Not installed", tone: present ? "success" : "muted",
      })),
      ...(present ? [] : jobLines(found)),
      ...(offer && failed ? [button(`Try again: ${clean(one.name)}`, `install:${one.id}`)] : []),
      ...(offer && !failed ? [el({ kind: "switch", id: `pick-${one.id}`, label: `Install ${clean(one.name)}`, on: true })] : []),
    ));
  }
  return [
    ...cards,
    ...(offered ? [] : [text("Installing from the app isn't available. Install them yourself, then choose Check again.", "muted")]),
    ...(picks.length === 0 ? [] : [button("Install picked harnesses", "install-picked", picks.map((id) => `pick-${id}`))]),
  ];
}

/** Queues one harness again, or the picked ones. Inputs: the bound host, the action id and its
 * inputs. Output: what to tell, or "". */
export async function installHarnesses(host: Host, id: string, inputs: { readonly [name: string]: string }): Promise<string> {
  const picked = id === "install-picked"
    ? Object.keys(inputs).filter((key) => key.startsWith("pick-") && inputs[key] === "true").map((key) => key.slice("pick-".length))
    : [id.slice("install:".length)];
  if (picked.length === 0) return "Pick a harness to install.";
  const keep = await marker(host, picked);
  const done = picked.length === 1 ? await install(host, picked[0]!) : await installMany(host, picked);
  if (!done.ok) return refusalWords(done.refusal);
  keep();
  return "";
}
