/** The most nodes one page may hold. */
export const NODES_MAX = 2_048;
/** The most levels from the root to the deepest node, the root counting as one. */
export const DEPTH_MAX = 16;
/** The most bytes one text value of a node may hold, as UTF-8. */
export const TEXT_BYTES_MAX = 8_192;
/** The most items one list inside a node, or the reply's kinds, may hold. */
export const ITEMS_MAX = 64;
/** The most characters one of a client's arrow glyphs may hold. */
export const ARROW_CHARS_MAX = 4;
/** The most bytes one field id, action id or event kind may hold. */
export const ID_BYTES_MAX = 192;
/** The widest a node may ask to be, in terminal cells. */
export const WIDTH_CELLS_MAX = 1_024;
/** The most bytes of an action name that leads an action id, before its `:` and target. */
export const ACTION_NAME_BYTES_MAX = 63;
/** The most bytes of an engine identity an action id may carry as its target. */
export const IDENTITY_BYTES_MAX = 128;
/** The line the TUI shows in place of a desktop-only view. */
export const DESKTOP_ONLY_LINE = "Open in the desktop app";

/** Which client asks a plugin for a page; a plugin may return different trees to each. */
export type Client = "desktop" | "tui";
/** One key and what it does, as a key list shows it. */
export type KeyHint = { readonly keys: string; readonly meaning: string };
/** The arrow glyphs a client draws, so a plugin writes arrows the way its client shows them. */
export type Arrows = {
  readonly left: string;
  readonly right: string;
  readonly up: string;
  readonly down: string;
};
/** The key a client names its shortcuts with: Cmd on the macOS desktop, Ctrl elsewhere. */
export type Modifier = "Cmd" | "Ctrl";
/** What a client hands a plugin's `render`: which client it is, its own screen's keys, its
 * arrow glyphs and its shortcut key. The host passes it through checkInput first. */
export type RenderInput = {
  readonly client: Client;
  readonly keys: readonly KeyHint[];
  readonly arrows: Arrows;
  readonly modifier: Modifier;
};
/** What an owner key or click asks `act` to do: a page-unique id and the input ids it takes. */
export type Action = { readonly id: string; readonly inputs?: readonly string[] };
/** One option of a select or segmented control: the value sent and the label shown. */
export type Choice = { readonly value: string; readonly label: string };
/** The colour role of a text, chip or notice, mapped by each client to its own theme. */
export type Tone = "normal" | "muted" | "accent" | "success" | "warning" | "danger";

/** The components a page is built from, mirroring the Rust `ui::Component`. Containers are
 * stack, list, list_row, card, dialog, drawer and tabs. `owner_confirmation` is reserved for
 * the clients and refused in any page. */
export type Component =
  | { readonly kind: "stack"; readonly direction: "row" | "column"; readonly gap: number }
  | { readonly kind: "heading"; readonly text: string }
  | { readonly kind: "text"; readonly text: string; readonly tone: Tone }
  | { readonly kind: "button"; readonly label: string; readonly action: Action;
      readonly key?: string | null }
  | { readonly kind: "list"; readonly selectable: boolean }
  | { readonly kind: "list_row"; readonly action?: Action | null }
  | { readonly kind: "card"; readonly action?: Action | null }
  | { readonly kind: "key_list"; readonly title: string; readonly rows: readonly KeyHint[];
      readonly key_width?: number | null }
  | { readonly kind: "field"; readonly id: string; readonly label: string;
      readonly value: string; readonly multiline: boolean }
  | { readonly kind: "select" | "segmented"; readonly id: string; readonly label: string;
      readonly choices: readonly Choice[]; readonly selected: number }
  | { readonly kind: "switch"; readonly id: string; readonly label: string;
      readonly on: boolean }
  | { readonly kind: "dialog" | "drawer"; readonly title: string }
  | { readonly kind: "tabs"; readonly id: string; readonly labels: readonly string[];
      readonly selected: number }
  | { readonly kind: "status_chip" | "notice"; readonly text: string; readonly tone: Tone }
  | { readonly kind: "empty" | "loading" | "load_error"; readonly text: string }
  | { readonly kind: "icon"; readonly name: string }
  | { readonly kind: "desktop_only"; readonly feature: "chart" | "terminal" | "graph";
      readonly title: string }
  | { readonly kind: "owner_confirmation" };

