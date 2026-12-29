import type { Host, Result } from "../../../../crates/sdk/ts/src/core.ts";
import { overview, saveRefresh, saveSetup, setup } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import type { ApplyWhen, RefreshSettings, RefreshWhen, SetupFields } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { button, clean, el, heading, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { accessAct, accessSection, forgetAccess } from "./access.ts";
import { forgetLanding, landingAct, landingSection } from "./landing.ts";
import { ELSEWHERE, UNWRITTEN, picks } from "../../../../crates/sdk/ts/src/picks.ts";
import { PLATFORMS, codeOf, prose } from "./common.ts";
import { poolSection, savePoolChoice } from "./pool.ts";
import { forgetRemove, removeAct, removeSection, removedPage } from "./remove.ts";

const WRITTEN: readonly { readonly value: RefreshWhen; readonly label: string }[] = [
  { value: "after_landing", label: "After each landed change set and Refresh" },
  { value: "refresh_only", label: "Refresh only" },
  { value: "off", label: "Off" },
];
const APPLIED: readonly { readonly value: ApplyWhen; readonly label: string }[] = [
  { value: "always_ask", label: "Always ask me" },
  { value: "when_unedited", label: "Apply when I have not edited the tab" },
];

const FAILURES: { readonly [code: string]: string } = {
  project_about_invalid: "The description is too long or has characters that can't be saved.",
  tech_stack_too_long: "Pick at most 32 tech stack items.",
  tech_stack_entry_invalid: "Each tech stack item must be unique and at most 64 characters.",
};

let project: string | null = null;
let note = "";
let unsaved = "";
const made = picks();

const failed = (result: Result<unknown>): string => {
  if (result.ok) return "";
  const code = codeOf(result.refusal);
  return FAILURES[code] ?? `That wasn't saved (${clean(code)}). Try again.`;
};

function general(id: string, fields: SetupFields): Tree {
  return stack(
    heading("General"),
    el({ kind: "field", id: "about", label: "What is it about?", value: prose(fields.about), multiline: true }),
    el({ kind: "field", id: "tech", label: "Tech stack, one item per line", value: prose(fields.tech_stack.join("\n")), multiline: true }),
    text("Platforms", "muted"),
    ...PLATFORMS.map((each) => el({ kind: "switch", id: `platform-${each.value}`, label: each.label, on: fields.platforms.includes(each.value) })),
    button("Save changes", "save-setup", ["about", "tech", ...PLATFORMS.map((each) => `platform-${each.value}`)]),
    text(`Project id for support: ${clean(id)}`, "muted"),
  );
}

function refreshing(id: string, settings: RefreshSettings): Tree {
  made.drawn(`${id}:written`, settings.overview);
  made.drawn(`${id}:applied`, settings.apply);
  return stack(
    heading("Overview"),
    text("The Overview tabs describe this project: Quick info, Features, Competitors and Install & use.", "muted"),
    el({
      kind: "segmented", id: "written", label: "Overview tabs", choices: WRITTEN,
      selected: WRITTEN.findIndex((each) => each.value === settings.overview),
      change: { id: `overview:written:${settings.overview}`, inputs: ["written"] },
    }),
    el({
      kind: "segmented", id: "applied", label: "Refreshed tabs", choices: APPLIED,
      selected: APPLIED.findIndex((each) => each.value === settings.apply),
      change: { id: `overview:applied:${settings.apply}`, inputs: ["applied"] },
    }),
    ...(unsaved === "" ? [] : [el({ kind: "notice", text: unsaved, tone: "warning" })]),
  );
}

function unread(what: string, result: Result<unknown>): Tree {
  const code = result.ok ? "" : ` (${clean(codeOf(result.refusal))})`;
  return stack(el({ kind: "load_error", text: `Couldn't load ${what}.${code}` }), button("Try again", "retry"));
}

/** The Settings page of one project: setup, Overview settings, agent access and removal.
 * Inputs: the host, the project id and whether the client is on macOS. Output: the page's
 * tree. */
export async function settingsPage(host: Host, id: string, mac: boolean): Promise<Tree> {
  if (id !== project) {
    project = id;
    note = "";
    unsaved = "";
    forgetAccess();
    forgetRemove();
    forgetLanding();
  }
  const gone = removedPage();
  if (gone !== null) return gone;
  const fields = await setup(host, id);
  const read = await overview(host, id);
  return stack(
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    fields.ok ? general(id, fields.value) : unread("project details", fields),
    await poolSection(host, id),
    ...(read.ok ? [refreshing(id, read.value.refresh)] : []),
    await accessSection(host, id, mac),
    await landingSection(host, id),
    removeSection(),
  );
}

async function saveGeneral(host: Host, id: string, inputs: { readonly [key: string]: string }): Promise<void> {
  const held = await setup(host, id);
  if (!held.ok) {
    note = failed(held);
    return;
  }
  const tech = (inputs.tech ?? "").split("\n").map((line) => line.trim()).filter((line) => line !== "");
  const saved = await saveSetup(host, id, {
    ...held.value,
    about: inputs.about ?? held.value.about,
    tech_stack: tech,
    platforms: PLATFORMS.filter((each) => inputs[`platform-${each.value}`] === "true").map((each) => each.value),
  });
  note = failed(saved);
}

/** Stores one picked Overview choice, keeping the others as stored. Inputs: the host, the
 * project id, which choice, the value the pick was made on and the values. Output: why it was
 * not saved, or "". */
async function pickOverview(
  host: Host,
  id: string,
  which: string | undefined,
  seen: string | undefined,
  inputs: { readonly [key: string]: string },
): Promise<string> {
  const offered = which === "written" ? WRITTEN : APPLIED;
  const field = which === "written" ? "overview" : "apply";
  const value = offered.find((each) => each.value === inputs[which ?? ""])?.value;
  if (value === undefined) return "";
  const read = await overview(host, id);
  if (!read.ok) return UNWRITTEN;
  const stored = read.value.refresh[field];
  if (value === stored) return "";
  if (made.older(`${id}:${which}`, seen, stored)) return ELSEWHERE;
  const saved = await saveRefresh(host, id, { ...read.value.refresh, [field]: value });
  if (!saved.ok) return UNWRITTEN;
  made.wrote(`${id}:${which}`, value);
  return "";
}

/** Carries out one Settings action for the project the page last drew. Inputs: the host, the
 * action id and the named inputs. Output: none. */
export async function settingsAct(host: Host, id: string, inputs: { readonly [key: string]: string }): Promise<void> {
  if (project === null) return;
  note = "";
  unsaved = "";
  if (id === "save-setup") await saveGeneral(host, project, inputs);
  if (id.startsWith("overview:")) {
    const [, which, seen] = id.split(":");
    unsaved = await pickOverview(host, project, which, seen, inputs);
  }
  if (id === "save-pool") note = await savePoolChoice(host, project, inputs);
  await accessAct(host, project, id, inputs);
  await landingAct(host, project, id, inputs);
  await removeAct(host, project, id);
}
