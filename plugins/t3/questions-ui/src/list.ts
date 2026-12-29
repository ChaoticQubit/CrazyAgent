import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { list } from "../../../../crates/sdk/ts/src/generated/questions.ts";
import type { Question, QuestionPage, Read } from "../../../../crates/sdk/ts/src/generated/questions.ts";
import { actionable, button, clean, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { ago, askerTitle, codeOf, prose, refusalLine, statusChip } from "./words.ts";

type View = {
  project: string;
  after: bigint | null;
  note: string;
  waiting: readonly Read[];
  askers: ReadonlyMap<string, string>;
  suggested: Set<string>;
  single: ReadonlySet<string>;
  commenting: Set<string>;
};

const fresh = (project: string): View => ({
  project, after: null, note: "", waiting: [], askers: new Map(), suggested: new Set(), single: new Set(), commenting: new Set(),
});

export const view: View = fresh("");

/** The events that draw the page again. */
export const KINDS = ["questions.QuestionAsked", "questions.QuestionSettled"];

/** Forgets what belongs to another project's page. Input: the project now drawn. */
export function enter(project: string): void {
  if (view.project === project) return;
  Object.assign(view, fresh(project));
}

/** Whether a question is answered in its own terminal and on no page. Input: the question. */
export const fromTerminal = (question: Question): boolean => question.asker.startsWith("terminal:");

/** The words of one option as a short mark of 16 hex digits (FNV-1a). */
function mark(words: string): string {
  let hash = 0xcbf29ce484222325n;
  for (let at = 0; at < words.length; at += 1) hash = BigInt.asUintN(64, (hash ^ BigInt(words.charCodeAt(at))) * 0x100000001b3n);
  return hash.toString(16).padStart(16, "0");
}

/** One switch per option, off until the owner turns it on. The client holds what is on, under
 * an id of the question, its version and the option's place and words. */
function choices(question: Question, key: string): { readonly ids: readonly string[]; readonly tree: Tree } {
  const ids = question.options.map((option, at) => `pick-${key}-${at}-${mark(option)}`);
  const rows = question.options.map((option, at) => el(
    { kind: "list_row", action: null },
    el({ kind: "switch", id: ids[at]!, label: option === question.recommended ? `${clean(option)} (recommended)` : clean(option), on: false }),
  ));
  return { ids, tree: el({ kind: "list", selectable: false }, ...rows) };
}

function form(question: Question): { readonly ids: readonly string[]; readonly trees: readonly Tree[] } {
  const key = `${question.id}.${question.version}`;
  const typing = question.kind === "text";
  const trees: Tree[] = [];
  const offered = typing ? null : choices(question, key);
  const ids = offered?.ids ?? [];
  if (offered !== null) trees.push(text(question.kind === "multi" ? "Pick any" : "Pick one", "muted"), offered.tree);
  const suggestion = typing ? question.recommended : null;
  if (suggestion !== null) {
    trees.push(row(text(`Suggested: ${clean(suggestion)}`, "muted"), button("Use suggested answer", `suggest:${question.id}`)));
  }
  const commenting = view.commenting.has(key);
  if (!typing) {
    trees.push(row(button(commenting ? "Remove comment" : "Add a comment", `comment:${key}`, [], { look: "quiet", icon: "message-square" })));
  }
  if (!typing && !commenting) return { ids, trees };
  const value = suggestion !== null && view.suggested.has(String(question.id)) ? prose(suggestion) : "";
  trees.push(el({ kind: "field", id: `note-${key}`, label: typing ? "Your answer" : "Your comment", value, multiline: true }));
  return { ids: [...ids, `note-${key}`], trees };
}

/** One question with its choices, Answer and Dismiss. Inputs: the question and now. Output:
 * the card. */
export function card(question: Question, now: number): Tree {
  const chip = statusChip(question);
  const body: Tree[] = [
    row(heading(askerTitle(question)), el({ kind: "status_chip", text: chip.word, tone: chip.tone })),
    text(ago(Number(question.created), now), "muted"),
    text(prose(question.question)),
  ];
  if (question.context !== null) {
    body.push(el({ kind: "fold", title: "Context", open: false }, text(prose(question.context), "muted")));
  }
  if (question.status === "pending") {
    const target = `${question.id}:${question.version}`;
    const dismissal = button("Dismiss", `dismiss:${target}`, [], { look: "quiet" });
    if (fromTerminal(question)) {
      body.push(text("Answer it in that agent's terminal. It is marked answered here when the question leaves the screen.", "muted"), row(dismissal));
    } else {
      const drawn = form(question);
      body.push(...drawn.trees, row(button("Answer", `answer:${target}`, drawn.ids, { look: "primary" }), dismissal));
    }
  } else if (question.answer !== null) {
    body.push(text(`Answer: ${prose(question.answer)}`));
  }
  return el({ kind: "card", action: null }, ...body);
}

/** Keeps what a press on these questions needs: who asked each, and which take one pick.
 * Input: the questions drawn. */
export function remember(items: readonly Question[]): void {
  view.askers = new Map(items.map((item) => [String(item.id), item.asker]));
  view.single = new Set(items.filter((item) => item.kind === "single").map((item) => `${item.id}.${item.version}`));
}

function body(page: QuestionPage, now: number): Tree[] {
  const waiting = page.items.filter((item) => item.status === "pending");
  view.waiting = waiting.map((item) => ({ id: item.id, version: item.version }));
  remember(page.items);
  const parts: Tree[] = [];
  if (page.items.length === 0) {
    parts.push(
      el({ kind: "empty", text: "No questions yet" }),
      text("When the master, a sub-agent or a CrazyAgent step needs a decision from you, its question waits here.", "muted"),
    );
  }
  if (waiting.length >= 2) {
    parts.push(row(text(`${waiting.length} questions wait for you.`, "muted"), button("Dismiss all", "dismiss-all")));
  }
  parts.push(...page.items.map((item) => card(item, now)));
  const pager: Tree[] = [];
  if (view.after !== null) pager.push(button("Newest questions", "newest"));
  if (page.next !== null && actionable(String(page.next))) pager.push(button("Show older questions", `older:${page.next}`));
  if (pager.length > 0) parts.push(row(...pager));
  return parts;
}

/** One project's questions page. Inputs: the bound host and the project. Output: the reply. */
export async function questions(host: Host, project: string): Promise<RenderReply> {
  enter(project);
  const read = await list(host, project, view.after);
  const note = view.note === "" ? [] : [el({ kind: "notice", text: view.note, tone: "accent" })];
  if (!read.ok) {
    return reply(stack(
      heading("Questions"),
      ...note,
      el({ kind: "load_error", text: `Couldn't load questions. ${refusalLine(codeOf(read.refusal))}` }),
      button("Try again", "retry"),
    ), KINDS);
  }
  return reply(stack(heading("Questions"), ...note, ...body(read.value, Date.now())), KINDS);
}
