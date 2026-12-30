import { button, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import {
  addHooks, addSkill, findSkills, hooks, hooksIn, importSkills, leaveFolder, removeHooks, removeSkill, skill, skills, switchHook, switchSkill,
} from "../../../../crates/sdk/ts/src/generated/packs.ts";
import type { HookFolder, WantedSkill } from "../../../../crates/sdk/ts/src/generated/packs.ts";
import { list as projects } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import type { Host, Refusal, Result } from "../../../../crates/sdk/ts/src/core.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { underSections } from "../../project-ui/src/sections.ts";
import { reading, written } from "./detail.ts";
import { groupCard, preview } from "./hooks.ts";
import { finding, outcome, picked as pickedOf, wanted } from "./import.ts";
import type { Finding } from "./import.ts";
import { card } from "./skills.ts";

const KINDS = ["packs.PacksChanged"];
const NAME_PAGE = 32;
const NAME_PAGES = 16;
const WHAT = "A skill is a folder with a SKILL.md file that teaches agents how to do one thing.";
const HOOKS = "Hooks are commands that agents run on their own at set moments. Add them from a Claude Code plugin folder.";
const SENTENCES: Readonly<Record<string, string>> = {
  folders_changed: "A file changed while it was read. Nothing was added.",
  folders_empty: "That folder has no files to keep.",
  folders_left_out: "Every file there is hidden, or it or its folder has a name that looks like a key.",
  folders_failed: "The folder couldn't be copied.",
  folders_gone: "It is no longer there.",
  folders_later: "There was no time left for this one. Import it again.",
  folders_link: "That folder holds a link or a second name of a file, so nothing was added.",
  folders_name: "A file name in that folder hides characters, so nothing was added.",
  folders_not_folder: "That is not a folder.",
  folders_special: "That folder holds something that is not a plain file, so nothing was added.",
  folders_too_large: "A folder can be up to 200 files, 8 MB and 8 folders deep.",
  folders_unsafe: "Pick the skill's or plugin's own folder, not your home folder, the app's data or a place with your keys or sign-ins.",
  folders_unsupported: "Skills and hooks can't be added on Windows yet.",
  packs_hooks_differ: "These are not the hooks you were shown, so nothing was added. Add the folder again.",
  packs_hooks_file_too_large: "hooks.json and plugin.json can be up to 128 KB each.",
  packs_hooks_files: "A plugin folder can have up to 64 files.",
  packs_hooks_group_limit: "One plugin can have up to 64 hooks.",
  packs_hooks_limit: "All your hooks together are more than one agent can be started with. You can have up to 100. Remove some first.",
  packs_hooks_missing: "These hooks were removed.",
  packs_hooks_name: "The name in .claude-plugin/plugin.json must start with a letter or digit and have at most 64 letters, digits, dots, - or _.",
  packs_hooks_no_manifest: "That folder has no .claude-plugin/plugin.json file.",
  packs_hooks_none: "That plugin has no hooks.",
  packs_hooks_off_limit: "These hooks are turned off in too many places.",
  packs_hooks_refused: "Some of these hooks can't be used, so nothing was added.",
  packs_hooks_repeated: "A file in that plugin names a field twice, so nothing was added.",
  packs_hooks_shape: "hooks.json is not written the way Claude Code reads it.",
  packs_hooks_taken: "Hooks from a plugin with this name are already added. Remove them first.",
  packs_hooks_too_long: "The commands of one plugin's hooks can be up to 12 KB together.",
  packs_hooks_unreadable: "hooks.json or plugin.json can't be read as JSON.",
  packs_project_gone: "This project was removed, so nothing was imported.",
  packs_skill_description: "SKILL.md needs a description of at most 1024 bytes, without ---.",
  packs_skill_differs: "It is not the skill you were shown any more, so it was not added. Look again.",
  packs_skill_file_too_large: "SKILL.md can be up to 128 KB.",
  packs_skill_files: "A skill can have up to 64 files.",
  packs_skill_header: "SKILL.md needs a header between two --- lines at its top.",
  packs_skill_hidden: "SKILL.md has hidden or right-to-left characters, or too many marks on one letter, so nothing was added.",
  packs_skill_limit: "You can add up to 64 skills.",
  packs_skill_missing: "This skill was removed.",
  packs_skill_name: "The name in SKILL.md must be 1 to 64 lowercase letters, digits or -, with no - at either end and no ---.",
  packs_skill_no_file: "That folder has no SKILL.md file.",
  packs_skill_off_limit: "This skill is turned off in too many projects.",
  packs_skill_two_files: "That folder has two files named like SKILL.md. Keep one and add it again.",
  packs_skill_taken: "A skill with this name is already added. Remove it first.",
  packs_skill_unlooked: "The app had not looked at its files before you confirmed. Import it again.",
  plugin_off: "Skills and hooks are turned off under App plugins.",
  packs_skills_too_large: "All your skills and hooks together can be up to 32 MB and 1800 files and folders. Remove one first.",
};

let here: string | null = null;
let open: { readonly name: string; readonly from: string } | null = null;
let removing: { readonly name: string; readonly hooks: boolean } | null = null;
let picked: { readonly folder: string; readonly project: string | null; readonly found: HookFolder; readonly out: readonly string[] } | null = null;
let importing: Finding | null = null;
let problem = "";
let failed: readonly string[] = [];
let imported = "";
let leftOut: readonly string[] = [];

const worded = (code: string): string => SENTENCES[code] ?? "That did not work. Try again.";
const sentence = (refusal: Refusal): string => worded("code" in refusal ? refusal.code : refusal.kind);
const notice = (said: string): Tree => el({ kind: "notice", text: said, tone: "danger" });

function removal({ name, hooks: group }: { readonly name: string; readonly hooks: boolean }): Tree {
  return el(
    { kind: "dialog", title: group ? "Remove these hooks?" : "Remove this skill?", close: "remove-no" },
    text(group ? `Agents stop running the hooks of ${name} from their next start. The app's copy is deleted.`
      : `Agents stop getting ${name} from their next start. The app's copy is deleted.`),
    row(button("Cancel", "remove-no"), button("Remove", "remove-yes", [], { look: "danger" })),
  );
}

/** The names of the projects skills and hooks are for, as far as sixteen pages of the project list
 * hold them. */
async function projectNames(host: Host, all: readonly { readonly project: string | null }[]): Promise<ReadonlyMap<string, string>> {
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
    notice(sentence(read.refusal)),
    row(button("Close", "close", [], { look: "quiet" })),
  ];
}

