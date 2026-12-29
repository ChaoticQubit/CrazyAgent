import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { queued } from "../../../../crates/sdk/ts/src/generated/installer.ts";
import { run, status } from "../../../../crates/sdk/ts/src/generated/setup.ts";
import type { Tool } from "../../../../crates/sdk/ts/src/generated/setup.ts";
import { actionable, button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { job, jobLines, marker, refusalWords } from "./jobs.ts";

const NAMES: ReadonlyMap<string, string> = new Map([["uv", "uv"], ["node", "Node.js"], ["graphify", "graphify"], ["headroom", "headroom"], ["git", "git"]]);
const STATUS_ONLY = "git";

export const toolName = (id: string): string => NAMES.get(id) ?? clean(id);

async function card(host: Host, one: Tool, waiting: readonly string[] | null): Promise<Tree> {
  const found = one.id === STATUS_ONLY ? null : await job(host, one.id, waiting ?? []);
  const present = one.path !== null;
  const offer = !present && one.installable && one.id !== STATUS_ONLY && waiting !== null && found?.state === "idle";
  return el(
    { kind: "card", action: null },
    row(heading(toolName(one.id)), el({
      kind: "status_chip", text: present ? "Installed" : "Not installed", tone: present ? "success" : "muted",
    })),
    ...(present
      ? [
        text(one.version === null ? "Version unknown." : clean(`Version ${one.version}.`)),
        text(clean(`Found at ${one.path}`), "muted"),
      ]
      : []),
    ...(!present && one.id === STATUS_ONLY ? [text("Install git yourself.", "muted")] : []),
    ...(found === null ? [] : jobLines(found)),
    ...(offer ? [button(`Install ${toolName(one.id)}`, `tool:${one.id}`)] : []),
  );
}

export async function toolSection(host: Host): Promise<Tree> {
  const read = await status(host);
  if (!read.ok) return stack(heading("Tools"), text("Couldn't check tools.", "danger"));
  const waiting = await queued(host);
  const cards: Tree[] = [];
  for (const one of read.value.filter((tool) => actionable(tool.id))) {
    cards.push(await card(host, one, waiting.ok ? waiting.value : null));
  }
  return stack(heading("Tools"), ...cards);
}

/** Queues one tool's install. Inputs: the bound host and the tool id. Output: what to tell,
 * or "". */
export async function installTool(host: Host, id: string): Promise<string> {
  const keep = await marker(host, [id]);
  const done = await run(host, id);
  if (!done.ok) return refusalWords(done.refusal);
  keep();
  return "";
}
