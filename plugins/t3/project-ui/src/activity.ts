import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { activity } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import type { Activity, ActivityList } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { actionable, button, clean, el, heading, list, listRow, row, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { ago } from "../../questions-ui/src/words.ts";
import { codeOf } from "./common.ts";

const PAGE_ROWS = 64;
const GOAL_ROWS = 8;
const UNNAMED = "Without a goal";
const ICONS: { readonly [kind: string]: string } = {
  started: "zap", resumed: "refresh-cw", finished: "circle-check", failed: "circle-x", stopped: "circle-stop",
  accepted: "check", undone: "refresh-cw", discarded: "x", restored: "inbox",
  run_started: "search", run_saved: "file-text", run_failed: "circle-x",
  landing_finished: "check", landing_undone: "refresh-cw", files_kept: "inbox", files_left: "circle-x", index_left: "circle-x",
  not_accepted: "circle-x", end_unknown: "circle-x",
};

type Goal = { readonly goal: string; readonly rows: Activity[] };

let project: string | null = null;
let timeline = false;
let skip = 0;
let goals: string[] = [];
let whole = new Set<string>();
let newest: Activity | undefined;

const nameOf = (item: Activity): string => clean(item.goal) || UNNAMED;

/** The rows grouped under their goal. Input: the rows, newest first. Output: the goals, the one
 * with the newest row first. */
function grouped(items: readonly Activity[]): Goal[] {
  const found = new Map<string, Activity[]>();
  for (const item of items) {
    const rows = found.get(nameOf(item));
    if (rows === undefined) found.set(nameOf(item), [item]);
    else rows.push(item);
  }
  return [...found].map(([goal, rows]) => ({ goal, rows }));
}

/** One row, with the way to Changes on the newest accept alone. Inputs: the row, the project,
 * the time now and the goal when the row must name it. Output: the row. */
function line(item: Activity, id: string, now: number, goal: string | null): Tree {
  const when = ago(Number(item.at_ms), now);
  const leads = item === newest && actionable(id)
    ? [button("Open Changes", `go:project:changes:${id}`)]
    : [];
  return listRow(ICONS[item.kind] ?? "clock", row(
    text(clean(item.text)),
    text(goal === null ? when : `${when} · ${goal}`, "muted"),
    ...leads,
  ));
}

function folded(group: Goal, at: number, id: string, now: number, part: boolean): Tree {
  const count = group.rows.length;
  const all = whole.has(group.goal);
  const items = `${count} ${count === 1 ? "item" : "items"}${part ? " on this page" : ""}`;
  const last = skip === 0 ? ` · last ${ago(Number(group.rows[0]!.at_ms), now).toLowerCase()}` : "";
  return el(
    { kind: "fold", title: `${group.goal} · ${items}${last}`, open: true },
    list(...(all ? group.rows : group.rows.slice(0, GOAL_ROWS)).map((item) => line(item, id, now, null))),
    ...(all || count <= GOAL_ROWS ? [] : [button(`Show all (${count})`, `activity:all:${at}`)]),
  );
}

function rows(read: ActivityList, id: string, now: number): Tree[] {
  if (read.items.length === 0) return [text("Nothing has happened here yet.", "muted")];
  newest = read.items.find((item) => item.kind === "accepted");
  if (timeline) return [list(...read.items.map((item) => line(item, id, now, nameOf(item))))];
  const found = grouped(read.items);
  goals = found.map((each) => each.goal);
  return found.map((group, at) => folded(group, at, id, now, read.more || skip > 0));
}

/** What happened in one project, by goal or as a timeline, one page of the host's rows at a
 * time. Inputs: the host and the project id. Output: the card. */
export async function activityCard(host: Host, id: string): Promise<Tree> {
  if (id !== project) {
    project = id;
    timeline = false;
    skip = 0;
    whole = new Set();
  }
  const read = await activity(host, id, skip);
  if (!read.ok) {
    const words = `Couldn't load the activity. (${clean(codeOf(read.refusal))})`;
    return el({ kind: "card" }, heading("Activity"), el({ kind: "load_error", text: words }), button("Try again", "retry"));
  }
  const pages = [
    ...(skip === 0 ? [] : [button("Newer", "activity:newer")]),
    ...(read.value.more ? [button("Older", "activity:older")] : []),
  ];
  const view = el({
    kind: "segmented", id: "activity", label: "Activity",
    choices: [{ value: "goals", label: "By goal" }, { value: "timeline", label: "Timeline" }],
    selected: timeline ? 1 : 0, change: { id: "activity:view", inputs: ["activity"] },
  });
  return el(
    { kind: "card" },
    heading("Activity"),
    ...(read.value.items.length === 0 ? [] : [view]),
    ...rows(read.value, id, Date.now()),
    ...(pages.length === 0 ? [] : [row(...pages)]),
  );
}

/** Carries out one "activity:" action of the card last drawn. Inputs: the action id and the
 * named inputs. Output: none. */
export function activityAct(id: string, inputs: { readonly [key: string]: string }): void {
  if (id === "activity:view") timeline = inputs.activity === "timeline";
  if (id === "activity:older") skip += PAGE_ROWS;
  if (id === "activity:newer") skip = Math.max(0, skip - PAGE_ROWS);
  const goal = id.startsWith("activity:all:") ? goals[Number(id.slice("activity:all:".length))] : undefined;
  if (goal !== undefined) whole.add(goal);
}
