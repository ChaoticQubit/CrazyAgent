import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { addItem, bundle, deleteItem, item as readItem, items } from "../../../../crates/sdk/ts/src/generated/context.ts";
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
  picked: Item | null;
  asked: Item | null;
  failed: string;
  note: string;
  name: string;
  body: string;
  turn: number;
};

const fresh = (project: string): Held => ({
  project, after: null, rows: [], picked: null, asked: null, failed: "", note: "", name: "", body: "", turn: 0,
});

let held = fresh("");

async function given(host: Host, project: string): Promise<Tree> {
  const read = await bundle(host, project, 0n, TEXT_BYTES_MAX);
  if (!read.ok) return el({ kind: "notice", text: failure("What agents get could not be read.", read.refusal), tone: "danger" });
  const value = read.value.items.join("");
  if (value.trim() === "") return text("Agents get no instructions from you now.", "muted");
  return stack(...parts(shown(value)).map((part) => text(part)));
}

function size(count: number): string {
  return count < 1_024 ? `${count} bytes` : `${Math.round(count / 1_024)} KB`;
}

/** The open item's name, its Delete and its text, drawn as plain text only. */
async function shownItem(host: Host, project: string, item: Item): Promise<Tree> {
  const head = row(heading(clean(item.id)), button("Delete", "delete"));
  const read = await readItem(host, project, item.from, item.id);
  if (!read.ok) return el({ kind: "card" }, head, el({ kind: "notice", text: failure("Couldn't open this item.", read.refusal), tone: "danger" }));
  const value = shown(read.value.chunks.join(""));
  const body = value.trim() === "" ? [text("This item is empty.", "muted")] : parts(value).map((part) => text(part));
  if (read.value.cut) body.unshift(el({ kind: "notice", text: "This item is long. Only its first 16 KB are shown.", tone: "warning" }));
  return el({ kind: "card" }, head, ...body);
}

/** The items on the left and the open one on the right: the picked one, else the first. The
 * last child is the fold that adds an item. */
async function listed(host: Host, project: string, add: Tree): Promise<Tree> {
  const fold = (open: boolean) => el({ kind: "fold", title: "Add item", open }, add);
  const page = await items(host, project, held.after);
  if (!page.ok) {
    held.rows = [];
    return stack(el({ kind: "load_error", text: failure("Couldn't load the context items.", page.refusal) }), button("Try again", "retry"), fold(false));
  }
  held.rows = page.value.items.map((item) => ({ from: item.from, id: item.id }));
  const open = held.rows.find((item) => item.from === held.picked?.from && item.id === held.picked.id) ?? held.rows[0] ?? null;
  held.picked = open;
  if (open === null && held.after === null) {
    return stack(el({ kind: "empty", text: "Nothing here yet" }), text("Agents can search the items listed here.", "muted"), fold(true));
  }
  const rows = page.value.items.map((item, at) => el(
    { kind: "list_row", action: { id: `pick:${at}` }, current: item.from === open?.from && item.id === open.id },
    text(clean(item.id)),
    text(`${item.from === OWN ? "Added by you" : `From ${clean(item.from)}`}, ${size(item.bytes)}`, "muted"),
  ));
  const pager: Tree[] = [];
  if (held.after !== null) pager.push(button("First items", "first"));
  if (page.value.more) pager.push(button("More items", "more"));
  const left = stack(el({ kind: "list", selectable: true }, ...rows), row(...pager), fold(false));
  const right = open === null ? stack() : await shownItem(host, project, open);
  return el({ kind: "split", direction: "row", ratio: 33 }, left, right);
}

/** Draws a project's Context tab: its context items with the open one's text and delete, the
 * add form in a fold, and the instructions its agents get. Inputs: the host and the project.
 * Output: the tree. */
export async function context(host: Host, project: string): Promise<Tree> {
  if (held.project !== project) held = fresh(project);
  const tree: Tree[] = [heading("Context")];
  if (held.failed !== "") tree.push(el({ kind: "notice", text: held.failed, tone: "danger" }));
  if (held.note !== "") tree.push(el({ kind: "notice", text: held.note, tone: "success" }));
  const ids = [`name.turn${held.turn}`, `body.turn${held.turn}`];
  const add = el(
    { kind: "form", id: "add", label: "Add item", submit: { id: "add", inputs: ids } },
    el({ kind: "field", id: ids[0], label: "Name", value: clean(held.name), multiline: false }),
    el({ kind: "field", id: ids[1], label: "Text agents can search", value: parts(shown(held.body))[0] ?? "", multiline: true }),
  );
  tree.push(
    await listed(host, project, add),
    heading("What agents get"),
    await given(host, project),
    row(button("Edit instructions", `go:project:process:${project}`)),
  );
  if (held.asked !== null) {
    tree.push(el(
      { kind: "dialog", title: `Delete ${clean(held.asked.id)}?`, close: "keep" },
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
  const name = (inputs[`name.turn${held.turn}`] ?? "").trim();
  const body = inputs[`body.turn${held.turn}`] ?? "";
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
      held.picked = { from: OWN, id: name };
      held.name = "";
      held.body = "";
      held.turn += 1;
    }
  }
}

/** Runs a Context tab action: add, pick, delete then confirm or keep, and the pages. Inputs: the
 * host, the action id and the fields it sent. Output: none. */
export async function act(host: Host, id: string, inputs: Readonly<Record<string, string>>): Promise<void> {
  held.note = "";
  held.failed = "";
  if (id === "add") await add(host, inputs);
  else if (id.startsWith("pick:")) held.picked = held.rows[Number(id.slice("pick:".length))] ?? held.picked;
  else if (id === "delete") held.asked = held.picked;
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
