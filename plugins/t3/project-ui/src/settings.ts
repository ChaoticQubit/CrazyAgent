import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { el, stack } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { accessAct, accessSection } from "./access.ts";
import { foldersAct, foldersSection } from "./folders.ts";
import { generalAct, generalSection } from "./general.ts";
import { findAct, moveAct, moveSection } from "./move.ts";
import { nameSection, renameAct } from "./name.ts";
import { poolSection, savePoolChoice } from "./pool.ts";
import { refreshAct, refreshSection } from "./refresh.ts";
import { removeAct, removeSection } from "./remove.ts";

type Inputs = { readonly [key: string]: string };

/** One section of a project's Settings: the page it is placed as, how it is drawn and what its
 * actions do. */
type Section = {
  readonly page: string;
  readonly draw: (host: Host, project: string, mac: boolean) => Promise<Tree>;
  readonly act: (host: Host, project: string, id: string, inputs: Inputs) => Promise<void>;
};

let poolNote = "";

const SECTIONS: readonly Section[] = [
  {
    page: "settings",
    draw: async (host, project) =>
      stack(await nameSection(host, project), await generalSection(host, project), await moveSection(host, project)),
    act: (host, project, id, inputs) => id === "rename" ? renameAct(host, project, inputs)
      : id === "move-project" || id === "copy-project" ? moveAct(host, project, id)
      : id === "find-folder" ? findAct(host, project)
      : generalAct(host, project, id, inputs),
  },
  { page: "settings-overview", draw: refreshSection, act: refreshAct },
  {
    page: "settings-pool",
    async draw(host, project) {
      const drawn = await poolSection(host, project);
      return poolNote === "" ? drawn : stack(drawn, el({ kind: "notice", text: poolNote, tone: "warning" }));
    },
    async act(host, project, id, inputs) {
      poolNote = id === "save-pool" ? await savePoolChoice(host, project, inputs) : "";
    },
  },
  { page: "settings-access", draw: accessSection, act: accessAct },
  { page: "settings-sandbox", draw: foldersSection, act: foldersAct },
  { page: "settings-remove", draw: removeSection, act: removeAct },
];

let open: { readonly section: Section; readonly project: string } | null = null;

/** Whether a page is a section of a project's Settings. Input: the page. Output: the answer. */
export const isSettings = (page: string): boolean => SECTIONS.some((section) => section.page === page);

/** One section of a project's Settings, General for a page that is none. Inputs: the host, the
 * page, the project id and whether the client is on macOS. Output: the section's tree. */
export async function settingsPage(host: Host, page: string, project: string, mac: boolean): Promise<Tree> {
  const section = SECTIONS.find((each) => each.page === page) ?? SECTIONS[0]!;
  open = { section, project };
  return section.draw(host, project, mac);
}

/** Carries out one action of the section last drawn. Inputs: the host, the action id and the
 * named inputs. Output: none. */
export async function settingsAct(host: Host, id: string, inputs: Inputs): Promise<void> {
  if (open !== null) await open.section.act(host, open.project, id, inputs);
}
