import type { Host, Result } from "../../../../crates/sdk/ts/src/core.ts";
import {
  accept, acceptUnshown, commitOwnerFiles, discard, discardWithout, list, restore, undo, update,
} from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import type { Agent } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { TICK } from "../../../../crates/sdk/ts/src/tick.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { button, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { failed, words } from "../../agents-ui/src/words.ts";
import { detail } from "./detail.ts";
import { INVALID, MOVED, dialog, fieldId, mayCommit, none, opened } from "./message.ts";
import type { Draft } from "./message.ts";
import { turn, unchanged, unseen, wait } from "./diff.ts";
import type { Shown } from "./diff.ts";
import type { Paging } from "./detail.ts";
import { changed, forget, sets } from "./list.ts";
import { NOTHING, lost, without } from "./unkept.ts";

const KINDS = ["agent_desk.AgentsChanged"];

const page = {
  project: "",
  note: "",
  problem: "",
  blocked: { id: "", message: "" },
  unkept: NOTHING,
  turn: 0,
  older: 0,
  agent: null as Agent | null,
  draft: none() as Draft,
  shown: unseen("") as Shown,
  paging: { after: 0, earlier: [], read: null } as Paging,
};

/** Takes a set, or reads the taken one again. */
function pick(id: string): void {
  if (id !== page.shown.id) {
    page.agent = null;
    page.draft.open = false;
  }
  page.paging = { after: 0, earlier: [], read: null };
  page.shown = unseen(id);
  page.unkept = NOTHING;
}

/** The form that commits the owner's uncommitted files and accepts after it. */
function commitForm(id: string): Tree[] {
  const field = `commit.turn${page.turn}`;
  return [
    text("Your uncommitted files are in the way of these changes. This commits every uncommitted file in your project folder that Git does not ignore, then accepts. Move a file Git ignores out of the folder yourself.", "muted"),
    el(
      { kind: "form", id: "commit", label: "Commit my files, then accept", submit: { id: `commit:${id}`, inputs: [field] } },
      el({ kind: "field", id: field, label: "Commit message for your files", value: "", multiline: false }),
    ),
  ];
}

async function changesPage(host: Host, project: string, desktop: boolean): Promise<{ tree: Tree; waiting: boolean }> {
  const all = await list(host, project, page.older);
  if (!all.ok && page.agent === null) return { tree: failed("changes", all.refusal), waiting: false };
  const agents = all.ok ? all.value.items.filter(({ state }) => state !== "starting" && state !== "refused") : [];
  const { listed, read, reading } = await changed(host, agents, page.shown.id);
  if (page.shown.id === "" && listed[0] !== undefined) {
    pick(listed[0].id);
    page.paging.read = read.get(listed[0].id) ?? null;
  }
  page.agent = agents.find((agent) => agent.id === page.shown.id) ?? page.agent;
  const shown = page.agent;
  const older = [
    ...(page.older > 0 ? [button("Newer agents", "newer")] : []),
    ...(all.ok && all.value.more ? [button("Older agents", "older")] : []),
  ];
  const aside = [
    ...(page.problem === "" ? [] : [el({ kind: "notice", text: page.problem, tone: "danger" })]),
    ...(page.note === "" ? [] : [el({ kind: "notice", text: page.note, tone: "success" })]),
    ...(all.ok ? [] : [failed("changes", all.refusal)]),
    ...(listed.length === 0 ? [] : [sets(listed, page.shown.id)]),
    ...(older.length > 0 ? [row(...older)] : []),
  ];
  const card = shown === null
    ? null
    : await detail(host, shown, page.paging, page.shown, [
      ...(page.blocked.id === shown.id ? commitForm(shown.id) : []),
      ...(page.unkept.id === shown.id ? [without(page.unkept)] : []),
    ], desktop);
  const nothing = reading ? [wait()] : [
    el({ kind: "empty", text: "No changes yet" }),
    text("When an agent edits files, its changes wait here for you to review and accept.", "muted"),
  ];
  const body = card === null
    ? [...aside, ...nothing]
    : [el(
      { kind: "split", direction: "row", ratio: 28, fill: true },
      stack(...aside),
      card.tree,
    )];
  const accepting = shown !== null && page.draft.open && page.draft.id === shown.id
    && shown.state !== "accepted" && shown.state !== "discarded";
  if (accepting) body.push(dialog(page.draft, page.shown.newer));
  const works = shown === null
    ? agents.some((agent) => agent.state === "running")
    : shown.state === "running" && !page.shown.newer;
  const waiting = works || reading || card?.reading === true;
  return { tree: stack(heading("Changes"), ...body), waiting };
}

