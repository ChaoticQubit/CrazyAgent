import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { rules, rulesLoad, setRule } from "../../../../crates/sdk/ts/src/generated/github.ts";
import type { RuleReport, RuleState } from "../../../../crates/sdk/ts/src/generated/github.ts";
import { button, clean, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { underSections } from "../../project-ui/src/sections.ts";
import { codeOf, notice, prose, ruleLabel, sentence } from "./common.ts";

const KINDS = ["github.GithubChanged"];
/** The rules a publish writes as files, which GitHub has no setting for. */
const FILES: readonly string[] = ["dependabot_version_updates", "security_policy"];

const notes = new Map<string, string>();

function words(one: RuleState, checks: readonly string[]): readonly Tree[] {
  const message = one.message === null ? [] : prose(one.message, one.state === "refused" ? "danger" : "muted");
  const named = one.rule === "required_checks" && checks.length > 0
    ? [text(`Checks required: ${checks.map((each) => clean(each)).join(", ")}`, "muted")] : [];
  return [...message, ...named];
}

function ruleRow(project: string, one: RuleState, checks: readonly string[]): Tree {
  const label = ruleLabel(one.rule);
  if (FILES.includes(one.rule) || one.state === "not_applicable") {
    const reason = one.message === null ? [text("Written when the project is published.", "muted")] : words(one, checks);
    return stack(text(label), ...reason);
  }
  const toggle = el({
    kind: "switch", id: `rule.${one.rule}`, label, on: one.on === true,
    change: { id: `rules-set:${project}:${one.rule}`, inputs: [`rule.${one.rule}`] },
  });
  const said = words(one, checks);
  return said.length === 0 ? toggle : stack(toggle, ...said);
}

const load = (label: string, project: string, look: "primary" | "quiet"): Tree =>
  row(button(label, `rules-load:${project}`, [], { look }));

function body(project: string, report: RuleReport): readonly Tree[] {
  if (report.full_name === null) {
    return [text("Publish this project from its Overview first. Its branch rules show here then."),
      row(button("Go to Overview", `go:project:overview:${project}`, [], { look: "primary" }))];
  }
  const head = text(`${clean(report.full_name)}, ${report.is_private ? "Private" : "Public"}. A switch changes the repository on GitHub, after you confirm it.`);
  const problem = report.problem === null ? [] : [notice(sentence(report.problem))];
  if (report.loading) {
    return [head, row(el({ kind: "status_chip", tone: "accent", text: "Working" }), text("Talking to GitHub. This can take a few minutes."))];
  }
  if (report.rules.length === 0) return [head, ...problem, load("Read the rules from GitHub", project, "primary")];
  return [head, ...problem, ...report.rules.map((one) => ruleRow(project, one, report.checks)), load("Read again", project, "quiet")];
}

/** Draws the branch rules of a project's repository. Inputs: the bound host and the render
 * input, whose target names the project. Output: the reply. */
export async function rulesPage(host: Host, input: RenderInput): Promise<RenderReply> {
  if (input.target.kind !== "project") return reply(stack(), KINDS);
  const project = input.target.id;
  const read = await rules(host, project);
  const note = notes.get(project);
  const kids = read.ok ? body(project, read.value) : [el({ kind: "load_error", text: "Couldn't load this project's branch rules." })];
  const drawn = el({ kind: "card", action: null }, heading("GitHub branch rules"), ...(note === undefined ? [] : [notice(sentence(note))]), ...kids);
  return reply(underSections(input, "settings-github", drawn), KINDS);
}

/** Reads the rules from GitHub or changes one. Inputs: the bound host, the action id and the
 * form's inputs. Output: none. */
export async function rulesAct(host: Host, id: string, inputs: Readonly<Record<string, string>>): Promise<void> {
  const [verb, project = "", rule = ""] = id.split(":");
  notes.delete(project);
  const done = verb === "rules-set"
    ? await setRule(host, project, rule, inputs[`rule.${rule}`] === "true")
    : await rulesLoad(host, project);
  if (!done.ok && codeOf(done.refusal) !== "owner_declined") notes.set(project, codeOf(done.refusal));
}
