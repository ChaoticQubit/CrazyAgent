import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { profile } from "../../../../crates/sdk/ts/src/generated/settings.ts";
import type { AnswerDetail, Initiative } from "../../../../crates/sdk/ts/src/generated/settings.ts";
import { hideGuide, saveProfile } from "../../../../crates/sdk/ts/src/generated/app_settings.ts";
import { button, el, heading, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { failed, noted, top, unread } from "./common.ts";
import type { Note } from "./common.ts";

const DETAILS: readonly (readonly [AnswerDetail, string])[] = [["terse", "Short"], ["detailed", "Detailed"]];
const INITIATIVES: readonly (readonly [Initiative, string])[] = [["ask_first", "Ask first"], ["act_first", "Act first"]];
const FIELDS = ["name", "role", "bio", "stack", "detail", "initiative"] as const;
const REFUSALS = {
  owner_profile_name: "Enter your name on one line, up to 100 bytes, with no hidden characters.",
  owner_profile_role: "Keep your role on one line, up to 100 bytes, with no hidden characters.",
  owner_profile_bio: "Keep your bio to 1000 bytes, with no tabs, special or hidden characters.",
  owner_profile_stack: "List up to 12 technologies, each up to 40 bytes, with no hidden characters.",
};

type Draft = Readonly<Record<(typeof FIELDS)[number], string>>;

let draft: Draft | null = null;
let note: Note = null;
let guideNote: Note = null;

const field = (id: string, label: string, value: string, multiline = false): Tree =>
  el({ kind: "field", id, label, value, multiline });

const choice = (id: string, label: string, choices: readonly (readonly [string, string])[], picked: string): Tree =>
  el({ kind: "segmented", id, label,
    choices: choices.map(([value, words]) => ({ value, label: words })),
    selected: Math.max(0, choices.findIndex(([value]) => value === picked)) });

const card = (title: string, ...kids: readonly Tree[]): Tree =>
  el({ kind: "card", action: null }, stack(heading(title), ...kids));

/** What the fields show: the text a refused save kept, else the stored profile. */
async function shown(host: Host): Promise<Draft | null> {
  if (draft !== null) return draft;
  const read = await profile(host);
  if (!read.ok) return null;
  const { preferred_stack, ...stored } = read.value;
  return { ...stored, stack: preferred_stack.join(", ") };
}

/** The profile's fields with what the last save said, and the button that saves them.
 * Inputs: the bound host and the button's words. Output: the parts, or null when the profile
 * can't be read. */
export async function form(host: Host, submit: string): Promise<readonly Tree[] | null> {
  const now = await shown(host);
  if (now === null) return null;
  return [
    card("You",
      field("name", "Name", now.name),
      field("role", "Role", now.role),
      field("bio", "Short bio", now.bio, true),
      field("stack", "Preferred stack", now.stack),
      text("Separate technologies with commas.", "muted")),
    card("How you like to work",
      choice("detail", "Replies", DETAILS, now.detail),
      choice("initiative", "Before acting", INITIATIVES, now.initiative)),
    text("Agents don't read this. Keep passwords and keys out of it.", "muted"),
    ...noted(note),
    button(submit, "profile:save", FIELDS, { look: "primary" }),
  ];
}

/** The Profile page. Input: the bound host. Output: the page. */
export async function draw(host: Host): Promise<Tree> {
  const title = top("Profile", "About you. Kept on this computer.");
  const parts = await form(host, "Save changes");
  if (parts === null) return stack(title, unread("Couldn't load your profile."));
  return stack(
    title,
    ...parts,
    card("Learn CrazyAgent",
      text("Bring back the guide on Home.", "muted"),
      ...noted(guideNote),
      button("Show the learning guide again", "profile:guide")),
  );
}

/** Saves the typed profile; a refused save keeps what was typed. Inputs: the bound host and
 * the typed values. Output: none. */
export async function save(host: Host, inputs: Readonly<Record<string, string>>): Promise<void> {
  const detail = DETAILS.find(([value]) => value === inputs.detail)?.[0];
  const initiative = INITIATIVES.find(([value]) => value === inputs.initiative)?.[0];
  if (detail === undefined || initiative === undefined) return;
  const { name = "", role = "", bio = "", stack: typed = "" } = inputs;
  const items = typed.split(",").map((item) => item.trim()).filter((item) => item !== "");
  const saved = await saveProfile(host, {
    name: name.trim(), role: role.trim(), bio: bio.trim(),
    preferred_stack: [...new Set(items)], detail, initiative,
  });
  draft = saved.ok ? null : { name, role, bio, stack: typed, detail, initiative };
  note = saved.ok
    ? { tone: "success", text: "Profile saved." }
    : failed("Couldn't save your profile.", saved.refusal, REFUSALS);
}

/** Shows the learning guide on Home again. Input: the bound host. Output: none. */
export async function showGuide(host: Host): Promise<void> {
  const saved = await hideGuide(host, false);
  guideNote = saved.ok
    ? { tone: "success", text: "The guide is back on Home." }
    : failed("Couldn't show the guide.", saved.refusal, {});
}

/** Drops what was typed and what the last act said. */
export function forget(): void {
  draft = null;
  note = null;
  guideNote = null;
}
