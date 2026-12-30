import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Places } from "./notes.ts";

/** A place a new or a moved note can go: its name and its project, null for every project. */
export type Place = readonly [string, string | null];

export type Form =
  | { readonly kind: "add"; readonly typed: string; readonly picked: number }
  | { readonly kind: "edit"; readonly id: string; readonly stored: string; readonly typed: string }
  | { readonly kind: "move"; readonly id: string };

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

const select = (choices: readonly Place[], selected: number): Tree =>
  el({ kind: "select", id: "place", label: "For", choices: choices.map(([name], at) => ({ value: String(at), label: clean(name) })), selected });

/** The form that is open, in a card. Inputs: the form, the places offered and what to say
 * under its button. Output: its tree. */
export function formTree(form: Form, places: readonly Place[], said: readonly Tree[]): Tree {
  const cancel = row(button("Cancel", "cancel", [], { look: "quiet" }));
  if (form.kind === "move") {
    const projects = places.filter(([, project]) => project !== null);
    return el(
      { kind: "card" },
      stack(
        heading("Move to a project"),
        el({ kind: "form", id: "move", label: "Move", submit: { id: "moved", inputs: ["place"] } }, select(projects, 0)),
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
