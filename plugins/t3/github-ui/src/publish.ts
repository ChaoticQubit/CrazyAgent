import type { Host, Result } from "../../../../crates/sdk/ts/src/core.ts";
import {
  answerPrompt, owners, ownersLoad, prompt, publish, publishApprove, publishContinue, publishDiscard,
  publishExclude, publishRecheck, publishStart, status,
} from "../../../../crates/sdk/ts/src/generated/github.ts";
import type { Finding, Plan, Publish, Step } from "../../../../crates/sdk/ts/src/generated/github.ts";
import { list as projects } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { button, clean, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { codeOf, notice, prose, ruleLabel, sentence } from "./common.ts";
import { planFields, planInputs, readPlan, startingPlan } from "./plan_form.ts";

const KINDS = ["github.GithubChanged"];
const PROJECT_PAGES_MAX = 20;
const FINDING_KINDS: { readonly [kind: string]: string } = {
  token: "looks like an access token",
  private_key: "looks like a private key",
  named_value: "looks like a secret value",
};
const BUSY: { readonly [step in Step]: string } = {
  not_started: "Working...",
  lines: "Looking at the project...",
  blocked: "Looking at the project...",
  checking: "Checking for secrets, then committing...",
  committed: "Creating the repository on GitHub...",
  creating: "Creating the repository on GitHub...",
  created: "Pushing to GitHub...",
  pushed: "Setting the branch rules...",
  done: "Finishing...",
};

/** What the page holds for one project between a draw and the press on it. */
type Open = {
  shown: Publish | null;
  form: Plan | "new" | null;
  discarding: boolean;
  note: string;
};

const held = new Map<string, Open>();

function openOf(project: string): Open {
  const open = held.get(project) ?? { shown: null, form: null, discarding: false, note: "" };
  held.set(project, open);
  return open;
}

const card = (...kids: readonly Tree[]): Tree => el({ kind: "card", action: null }, ...kids);
const fold = (title: string, ...kids: readonly Tree[]): Tree => el({ kind: "fold", title, open: false }, ...kids);
const press = (label: string, verb: string, project: string, look: "primary" | "quiet" | "danger" | null = null, inputs: readonly string[] = []): Tree =>
  button(label, `publish-${verb}:${project}`, inputs, look === null ? {} : { look });
const discard = (project: string): Tree => press("Discard", "discard", project, "danger");

async function projectName(host: Host, project: string): Promise<string> {
  let after: string | null = null;
  for (let walked = 0; walked < PROJECT_PAGES_MAX; walked += 1) {
    const page: Result<{ readonly items: readonly { readonly id: string; readonly name: string }[]; readonly more: boolean }> =
      await projects(host, after, 32);
    if (!page.ok) return "";
    const found = page.value.items.find((one) => one.id === project);
    if (found !== undefined) return found.name;
    const last = page.value.items.at(-1);
    if (!page.value.more || last === undefined) return "";
    after = last.id;
  }
  return "";
}

async function formCard(host: Host, project: string, form: Plan | "new"): Promise<readonly Tree[]> {
  const cancel = press("Cancel", "cancel", project, "quiet");
  const signed = await status(host);
  if (!signed.ok) return [notice("Couldn't load your GitHub sign-in."), row(cancel)];
  if (signed.value.state !== "signed_in" || signed.value.login === null) {
    return [text("Sign in to GitHub first. Then come back here."),
      row(button("Open GitHub settings", "go:settings:github", [], { look: "primary" }), cancel)];
  }
  const accounts = await owners(host);
  const logins = accounts.ok ? accounts.value.logins : [];
  const problem = accounts.ok ? accounts.value.problem : codeOf(accounts.refusal);
  const plan = form === "new" ? startingPlan(signed.value.login, await projectName(host, project)) : form;
  return [
    ...planFields(logins, plan),
    ...(accounts.ok && accounts.value.loading ? [text("Reading your organizations...", "muted")] : []),
    ...(accounts.ok && accounts.value.more ? [text("Only the first organizations are listed.", "muted")] : []),
    ...(problem === null ? [] : [notice(sentence(problem), "warning")]),
    text("Nothing is sent until you have seen it and pressed Publish.", "muted"),
    row(press("Check what will be sent", "start", project, "primary", planInputs()), cancel),
  ];
}

const target = (plan: Plan): string => `${plan.owner}/${plan.name}`;

function chips(plan: Plan): Tree {
  return row(
    text(clean(target(plan)), "accent"),
    el({ kind: "status_chip", tone: plan.is_private ? "muted" : "warning", text: plan.is_private ? "Private" : "Public" }),
  );
}

function named(title: string, names: readonly string[], count: number): Tree {
  const more = count - names.length;
  return fold(title, ...names.map((name) => text(clean(name), "muted")), ...(more > 0 ? [text(`and ${more} more`, "muted")] : []));
}

function approval(project: string, shown: Publish, plan: Plan): readonly Tree[] {
  const count = shown.file_count;
  const lines = shown.lines.split("\n").map((line) => clean(line)).join("\n");
  return [
    ...(shown.stopped === null ? [] : [notice(sentence(shown.stopped), "warning")]),
    chips(plan),
    text(`Signed in as ${clean(shown.account ?? "")}`, "muted"),
    ...(plan.description === "" ? [] : [text(clean(plan.description))]),
    text(`Docs folder: ${plan.docs ? "included" : "left out"}`),
    ...prose(shown.sends),
    count === null
      ? text("The project has too many files to list.", "muted")
      : named(`Files in the project now (${count})`, shown.files, count),
    ...(shown.older_count === 0 ? [] : [
      notice(`${shown.older_count} older files of this app's own are in the history and will be published.`, "warning"),
      named("Older files", shown.older, shown.older_count),
    ]),
    fold(`Rules that will be turned on (${shown.rules.length})`,
      ...shown.rules.map((rule) => text(ruleLabel(rule))),
      text("Rules not listed here are turned off.", "muted")),
    el({ kind: "field", id: "lines", label: "Files to leave out, one .gitignore line each", value: lines, multiline: true }),
    row(
      press("Publish", "approve", project, "primary", ["lines"]),
      press("Check again", "recheck", project),
      ...(shown.full_name === null ? [press("Change", "change", project, "quiet")] : []),
      discard(project),
    ),
  ];
}

function found(finding: Finding): string {
  const where = finding.line === 0 ? "" : `, line ${finding.line}`;
  const kind = FINDING_KINDS[finding.kind] ?? "looks like a secret";
  return `${clean(finding.path)}${where}: ${kind}`;
}

/** Whether what is sent is the project's own commits, where leaving a file out removes nothing. */
const hasHistory = (shown: Publish): boolean => !shown.sends.startsWith("Every file");

/** One finding: its place and kind, and in the desktop app, for a path written as it is,
 * the press that opens the file there in the editor. */
function place(finding: Finding, desktop: boolean): readonly Tree[] {
  if (!desktop || clean(finding.path) !== finding.path) return [text(found(finding))];
  const kind = FINDING_KINDS[finding.kind] ?? "looks like a secret";
  const open = button("Open in editor", `editor:show:-:${finding.line}`, [], { look: "quiet" });
  return [
    row(text(finding.path), open),
    text(finding.line === 0 ? kind : `Line ${finding.line}: ${kind}`, "muted"),
  ];
}

function blocked(project: string, shown: Publish, desktop: boolean): readonly Tree[] {
  const history = hasHistory(shown);
  return [
    notice(sentence("github_publish_secret_found")),
    ...shown.findings.map((finding, at) => stack(
      ...place(finding, desktop),
      ...(history ? [] : [row(button("Leave this file out", `publish-exclude:${project}:${at}`))]),
    )),
    ...(shown.more ? [text("There are more. Check again after these.", "muted")] : []),
    ...(history ? [text("This is already in a commit, so leaving the file out would not remove it. Remove it from the history, then check again.")] : []),
    row(press("Check again", "recheck", project, "primary"), press("Change", "change", project, "quiet"), discard(project)),
  ];
}

function stopped(project: string, shown: Publish): readonly Tree[] {
  const again = press("Try again", shown.step === "lines" ? "recheck" : "continue", project, "primary");
  const unmade = shown.full_name === null && (shown.step === "lines" || shown.step === "committed");
  const made = shown.step === "created" && shown.full_name !== null;
  return [
    ...(shown.stopped === null ? [] : [notice(sentence(shown.stopped))]),
    ...(made ? [text(`${clean(shown.full_name ?? "")} is on GitHub. Your files may not all be there yet.`)] : []),
    ...(shown.step === "creating" ? [text("The repository may already be on GitHub.", "muted")] : []),
    row(
      again,
      ...(unmade ? [press("Change", "change", project, "quiet")] : []),
      discard(project),
    ),
  ];
}

function finished(shown: Publish): readonly Tree[] {
  const name = clean(shown.full_name ?? "");
  const gone = shown.stopped === "github_repo_not_found" || shown.stopped === "github_repo_changed";
  return [
    ...(gone ? [] : [notice(`This project is on GitHub as ${name}.`, "success")]),
    text(`https://github.com/${name}`, "muted"),
    ...(shown.stopped === null ? [] : [notice(sentence(shown.stopped), "warning")]),
  ];
}

function inProgress(project: string, open: Open, shown: Publish, desktop: boolean): readonly Tree[] {
  if (shown.busy) {
    return [row(el({ kind: "status_chip", tone: "accent", text: "Working" }), text(BUSY[shown.step])),
      text("You can leave this page; it carries on.", "muted")];
  }
  if (shown.step === "done") return finished(shown);
  if (open.discarding) {
    return [text("Discard this publish?"),
      ...(shown.full_name === null ? [] : [text(`${clean(shown.full_name)} stays on GitHub.`, "muted")]),
      row(press("Discard", "discard-yes", project, "danger"), press("Keep it", "keep", project))];
  }
  if (shown.step === "lines" && shown.ready && shown.plan !== null) return approval(project, shown, shown.plan);
  if (shown.step === "blocked") return blocked(project, shown, desktop);
  return stopped(project, shown);
}

/** What a discarded publish left on GitHub. Inputs: why it stopped and the repository's name. */
function leftBehind(stopped: string | null, name: string): string {
  if (stopped === "github_publish_left_pushed") return `Your files are on GitHub in ${name}. Delete it there if you don't want it.`;
  if (stopped === "github_publish_left_maybe_pushed") return `${name} may hold your files. Check on GitHub, and delete it if you don't want it.`;
  if (stopped === "github_publish_left_maybe") return `${name} may be on GitHub. Check there, and delete it if you don't want it.`;
  return `The empty repository ${name} is still on GitHub. Delete it there if you don't want it.`;
}

async function unpublished(host: Host, project: string, shown: Publish): Promise<readonly Tree[]> {
  const left = shown.left === null ? [] : [notice(leftBehind(shown.stopped, clean(shown.left)), "warning")];
  const offer = await prompt(host, project);
  if (!offer.ok || !offer.value) return [...left, row(press("Publish to GitHub", "open", project, "quiet"))];
  return [
    ...left,
    text("This project is not on GitHub. Publish it?"),
    row(press("Publish", "open", project, "primary"), press("Not now", "later", project), press("Don't ask again", "never", project, "quiet")),
  ];
}

/** Draws the publish card of a project's Overview. Inputs: the bound host and the render input,
 * whose target names the project. Output: the reply. */
export async function publishPage(host: Host, input: RenderInput): Promise<RenderReply> {
  if (input.target.kind !== "project") return reply(stack(), KINDS);
  const project = input.target.id;
  const open = openOf(project);
  const read = await publish(host, project);
  open.shown = read.ok ? read.value : null;
  if (!read.ok) {
    return reply(card(heading("GitHub"), el({ kind: "load_error", text: "Couldn't load this project's publishing." })), KINDS);
  }
  const shown = read.value;
  const body = open.form !== null
    ? await formCard(host, project, open.form)
    : shown.step === "not_started" ? await unpublished(host, project, shown) : inProgress(project, open, shown, input.client === "desktop");
  return reply(card(heading("GitHub"), ...(open.note === "" ? [] : [notice(sentence(open.note))]), ...body), KINDS);
}

async function carry(host: Host, verb: string, project: string, at: string, open: Open, inputs: Readonly<Record<string, string>>): Promise<Result<unknown> | null> {
  const shown = open.shown;
  if (verb === "later") return answerPrompt(host, project, "not_now");
  if (verb === "never") return answerPrompt(host, project, "never");
  if (verb === "recheck") return publishRecheck(host, project);
  if (verb === "continue") return publishContinue(host, project);
  if (verb === "discard-yes") return publishDiscard(host, project);
  if (verb === "start") {
    const plan = readPlan(inputs);
    const done = await publishStart(host, project, plan);
    open.form = done.ok ? null : plan;
    return done;
  }
  if (verb === "exclude") {
    const finding = shown?.findings[Number(at)];
    return finding === undefined ? null : publishExclude(host, project, finding.path);
  }
  if (verb !== "approve" || shown === null || shown.plan === null) return null;
  const plan = shown.plan;
  return publishApprove(host, project, shown.account ?? "", target(plan), plan.is_private, plan.description,
    plan.docs, shown.sends, shown.older, shown.older_count, inputs["lines"] ?? shown.lines);
}

/** Carries out one press of the publish card. Inputs: the bound host, the action id and the
 * form's inputs. Output: none. */
export async function publishAct(host: Host, id: string, inputs: Readonly<Record<string, string>>): Promise<void> {
  const [name = "", project = "", at = ""] = id.split(":");
  const verb = name.slice("publish-".length);
  const open = openOf(project);
  open.note = "";
  open.discarding = verb === "discard";
  if (verb === "cancel") open.form = null;
  if (verb === "change") open.form = open.shown?.plan ?? "new";
  if (verb === "open" || verb === "change") {
    open.form ??= "new";
    await ownersLoad(host);
    return;
  }
  const done = await carry(host, verb, project, at, open, inputs);
  if (done !== null && !done.ok && codeOf(done.refusal) !== "owner_declined") open.note = codeOf(done.refusal);
}
