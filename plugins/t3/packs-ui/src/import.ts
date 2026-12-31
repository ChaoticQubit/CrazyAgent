import { button, clean, el, heading, list, listRow, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { FoundSkill, FoundSkills, ImportedSkill, LeftSkill, WantedSkill } from "../../../../crates/sdk/ts/src/generated/packs.ts";
import { written } from "./detail.ts";

/** The skills found in the owner's own tools: the project they are for, none for every one, and
 * the places of those picked. */
export type Finding = { readonly project: string | null; readonly found: FoundSkills; readonly picks: ReadonlySet<number> };

const TOOLS: Readonly<Record<string, string>> = { claude: "Claude Code", codex: "Codex" };
const UNREAD = "it can't be read";
const WHY: Readonly<Record<string, string>> = {
  folders_failed: UNREAD,
  folders_gone: "it leads to a folder that is not there",
  folders_hidden: "SKILL.md has hidden or right-to-left characters",
  folders_link: "SKILL.md is a link",
  folders_name: "the folder's name has hidden characters",
  folders_special: "SKILL.md is not a file",
  folders_unsafe: "it leads to your home folder, the app's data or a place with your keys or sign-ins",
  packs_skill_description: "SKILL.md has no description, or one that can't be used",
  packs_skill_header: "SKILL.md has no header between two --- lines at its top",
  packs_skill_hidden: "SKILL.md has hidden or right-to-left characters, or too many marks on one letter",
  packs_skill_name: "the name in SKILL.md can't be used",
  packs_skill_taken: "already added",
  packs_skill_twice: "another skill above has the same name",
};
const WHOLE: Readonly<Record<string, string>> = {
  folders_too_many: "holds more than 1024 things, so it was not read.",
  folders_unsafe: "leads to your home folder, the app's data or a place with your keys or sign-ins, so it was not read.",
};

const NOT_IMPORTED: Readonly<Record<string, string>> = {
  folders_unknown: "The app can't use it.",
  folders_unsafe: "It leads to your home folder, the app's data or a place with your keys or sign-ins.",
  packs_skill_failed: "The app can't use it.",
};

const named = (tool: string): string => TOOLS[tool] ?? clean(tool);
const pick = (at: number): string => `pick-${at}`;

function leftLine({ tool, folder, why }: LeftSkill): string {
  if (folder === "") return `Your ${named(tool)} skills folder ${WHOLE[why] ?? "can't be read."}`;
  return `${clean(folder)} (${named(tool)}): ${WHY[why] ?? UNREAD}`;
}

function offer(skill: FoundSkill, at: number, on: boolean): Tree {
  const label = `${clean(skill.name)} (${skill.tools.map(named).join(" and ")})`;
  return listRow(null, stack(el({ kind: "switch", id: pick(at), label, on }), text(clean(skill.description), "muted")));
}

/** The list the owner picks from. Input: what was found. Output: its page parts. */
export function finding({ project, found, picks }: Finding): readonly Tree[] {
  const { skills, more, left, left_more: leftMore } = found;
  const none = left.length === 0
    ? "No skills found. Claude Code keeps yours in .claude/skills and Codex in .codex/skills, in your home folder."
    : "None of your own skills can be imported.";
  const place = project === null ? "every project" : "this project";
  return [
    heading("Import my skills"),
    ...(skills.length === 0 ? [text(none)] : [
      text(`Pick the skills agents in ${place} should get. The app keeps its own copy, so later changes to yours change nothing here.`),
      list(...skills.map((skill, at) => offer(skill, at, picks.has(at)))),
      ...(more === 0 ? [] : [text(`${more} more are not shown. Import some of these first, then look again.`, "muted")]),
      text("A skill that is a link is copied from the folder it leads to. Files and folders with names that look like keys are left out, except Markdown files named for keys or tokens, such as api-keys.md. Hidden files are left out too, except the .claude-plugin and .codex-plugin folders at the top.", "muted"),
    ]),
    row(
      ...(skills.length === 0 ? [] : [button("Import", "bring-go", skills.map((_, at) => pick(at)), { look: "primary" })]),
      button(skills.length === 0 ? "Close" : "Cancel", "bring-leave", [], { look: "quiet" }),
    ),
    ...(left.length === 0 ? [] : [
      heading("Can't be imported"),
      ...left.map((one) => text(leftLine(one), "muted")),
      ...(leftMore === 0 ? [] : [text(`and ${leftMore} more`, "muted")]),
    ]),
  ];
}

/** The places of the skills whose boxes are on. Inputs: what was found and the page's inputs. */
export function picked(found: FoundSkills, inputs: Readonly<Record<string, string>>): ReadonlySet<number> {
  return new Set(found.skills.flatMap((_, at) => inputs[pick(at)] === "true" ? [at] : []));
}

/** A picked skill as the page sends it: the shell adds the digest of its files, or why it has none,
 * when it asks the owner. */
export type Wanted = Omit<WantedSkill, "digest" | "problem">;

/** The picked skills exactly as they were shown, for the owner to confirm. */
export function wanted({ found, picks }: Finding): Wanted[] {
  return found.skills.flatMap(({ tools, folder, name, description }, at) =>
    picks.has(at) ? [{ tool: tools[0] ?? "", folder, name, description }] : []);
}

/** What became of an import. Inputs: each skill's result and the words for a refusal's code.
 * Output: a line for what was imported, one for each skill that was not, and the paths that
 * are not in the copies. */
export function outcome(results: readonly ImportedSkill[], sentence: (code: string) => string): {
  readonly done: string; readonly failed: readonly string[]; readonly out: readonly string[];
} {
  const good = results.filter(({ problem }) => problem === null);
  return {
    done: good.length === 0 ? "" : `Imported ${good.map(({ name }) => clean(name)).join(", ")}.`,
    failed: results.flatMap(({ name, problem }) => problem === null ? [] : [`${clean(name)} was not imported. ${NOT_IMPORTED[problem] ?? sentence(problem)}`]),
    out: good.flatMap(({ name, left_out: out, left_out_count: count }) => [
      ...out.map((path) => `${clean(name)}: ${written(path)}`),
      ...(count > out.length ? [`${clean(name)}: and ${count - out.length} more`] : []),
    ]),
  };
}
