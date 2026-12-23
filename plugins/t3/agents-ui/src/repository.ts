import type { Repository } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { actionable, button, clean, el, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { words } from "./words.ts";

/** What a folder agents can't work on yet offers instead of the start form: why, what a first
 * commit would hold and keep out, and the button that asks for it. Inputs: the project id and
 * what the host found. Output: the section. */
export function offer(project: string, found: Repository): Tree {
  const why = found.state === "no_commit" ? "agents_project_no_commit" : "agents_project_not_a_repo";
  const files = found.files === 1 ? "1 file" : `${found.files} files`;
  return stack(
    el({ kind: "notice", text: words({ kind: "rejected", code: why }), tone: "warning" }),
    text(`A first commit would hold ${files}.`),
    ...found.commit.map((line) => text(clean(line), "muted")),
    ...(found.left_out.length === 0 ? [] : [text("Kept out of the commit")]),
    ...found.left_out.map((line) => text(clean(line), "muted")),
    ...(actionable(project) ? [button("Make first commit", "first-commit")] : []),
  );
}
