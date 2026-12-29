import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import type { HarnessRow } from "../../../../crates/sdk/ts/src/generated/harness.ts";
import { install, installMany, queued, settings } from "../../../../crates/sdk/ts/src/generated/installer.ts";
import { actionable, button, clean, el, heading, row, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { job, jobLines, refusalWords } from "../../installers-ui/src/jobs.ts";
import { ask, failedWords, follow, keepDrawing, stallLines } from "../../installers-ui/src/tools.ts";

/** Whether an install from the app has landed and no listed harness is installing or failed to.
 * Inputs: the bound host and the listed harnesses. Output: the answer. */
export async function harnessesDone(host: Host, listed: readonly HarnessRow[]): Promise<boolean> {
  const waiting = await queued(host);
  let landed = false;
  let unsettled = false;
  for (const one of listed.filter((each) => actionable(each.id))) {
    const present = one.path !== null;
    const found = follow(one.id, await job(host, one.id, waiting.ok ? waiting.value : []), present);
    if (present) landed ||= found.ended?.ok === true;
    else unsettled ||= found.state !== "idle" || found.ended?.ok === false;
  }
  return landed && !unsettled;
}

/** The harnesses to pick from, each with where its install stands. Inputs: the bound host and
 * the listed harnesses. Output: the rows and the install button. */
export async function harnessStep(host: Host, listed: readonly HarnessRow[]): Promise<Tree[]> {
  const rules = await settings(host);
  const waiting = await queued(host);
  const offered = rules.ok && waiting.ok && rules.value.install === "on";
  const picks: string[] = [];
  const cards: Tree[] = [];
  const busy: string[] = [];
  for (const one of listed.filter((each) => actionable(each.id))) {
    const present = one.path !== null;
    const found = follow(one.id, await job(host, one.id, waiting.ok ? waiting.value : []), present);
    const offer = offered && !present && found.state === "idle";
    const failed = !present && found.state === "idle" && found.ended?.ok === false;
    if (!present && found.state !== "idle") {
      keepDrawing();
      busy.push(clean(one.name));
    }
    if (offer && !failed) picks.push(one.id);
    cards.push(el(
      { kind: "card", action: null },
      row(heading(clean(one.name)), el({
        kind: "status_chip", text: present ? "Installed" : "Not installed", tone: present ? "success" : "muted",
      })),
      ...(!present && found.state !== "idle" ? jobLines(found) : []),
      ...(failed ? [text(failedWords(clean(one.name), found.ended?.code ?? null), "danger")] : []),
      ...(offer && failed ? [button(`Try again: ${clean(one.name)}`, `install:${one.id}`)] : []),
      ...(offer && !failed ? [el({ kind: "switch", id: `pick-${one.id}`, label: `Install ${clean(one.name)}`, on: true })] : []),
    ));
  }
  if (!offered) keepDrawing();
  return [
    ...stallLines(busy, ", and it carries on if you skip this step"),
    ...cards,
    ...(offered ? [] : [text("Install one yourself. This step moves on when CrazyAgent finds it.", "muted")]),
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
  const accepted = await ask(host, picked);
  const done = picked.length === 1 ? await install(host, picked[0]!) : await installMany(host, picked);
  if (!done.ok) return refusalWords(done.refusal);
  picked.forEach(accepted);
  return "";
}
