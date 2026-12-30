import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { changes } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import type { Agent, ChangeList } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { actionable, button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { failed } from "../../agents-ui/src/words.ts";
import { review } from "./diff.ts";
import type { Shown } from "./diff.ts";
import { chip } from "./list.ts";

const STATUS: { readonly [status: string]: string } = {
  added: "Added", deleted: "Deleted", modified: "Modified", renamed: "Renamed", copied: "Copied",
};

/** The pages of one change set's files: where this page starts, where the earlier ones did
 * and the page read there. */
export type Paging = { after: number; earlier: number[]; read: ChangeList | null };

async function files(host: Host, id: string, paging: Paging): Promise<{ tree: Tree; next: number | null }> {
  if (paging.read === null) {
    const first = await changes(host, id, paging.after);
    if (!first.ok) return { tree: failed("the changed files", first.refusal), next: null };
    paging.read = first.value;
  }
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
      })) },
    ), text(`${total} changed ${total === 1 ? "file" : "files"}`, "muted")];
  return {
    tree: stack(
      heading("Changed files"),
      ...list,
      ...(cut ? [text("Part of these changes is not listed: there is more than CrazyAgent reads at once.", "muted")] : []),
      ...(pager.length > 0 ? [row(...pager)] : []),
    ),
    next,
  };
}

function choices(agent: Agent, shown: Shown, acceptable: boolean, unshown: boolean): Tree[] {
  const id = agent.id;
  const newer: Tree[] = shown.newer
    ? [el({ kind: "status_chip", text: "Newer changes are waiting", tone: "warning" }), button("Show new changes", "show")]
    : [];
  if (!actionable(id)) return newer;
  if (agent.state === "accepted") return [...newer, button("Undo accept", `undo:${id}`)];
  if (agent.state === "discarded") return [...newer, button("Restore", `restore:${id}`)];
  const update = agent.state === "running" ? [] : [button("Update from your branch", `update:${id}`)];
  const take = acceptable ? [button(unshown ? "Accept without the full diff" : "Accept", `accept:${id}`)] : [];
  const drop = shown.newer || shown.read === null ? [] : [button("Discard", `discard:${id}`)];
  return [...newer, ...take, ...update, ...drop];
}

/** One change set: whose it is, its files and what the owner may do with it. Inputs: the
 * host, the agent, the page of files, what is shown of the diff, the form that commits the
 * owner's files, when it is needed, and whether the desktop app draws it. Output: the tree. */
export async function detail(
  host: Host, agent: Agent, paging: Paging, shown: Shown, commit: readonly Tree[], desktop: boolean,
): Promise<Tree> {
  const kept = agent.state !== "accepted" && agent.state !== "discarded";
  const diff = await review(host, shown, desktop && kept && actionable(agent.id) ? agent.id : null);
  const table = diff.unshown ? [] : [(await files(host, agent.id, paging)).tree];
  return el(
    { kind: "card", action: null },
    heading(`Changes from ${clean(agent.task)}`),
    row(chip(agent.state), text(`${clean(agent.branch)} into ${clean(agent.target)}`, "muted")),
    ...(agent.state === "running" ? [text("Accepting or discarding stops the agent first.", "muted")] : []),
    row(...choices(agent, shown, diff.acceptable, diff.unshown)),
    ...commit,
    ...table,
    diff.tree,
  );
}
