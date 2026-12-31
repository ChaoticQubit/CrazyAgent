import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { unkept } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { button, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { visible } from "./visible.ts";

/** What a refused discard of one set does not keep, in lines that leave nothing out: those that
 * stand for more than one file come first. */
export type Unkept = { readonly id: string; readonly files: readonly string[] };

export const NOTHING: Unkept = { id: "", files: [] };

/** Reads what the last discard of a set could not set aside. Inputs: the host and the set.
 * Output: the files, none when the host names none. */
export async function lost(host: Host, id: string): Promise<Unkept> {
  const read = await unkept(host, id);
  return read.ok && read.value.files.length > 0 ? { id, files: read.value.files } : NOTHING;
}

/** Why a copy that Git cannot read is not shown. Input: the lines of what a discard of it is
 * known not to keep. Output: the notice. */
export function blocked(files: readonly string[]): Tree {
  return stack(
    el({ kind: "notice", text: "Git can't read every file in the agent's copy, so its changes can't be shown or accepted.", tone: "danger" }),
    ...(files.length > 0 ? [text("If you discard the copy, this can't be kept:"), ...files.map((file) => text(visible(file), "muted"))] : []),
    text("Once the agent is stopped, you can discard the copy. You see everything that can't be kept before it is deleted.", "muted"),
  );
}

/** What a discard would lose, every line whole, and the press that goes on without it. Input:
 * the lines. Output: the card. */
export function without({ id, files }: Unkept): Tree {
  return el(
    { kind: "card", action: null },
    heading("Files that cannot be kept"),
    text("If you go on, everything listed here is deleted for good. Everything else can be restored, except ignored folders that tools make again, such as node_modules, target, dist and build."),
    ...files.map((file) => text(visible(file), "muted")),
    row(button("Discard without these files", `without:${id}`)),
  );
}
