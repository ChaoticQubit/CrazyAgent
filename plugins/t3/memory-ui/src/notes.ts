import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Note } from "../../../../crates/sdk/ts/src/generated/memory.ts";

export type Places = ReadonlyMap<string, string>;

/** A note's words as a page draws and edits them. Input: the words. Output: them with each
 * tab as four spaces. */
export function shown(words: string): string {
  return words.replace(/\t/gu, "    ");
}

function moves(note: Note, here: string | null, places: Places): Tree[] {
  if (note.project !== null) return [button("Use in every project", `place:${note.id}:every`, [], { look: "quiet" })];
  if (here !== null) return [button("Keep to this project", `place:${note.id}:here`, [], { look: "quiet" })];
  return places.size === 0 ? [] : [button("Move to a project", `move:${note.id}`, [], { look: "quiet" })];
}

function card(note: Note, here: string | null, places: Places): Tree {
  const waiting = note.state === "waiting";
  const place = note.project === null ? "Every project" : note.project === here ? "This project" : places.get(note.project) ?? "A project";
  const ways = waiting
    ? [
      button("Save", `approve:${note.id}`, [], { look: "primary" }),
      button("Edit first", `edit:${note.id}`),
      button("Dismiss", `remove:${note.id}`, [], { look: "quiet" }),
    ]
    : [
      button("Edit", `edit:${note.id}`, [], { look: "quiet" }),
      ...moves(note, here, places),
      button("Delete", `delete:${note.id}`, [], { look: "quiet" }),
    ];
  return el(
    { kind: "card" },
    stack(
      text(shown(note.text)),
      ...(waiting ? [text(clean(`For: ${place}`), "muted")] : []),
      ...(note.from === null ? [] : [text(clean(`From ${note.from}`), "muted")]),
      ...(note.left_out ? [text("Left out of what new agents start with: no room. A search still finds it.", "warning")] : []),
      row(...ways),
    ),
  );
}

/** The notes of one page under a heading for each place, the waiting ones first. Inputs: the
 * notes in the order read, the project looked at, null for every project, and the names of
 * the projects. Output: the trees. */
export function groups(notes: readonly Note[], here: string | null, places: Places): Tree[] {
  const drawn: Tree[] = [];
  let last = "";
  for (const note of notes) {
    const scope = note.state === "waiting" ? "waiting" : `in ${JSON.stringify(note.project)}`;
    const title = note.state === "waiting" ? "Waiting for you"
      : note.project === null ? "Every project"
        : note.project === here ? "This project" : clean(places.get(note.project) ?? "A project");
    if (scope !== last) drawn.push(heading(title));
    last = scope;
    drawn.push(card(note, here, places));
  }
  return drawn;
}
