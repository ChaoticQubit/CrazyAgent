import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { unkept } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { button, clean, el, heading, row, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

/** The files of one set that a refused discard could not set aside. */
export type Unkept = { readonly id: string; readonly files: readonly string[] };

export const NOTHING: Unkept = { id: "", files: [] };

/** Reads what the last discard of a set could not set aside. Inputs: the host and the set.
 * Output: the files, none when the host names none. */
export async function lost(host: Host, id: string): Promise<Unkept> {
  const read = await unkept(host, id);
  return read.ok && read.value.files.length > 0 ? { id, files: read.value.files } : NOTHING;
}

/** The files a discard would lose and the press that goes on without them. Input: the files.
 * Output: the card. */
export function without({ id, files }: Unkept): Tree {
  return el(
    { kind: "card", action: null },
    heading("Files that cannot be kept"),
    text("These files could not be set aside. If you go on, they are deleted for good. Everything else can be restored."),
    ...files.map((file) => text(clean(file), "muted")),
    row(button("Discard without these files", `without:${id}`)),
  );
}