/** Draws a project's changes: the sets with changed files beside the one being read. It is
 * drawn again when agents change and every few seconds while the shown agent works and nothing
 * newer is known, while nothing is shown and an agent works, or while the host still reads.
 * Inputs: the bound host and the render input. Output: the reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  if (input.target.kind !== "project") return reply(el({ kind: "load_error", text: "No project is open." }), KINDS);
  if (input.target.id !== page.project) {
    page.project = input.target.id;
    page.note = "";
    page.problem = "";
    page.blocked = { id: "", message: "" };
    page.older = 0;
    page.draft = none(page.draft.turn);
    pick("");
  }
  const { tree, waiting } = await changesPage(host, page.project, input.client === "desktop");
  return reply(tree, waiting ? [...KINDS, TICK] : KINDS);
}

/** Records how a write ended and shows its sentence. Inputs: the result and the note a pass
 * shows. Output: whether it passed. */
function settled(result: Result<unknown>, note: string): boolean {
  page.problem = result.ok ? "" : words(result.refusal);
  page.note = result.ok ? note : "";
  if (result.ok) forget();
  return result.ok;
}

/** Shows a set's newer changes and says why it was not discarded. Inputs: the set and the
 * sentence. */
function movedSince(id: string, why = "The agent's files changed since you read them, so nothing was discarded. These are the new changes."): void {
  page.note = "";
  page.problem = why;
  pick(id);
}

/** Discards only the changes on screen: the host refuses a set that is no longer them. Files
 * it cannot keep are named, and a second press goes on without those that were read. Changes
 * the host could not show are discarded as such, with no tree. Inputs:
 * the host, the set and the files that were read, none for the first press. */
async function discardChanges(host: Host, id: string, read: readonly string[] | null): Promise<void> {
  const tree = page.shown.id === id ? page.shown.read?.tree ?? "" : "";
  if (tree === "" && !(page.shown.id === id && page.shown.unread)) {
    page.problem = "Read the changes, then discard them.";
  } else if (!(await unchanged(host, page.shown)).same && page.shown.newer) {
    movedSince(id);
  } else {
    const discarded = read === null ? await discard(host, id, tree) : await discardWithout(host, id, tree, read);
    const code = !discarded.ok && "code" in discarded.refusal ? discarded.refusal.code : "";
    page.unkept = code === "agents_ignored_files_not_kept" ? await lost(host, id) : NOTHING;
    if (code === "agents_changes_moved") {
      movedSince(id);
    } else if (!discarded.ok && (code === "agents_changes_moved_after_stop" || code === "agents_copy_unread")) {
      movedSince(id, words(discarded.refusal));
    } else if (settled(discarded, read === null
      ? "Discarded. You can restore these changes."
      : "Discarded without the files that were listed. You can restore the rest.")) {
      pick(id);
    } else if (page.unkept.id === id) {
      page.problem = read === null
        ? "Nothing was discarded: some files cannot be kept."
        : "Nothing was discarded: the files that cannot be kept are other ones now.";
    }
  }
}

/** Runs a write on one set and reads it again when it passed. */
async function wrote(result: Result<unknown>, id: string, note: string): Promise<void> {
  if (settled(result, note) && page.shown.id === id) pick(id);
}

/** Says why the set was not accepted, in the dialog while it is open. */
function unaccepted(sentence: string): void {
  if (page.draft.open) page.draft.problem = sentence;
  else page.problem = sentence;
}