/** Draws the owner's skills and hooks, for every project in Settings and for one project on its
 * settings. Inputs: the bound host and the page asked for. Output: the reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  here = input.target.kind === "project" ? input.target.id : null;
  const paged = (tree: Tree): RenderReply => reply(underSections(input, "settings-skills", tree), KINDS);
  const top = [heading("Skills"), text("Agents get this from their next start.", "muted")];
  const read = await skills(host, here);
  const groups = await hooks(host, here);
  if (!read.ok || !groups.ok) {
    const refusal = !read.ok ? read.refusal : (groups as { readonly refusal: Refusal }).refusal;
    const off = "code" in refusal ? refusal.code === "plugin_off" : refusal.kind === "plugin_off";
    const said = off ? sentence(refusal) : "Couldn't load your skills and hooks.";
    return paged(stack(...top, el({ kind: "load_error", text: said }), row(button("Try again", "retry"))));
  }
  if (open !== null) return paged(stack(...top, ...await opened(host)));
  const problems = [...(problem === "" ? [] : [problem]), ...failed].map(notice);
  if (importing !== null && importing.project === here) return paged(stack(...top, ...problems, ...finding(importing)));
  const names = here === null ? await projectNames(host, [...read.value, ...groups.value]) : new Map<string, string>();
  return paged(stack(
    ...top,
    ...problems,
    ...(imported === "" ? [] : [text(imported)]),
    ...(leftOut.length === 0 ? [] : [heading("Left out of the app's copy"), ...leftOut.map((line) => text(line, "muted"))]),
    ...(read.value.length === 0 ? [text(WHAT)] : []),
    row(button("Add a skill", "add", [], { icon: "plus" }), button("Import my skills", "bring", [], { look: "quiet" })),
    text("The app keeps its own copy and runs nothing in it. Files and folders with names that look like keys are left out, except Markdown files named for keys or tokens, such as api-keys.md. Hidden files are left out too, except the .claude-plugin and .codex-plugin folders at the top.", "muted"),
    text("Claude Code running on an API key gets no skills.", "muted"),
    ...read.value.map((each) => card(each, here, names.get(each.project ?? ""))),
    heading("Hooks"),
    ...(groups.value.length === 0 ? [text(HOOKS)] : []),
    ...(picked !== null && picked.project === here ? [preview(picked.found, picked.out)]
      : [row(button("Add hooks", "add-hooks", [], { icon: "plus" }))]),
    text("Agents run hooks inside their sandbox. In a project with Full access there is no sandbox, so hooks run with your own permissions. Hooks never run in your own terminal.", "muted"),
    text("Claude Code running on an API key runs no hooks.", "muted"),
    text("If Codex does not take a hook, the agent's page says so. In a terminal, Codex asks you there.", "muted"),
    text("An agent can start another Claude Code or Codex of its own, and that one runs without these hooks. The app can't prevent that.", "muted"),
    text("Only the hooks of a plugin are used, not its skills, commands, agents or servers.", "muted"),
    ...groups.value.map((each) => groupCard(each, here, names.get(each.project ?? ""))),
    ...(removing === null ? [] : [removal(removing)]),
  ));
}

function report(answer: Result<unknown>): void {
  if (!answer.ok && !("code" in answer.refusal && answer.refusal.code === "owner_declined")) problem = sentence(answer.refusal);
}

/** Has the frame ask the owner for a folder. Input: what the app's copy of it is for. Output:
 * the copy's id and one line for each path that is not in it, or none after saying why. */