/** One node: its component, its children's indexes in drawing order, and an optional TUI-only
 * width hint in terminal cells (a box or column width; the desktop ignores it). */
export type Node = {
  readonly component: Component;
  readonly children?: readonly number[];
  readonly width?: number | null;
};
/** A page: a flat node table, children named by index, and the root's index. */
export type Page = { readonly nodes: readonly Node[]; readonly root: number };
/** What a plugin's `render` returns: the page and the event kinds that draw it again. */
export type RenderReply = { readonly page: Page; readonly kinds: readonly string[] };
declare const checked: unique symbol;
/** A page that passed checkReply. Only checkReply brands one, so drawing code that takes it
 * is never handed an unchecked page. */
export type CheckedPage = Page & { readonly [checked]: true };
/** Type-level pin that a plain Page is not a CheckedPage: this stops compiling if the brand
 * is ever dropped. */
export const PAGE_IS_NOT_CHECKED: Page extends CheckedPage ? never : true = true;
/** A reply that passed checkReply: its checked page and its kinds. */
export type CheckedReply = { readonly page: CheckedPage; readonly kinds: readonly string[] };
/** A checked reply, or the refusal code and the node it was found at. */
export type Verdict =
  | { readonly ok: true; readonly reply: CheckedReply }
  | { readonly ok: false; readonly code: string; readonly node: number | null };

/** How the TUI draws a component: like the desktop, not at all, or as one fixed line. */
export type TuiForm =
  | { readonly form: "drawn" | "nothing" }
  | { readonly form: "line"; readonly line: string };

type Spec =
  | "text" | "text?" | "id" | "u8" | "u8?" | "u16" | "bool" | "action" | "action?"
  | "rows" | "choices" | "labels" | readonly string[];

const TONES = ["normal", "muted", "accent", "success", "warning", "danger"] as const;
const SPECS: { readonly [kind: string]: { readonly [field: string]: Spec } } = {
  stack: { direction: ["row", "column"], gap: "u8" },
  heading: { text: "text" },
  text: { text: "text", tone: TONES },
  button: { label: "text", action: "action", key: "text?" },
  list: { selectable: "bool" },
  list_row: { action: "action?" },
  card: { action: "action?" },
  key_list: { title: "text", rows: "rows", key_width: "u8?" },
  field: { id: "text", label: "text", value: "text", multiline: "bool" },
  select: { id: "text", label: "text", choices: "choices", selected: "u16" },
  segmented: { id: "text", label: "text", choices: "choices", selected: "u16" },
  switch: { id: "text", label: "text", on: "bool" },
  dialog: { title: "text" },
  drawer: { title: "text" },
  tabs: { id: "text", labels: "labels", selected: "u16" },
  status_chip: { text: "text", tone: TONES },
  notice: { text: "text", tone: TONES },
  empty: { text: "text" },
  loading: { text: "text" },
  load_error: { text: "text" },
  icon: { name: "text" },
  desktop_only: { feature: ["chart", "terminal", "graph"], title: "text" },
  owner_confirmation: {},
};
const CONTAINERS: ReadonlySet<string> =
  new Set(["stack", "list", "list_row", "card", "dialog", "drawer", "tabs"]);
const INPUTS: ReadonlySet<string> = new Set(["field", "select", "segmented", "switch", "tabs"]);

/** Throws when a belief the checker relies on is false. Inputs: the belief and its name. */
function invariant(belief: boolean, name: string): asserts belief {
  if (!belief) {
    throw new Error(`ui invariant broken: ${name}`);
  }
}

invariant(ACTION_NAME_BYTES_MAX + 1 + IDENTITY_BYTES_MAX <= ID_BYTES_MAX,
  "an action id holds an action name, a colon and an engine identity");

type Bag = { readonly [key: string]: unknown };

