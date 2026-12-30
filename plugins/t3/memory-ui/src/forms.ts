import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Places } from "./notes.ts";
import type { Imported } from "../../../../crates/sdk/ts/src/generated/memory.ts";

/** A place a new or a moved note can go: its name and its project, null for every project. */
export type Place = readonly [string, string | null];

export type Form =
  | { readonly kind: "add"; readonly typed: string; readonly picked: string }
  | { readonly kind: "edit"; readonly id: string; readonly stored: string; readonly typed: string }
  | { readonly kind: "move"; readonly id: string }
  | { readonly kind: "from" }
  | { readonly kind: "found"; readonly project: string; readonly folder: string; readonly found: Imported; readonly unread: readonly string[] };

/** The most choices one list of a page holds. */
const CHOICES_MAX = 64;

/** The places offered. Inputs: the project looked at, null for every project, and the names
 * of the projects. Output: for a project it and every project, else every project and then
 * each project. */
export function offered(here: string | null, places: Places): readonly Place[] {
  if (here !== null) return [["This project", here], ["Every project", null]];
  const each = [...places].map(([id, name]): Place => [name, id]);
  return [["Every project", null], ...each.slice(0, CHOICES_MAX - 1)];
}

/** What a list's choice sends back: the place itself, never its position. Input: the
 * project, null for every project. Output: the choice. */
export function choice(project: string | null): string {
  return project === null ? "every" : `p:${project}`;
}

const select = (places: readonly Place[], picked: string): Tree => {
  const choices = places.map(([name, project]) => ({ value: choice(project), label: clean(name) }));
  return el({ kind: "select", id: "place", label: "For", choices, selected: Math.max(0, choices.findIndex((each) => each.value === picked)) });
};

/** The form that asks which project an import goes to. Inputs: the places offered and what
 * to say under it. Output: its card. */
function fromTree(places: readonly Place[], said: readonly Tree[]): Tree {
  const projects = places.filter(([, project]) => project !== null);
  return el(
    { kind: "card" },
    stack(
      heading("Import a folder of notes"),
      el({ kind: "form", id: "from", label: "Choose folder", submit: { id: "import-pick", inputs: ["place"] } }, select(projects, "")),
      ...said,
      text("Each markdown file becomes one note. You see the names before anything is saved.", "muted"),
      row(button("Cancel", "cancel", [], { look: "quiet" })),
    ),
  );
}

/** The form that is open, in a card. Inputs: the form, the places offered and what to say
 * under its button. Output: its tree. */
export function formTree(form: Exclude<Form, { readonly kind: "found" }>, places: readonly Place[], said: readonly Tree[]): Tree {
  if (form.kind === "from") return fromTree(places, said);
  const cancel = row(button("Cancel", "cancel", [], { look: "quiet" }));
  if (form.kind === "move") {
    const projects = places.filter(([, project]) => project !== null);
    return el(
      { kind: "card" },
      stack(
        heading("Move to a project"),
        el({ kind: "form", id: "move", label: "Move", submit: { id: "moved", inputs: ["place"] } }, select(projects, "")),
        ...said,
        cancel,
      ),
    );
  }
  const adding = form.kind === "add";
  return el(
    { kind: "card" },
    stack(
      heading(adding ? "Add a note" : "Edit the note"),
      el(
        { kind: "form", id: "write", label: "Save", submit: { id: "save", inputs: adding ? ["note", "place"] : ["note"] } },
        el({ kind: "field", id: "note", multiline: true, label: "Note", value: form.typed }),
        ...(adding ? [select(places, form.picked)] : []),
      ),
      ...said,
      text("Agents get the words exactly as written.", "muted"),
      cancel,
    ),
  );
}