async function kept(host: Host, purpose: "skill" | "hooks"): Promise<{ readonly folder: string; readonly out: readonly string[] } | null> {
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

/** Looks for the skills of the owner's own tools, to be listed. */
async function looking(host: Host): Promise<void> {
  const read = await findSkills(host);
  report(read);
  if (read.ok) importing = { project: here, found: read.value, picks: new Set() };
}

/** Asks the owner to confirm the skills they picked and imports them. Only a cancelled sheet or
 * a refused call keeps the list open. */
async function bringing(host: Host, inputs: Readonly<Record<string, string>>): Promise<void> {
  if (importing === null) return;
  importing = { ...importing, picks: pickedOf(importing.found, inputs) };
  if (importing.picks.size === 0) {
    problem = "Pick at least one skill.";
    return;
  }
  const read = await importSkills(host, importing.project, wanted(importing) as readonly WantedSkill[]);
  report(read);
  if (!read.ok) return;
  importing = null;
  ({ done: imported, failed, out: leftOut } = outcome(read.value, worded));
}

/** Shows the hooks of a folder the owner picks. One that cannot be read is not kept. */
async function picking(host: Host): Promise<void> {
  const copy = await kept(host, "hooks");
  if (copy === null) return;
  const read = await hooksIn(host, copy.folder);
  if (read.ok) {
    if (picked !== null && picked.folder !== copy.folder) await leaveFolder(host, picked.folder);
    picked = { folder: copy.folder, project: here, found: read.value, out: copy.out };
    return;
  }
  report(read);
  await leaveFolder(host, copy.folder);
}

/** Asks the owner to approve exactly the hooks shown. Only a cancelled sheet keeps them shown. */
async function approving(host: Host): Promise<void> {
  if (picked === null) return;
  const { folder, project, found } = picked;
  const done = await addHooks(host, project, folder, found.name, found.hooks);
  report(done);
  if (!done.ok && problem === "") return;
  picked = null;
  if (!done.ok) await leaveFolder(host, folder);
}

/** Carries out one action of the page. Inputs: the bound host, the action id and the page's
 * inputs. Output: none. */
export async function act(host: Host, press: { readonly id: string; readonly inputs?: Readonly<Record<string, string>> }): Promise<void> {
  const [verb, first = "", at = "all"] = press.id.split(":");
  problem = "";
  leftOut = [];
  failed = [];
  imported = "";
  if (verb === "bring") await looking(host);
  if (verb === "bring-go") await bringing(host, press.inputs ?? {});
  if (verb === "bring-leave") importing = null;
  if (verb === "add") await adding(host);
  if (verb === "add-hooks") await picking(host);
  if (verb === "approve") await approving(host);
  if (verb === "leave" && picked !== null) {
    const { folder } = picked;
    picked = null;
    report(await leaveFolder(host, folder));
  }
  if (verb === "hook") {
    const on = press.inputs?.[`hook.${at}.${first}`] === "true";
    report(await switchHook(host, first, at === "all" ? null : Number(at), here, on));
  }
  if (verb === "toggle") report(await switchSkill(host, first, here, press.inputs?.[`on.${first}`] === "true"));
  if (verb === "read") open = { name: first, from: "0" };
  if (verb === "more" && open !== null) open = { ...open, from: first };
  if (verb === "close") open = null;
  if (verb === "remove") removing = { name: first, hooks: false };
  if (verb === "hooks-remove") removing = { name: first, hooks: true };
  if (verb === "remove-no") removing = null;
  if (verb === "remove-yes" && removing !== null) {
    const { name, hooks: group } = removing;
    removing = null;
    report(group ? await removeHooks(host, name) : await removeSkill(host, name));
  }
}
