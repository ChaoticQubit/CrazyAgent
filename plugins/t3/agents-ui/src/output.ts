import type { Host, Wire } from "../../../../crates/sdk/ts/src/core.ts";
import { given } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { el, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { printed, utf8 } from "./printed.ts";

const ENTRIES_MAX = 40;
const ENTRY_CHARS_MAX = 2_000;
const LINE_CHARS_MAX = 262_144;
const READS_PER_DRAW = 16;

export type Entry = { readonly author: "Agent" | "Tool" | "Result" | "Output"; readonly body: string };
export type Transcript = {
  next: bigint; rest: string; entries: Entry[]; cut: boolean; ended: boolean;
  partial: readonly number[];
};

export function transcript(): Transcript {
  return { next: 0n, rest: "", entries: [], cut: false, ended: false, partial: [] };
}

const record = (value: Wire | undefined): { readonly [key: string]: Wire } | null =>
  value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as { readonly [key: string]: Wire } : null;

/** The entries one line of a harness's stream-json output shows; a line that is not such a
 * record is shown as it is, and records the owner has no use for show nothing. Input: the
 * line. Output: the entries. */
export function entries(line: string): Entry[] {
  let parsed: Wire;
  try {
    parsed = JSON.parse(line) as Wire;
  } catch {
    return [{ author: "Output", body: line }];
  }
  const top = record(parsed);
  if (top === null) return [{ author: "Output", body: line }];
  if (top["type"] === "result") {
    const result = top["result"];
    return [{ author: "Result", body: typeof result === "string" ? result : "The turn ended." }];
  }
  if (top["type"] !== "assistant") return [];
  const content = record(top["message"])?.["content"];
  if (!Array.isArray(content)) return [];
  return content.flatMap((part): Entry[] => {
    const block = record(part);
    const body = block?.["text"];
    const tool = block?.["name"];
    if (block?.["type"] === "text" && typeof body === "string") return [{ author: "Agent", body }];
    if (block?.["type"] === "tool_use" && typeof tool === "string") return [{ author: "Tool", body: `Used ${tool}` }];
    return [];
  });
}

/** Adds what the agent printed since the last read, keeping the last entries. Inputs: the
 * transcript, the new text and whether the provider dropped earlier bytes. */
function take(held: Transcript, chunk: string, dropped: boolean): void {
  if (dropped) {
    held.cut = true;
    held.rest = "";
  }
  const lines = `${held.rest}${chunk}`.split("\n");
  held.rest = (lines.pop() ?? "").slice(-LINE_CHARS_MAX);
  for (const line of lines) {
    if (line.trim() !== "") held.entries.push(...entries(line));
  }
  if (held.entries.length > ENTRIES_MAX) {
    held.cut = true;
    held.entries.splice(0, held.entries.length - ENTRIES_MAX);
  }
}

/** Reads what a running agent printed. A refused read leaves the transcript as it was.
 * Inputs: the host, the agent id and its transcript. */
export async function follow(host: Host, id: string, held: Transcript): Promise<void> {
  for (let reads = 0; reads < READS_PER_DRAW; reads += 1) {
    const read = await printed(host, id, held.next);
    if (!read.ok) return;
    const { bytes, next, ended, dropped } = read.value;
    const { text: said, rest } = utf8(dropped > 0n ? bytes : [...held.partial, ...bytes]);
    held.partial = rest;
    take(held, said, dropped > 0n);
    held.ended = ended;
    const moved = next > held.next;
    held.next = next;
    if (!moved) return;
  }
}

const UNDRAWABLE = /(?!\n)[\p{Cc}\p{Cf}\p{Cs}]/gu;

const drawn = (value: string): string => {
  const plain = value.replace(UNDRAWABLE, " ");
  const points = [...plain];
  return points.length > ENTRY_CHARS_MAX ? `${points.slice(0, ENTRY_CHARS_MAX - 1).join("")}…` : plain;
};

/** The transcript as the owner reads it. Input: the transcript, or none yet. Output: the tree. */
export function shown(held: Transcript | undefined): Tree {
  if (held === undefined || held.entries.length === 0) return text("No output yet.", "muted");
  return stack(
    ...(held.cut ? [text("Earlier output is not shown.", "muted")] : []),
    ...held.entries.map((entry) => el({
      kind: "message", author: entry.author, tone: entry.author === "Tool" ? "muted" : "normal", text: drawn(entry.body),
    })),
  );
}

/** What the agent was asked to do and what it was given at its start and with later messages,
 * as the host kept it. Inputs: the host, the agent id and its task. Output: the text, or why
 * there is none. */
export async function instructions(host: Host, id: string, task: string): Promise<Tree> {
  const asked = el({ kind: "message", author: "Task", tone: "normal", text: drawn(task.slice(0, 2 * ENTRY_CHARS_MAX)) });
  const read = await given(host, id);
  if (!read.ok) return stack(asked, text("The instructions could not be read.", "warning"));
  const { chunks, more } = read.value;
  if (chunks.length === 0) return stack(asked, text("No instructions were recorded for this agent.", "muted"));
  return stack(
    asked,
    ...chunks.map((chunk) => el({ kind: "message", author: "Instructions", tone: "muted", text: chunk.replace(UNDRAWABLE, " ") })),
    ...(more ? [text("The rest is not shown.", "muted")] : []),
  );
}
