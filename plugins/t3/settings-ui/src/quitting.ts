import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { saveQuit } from "../../../../crates/sdk/ts/src/generated/app_settings.ts";
import { quit } from "../../../../crates/sdk/ts/src/generated/settings.ts";
import type { LeftRunning, OnQuit } from "../../../../crates/sdk/ts/src/generated/settings.ts";
import { button, el, list, listRow, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { failed, noted, top, unread } from "./common.ts";
import type { Note } from "./common.ts";

const HOURS_MIN = 1;
const HOURS_MAX = 168;
const HOURS_REFUSED = `Enter a whole number of hours from ${HOURS_MIN} to ${HOURS_MAX}.`;
const ON_QUIT: readonly (readonly [OnQuit, string, string])[] = [
  ["keep_running", "Keep team agents running",
    "They go on with their work, and CrazyAgent takes them over when it opens again. An agent under network None is frozen instead, until CrazyAgent opens again."],
  ["stop", "Stop team agents", "Each agent stops as Stop would, and its task goes back to the queue."],
];
const LEFT_NOTE = "An agent still running when the time is up ends with its terminal. Opening CrazyAgent before then takes it over. The limit also covers agents left behind when CrazyAgent did not quit cleanly.";

let note: Note = null;

/** The typed hours as the kernel takes them. Input: the text. Output: 1 to 168, or null. */
function typedHours(typed: string): number | null {
  const digits = typed.trim();
  const hours = /^\d{1,3}$/u.test(digits) ? Number(digits) : Number.NaN;
  return hours >= HOURS_MIN && hours <= HOURS_MAX ? hours : null;
}

const after = (hours: number): string => `${hours} ${hours === 1 ? "hour" : "hours"} after CrazyAgent quits`;

/** The Quitting page. Input: the bound host. Output: the page. */
export async function draw(host: Host): Promise<Tree> {
  const title = top("Quitting", "What happens to team agents when CrazyAgent quits.");
  const read = await quit(host);
  if (!read.ok) return stack(title, unread("Couldn't load the quitting setting."));
  const { on_quit, left_running, hours } = read.value;
  return stack(
    title,
    list(listRow(null, el({ kind: "segmented", id: "on_quit", label: "When CrazyAgent quits",
      choices: ON_QUIT.map(([value, label]) => ({ value, label })),
      selected: Math.max(0, ON_QUIT.findIndex(([value]) => value === on_quit)) }),
    el({ kind: "kv", rows: ON_QUIT.map(([, key, value]) => ({ key, value, tone: "normal" as const })) })),
    listRow(null, el({ kind: "segmented", id: "left_running", label: "End agents left running",
      choices: [
        { value: "after_hours", label: after(hours) },
        { value: "never", label: "No limit, until CrazyAgent opens again" },
      ],
      selected: left_running === "never" ? 1 : 0 }),
    text(LEFT_NOTE, "muted")),
    listRow(null, el({ kind: "field", id: "hours", label: "Hours after CrazyAgent quits", value: String(hours), multiline: false }))),
    ...noted(note),
    button("Save changes", "quit:save", ["on_quit", "left_running", "hours"], { look: "primary" }),
  );
}

/** Saves the picked quit options; under No limit a bad hours entry keeps the stored hours.
 * Inputs: the bound host and the picked values. Output: none. */
export async function save(host: Host, inputs: Readonly<Record<string, string>>): Promise<void> {
  const onQuit = ON_QUIT.find(([value]) => value === inputs.on_quit)?.[0];
  const left: LeftRunning | undefined = (["after_hours", "never"] as const).find((value) => value === inputs.left_running);
  if (onQuit === undefined || left === undefined) return;
  let hours = typedHours(inputs.hours ?? "");
  if (hours === null && left === "never") {
    const read = await quit(host);
    hours = read.ok ? read.value.hours : null;
  }
  if (hours === null) {
    note = { tone: "danger", text: HOURS_REFUSED };
    return;
  }
  const saved = await saveQuit(host, { on_quit: onQuit, left_running: left, hours });
  note = saved.ok
    ? { tone: "success", text: "Quitting setting saved." }
    : failed("Couldn't save the quitting setting.", saved.refusal);
}

/** Drops what the last act said. */
export function forget(): void {
  note = null;
}
