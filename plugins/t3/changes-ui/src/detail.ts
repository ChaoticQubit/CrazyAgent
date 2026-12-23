import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { changes } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import type { Agent } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { actionable, button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { failed } from "../../agents-ui/src/words.ts";
import { review } from "./diff.ts";
import type { Shown } from "./diff.ts";
import { chip } from "./list.ts";

const STATUS: { readonly [status: string]: string } = {
  added: "Added", deleted: "Deleted", modified: "Modified", renamed: "Renamed", copied: "Copied",
};

/** The pages of one change set's files: where this page starts and where the earlier ones did. */
export type Paging = { after: number; earlier: number[] };

async function files(host: Host, id: string, paging: Paging): Promise<{ tree: Tree; next: number | null }> {
  const read = await changes(host, id, paging.after);
  if (!read.ok) return { tree: failed("the changed files", read.refusal), next: null };
  const { files: found, total, cut } = read.value;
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

function choices(agent: Agent, acceptable: boolean): Tree[] {
  const id = agent.id;
  if (!actionable(id)) return [];
  if (agent.state === "accepted") return [button("Undo accept", `undo:${id}`)];
  if (agent.state === "discarded") return [button("Restore", `restore:${id}`)];
  const update = agent.state === "running" ? [] : [button("Update from your branch", `update:${id}`)];
  const take = acceptable ? [button("Accept", `accept:${id}`)] : [];
  return [...take, ...update, button("Discard", `discard:${id}`)];
}

/** One change set: whose it is, its files and what the owner may do with it. Inputs: the host,
 * the agent, the page of files, what was shown of the diff and the form that commits the
 * owner's files, when it is needed. Output: the tree. */
export async function detail(
  host: Host, agent: Agent, paging: Paging, shown: Shown, commit: readonly Tree[],
): Promise<Tree> {
  const { tree } = await files(host, agent.id, paging);
  const diff = await review(host, shown);
  return el(
    { kind: "card", action: null },
    heading(`Changes from ${clean(agent.task)}`),
    row(chip(agent.state), text(`${clean(agent.branch)} into ${clean(agent.target)}`, "muted")),
    ...(agent.state === "running" ? [text("Accepting or discarding stops the agent first.", "muted")] : []),
    row(...choices(agent, diff.acceptable)),
    ...commit,
    tree,
    diff.tree,
  );
}
