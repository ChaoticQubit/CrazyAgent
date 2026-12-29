import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { el, stack } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { accessAct, accessSection, forgetAccess } from "./access.ts";
import { generalAct, generalSection } from "./general.ts";
import { forgetLanding } from "./landing.ts";
import { poolSection, savePoolChoice } from "./pool.ts";
import { refreshAct, refreshSection } from "./refresh.ts";
import { forgetRemove, removeAct, removeSection, removedPage } from "./remove.ts";

let project = "";
let note = "";

/** A project's Settings page. Inputs: the host, the project id and whether the client is on
 * macOS. Output: the page's tree. */
export async function settingsPage(host: Host, id: string, mac: boolean): Promise<Tree> {
  if (id !== project) {
    project = id;
    note = "";
    forgetAccess();
    forgetLanding();
    forgetRemove();
  }
  const removed = removedPage();
  if (removed !== null) return removed;
  return stack(
    await generalSection(host, id),
    await refreshSection(host, id),
    await poolSection(host, id),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    await accessSection(host, id, mac),
    removeSection(),
  );
}

/** Carries out one settings action: each section takes its own ids. Inputs: the host, the
 * action id and the named inputs. Output: none. */
export async function settingsAct(host: Host, id: string, inputs: { readonly [key: string]: string }): Promise<void> {
  if (project === "") return;
  note = id === "save-pool" ? await savePoolChoice(host, project, inputs) : "";
  await generalAct(host, project, id, inputs);
  await refreshAct(host, project, id, inputs);
  await accessAct(host, project, id, inputs);
  await removeAct(host, project, id);
}
