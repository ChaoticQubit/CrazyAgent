import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { actionable, button, el, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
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

/** One section of a project's Settings: the page it is placed as, its name in the list, how it
 * is drawn and what its actions do. */
type Section = {
  readonly page: string;
  readonly label: string;
  readonly draw: (host: Host, project: string, mac: boolean) => Promise<Tree>;
  readonly act: (host: Host, project: string, id: string, inputs: Inputs) => Promise<void>;
};

let poolNote = "";

const SECTIONS: readonly Section[] = [
  {
    page: "settings",
    label: "General",
    draw: async (host, project) =>
      stack(await nameSection(host, project), await generalSection(host, project), await moveSection(host, project)),
    act: (host, project, id, inputs) => id === "rename" ? renameAct(host, project, inputs)
      : id === "move-project" || id === "copy-project" ? moveAct(host, project, id)
      : id === "find-folder" ? findAct(host, project)
      : generalAct(host, project, id, inputs),
  },
  { page: "settings-overview", label: "Overview", draw: refreshSection, act: refreshAct },
  {
    page: "settings-pool",
    label: "Pool",
    async draw(host, project) {
      const drawn = await poolSection(host, project);
      return poolNote === "" ? drawn : stack(drawn, el({ kind: "notice", text: poolNote, tone: "warning" }));
    },
    async act(host, project, id, inputs) {
      poolNote = id === "save-pool" ? await savePoolChoice(host, project, inputs) : "";
    },
  },
  { page: "settings-access", label: "Agent access", draw: accessSection, act: accessAct },
  { page: "settings-sandbox", label: "Sandbox", draw: foldersSection, act: foldersAct },
  { page: "settings-remove", label: "Remove project", draw: removeSection, act: removeAct },
];

let open: { readonly section: Section; readonly project: string } | null = null;

/** Whether a page is a section of a project's Settings. Input: the page. Output: the answer. */
export const isSettings = (page: string): boolean => SECTIONS.some((section) => section.page === page);

/** The sections other plugins draw, each with the section it is listed before. */
const OTHERS: readonly { readonly page: string; readonly label: string; readonly before: string }[] = [
  { page: "settings-mcp", label: "MCP servers", before: "settings-access" },
  { page: "settings-github", label: "GitHub", before: "settings-remove" },
];

const listed = SECTIONS.flatMap((section) => [...OTHERS.filter(({ before }) => before === section.page), section]);

/** The ways to the sections, in two rows so that a terminal of 80 columns shows them all. */
function links(project: string, page: string): Tree {
  const all = listed.map((section) =>
    section.page === page ? text(section.label, "accent") : button(section.label, `go:project:${section.page}:${project}`));
  return stack(row(...all.slice(0, 4)), row(...all.slice(4)));
}

/** One section of a project's Settings. The terminal app has no list beside the page, so there
 * the page starts with a way to the others. Inputs: the host, the page, the project id and
 * whether the client is the terminal app and on macOS. Output: the page's tree. */
export async function settingsPage(host: Host, page: string, project: string, client: { readonly terminal: boolean; readonly mac: boolean }): Promise<Tree> {
  const section = SECTIONS.find((each) => each.page === page) ?? SECTIONS[0]!;
  open = { section, project };
  const drawn = await section.draw(host, project, client.mac);
  return client.terminal && actionable(project) ? stack(links(project, section.page), drawn) : drawn;
}

/** Carries out one action of the section last drawn. Inputs: the host, the action id and the
 * named inputs. Output: none. */
export async function settingsAct(host: Host, id: string, inputs: Inputs): Promise<void> {
  if (open !== null) await open.section.act(host, open.project, id, inputs);
}
