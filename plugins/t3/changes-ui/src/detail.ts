import type { Host, Refusal } from "../../../../crates/sdk/ts/src/core.ts";
import { changes } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import type { Agent, ChangeList } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { actionable, button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { failed } from "../../agents-ui/src/words.ts";
import { reading, review, wait } from "./diff.ts";
import type { Section, Shown } from "./diff.ts";
import { chip } from "./list.ts";

const STATUS: { readonly [status: string]: string } = {
  added: "Added", deleted: "Deleted", modified: "Modified", renamed: "Renamed", copied: "Copied",
};

/** The pages of one change set's files: where this page starts, where the earlier ones did
 * and the page read there. */
export type Paging = { after: number; earlier: number[]; read: ChangeList | null };

/** The page of files the owner is at. Inputs: the page and why it was not read. Output: the
 * tree. */
function files(paging: Paging, refusal: Refusal | null): Tree {
  if (paging.read === null) return refusal === null || reading(refusal) ? wait() : failed("the changed files", refusal);
  const { files: found, total, cut } = paging.read;
  const end = paging.after + found.length;
  const next = end < total && found.length > 0 ? end : null;
  const pager: Tree[] = [];
  if (paging.earlier.length > 0) pager.push(button("Previous page", "previous"));
  if (next !== null) pager.push(button("Next page", `next:${next}`));
  const list = total === 0
    ? [text("No files changed yet.", "muted")]
    : [el(
      { kind: "table", columns: [{ label: "Change" }, { label: "File" }], rows: found.map((file) => ({
        cells: [STATUS[file.status] ?? clean(file.status), clean(file.path)],
        action: file.part == null ? null : { id: `file:${file.part}` },
      })) },
    ), text(`${total} changed ${total === 1 ? "file" : "files"}`, "muted")];
  return stack(
    heading("Changed files"),
    ...list,
    ...(cut ? [text("Part of these changes is not listed: there is more than CrazyAgent reads at once.", "muted")] : []),
    ...(pager.length > 0 ? [row(...pager)] : []),
  );
}

/** Reads what is not yet read of the diff and of the page of files. A page read before the
 * lines were names no part a file's lines start at, so it is read again after them, unless
 * the files changed since. Inputs: the host, the agent's id, the page and what is shown.
 * Output: the diff's section and why the files were not read, if they were not. */
async function look(
  host: Host, id: string, paging: Paging, shown: Shown, from: string | null,
): Promise<{ readonly diff: Section; readonly refusal: Refusal | null }> {
  let refusal: Refusal | null = null;
  const list = async (): Promise<void> => {
    const read = await changes(host, id, paging.after);
    if (read.ok) paging.read = read.value;
    else refusal = read.refusal;
  };
  const first = shown.read === null;
  const [diff] = await Promise.all([review(host, shown, from), paging.read === null ? list() : null]);
  const unnamed = paging.read !== null && paging.read.total > 0 && paging.read.files.every((file) => file.part == null);
  if (first && shown.read !== null && !diff.unshown && unnamed) await list();
  return { diff, refusal };
}

function choices(agent: Agent, shown: Shown, listed: boolean, { acceptable, unshown, reading: late }: Section): Tree[] {
  const id = agent.id;
  const newer: Tree[] = shown.newer
    ? [el({ kind: "status_chip", text: "Newer changes are waiting", tone: "warning" }), button("Show new changes", "show")]
    : [];
  if (!actionable(id)) return newer;
  if (agent.state === "accepted") return [...newer, button("Undo accept", `undo:${id}`)];
  if (agent.state === "discarded") return [...newer, button("Restore", `restore:${id}`)];
  const update = agent.state === "running" || (late && shown.read === null) || shown.unread ? [] : [button("Update from your branch", `update:${id}`)];
  const take = acceptable ? [button(unshown ? "Accept without the full diff" : "Accept", `accept:${id}`)] : [];
  const readable = shown.read !== null || (shown.unread && !listed && agent.state !== "running");
  const drop = shown.newer || !readable ? [] : [button("Discard", `discard:${id}`)];
  return [...newer, ...take, ...update, ...drop];
}

/** One change set: whose it is, its files and what the owner may do with it. Inputs: the
 * host, the agent, the page of files, what is shown of the diff, what the owner is asked
 * first, if anything, and whether the desktop app draws it. Output: the tree and whether the
 * host still reads the change. */
export async function detail(
  host: Host, agent: Agent, paging: Paging, shown: Shown, asked: readonly Tree[], desktop: boolean,
): Promise<{ tree: Tree; reading: boolean }> {
  const kept = agent.state !== "accepted" && agent.state !== "discarded";
  const from = desktop && kept && actionable(agent.id) ? agent.id : null;
  const { diff, refusal } = await look(host, agent.id, paging, shown, from);
  const late = diff.reading || (refusal !== null && reading(refusal));
  const table = diff.unshown ? [] : [files(paging, refusal)];
  const tree = el(
    { kind: "card", action: null },
    heading(`Changes from ${clean(agent.task)}`),
    row(chip(agent.state), text(`${clean(agent.branch)} into ${clean(agent.target)}`, "muted")),
    ...(agent.state === "running" ? [text("Accepting or discarding stops the agent first.", "muted")] : []),
    row(...choices(agent, shown, paging.read !== null, diff)),
    ...asked,
    ...table,
    ...(paging.read === null && diff.reading && !diff.unshown ? [] : [diff.tree]),
  );
  return { tree, reading: late };
}
