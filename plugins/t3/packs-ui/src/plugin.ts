import { button, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { addSkill, removeSkill, skill, skills, switchSkill } from "../../../../crates/sdk/ts/src/generated/packs.ts";
import type { Skill } from "../../../../crates/sdk/ts/src/generated/packs.ts";
import { list as projects } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import type { Host, Refusal, Result } from "../../../../crates/sdk/ts/src/core.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { underSections } from "../../project-ui/src/sections.ts";
import { reading, written } from "./detail.ts";
import { card } from "./skills.ts";

const KINDS = ["packs.PacksChanged"];
const NAME_PAGE = 32;
const NAME_PAGES = 16;
const WHAT = "A skill is a folder with a SKILL.md file that teaches agents how to do one thing.";
const SENTENCES: Readonly<Record<string, string>> = {
  folders_changed: "A file changed while it was read. Nothing was added.",
  folders_empty: "That folder has no files to keep.",
  folders_failed: "The folder couldn't be copied.",
  folders_link: "That folder holds a link or a second name of a file, so nothing was added.",
  folders_name: "A file name in that folder hides characters, so nothing was added.",
  folders_not_folder: "That is not a folder.",
  folders_special: "That folder holds something that is not a plain file, so nothing was added.",
  folders_too_large: "A skill folder can be up to 8 MB and 8 folders deep.",
  folders_unsafe: "Pick the skill's own folder, not your home folder or the app's data.",
  folders_unsupported: "Skills can't be added on Windows yet.",
  packs_skill_description: "SKILL.md needs a description of at most 1024 bytes, without ---.",
  packs_skill_file_too_large: "SKILL.md can be up to 128 KB.",
  packs_skill_files: "A skill can have up to 64 files.",
  packs_skill_header: "SKILL.md needs a header between two --- lines at its top.",
  packs_skill_hidden: "SKILL.md has hidden or right-to-left characters, so nothing was added.",
  packs_skill_limit: "You can add up to 64 skills.",
  packs_skill_missing: "This skill was removed.",
  packs_skill_name: "The name in SKILL.md must be 1 to 64 lowercase letters, digits or -, with no - at either end and no ---.",
  packs_skill_no_file: "That folder has no SKILL.md file.",
  packs_skill_off_limit: "This skill is turned off in too many projects.",
  packs_skill_two_files: "That folder has two files named like SKILL.md. Keep one and add it again.",
  packs_skill_taken: "A skill with this name is already added. Remove it first.",
  plugin_off: "Skills are turned off under App plugins.",
  packs_skills_too_large: "All your skills together can be up to 32 MB and 1800 files and folders. Remove one first.",
};

let here: string | null = null;
let open: { readonly name: string; readonly from: string } | null = null;
let removing: string | null = null;
let problem = "";
let leftOut: readonly string[] = [];

function sentence(refusal: Refusal): string {
  const code = "code" in refusal ? refusal.code : refusal.kind;
  return SENTENCES[code] ?? "That did not work. Try again.";
}

function removal(name: string): Tree {
  return el(
    { kind: "dialog", title: "Remove this skill?", close: "remove-no" },
    text(`Agents stop getting ${name} from their next start. The app's copy is deleted.`),
    row(button("Cancel", "remove-no"), button("Remove", `remove-yes:${name}`, [], { look: "danger" })),
  );
}

/** The names of the projects skills are for, as far as sixteen pages of the project list
 * hold them. */
async function projectNames(host: Host, all: readonly Skill[]): Promise<ReadonlyMap<string, string>> {
  const names = new Map<string, string>();
  const wanted = new Set(all.flatMap((each) => each.project ?? []));
  let after: string | null = null;
  for (let page = 0; page < NAME_PAGES && [...wanted].some((id) => !names.has(id)); page += 1) {
    const read = await projects(host, after, NAME_PAGE);
    if (!read.ok) break;
    for (const item of read.value.items) names.set(item.id, item.name);
    const last = read.value.items.at(-1);
    if (!read.value.more || last === undefined) break;
    after = last.id;
  }
  return names;
}

/** The skill being read, or nothing when none is or it cannot be read. */
async function opened(host: Host): Promise<readonly Tree[]> {
  if (open === null) return [];
  const read = await skill(host, open.name, BigInt(open.from));
  if (read.ok) return [reading(read.value, open.from !== "0")];
  return [
    el({ kind: "notice", text: sentence(read.refusal), tone: "danger" }),
    row(button("Close", "close", [], { look: "quiet" })),
  ];
}

/** Draws the owner's skills, for every project in Settings and for one project on its
 * settings. Inputs: the bound host and the page asked for. Output: the reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  here = input.target.kind === "project" ? input.target.id : null;
  const paged = (tree: Tree): RenderReply => reply(underSections(input, "settings-skills", tree), KINDS);
  const top = [heading("Skills"), text("Agents get this from their next start.", "muted")];
  const read = await skills(host, here);
  if (!read.ok) {
    const off = "code" in read.refusal ? read.refusal.code === "plugin_off" : read.refusal.kind === "plugin_off";
    const said = off ? sentence(read.refusal) : "Couldn't load your skills.";
    return paged(stack(...top, el({ kind: "load_error", text: said }), row(button("Try again", "retry"))));
  }
  if (open !== null) return paged(stack(...top, ...await opened(host)));
  const names = here === null ? await projectNames(host, read.value) : new Map<string, string>();
  return paged(stack(
    ...top,
    ...(problem === "" ? [] : [el({ kind: "notice", text: problem, tone: "danger" })]),
    ...(leftOut.length === 0 ? [] : [heading("Left out of the app's copy"), ...leftOut.map((line) => text(line, "muted"))]),
    ...(read.value.length === 0 ? [text(WHAT)] : []),
    row(button("Add a skill", "add", [], { icon: "plus" })),
    text("The app keeps its own copy and runs nothing in it. Hidden files and files that look like keys are left out.", "muted"),
    text("Claude Code running on an API key gets no skills.", "muted"),
    ...read.value.map((each) => card(each, here, names.get(each.project ?? ""))),
    ...(removing === null ? [] : [removal(removing)]),
  ));
}

function report(done: Result<unknown>): void {
  if (!done.ok && !("code" in done.refusal && done.refusal.code === "owner_declined")) problem = sentence(done.refusal);
}

/** Has the frame ask the owner for a folder. Input: what the app's copy of it is for. Output:
 * the copy's id and one line for each path that is not in it, or none after saying why. */
async function kept(host: Host, purpose: "skill"): Promise<{ readonly folder: string; readonly out: readonly string[] } | null> {
  const answer = await host.call("owner.keep_folder", { for: purpose });
  if (!("ok" in answer)) {
    report({ ok: false, refusal: answer.refused });
    return null;
  }
  const { folder, left_out: named, left_out_count: count } = (answer.ok ?? {}) as Readonly<Record<string, unknown>>;
  if (typeof folder !== "string") {
    problem = sentence({ kind: "failed", code: "sdk_reply_invalid" });
    return null;
  }
  const paths = Array.isArray(named) ? named.map((path) => written(String(path))) : [];
  const more = Number(count ?? 0) - paths.length;
  return { folder, out: more > 0 ? [...paths, `and ${more} more`] : paths };
}

/** Adds the skill in a folder the owner picks. */
async function adding(host: Host): Promise<void> {
  const copy = await kept(host, "skill");
  if (copy === null) return;
  const done = await addSkill(host, here, copy.folder);
  report(done);
  if (done.ok) leftOut = copy.out;
}

/** Carries out one action of the page. Inputs: the bound host, the action id and the page's
 * inputs. Output: none. */
export async function act(host: Host, press: { readonly id: string; readonly inputs?: Readonly<Record<string, string>> }): Promise<void> {
  const [verb, first = ""] = press.id.split(":");
  problem = "";
  leftOut = [];
  if (verb === "add") await adding(host);
  if (verb === "toggle") report(await switchSkill(host, first, here, press.inputs?.[`on.${first}`] === "true"));
  if (verb === "read") open = { name: first, from: "0" };
  if (verb === "more" && open !== null) open = { ...open, from: first };
  if (verb === "close") open = null;
  if (verb === "remove") removing = first;
  if (verb === "remove-no") removing = null;
  if (verb === "remove-yes") {
    removing = null;
    report(await removeSkill(host, first));
  }
}
