import { actionable, button, clean, el, heading, icon, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Hook, HookFolder, HookGroup, HookProblem, ListedHook } from "../../../../crates/sdk/ts/src/generated/packs.ts";

/** The events whose matcher only Claude Code uses, and those whose hooks Codex gives a few seconds. */
const NO_MATCHER = ["Interrupt"];
const BRIEF = ["Interrupt", "SessionEnd"];

/** A value cleaned in pieces, so nothing of what the owner approves is cut. */
const whole = (value: string): string => (value.match(/.{1,200}/gsu) ?? []).map((part) => clean(part)).join("");

/** What each kind of thing that is not taken is called to the owner, by its name. */
const PROBLEMS: Readonly<Record<string, (name: string) => string>> = {
  event: (name) => `There is no event called ${name}.`,
  field: (name) => `The field ${name} is not supported.`,
  type: (name) => name === "none" ? "A hook has no type." : `A hook has the type ${name}. Only commands can run.`,
  timeout: (name) => `A hook on ${name} needs a timeout of 1 to 600 whole seconds.`,
  no_command: (name) => `A hook on ${name} has no command.`,
  long: (name) => `A hook on ${name} is too long. A command can have 4096 bytes and a matcher 256.`,
  hidden: (name) => `A hook on ${name} has a line break, a hidden or right-to-left character, a blank that is not a plain space, or too many marks on one letter.`,
  matcher: (name) => `A hook on ${name} has a matcher. Claude Code ignores a matcher there, so remove it.`,
  variable: (name) => `A command uses ${name}, which would change it after you approve it.`,
  file: (name) => `${name} is named but is not in the app's copy.`,
  inline: () => "plugin.json holds hooks itself. Move them to hooks/hooks.json.",
  more: (name) => `And ${name} more.`,
};

function refusedLine(problem: HookProblem): string {
  const name = whole(problem.name);
  return PROBLEMS[problem.what]?.(name) ?? `${name} is not supported.`;
}

/** One hook's event, matcher, whole command and time. */
function facts(hook: Hook | ListedHook): readonly Tree[] {
  return [
    text(`When: ${whole(hook.event)}`),
    ...(hook.matcher === null ? [] : [text(`Matching: ${whole(hook.matcher)}`)]),
    text(`Runs: ${whole(hook.command)}`),
    ...(hook.timeout === null ? [] : [text(`Stopped after ${hook.timeout} s`, "muted")]),
  ];
}

/** Where Codex treats these hooks otherwise than Claude Code does. */
function codexLines(hooks: readonly (Hook | ListedHook)[], claudeOnly: readonly string[]): readonly Tree[] {
  const events = (test: (hook: Hook | ListedHook) => boolean): string =>
    [...new Set(hooks.filter(test).map((hook) => hook.event))].join(", ");
  const unmatched = events((hook) => hook.matcher !== null && NO_MATCHER.includes(hook.event));
  const brief = events((hook) => BRIEF.includes(hook.event));
  return [
    ...(claudeOnly.length === 0 ? [] : [`Only Claude Code runs hooks on ${claudeOnly.join(", ")}. Codex does not have ${claudeOnly.length === 1 ? "that event" : "those events"}.`]),
    ...(unmatched === "" ? [] : [`Codex ignores the matcher on ${unmatched}.`]),
    ...(brief === "" ? [] : [`Codex stops a hook on ${brief} after 3 seconds at most, or 1 second when it has no timeout.`]),
  ].map((line) => text(line, "muted"));
}

/** What a picked folder holds, before the owner approves it. Input: what was read of it and
 * the paths that are not in the app's copy. Output: the card. */
export function preview(found: HookFolder, out: readonly string[]): Tree {
  const taken = found.refused.length === 0;
  return el(
    { kind: "card" },
    stack(
      row(icon("plug"), heading(whole(found.name)), el({
        kind: "status_chip", text: taken ? "Needs approval" : "Can't be added", tone: taken ? "warning" : "danger",
      })),
      ...(found.description === "" ? [] : [text(whole(found.description), "muted")]),
      ...found.hooks.map((hook) => stack(...facts(hook))),
      ...codexLines(found.hooks, found.claude_only),
      ...(taken ? [] : [
        text("Nothing was added. These parts can't be used:"),
        ...found.refused.map((problem) => text(refusedLine(problem), "warning")),
      ]),
      ...(out.length === 0 ? [] : [text("Left out of the app's copy:", "muted"), ...out.map((line) => text(line, "muted"))]),
      row(
        ...(taken ? [button("Approve", "approve")] : []),
        button(taken ? "Cancel" : "Close", "leave", [], { look: "quiet" }),
      ),
    ),
  );
}

/** One switch of a group. Inputs: its group, the hook's place or "all", what it says, the
 * states for every project and here, and the project looked at. Output: the switch, or a line
 * when it is off for every project. */
function toggle(group: HookGroup, at: string, said: string, state: { readonly on: boolean; readonly on_here: boolean }, here: string | null): Tree {
  if (here !== null && !state.on) return text("Turned off for every project in Settings.", "muted");
  const id = `hook.${at}.${group.name}`;
  return el({
    kind: "switch", id, label: here === null ? said : `${said} in this project`, on: here === null ? state.on : state.on_here,
    change: { id: `hook:${group.name}:${at}`, inputs: [id] },
  });
}

/** One group's card: every hook whole, its switch, or why it does not run any more, and the
 * group's own switch. A group for every project, or one whose record cannot be read, is removed
 * in Settings only. Inputs: the group, the project looked at, none in
 * Settings, and the name of the group's project when known. Output: the card. */
export function groupCard(group: HookGroup, here: string | null, name?: string): Tree {
  if (!actionable(group.name)) return text("Hooks with an unreadable name are stored.", "warning");
  const remove = row(button("Remove", `hooks-remove:${group.name}`, [], { look: "quiet" }));
  if (group.hooks.length === 0) {
    return el({ kind: "card" }, stack(
      row(icon("plug"), heading(group.name), el({ kind: "status_chip", text: "Can't be read", tone: "danger" })),
      text(`What was saved of these hooks can't be read, so none of them runs. Remove them${here === null ? "" : " in Settings"} and add them again.`, "warning"),
      ...(here === null ? [remove] : []),
    ));
  }
  const runs = (state: { readonly on: boolean; readonly on_here: boolean }): boolean => state.on && state.on_here;
  const running = runs(group) ? group.hooks.filter((hook) => runs(hook) && hook.problem === null).length : 0;
  const [word, tone] = running === 0 ? ["Turned off", "muted"] as const
    : running < group.hooks.length ? ["Partly on", "warning"] as const : ["On", "success"] as const;
  const place = group.project === null ? "Every project" : here === null ? name ?? "One project" : "This project";
  return el(
    { kind: "card" },
    stack(
      row(icon("plug"), heading(group.name), el({ kind: "status_chip", text: word, tone })),
      el({ kind: "kv", rows: [{ key: "For", value: clean(place), tone: "normal" }] }),
      toggle(group, "all", "All on", group, here),
      ...group.hooks.map((hook, at) => stack(...facts(hook), hook.problem === null
        ? toggle(group, String(at), "On", hook, here)
        : text(`This hook does not run. ${refusedLine(hook.problem)} Remove these hooks and add them again.`, "warning"))),
      ...codexLines(group.hooks, group.claude_only),
      ...(here === null || group.project === here
        ? [remove] : []),
    ),
  );
}
