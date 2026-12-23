import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { addItem, bundle, deleteItem, items } from "../../../../crates/sdk/ts/src/generated/context.ts";
import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { bytes, failure, parts, PART_BYTES_MAX, shown, TEXT_BYTES_MAX } from "./text.ts";

/** The id the app gives this plugin, under which its added items are kept. */
const OWN = "context-ui";
/** The most pages of items one add reads to find a name already taken. */
const PAGES_MAX = 4;

type Item = { readonly from: string; readonly id: string };

type Held = {
  project: string;
  after: string | null;
  rows: readonly Item[];
  asked: Item | null;
  failed: string;
  note: string;
  name: string;
  body: string;
  turn: number;
};

const fresh = (project: string): Held => ({
  project, after: null, rows: [], asked: null, failed: "", note: "", name: "", body: "", turn: 0,
});

let held = fresh("");

async function given(host: Host, project: string): Promise<Tree> {
  const read = await bundle(host, project, 0n, TEXT_BYTES_MAX);
  if (!read.ok) return el({ kind: "notice", text: failure("What agents get could not be read.", read.refusal), tone: "danger" });
  const value = read.value.items.join("");
  if (value.trim() === "") return text("Agents get no instructions from you now.", "muted");
  return stack(...parts(shown(value)).map((part) => el({ kind: "markdown", text: part })));
}

async function listed(host: Host, project: string): Promise<Tree> {
  const page = await items(host, project, held.after);
  if (!page.ok) {
    held.rows = [];
    return stack(el({ kind: "load_error", text: failure("Couldn't load the context items.", page.refusal) }), button("Try again", "retry"));
  }
  held.rows = page.value.items.map((item) => ({ from: item.from, id: item.id }));
  if (page.value.items.length === 0 && held.after === null) {
    return stack(el({ kind: "empty", text: "Nothing here yet" }), text("Agents can search the items listed here.", "muted"));
  }
  const rows = page.value.items.map((item, at) => el(
    { kind: "list_row" },
    text(clean(item.id)),
    text(`From ${clean(item.from)}, ${item.bytes} bytes`, "muted"),
    button("Delete", `delete:${at}`),
  ));
  const pager: Tree[] = [];
  if (held.after !== null) pager.push(button("First items", "first"));
  if (page.value.more) pager.push(button("More items", "more"));
  return stack(el({ kind: "list", selectable: false }, ...rows), row(...pager));
}

/** Draws a project's Context tab: the instructions its agents get, its context items with
 * delete, and the add form. Inputs: the host and the project. Output: the tree. */
export async function context(host: Host, project: string): Promise<Tree> {
  if (held.project !== project) held = fresh(project);
  const tree: Tree[] = [heading("Context")];
  if (held.failed !== "") tree.push(el({ kind: "notice", text: held.failed, tone: "danger" }));
  if (held.note !== "") tree.push(el({ kind: "notice", text: held.note, tone: "success" }));
  tree.push(
    heading("What agents get"),
    await given(host, project),
    row(button("Edit instructions", `go:project:process:${project}`)),
    heading("Context items"),
    await listed(host, project),
  );
  const ids = [`name-${held.turn}`, `body-${held.turn}`];
  tree.push(el(
    { kind: "form", id: "add", label: "Add item", submit: { id: "add", inputs: ids } },
    el({ kind: "field", id: ids[0], label: "Name", value: clean(held.name), multiline: false }),
    el({ kind: "field", id: ids[1], label: "Text agents can search", value: parts(shown(held.body))[0] ?? "", multiline: true }),
  ));
  if (held.asked !== null) {
    tree.push(el(
      { kind: "dialog", title: `Delete ${clean(held.asked.id)}?` },
      text("Agents stop using it."),
      row(button("Cancel", "keep"), button("Delete", "confirm")),
    ));
  }
  return stack(...tree);
}

/** Whether this plugin already added an item of this name, read page by page. */
async function taken(host: Host, id: string): Promise<boolean> {
  let after: string | null = null;
  for (let page = 0; page < PAGES_MAX; page += 1) {
    const read = await items(host, held.project, after);
    if (!read.ok) return false;
    if (read.value.items.some((item) => item.from === OWN && item.id === id)) return true;
    const last = read.value.items.at(-1);
    if (!read.value.more || last === undefined) return false;
    after = `${last.from}/${last.id}`;
  }
  return false;
}

async function add(host: Host, inputs: Readonly<Record<string, string>>): Promise<void> {
  const name = (inputs[`name-${held.turn}`] ?? "").trim();
  const body = inputs[`body-${held.turn}`] ?? "";
  held.name = name;
  held.body = body;
  if (name === "" || body.trim() === "") {
    held.failed = "Give the item a name and some text.";
  } else if (bytes(body) > PART_BYTES_MAX) {
    held.failed = "This item is too long. An item can be up to 8 KB.";
  } else if (await taken(host, name)) {
    held.failed = "You already added an item with this name.";
  } else {
    const added = await addItem(host, held.project, name, body);
    if (!added.ok) held.failed = failure("Couldn't add the item.", added.refusal);
    else {
      held.note = "Item added.";
      held.name = "";
      held.body = "";
      held.turn += 1;
    }
  }
}

/** Runs a Context tab action: add, delete then confirm or keep, and the pages. Inputs: the
 * host, the action id and the fields it sent. Output: none. */
export async function act(host: Host, id: string, inputs: Readonly<Record<string, string>>): Promise<void> {
  held.note = "";
  held.failed = "";
  if (id === "add") await add(host, inputs);
  else if (id.startsWith("delete:")) held.asked = held.rows[Number(id.slice("delete:".length))] ?? null;
  else if (id === "keep") held.asked = null;
  else if (id === "confirm" && held.asked !== null) {
    const gone = await deleteItem(host, held.project, held.asked.from, held.asked.id);
    if (gone.ok) held.note = `${clean(held.asked.id)} deleted.`;
    else held.failed = failure("Couldn't delete the item.", gone.refusal);
    held.asked = null;
    held.after = null;
  } else if (id === "first") held.after = null;
  else if (id === "more") {
    const last = held.rows.at(-1);
    if (last !== undefined) held.after = `${last.from}/${last.id}`;
  }
}
