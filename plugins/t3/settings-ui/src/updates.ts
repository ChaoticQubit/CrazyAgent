import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { checkUpdate, setChannel } from "../../../../crates/sdk/ts/src/generated/app_settings.ts";
import type { FoundUpdate } from "../../../../crates/sdk/ts/src/generated/app_settings.ts";
import { settings as readUpdates } from "../../../../crates/sdk/ts/src/generated/update.ts";
import type { UpdateChannel } from "../../../../crates/sdk/ts/src/generated/update.ts";
import { button, clean, el, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { failed, noted, top, unread } from "./common.ts";
import type { Note } from "./common.ts";

const CHANNELS: readonly (readonly [UpdateChannel, string])[] = [["stable", "Stable"], ["dev", "Dev"]];
const SENTENCES: Readonly<Record<string, string>> = {
  update_check_failed: "Couldn't reach the update server. Check your connection and try again.",
  update_stable_not_published: "No stable release is published yet.",
  update_dev_not_published: "No dev release is published yet.",
  update_channel_invalid: "The saved update channel isn't valid. Choose Stable or Dev again.",
  update_io: "CrazyAgent couldn't save the update setting. Check that its data folder can be written.",
  busy: "Another update step is still running. Wait for it to finish.",
};

let checked: { readonly found: FoundUpdate | null } | null = null;
let note: Note = null;

function found(): Tree[] {
  if (checked === null) return [button("Check now", "updates:check")];
  if (checked.found === null) return [text("CrazyAgent is up to date."), button("Check now", "updates:check")];
  const { version, current_version, notes } = checked.found;
  return [
    text(clean(`CrazyAgent ${version} is available. You have ${current_version}.`)),
    ...(notes === null ? [] : [text(clean(notes), "muted")]),
    button("Check again", "updates:check"),
  ];
}

/** The Updates page: the version, the channel and the last check this session made. It shows a
 * newer version and installs nothing. Input: the bound host. Output: the page. */
export async function draw(host: Host): Promise<Tree> {
  const title = top("Updates", "Which CrazyAgent you run and how it gets new versions.");
  const read = await readUpdates(host);
  if (!read.ok) return stack(title, unread("Couldn't load the update settings."));
  const { current_version, channel } = read.value;
  return stack(
    title,
    text(clean(`CrazyAgent ${current_version}`)),
    el({ kind: "segmented", id: "channel", label: "Update channel",
      choices: CHANNELS.map(([value, label]) => ({ value, label })),
      selected: channel === "dev" ? 1 : 0 }),
    text("Stable gets tested releases. Dev gets every change as soon as it's merged.", "muted"),
    button("Change channel", "updates:channel", ["channel"]),
    ...found(),
    ...noted(note),
  );
}

/** Asks for a newer version and keeps the answer for the next draw. Input: the bound host.
 * Output: none. */
export async function check(host: Host): Promise<void> {
  note = null;
  const answer = await checkUpdate(host);
  checked = answer.ok ? { found: answer.value } : null;
  if (!answer.ok) note = failed("Couldn't check for updates.", answer.refusal, SENTENCES);
}

/** Changes the channel to the picked one; the owner confirms it. The channel already followed,
 * or a value that is no channel, does nothing. Inputs: the bound host and the values. Output:
 * none. */
export async function change(host: Host, inputs: Readonly<Record<string, string>>): Promise<void> {
  const channel = CHANNELS.find(([value]) => value === inputs.channel)?.[0];
  const read = await readUpdates(host);
  if (channel === undefined || !read.ok || read.value.channel === channel) return;
  const saved = await setChannel(host, channel);
  if (saved.ok) checked = null;
  note = saved.ok
    ? { tone: "success", text: "Update channel changed." }
    : failed("Couldn't change the update channel.", saved.refusal, SENTENCES);
}

/** Drops what the last act said. */
export function forget(): void {
  note = null;
}
