import type { Host, Result } from "../../../../crates/sdk/ts/src/core.ts";
import { overview, overviewAccept, overviewReject, overviewSave, setup } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import type { Overview, OverviewTab, OverviewTabId } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { actionable, button, clean, el, heading, list, listRow, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { activityAct, activityCard } from "./activity.ts";
import { commandsSection } from "./commands.ts";
import { codeOf, fromUtf8, prose, utf8 } from "./common.ts";
import { factsCard } from "./facts.ts";
import { readmePanel } from "./readme.ts";
import { roadmapAct, roadmapSection } from "./roadmap.ts";
import { usageCard } from "./usage.ts";

const TABS: readonly { readonly id: OverviewTabId; readonly label: string }[] = [
  { id: "quick_info", label: "Quick info" },
  { id: "features", label: "Features" },
  { id: "competitors", label: "Competitors" },
  { id: "install_and_use", label: "Install & use" },
];

const FAILURES: { readonly [code: string]: string } = {
  overview_tab_changed: "Someone changed this tab since you opened it. Your text is kept below; compare and save again.",
  overview_tab_too_large: "This text is too long for a tab. Shorten it and save again.",
  overview_tab_empty: "A tab can't be saved empty. Write something, or choose Cancel.",
  overview_no_proposal: "There is no proposal for this tab any more.",
  overview_proposal_changed: "A newer proposal replaced the one you opened. Look it over and choose again.",
};

type Editing = { readonly tab: OverviewTabId; readonly version: bigint | null; readonly draft: string | null };

let project: string | null = null;
let selected: OverviewTabId | "readme" = "quick_info";
let shown: OverviewTab | null = null;
let editing: Editing | null = null;
let reviewing = false;
let note = "";

/** Beside the facts, the part of the page's width the rest takes. */
const MAIN_SHARE = 68;

/** The tab picked, kept by the frame so the page opens on it again. */
export const pickedTab = (): string => selected;

const failure = (code: string): string => FAILURES[code] ?? `That didn't work (${clean(code)}). Try again.`;

function body(value: string): Tree {
  return el({ kind: "markdown", text: prose(value) });
}

/** The control that picks what the first card shows, the open one marked. Output: the control. */
function tabs(): Tree {
  const choices = [...TABS.map(({ id, label }) => ({ value: id as string, label })), { value: "readme", label: "README" }];
  const at = Math.max(0, choices.findIndex((each) => each.value === selected));
  return el({ kind: "segmented", id: "tab", label: "Overview", choices, selected: at, change: { id: "tab", inputs: ["tab"] } });
}

function editor(tab: OverviewTab, draft: string | null): Tree {
  const label = TABS.find((each) => each.id === tab.tab)?.label ?? "Overview";
  const field = `body-${tab.tab}`;
  return stack(
    el({ kind: "field", id: field, label, value: draft ?? prose(fromUtf8(tab.text)), multiline: true }),
    text("Markdown.", "muted"),
    row(button("Save", "save", [field]), button("Cancel", "cancel")),
    ...(draft === null || tab.text.length === 0 ? [] : [text("The tab as it is now:", "muted"), body(fromUtf8(tab.text))]),
  );
}

function proposed(tab: OverviewTab, proposal: Uint8Array): Tree {
  if (!reviewing) return row(text("A refresh proposes changes to this tab."), button("Review", "review"));
  return stack(
    heading("Proposed changes"),
    ...(tab.edited
      ? [el({ kind: "notice", text: "You edited this tab. Accept replaces your text with the proposal; Reject keeps yours.", tone: "warning" })]
      : []),
    text("The tab now", "muted"),
    body(fromUtf8(tab.text)),
    text("Proposed", "muted"),
    body(fromUtf8(proposal)),
    row(button("Accept", "accept"), button("Reject", "reject"), button("Close", "close")),
  );
}

function unwritten(off: boolean): Tree[] {
  if (!off) return [text("Not written yet.", "muted")];
  const leads = project !== null && actionable(project)
    ? [row(button("Open Overview settings", `go:project:settings-overview:${project}`))]
    : [];
  return [text("Overview tabs are off for this project.", "muted"), ...leads];
}

function panel(read: Overview, about: string): Tree {
  const tab = read.tabs.find((each) => each.tab === selected) ?? null;
  shown = tab;
  if (tab === null) return el({ kind: "load_error", text: "Couldn't load this tab." });
  if (editing !== null) {
    if (editing.version === null) editing = { ...editing, version: tab.version };
    return editor(tab, editing.draft);
  }
  const own = selected === "quick_info" && about.trim() !== "" ? [heading("About"), body(about)] : [];
  const written = tab.text.length > 0
    ? [body(fromUtf8(tab.text))]
    : unwritten(read.refresh.overview === "off");
  return stack(
    ...own,
    ...(tab.proposal === null ? [] : [proposed(tab, tab.proposal)]),
    ...(tab.proposal !== null && reviewing ? [] : written),
  );
}

/** The proposals waiting on this project, each a row with the button that opens its review. */
function queue(read: Overview, roadmapWaits: boolean): Tree[] {
  const tabs = TABS.filter((each) => read.tabs.some((tab) => tab.tab === each.id && tab.proposal !== null));
  const line = (label: string, id: string) =>
    listRow("file-text", row(text(`${label} has a proposed change.`), button(`Review ${label}`, `waiting:${id}`)));
  const lines = [...tabs.map((each) => line(each.label, each.id)), ...(roadmapWaits ? [line("Roadmap", "roadmap")] : [])];
  return lines.length === 0 ? [] : [stack(heading("Proposals waiting for you"), list(...lines))];
}

function refused(what: string, result: Result<unknown>): Tree {
  const code = result.ok ? "" : ` (${clean(codeOf(result.refusal))})`;
  return el({ kind: "load_error", text: `Couldn't load ${what}.${code}` });
}

/** The Overview page of one project: the four Overview tabs with their text,
 * proposal and editor, with the setup facts beside them. Inputs: the host, the project id,
 * whether the desktop app draws it and the tab kept from last time. Output: the page's tree. */
export async function overviewPage(host: Host, id: string, desktop: boolean, kept?: string): Promise<Tree> {
  if (id !== project) {
    project = id;
    selected = kept === "readme" ? kept : TABS.find((each) => each.id === kept)?.id ?? "quick_info";
    editing = null;
    reviewing = false;
    note = "";
  }
  const read = await overview(host, id);
  const fields = await setup(host, id);
  const plan = await roadmapSection(host, id);
  const current = TABS.find((each) => each.id === selected)?.label ?? "README";
  const file = selected === "readme" ? await readmePanel(host, id) : null;
  if (file !== null || !read.ok) shown = null;
  const main = file?.tree ?? (read.ok ? panel(read.value, fields.ok ? fields.value.about : "") : refused("the Overview tabs", read));
  const column = stack(
    heading("Overview"),
    tabs(),
    ...(read.ok ? queue(read.value, plan.waiting) : []),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    el({ kind: "card" }, row(heading(current), ...(shown === null || editing !== null ? [] : [button("Edit", "edit")])), main),
    ...(read.ok ? await commandsSection(host, id, selected, desktop) : []),
    await activityCard(host, id),
    plan.tree,
    await usageCard(host, id),
    ...(read.ok && fields.ok && file?.ok !== false ? [] : [button("Try again", "retry")]),
  );
  const beside = fields.ok ? factsCard(id, fields.value) : refused("project details", fields);
  return el({ kind: "split", direction: "row", ratio: MAIN_SHARE }, column, beside);
}

async function settle(result: Promise<Result<unknown>>): Promise<string | null> {
  const done = await result;
  if (done.ok) return null;
  const code = codeOf(done.refusal);
  note = failure(code);
  return code;
}

/** Carries out one Overview action against what the page last drew, so a tab changed since is
 * refused and not overwritten. Inputs: the host, the action id and the named inputs. Output:
 * none. */
export async function overviewAct(host: Host, id: string, inputs: { readonly [key: string]: string }): Promise<void> {
  if (id === "waiting:roadmap") return roadmapAct(host, "roadmap:review");
  if (id.startsWith("roadmap:")) return roadmapAct(host, id);
  if (id.startsWith("activity:")) return activityAct(id, inputs);
  note = "";
  if (id.startsWith("waiting:")) {
    selected = TABS.find((each) => each.id === id.slice("waiting:".length))?.id ?? selected;
    editing = null;
    reviewing = true;
    return;
  }
  if (id === "tab") {
    const wanted = inputs.tab;
    selected = wanted === "readme" ? wanted : (TABS.find((each) => each.id === wanted)?.id ?? selected);
    editing = null;
    reviewing = false;
    return;
  }
  if (id === "cancel") editing = null;
  if (id === "review") reviewing = true;
  if (id === "close") reviewing = false;
  if (project === null || shown === null) return;
  const tab = shown;
  if (id === "edit") editing = { tab: tab.tab, version: tab.version, draft: null };
  if (id === "save" && editing !== null && editing.version !== null) {
    const typed = inputs[`body-${editing.tab}`] ?? "";
    const code = await settle(overviewSave(host, project, editing.tab, utf8(typed), editing.version));
    if (code === null) editing = null;
    else editing = { tab: editing.tab, version: code === "overview_tab_changed" ? null : editing.version, draft: typed };
  }
  if (id === "accept" && tab.proposal !== null) {
    if (await settle(overviewAccept(host, project, tab.tab, tab.version, tab.proposal_version)) === null) reviewing = false;
  }
  if (id === "reject" && tab.proposal !== null) {
    if (await settle(overviewReject(host, project, tab.tab)) === null) reviewing = false;
  }
}
