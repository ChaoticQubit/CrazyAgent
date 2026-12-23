import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { list } from "../../../../crates/sdk/ts/src/generated/questions.ts";
import type { Question, QuestionPage, Read } from "../../../../crates/sdk/ts/src/generated/questions.ts";
import { actionable, button, clean, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { ago, askerLabel, codeOf, prose, refusalLine, statusChip } from "./words.ts";

type View = {
  project: string;
  after: bigint | null;
  note: string;
  waiting: readonly Read[];
  askers: ReadonlyMap<string, string>;
  suggested: Set<string>;
};

export const view: View = { project: "", after: null, note: "", waiting: [], askers: new Map(), suggested: new Set() };

/** Forgets what belongs to another project's page. Input: the project now drawn. */
export function enter(project: string): void {
  if (view.project === project) return;
  Object.assign(view, { project, after: null, note: "", waiting: [], askers: new Map(), suggested: new Set() });
}

const fromTerminal = (question: Question): boolean => question.asker.startsWith("terminal:");

function inputs(question: Question): { readonly ids: readonly string[]; readonly trees: readonly Tree[] } {
  const key = `${question.id}.${question.version}`;
  const recommended = (option: string): string =>
    clean(option === question.recommended ? `${option} (Recommended)` : option);
  const trees: Tree[] = [];
  const ids: string[] = [];
  if (question.kind === "single") {
    const choices = [{ value: "none", label: "No pick" }, ...question.options.map((option, at) => ({ value: String(at), label: recommended(option) }))];
    trees.push(el({ kind: "select", id: `pick-${key}`, label: "Pick one", choices, selected: 0 }));
    ids.push(`pick-${key}`);
  }
  if (question.kind === "multi") {
    trees.push(text("Pick any", "muted"));
    question.options.forEach((option, at) => {
      trees.push(el({ kind: "switch", id: `pick-${key}-${at}`, label: recommended(option), on: false }));
      ids.push(`pick-${key}-${at}`);
    });
  }
  const typing = question.kind === "text";
  const suggestion = typing ? question.recommended : null;
  if (suggestion !== null) {
    trees.push(row(text(`Suggested: ${clean(suggestion)}`, "muted"), button("Use suggested answer", `suggest:${question.id}`)));
  }
  const value = suggestion !== null && view.suggested.has(String(question.id)) ? prose(suggestion) : "";
  trees.push(el({ kind: "field", id: `note-${key}`, label: typing ? "Your answer" : "Add a comment", value, multiline: true }));
  ids.push(`note-${key}`);
  return { ids, trees };
}

function card(question: Question, now: number): Tree {
  const chip = statusChip(question);
  const body: Tree[] = [
    row(heading(askerLabel(question.asker)), el({ kind: "status_chip", text: chip.word, tone: chip.tone })),
    text(ago(Number(question.created), now), "muted"),
    text(prose(question.question)),
  ];
  if (question.context !== null) body.push(text("Context", "muted"), text(prose(question.context), "muted"));
  if (question.status === "pending") {
    const target = `${question.id}:${question.version}`;
    const dismissal = button("Dismiss", `dismiss:${target}`);
    if (fromTerminal(question)) {
      body.push(text("Answer it in that agent's terminal. It is marked answered here when the question leaves the screen.", "muted"), dismissal);
    } else {
      const form = inputs(question);
      body.push(...form.trees, row(button("Answer", `answer:${target}`, form.ids), dismissal));
    }
  } else if (question.answer !== null) {
    body.push(text(`Answer: ${prose(question.answer)}`));
  }
  return el({ kind: "card", action: null }, ...body);
}

function body(page: QuestionPage, now: number): Tree[] {
  const waiting = page.items.filter((item) => item.status === "pending");
  view.waiting = waiting.map((item) => ({ id: item.id, version: item.version }));
  view.askers = new Map(page.items.map((item) => [String(item.id), item.asker]));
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
    ));
  }
  return reply(stack(heading("Questions"), ...note, ...body(read.value, Date.now())));
}