/** Whether a value is a plain JSON object. Input: the value. Output: the answer. */
function isBag(value: unknown): value is Bag {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** Whether an object has exactly the wanted keys, the optional ones allowed to be missing.
 * Inputs: the object, the required keys and the optional keys. Output: the answer. */
function hasKeys(bag: Bag, required: readonly string[], optional: readonly string[]): boolean {
  const keys = Object.keys(bag);
  return required.every((key) => key in bag)
    && keys.every((key) => required.includes(key) || optional.includes(key));
}

/** The UTF-8 byte length of a string, or -1 when it holds a lone surrogate, which no Rust
 * string can hold. Input: the string. Output: the length or -1. */
export function utf8Bytes(text: string): number {
  let bytes = 0;
  for (let index = 0; index < text.length; index += 1) {
    const unit = text.charCodeAt(index);
    if (unit < 0x80) bytes += 1;
    else if (unit < 0x800) bytes += 2;
    else if (unit >= 0xd800 && unit <= 0xdbff) {
      const next = text.charCodeAt(index + 1);
      if (!(next >= 0xdc00 && next <= 0xdfff)) return -1;
      bytes += 4;
      index += 1;
    } else if (unit >= 0xdc00 && unit <= 0xdfff) return -1;
    else bytes += 3;
  }
  invariant(bytes >= text.length, "utf8 length covers every unit");
  return bytes;
}

/** Whether a value is a string any Rust string can hold. Input: the value. Output: the answer. */
function isText(value: unknown): value is string {
  return typeof value === "string" && utf8Bytes(value) >= 0;
}

/** Whether a value is an integer in [0, max]. Inputs: the value and the max. Output: answer. */
function isUint(value: unknown, max: number): value is number {
  return typeof value === "number" && Number.isInteger(value) && value >= 0 && value <= max;
}

/** Whether a value is an array with no missing entry whose every item passes a test.
 * `every` visits only present entries, so a count of the visits below the length is a hole.
 * Inputs: the value and the test. Output: the answer. */
function isArrayOf(value: unknown, item: (each: unknown) => boolean): value is unknown[] {
  if (!Array.isArray(value)) return false;
  let visited = 0;
  const passed = value.every((each) => {
    visited += 1;
    return item(each);
  });
  invariant(visited <= value.length, "every visits at most the length");
  return passed && visited === value.length;
}

/** Whether a value has the shape of an action. Input: the value. Output: the answer. */
function isAction(value: unknown): boolean {
  return isBag(value) && hasKeys(value, ["id"], ["inputs"]) && isText(value.id)
    && (value.inputs === undefined || isArrayOf(value.inputs, isText));
}

/** Whether one field value has the shape its spec names. Inputs: the value and the spec.
 * Output: the answer. */
function fits(value: unknown, spec: Spec): boolean {
  if (typeof spec !== "string") return typeof value === "string" && spec.includes(value);
  switch (spec) {
    case "text": case "id": return isText(value);
    case "text?": return value === undefined || value === null || isText(value);
    case "u8": return isUint(value, 0xff);
    case "u8?": return value === undefined || value === null || isUint(value, 0xff);
    case "u16": return isUint(value, 0xffff);
    case "bool": return typeof value === "boolean";
    case "action": return isAction(value);
    case "action?": return value === undefined || value === null || isAction(value);
    case "labels": return isArrayOf(value, isText);
    case "rows": return isArrayOf(value, (row) => isBag(row)
      && hasKeys(row, ["keys", "meaning"], []) && isText(row.keys) && isText(row.meaning));
    case "choices": return isArrayOf(value, (choice) => isBag(choice)
      && hasKeys(choice, ["value", "label"], []) && isText(choice.value) && isText(choice.label));
  }
}

/** Whether a value has the shape of a component: a known kind and exactly its fields.
 * Input: the value. Output: the answer. */
function isComponent(value: unknown): boolean {
  if (!isBag(value) || typeof value.kind !== "string" || !Object.hasOwn(SPECS, value.kind)) {
    return false;
  }
  const spec = SPECS[value.kind];
  invariant(spec !== undefined, "a known kind has a spec");
  const fields = Object.keys(spec);
  const optional = fields.filter((field) => {
    const each = spec[field];
    return each === "text?" || each === "action?" || each === "u8?";
  });
  const required = ["kind", ...fields.filter((field) => !optional.includes(field))];
  return hasKeys(value, required, optional)
    && fields.every((field) => fits(value[field], spec[field]!));
}

/** Whether a value has the shape of a reply, as the Rust decoder reads one: no unknown or
 * missing field, every value in its type. Input: the value. Output: the answer. */
function isReply(value: unknown): value is RenderReply {
  if (!isBag(value) || !hasKeys(value, ["page", "kinds"], [])) return false;
  const page = value.page;
  if (!isBag(page) || !hasKeys(page, ["nodes", "root"], []) || !isUint(page.root, 0xffff)) {
    return false;
  }
  return isArrayOf(value.kinds, isText) && isArrayOf(page.nodes, (node) => isBag(node)
    && hasKeys(node, ["component"], ["children", "width"]) && isComponent(node.component)
    && (node.width === undefined || node.width === null || isUint(node.width, 0xffff))
    && (node.children === undefined || isArrayOf(node.children, (at) => isUint(at, 0xffff))));
}

/** A refusal thrown inside the checker and turned into a verdict by `checkReply`. */
class Refused {
  readonly code: string;
  readonly node: number | null;

  constructor(code: string, node: number | null) {
    this.code = code;
    this.node = node;
  }
}

/** Refuses with a code. Inputs: the code and the node, if any. Output: never returns. */
function refuse(code: string, node: number | null = null): never {
  invariant(code.startsWith("ui_"), "refusal codes start with ui_");
  invariant(node === null || node < NODES_MAX, "a refused node is in the page");
  throw new Refused(code, node);
}

/** Whether a value is a well-formed id: 1 to ID_BYTES_MAX bytes of ASCII letters, digits,
 * `_`, `.`, `:` or `-`. Input: the value. Output: the answer. */
function isId(value: string): boolean {
  return value.length > 0 && value.length <= ID_BYTES_MAX && /^[A-Za-z0-9_.:-]+$/.test(value);
}

/** Direction controls: the Arabic letter mark, the two direction marks, embeddings,
 * overrides and isolates, which could reorder what the owner reads. */
const BIDI_CONTROL = /[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/u;
/** C0 other than a line feed, DEL and C1: controls a terminal could act on. */
const REFUSED_CONTROL = /[\u0000-\u0009\u000b-\u001f\u007f-\u009f]/u;

/** Refuses a text over TEXT_BYTES_MAX bytes or holding a control other than a line feed,
 * since the TUI writes it into terminal cells. Inputs: the text and its node. */
function text(value: string, at: number): void {
  if (utf8Bytes(value) > TEXT_BYTES_MAX) refuse("ui_text_too_long", at);
  if (REFUSED_CONTROL.test(value)) refuse("ui_text_control", at);
  if (BIDI_CONTROL.test(value)) refuse("ui_text_bidi", at);
}

/** Refuses a TUI-only width hint of 0 or more than WIDTH_CELLS_MAX cells. Inputs: the width,
 * if any, and its node. */
function width(cells: number | null | undefined, at: number): void {
  invariant(at < NODES_MAX, "the node is in the page");
  if (cells === undefined || cells === null) return;
  if (cells === 0 || cells > WIDTH_CELLS_MAX) refuse("ui_bad_width", at);
}

/** Refuses a malformed id. Inputs: the id and its node. */
function id(value: string, at: number): void {
  if (!isId(value)) refuse("ui_bad_id", at);
}

/** Refuses an empty, overlong or out-of-range option list. Inputs: count, selected, node. */
function items(count: number, selected: number, at: number): void {
  if (count === 0) refuse("ui_no_choices", at);
  if (count > ITEMS_MAX) refuse("ui_too_many_items", at);
  if (selected >= count) refuse("ui_selected_out_of_range", at);
}

/** Checks an action's id and inputs. Inputs: the action and its node. */
function action(value: Action, at: number): void {
  id(value.id, at);
  const inputs = value.inputs ?? [];
  if (inputs.length > ITEMS_MAX) refuse("ui_too_many_items", at);
  inputs.forEach((input) => id(input, at));
}

/** Checks the fields of one component, in the Rust checker's order. Inputs: the component
 * and its node index. */
function component(value: Component, at: number): void {
  invariant(at < NODES_MAX, "the node is in the page");
  switch (value.kind) {
    case "owner_confirmation": return refuse("ui_reserved_component", at);
    case "stack": case "list": return;
    case "heading": case "text": case "status_chip": case "notice": case "empty":
    case "loading": case "load_error": return text(value.text, at);
    case "dialog": case "drawer": case "desktop_only": return text(value.title, at);
    case "icon": return id(value.name, at);
    case "button":
      text(value.label, at);
      if (value.key !== undefined && value.key !== null) text(value.key, at);
      return action(value.action, at);
    case "list_row": case "card":
      if (value.action !== undefined && value.action !== null) action(value.action, at);
      return;
    case "key_list":
      text(value.title, at);
      if (value.key_width === 0) refuse("ui_bad_width", at);
      if (value.rows.length > ITEMS_MAX) refuse("ui_too_many_items", at);
      return value.rows.forEach((row) => { text(row.keys, at); text(row.meaning, at); });
    case "field": id(value.id, at); text(value.label, at); return text(value.value, at);
    case "switch": id(value.id, at); return text(value.label, at);
    case "select": case "segmented":
      id(value.id, at);
      text(value.label, at);
      items(value.choices.length, value.selected, at);
      return value.choices.forEach((choice) => { id(choice.value, at); text(choice.label, at); });
    case "tabs":
      id(value.id, at);
      items(value.labels.length, value.selected, at);
      return value.labels.forEach((label) => text(label, at));
  }
}

/** Checks one node's children against the page, in the Rust checker's order. Inputs: the
 * page, the node and its index. */
function children(page: Page, node: Node, at: number): void {
  invariant(at < page.nodes.length, "the node is in the page");
  const below = node.children ?? [];
  const kind = node.component.kind;
  if (!CONTAINERS.has(kind) && below.length > 0) refuse("ui_leaf_has_children", at);
  if (node.component.kind === "tabs" && node.component.labels.length !== below.length) {
    refuse("ui_tabs_mismatch", at);
  }
  for (const child of below) {
    const target = page.nodes[child];
    if (target === undefined) return refuse("ui_child_out_of_range", at);
    const isRow = target.component.kind === "list_row";
    if (kind === "list" && !isRow) refuse("ui_list_child_not_row", child);
    if (isRow && kind !== "list") refuse("ui_row_outside_list", child);
  }
}

/** Checks that the child indexes form one tree under the root no deeper than DEPTH_MAX.
 * Input: a page whose child indexes are in range. */
function tree(page: Page): void {
  const count = page.nodes.length;
  invariant(page.root < count, "the root is in the page");
  const parented = new Array<boolean>(count).fill(false);
  for (const node of page.nodes) {
    for (const child of node.children ?? []) {
      if (child === page.root) refuse("ui_cycle", child);
      if (parented[child]) refuse("ui_shared_child", child);
      parented[child] = true;
    }
  }
  if (page.nodes[page.root]!.component.kind === "list_row") {
    refuse("ui_row_outside_list", page.root);
  }
  const reached = new Array<boolean>(count).fill(false);
  const stack: [number, number][] = [[page.root, 1]];
  for (let next = stack.pop(); next !== undefined; next = stack.pop()) {
    const [at, depth] = next;
    invariant(!reached[at], "a tree reaches each node once");
    if (depth > DEPTH_MAX) refuse("ui_too_deep", at);
    reached[at] = true;
    const below = page.nodes[at]!.children ?? [];
    for (let index = below.length - 1; index >= 0; index -= 1) {
      stack.push([below[index]!, depth + 1]);
    }
  }
  const orphan = reached.indexOf(false);
  if (orphan >= 0) refuse("ui_orphan_node", orphan);
}

/** The action of a component that runs one. Input: the component. Output: it, or null. */
function actionOf(value: Component): Action | null {
  if (value.kind === "button") return value.action;
  if (value.kind === "list_row" || value.kind === "card") return value.action ?? null;
  return null;
}

/** Checks that input ids and action ids are unique and every action input names an input.
 * Input: the page. */
function ids(page: Page): void {
  const inputs = new Set<string>();
  const actions = new Set<string>();
  page.nodes.forEach((node, at) => {
    const value = node.component;
    if (INPUTS.has(value.kind) && "id" in value) {
      if (inputs.has(value.id)) refuse("ui_duplicate_id", at);
      inputs.add(value.id);
    }
    const act = actionOf(value);
    if (act !== null) {
      if (actions.has(act.id)) refuse("ui_duplicate_action", at);
      actions.add(act.id);
    }
  });
  page.nodes.forEach((node, at) => {
    const wanted = actionOf(node.component)?.inputs ?? [];
    if (wanted.some((input) => !inputs.has(input))) refuse("ui_unknown_input", at);
  });
  invariant(inputs.size <= page.nodes.length, "at most one input per node");
  invariant(actions.size <= page.nodes.length, "at most one action per node");
}

/** Checks a page once, in O(nodes), in the order of the Rust `ui::check`. Input: the page.
 * Throws the first refusal found. */
function page(value: Page): void {
  const count = value.nodes.length;
  if (count === 0) refuse("ui_page_empty");
  if (count > NODES_MAX) refuse("ui_too_many_nodes");
  if (value.root >= count) refuse("ui_root_out_of_range");
  value.nodes.forEach((node, at) => {
    component(node.component, at);
    width(node.width, at);
    children(value, node, at);
  });
  tree(value);
  ids(value);
}

/** Checks what a host is about to hand a plugin's `render`, as the Rust `ui::check_input`
 * does, with the same text rules as a reply. Input: the input. Output: null, or the refusal
 * code: `ui_too_many_items`, `ui_bad_arrow` (0 or more than ARROW_CHARS_MAX characters),
 * `ui_bad_modifier`, or a text refusal. */
export function checkInput(input: RenderInput): string | null {
  try {
    if (input.keys.length > ITEMS_MAX) refuse("ui_too_many_items");
    const { left, right, up, down } = input.arrows;
    const glyphs = [left, right, up, down];
    for (const arrow of glyphs) {
      const chars = [...arrow].length;
      if (chars === 0 || chars > ARROW_CHARS_MAX) refuse("ui_bad_arrow");
    }
    if (input.modifier !== "Cmd" && input.modifier !== "Ctrl") refuse("ui_bad_modifier");
    for (const value of [...input.keys.flatMap((hint) => [hint.keys, hint.meaning]), ...glyphs]) {
      text(value, 0);
    }
  } catch (error) {
    if (error instanceof Refused) return error.code;
    throw error;
  }
  invariant(input.keys.length <= ITEMS_MAX, "a checked input is within the item limit");
  return null;
}

/** Checks a reply a plugin returned, as the Rust `ui::decode_reply` does after decoding:
 * shape first (`ui_malformed`), then the page, then the kinds. A duplicated JSON key cannot
 * reach here, since the value is already parsed. Input: the reply value. Output: the verdict. */
export function checkReply(value: unknown): Verdict {
  if (!isReply(value)) return { ok: false, code: "ui_malformed", node: null };
  try {
    page(value.page);
    if (value.kinds.length > ITEMS_MAX) refuse("ui_too_many_items");
    if (value.kinds.some((kind) => !isId(kind))) refuse("ui_bad_kind");
  } catch (error) {
    if (error instanceof Refused) return { ok: false, code: error.code, node: error.node };
    throw error;
  }
  invariant(value.page.nodes.length <= NODES_MAX, "a checked page is within the node limit");
  return { ok: true, reply: { page: value.page as CheckedPage, kinds: value.kinds } };
}

/** How the TUI draws a component. Input: the component. Output: nothing for an icon, the
 * desktop-only line for a chart, terminal or graph, else drawn. */
export function tuiForm(value: Component): TuiForm {
  if (value.kind === "icon") return { form: "nothing" };
  if (value.kind === "desktop_only") return { form: "line", line: DESKTOP_ONLY_LINE };
  return { form: "drawn" };
}
