import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { notify } from "../../../../crates/sdk/ts/src/generated/settings.ts";
import { saveNotify } from "../../../../crates/sdk/ts/src/generated/app_settings.ts";
import { el, list, listRow, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { noted, top, unread } from "./common.ts";
import type { Note } from "./common.ts";

const CHOICES = [
  { value: "on", label: "On" },
  { value: "off", label: "Off" },
];

let note: Note = null;

const choice = (id: string, label: string, on: boolean): Tree =>
  el({
    kind: "segmented", id, label, choices: CHOICES, selected: on ? 0 : 1,
    change: { id: `notify:save:${id}`, inputs: ["questions", "finished"] },
  });

/** The Notifications page. Input: the bound host. Output: the page. */
export async function draw(host: Host): Promise<Tree> {
  const title = top("Notifications", "System notifications the app sends while its window is in the background.");
  const read = await notify(host);
  if (!read.ok) return stack(title, unread("Couldn't load the notification settings."));
  return stack(
    title,
    list(
      listRow(null, choice("questions", "A question is waiting", read.value.questions)),
      listRow(null, choice("finished", "An agent finished", read.value.finished)),
    ),
    text("A notification names the project and nothing else.", "muted"),
    ...noted(note),
  );
}

/** Saves the two choices. Inputs: the bound host and the picked values. Output: none. */
export async function save(host: Host, inputs: Readonly<Record<string, string>>): Promise<void> {
  const { questions, finished } = inputs;
  if ((questions !== "on" && questions !== "off") || (finished !== "on" && finished !== "off")) return;
  const saved = await saveNotify(host, { questions: questions === "on", finished: finished === "on" });
  note = saved.ok
    ? { tone: "success", text: "Notification settings saved." }
    : { tone: "danger", text: "Couldn't save the notification settings because CrazyAgent couldn't write them." };
}

/** Drops what the last act said. */
export function forget(): void {
  note = null;
}