async function acceptChanges(host: Host, id: string, message: string): Promise<void> {
  const tree = page.shown.id === id ? page.shown.read?.tree ?? "" : "";
  if (tree === "") {
    unaccepted("Read the changes, then accept them.");
    return;
  }
  const land = page.shown.read?.cut === true ? acceptUnshown : accept;
  const accepted = await land(host, id, tree, message);
  const code = !accepted.ok && "code" in accepted.refusal ? accepted.refusal.code : "";
  if (code === "agents_changes_moved" || code === "agents_changes_moved_after_stop") page.shown.newer = true;
  const inTheWay = code === "agents_your_files_in_the_way";
  page.blocked = inTheWay ? { id, message } : { id: "", message: "" };
  if (inTheWay) page.draft.open = false;
  if (accepted.ok) {
    page.draft = none(page.draft.turn);
    settled(accepted, "");
    pick(id);
    page.note = `Accepted as commit ${accepted.value.commit.replace(/[^0-9a-f]/gu, "").slice(0, 8)}.`;
    return;
  }
  page.note = "";
  if (!accepted.ok && (code === "agents_index_left_old" || code === "agents_copy_unread")) {
    page.draft = none(page.draft.turn);
    page.problem = words(accepted.refusal);
    forget();
    pick(id);
    return;
  }
  page.problem = !accepted.ok && code === "agents_changes_moved_after_stop" ? words(accepted.refusal) : "";
  page.draft.why = page.problem;
  if (page.problem === "") {
    unaccepted(code === "agents_commit_message_invalid" ? INVALID : code === "agents_changes_moved" ? MOVED : words(accepted.refusal));
  }
}

/** Runs a press of the Accept dialog: keeps what was typed, then closes it, shows the newer
 * changes or accepts. */
async function answered(host: Host, verb: string, id: string, typed: string): Promise<void> {
  if (page.draft.id !== id) return;
  page.draft.typed = typed;
  page.draft.problem = "";
  if (verb !== "send") {
    page.draft.open = false;
    if (verb === "review") pick(id);
  } else if (page.shown.newer) {
    page.draft.problem = MOVED;
  } else if (!mayCommit(typed)) {
    page.draft.problem = INVALID;
  } else await acceptChanges(host, id, typed);
}

/** Runs one press: pick a set, turn its file pages or diff parts, show newer changes,
 * accept, undo, discard, discard without the files that cannot be kept, restore, update from
 * the branch, or commit the owner's files and
 * accept. The shell confirms a discard and a commit before they run. Inputs: the bound host
 * and the action. Output: none. */
export async function act(
  host: Host, action: { readonly id: string; readonly inputs?: { readonly [id: string]: string } },
): Promise<void> {
  const [verb = "", ...parts] = action.id.split(":");
  const id = parts.join(":");
  if (verb === "pick" || verb === "show") {
    pick(verb === "show" ? page.shown.id : id);
    page.note = "";
    page.problem = "";
  } else if (verb === "part" || verb === "file") {
    const refusal = await turn(host, page.shown, Number(id));
    page.problem = refusal === null ? "" : words(refusal);
  } else if (verb === "older" || verb === "newer") {
    page.older = Math.max(0, page.older + (verb === "older" ? 64 : -64));
    pick("");
  } else if (verb === "next") {
    page.paging = { after: Number(id), earlier: [...page.paging.earlier, page.paging.after], read: null };
  } else if (verb === "previous") {
    page.paging = { after: page.paging.earlier.at(-1) ?? 0, earlier: page.paging.earlier.slice(0, -1), read: null };
  } else if (verb === "accept") {
    if ((page.shown.id === id ? page.shown.read?.tree ?? "" : "") === "") {
      page.problem = "Read the changes, then accept them.";
    } else {
      page.draft = opened(page.draft, id, page.agent?.task ?? "");
      page.note = "";
      page.problem = "";
    }
  } else if (verb === "send" || verb === "keep" || verb === "review") {
    await answered(host, verb, id, action.inputs?.[fieldId(page.draft)] ?? page.draft.typed);
  }
  else if (verb === "discard") await discardChanges(host, id, null);
  else if (verb === "without" && page.unkept.id === id) await discardChanges(host, id, page.unkept.files);
  else if (verb === "restore") await wrote(await restore(host, id), id, "Restored. The changes are ready to review again.");
  else if (verb === "undo") await wrote(await undo(host, id), id, "Taken off your branch. The changes are kept.");
  else if (verb === "update") await wrote(await update(host, id), id, "Your branch is merged into the agent's copy.");
  else if (verb === "commit" && page.blocked.id === id) {
    const kept = page.blocked.message;
    const message = action.inputs?.[`commit.turn${page.turn}`] ?? "";
    if (message.trim() === "") {
      page.problem = "Write a commit message for your files.";
      return;
    }
    if (settled(await commitOwnerFiles(host, page.project, message), "")) {
      page.turn += 1;
      await acceptChanges(host, id, kept);
    }
  }
}
