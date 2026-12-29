import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { readme } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import { clean, el, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { codeOf, fromUtf8, prose } from "./common.ts";

const OWN = "This is the project's own file. Edit it in the project.";
const CUT = " Showing the first part of a long file.";
const NONE = "This project has no README file.";

/** The README tab of a project: its own file, read only, under its name. Inputs: the host and
 * the project id. Output: the panel and whether the read worked. */
export async function readmePanel(host: Host, id: string): Promise<{ readonly ok: boolean; readonly tree: Tree }> {
  const read = await readme(host, id);
  if (!read.ok) {
    const code = clean(codeOf(read.refusal));
    return { ok: false, tree: el({ kind: "load_error", text: `Couldn't load the README. (${code})` }) };
  }
  const file = read.value;
  if (file === null) return { ok: true, tree: text(NONE, "muted") };
  const about = `${clean(file.name)} ${OWN}${file.cut ? CUT : ""}`;
  const shown = el({ kind: "markdown", text: prose(fromUtf8(file.text)) });
  return { ok: true, tree: stack(text(about, "muted"), shown) };
}
