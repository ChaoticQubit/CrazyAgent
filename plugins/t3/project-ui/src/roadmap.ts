import type { Host, Result } from "../../../../crates/sdk/ts/src/core.ts";
import { roadmap, roadmapAccept, roadmapReject } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import type { Roadmap } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { codeOf, fromUtf8, prose } from "./common.ts";

const FAILURES: { readonly [code: string]: string } = {
  overview_tab_changed: "Someone changed the roadmap since you opened it. Look it over and choose again.",
  overview_no_proposal: "There is no proposed roadmap any more.",
  overview_proposal_changed: "A newer proposal replaced the one you opened. Look it over and choose again.",
};

let shown: { readonly project: string; readonly roadmap: Roadmap } | null = null;
let reviewing = false;
let note = "";

const OWN_TITLE = /^\s*#[ \t]+(?:project[ \t]+)?roadmap[ \t]*(?:\r?\n|$)/iu;

const body = (bytes: Uint8Array): Tree => el({ kind: "markdown", text: prose(fromUtf8(bytes)) });

/** The saved roadmap under this card's own Roadmap title, without a first line that says the
 * same again. Input: the file's bytes. Output: the markdown. */
const saved = (bytes: Uint8Array): Tree => {
  const whole = prose(fromUtf8(bytes));
  const rest = whole.replace(OWN_TITLE, "");
  return el({ kind: "markdown", text: rest.trim() === "" ? whole : rest });
};

function proposed(read: Roadmap, proposal: Uint8Array): Tree {
  if (!reviewing) return row(text("A refresh proposes a new roadmap."), button("Review roadmap", "roadmap:review"));
  return stack(
    heading("Proposed roadmap"),
    ...(read.edited
      ? [el({ kind: "notice", text: "You edited the roadmap. Accept replaces your text with the proposal; Reject keeps yours.", tone: "warning" })]
      : []),
    text("The roadmap now", "muted"),
    read.text.length > 0 ? body(read.text) : text("Not written yet.", "muted"),
    text("Proposed", "muted"),
    body(proposal),
    row(button("Accept", "roadmap:accept"), button("Reject", "roadmap:reject"), button("Close", "roadmap:close")),
  );
}

/** The roadmap of one project: its text, or the waiting proposal and its review with Accept
 * and Reject. Inputs: the bound host and the project id. Output: the section and whether a
 * proposal waits. */
export async function roadmapSection(host: Host, project: string): Promise<{ readonly tree: Tree; readonly waiting: boolean }> {
  if (shown !== null && shown.project !== project) {
    reviewing = false;
    note = "";
  }
  const read = await roadmap(host, project);
  if (!read.ok) {
    shown = null;
    const failed = el({ kind: "load_error", text: `Couldn't load the roadmap. (${clean(codeOf(read.refusal))})` });
    return { tree: el({ kind: "card" }, heading("Roadmap"), failed, button("Try again", "retry")), waiting: false };
  }
  shown = { project, roadmap: read.value };
  const { proposal } = read.value;
  if (proposal === null) reviewing = false;
  const written = read.value.text.length > 0 ? saved(read.value.text) : text("Not written yet.", "muted");
  return {
    tree: el({ kind: "card" },
      heading("Roadmap"),
      ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
      ...(proposal === null ? [written] : reviewing ? [proposed(read.value, proposal)] : [proposed(read.value, proposal), written]),
    ),
    waiting: proposal !== null,
  };
}

async function settle(result: Promise<Result<unknown>>): Promise<void> {
  const done = await result;
  if (done.ok) {
    reviewing = false;
    return;
  }
  const code = codeOf(done.refusal);
  note = FAILURES[code] ?? `That didn't work (${clean(code)}). Try again.`;
}

/** Opens or closes the review, or accepts or rejects the proposal the page last drew, so a
 * roadmap or proposal changed since is refused. Inputs: the bound host and the action id.
 * Output: none. */
export async function roadmapAct(host: Host, id: string): Promise<void> {
  note = "";
  if (id === "roadmap:review") reviewing = true;
  if (id === "roadmap:close") reviewing = false;
  if (shown === null || shown.roadmap.proposal === null) return;
  const { project, roadmap: held } = shown;
  if (id === "roadmap:accept") await settle(roadmapAccept(host, project, held.version, held.proposal_version));
  if (id === "roadmap:reject") await settle(roadmapReject(host, project));
}
