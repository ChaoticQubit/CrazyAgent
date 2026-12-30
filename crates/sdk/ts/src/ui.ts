import { BIDI_CONTROL, REFUSED_CONTROL, TEXT_BYTES_MAX } from "./plain.ts";
import {
  DIFF_LINES_MAX, ICON_NAMES, ITEMS_MAX, KEEP_BYTES_MAX, NODES_MAX, TABLE_COLUMNS_MAX,
  invariant, replyShape, utf8Bytes,
} from "./ui_shape.ts";

import type {
  Action, ChartBar, Choice, Column, Component, DiffLine, KeyHint, Needs, TableRow,
} from "./ui_kinds.ts";

export type {
  Action, ChartBar, Choice, Column, Component, DiffKind, DiffLine, KeyHint, KvRow, Look, Needs, TableRow, Tone,
} from "./ui_kinds.ts";
export { TEXT_BYTES_MAX, diffLine, plainText } from "./plain.ts";
export {
  DIFF_LINES_MAX, ICON_NAMES, ITEMS_MAX, KEEP_BYTES_MAX, NODES_MAX, REPLY_BYTES_MAX,
  TABLE_COLUMNS_MAX, utf8Bytes,
} from "./ui_shape.ts";

/** The most levels from the root to the deepest node, the root counting as one. */
export const DEPTH_MAX = 16;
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
/** The most bytes one route id may hold. */
export const PAGE_ID_BYTES_MAX = 63;
/** The page a plugin with a single page serves: the default route. */
export const PAGE_MAIN = "main";
/** The smallest share, in percent, a split gives its first child. */
export const SPLIT_RATIO_MIN = 10;
/** The largest share, in percent, a split gives its first child. */
export const SPLIT_RATIO_MAX = 90;
/** The largest share, in percent, a meter shows. */
export const PERCENT_MAX = 100;
/** The most columns one grid may set its children in. */
export const GRID_COLUMNS_MAX = 4;
/** The most series one chart may stack. */
export const CHART_SERIES_MAX = 3;
/** The most UTF-8 bytes one Markdown document may hold. */
export const MARKDOWN_BYTES_MAX = 1_048_576;
/** The most UTF-8 bytes all the line texts of one diff may hold together. */
export const DIFF_BYTES_MAX = 98_304;
/** The line the TUI shows in place of a desktop-only view. */
export const DESKTOP_ONLY_LINE = "Open in the desktop app";

/** Which client asks a plugin for a page; a plugin may return different trees to each. */
export type Client = "desktop" | "tui";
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
 * arrow glyphs and its shortcut key, the page to draw and what it is drawn for. The host
 * passes it through checkInput first. */
export type RenderInput = {
  readonly client: Client;
  readonly keys: readonly KeyHint[];
  readonly arrows: Arrows;
  readonly modifier: Modifier;
  readonly page: string;
  readonly target: Target;
  /** What this page last asked to have kept, for this plugin, page and target. */
  readonly keep?: string | null;
};
/** What a page is drawn for: nothing in particular, one project or one run. */
export type Target =
  | { readonly kind: "none" }
  | { readonly kind: "project"; readonly id: string }
  | { readonly kind: "run"; readonly id: string };
/** One node: its component, its children's indexes in drawing order, and an optional TUI-only
 * width hint in terminal cells (a box or column width; the desktop ignores it). */
export type Node = {
  readonly component: Component;
  readonly children?: readonly number[];
  readonly width?: number | null;
};
/** A page: a flat node table, children named by index, and the root's index. */
export type Page = { readonly nodes: readonly Node[]; readonly root: number };
/** What a page asks of its client besides drawing: `keep`, text handed back as
 * `RenderInput.keep`, never a secret or typed text; and `go`, a `go:` action obeyed once, right
 * after the owner's own press on the page. */
export type Asks = { readonly keep?: string | null; readonly go?: string | null };
/** What a plugin's `render` returns: the page, the event kinds that draw it again and its asks. */
export type RenderReply = { readonly page: Page; readonly kinds: readonly string[] } & Asks;
declare const checked: unique symbol;
/** A page that passed checkReply. Only checkReply brands one, so drawing code that takes it
 * is never handed an unchecked page. */
export type CheckedPage = Page & { readonly [checked]: true };
/** Type-level pin that a plain Page is not a CheckedPage: this stops compiling if the brand
 * is ever dropped. */
export const PAGE_IS_NOT_CHECKED: Page extends CheckedPage ? never : true = true;
/** A reply that passed checkReply: its checked page and its kinds. */
export type CheckedReply = { readonly page: CheckedPage; readonly kinds: readonly string[] } & Asks;
/** A checked reply, or the refusal code and the node it was found at. */
export type Verdict =
  | { readonly ok: true; readonly reply: CheckedReply }
  | { readonly ok: false; readonly code: string; readonly node: number | null };

/** How the TUI draws a component: like the desktop, not at all, or as one fixed line. */
export type TuiForm =
  | { readonly form: "drawn" | "nothing" }
  | { readonly form: "line"; readonly line: string };

const CONTAINERS: ReadonlySet<string> = new Set(
  [
    "stack", "list", "list_row", "card", "dialog", "drawer", "tabs", "split", "grid", "form",
    "menu", "fold",
  ]);
const INPUTS: ReadonlySet<string> = new Set(["field", "select", "segmented", "radio_group", "switch", "tabs"]);

invariant(ACTION_NAME_BYTES_MAX + 1 + IDENTITY_BYTES_MAX <= ID_BYTES_MAX,
  "an action id holds an action name, a colon and an engine identity");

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
/** C0 other than a line feed, DEL and C1: controls a terminal could act on. */

/** Refuses a text that holds a lone surrogate (`ui_malformed`), a text over its byte bound,
 * TEXT_BYTES_MAX unless given, or one holding a control other than a line feed, since the TUI
 * writes it into terminal cells. Inputs: the text, its node and the bound. */
function text(value: string, at: number | null, bytesMax: number = TEXT_BYTES_MAX): void {
  invariant([KEEP_BYTES_MAX, TEXT_BYTES_MAX, MARKDOWN_BYTES_MAX].includes(bytesMax),
    "a known text bound");
  const bytes = utf8Bytes(value);
  if (bytes < 0) refuse("ui_malformed", at);
  if (bytes > bytesMax) refuse("ui_text_too_long", at);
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

/** Checks an action a component may carry. Inputs: the action, if any, and its node. */
function optionalAction(value: Action | null | undefined, at: number): void {
  if (value !== undefined && value !== null) action(value, at);
}

/** Refuses an icon outside ICON_NAMES. Inputs: the name, if any, and its node. */
function icon(name: string | null | undefined, at: number): void {
  if (name !== undefined && name !== null && !ICON_NAMES.has(name)) refuse("ui_bad_icon", at);
}

/** Checks what a button waits for. Inputs: the needs, if any, and its node. */
function needed(value: Needs | null | undefined, at: number): void {
  if (value === undefined || value === null) return;
  items(value.any.length, 0, at);
  value.any.forEach((input) => id(input, at));
  text(value.why, at);
}

/** Checks the options of a select, segmented control or radio group. Inputs: the choices, the
 * selected index and the node. */
function choices(values: readonly Choice[], selected: number, at: number): void {
  items(values.length, selected, at);
  values.forEach((choice) => { id(choice.value, at); text(choice.label, at); });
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
    case "dialog": case "drawer":
      text(value.title, at);
      if (value.close !== undefined && value.close !== null) id(value.close, at);
      return;
    case "desktop_only":
      text(value.title, at);
      if (value.handle !== undefined) id(value.handle, at);
      return;
    case "icon": return id(value.name, at);
    case "button":
      text(value.label, at);
      if (value.key !== undefined && value.key !== null) text(value.key, at);
      icon(value.icon, at);
      needed(value.needs, at);
      return action(value.action, at);
    case "list_row": icon(value.icon, at); return optionalAction(value.action, at);
    case "card": return optionalAction(value.action, at);
    case "menu": return text(value.label, at);
    case "fold": return text(value.title, at);
    case "key_list":
      text(value.title, at);
      if (value.key_width === 0) refuse("ui_bad_width", at);
      if (value.rows.length > ITEMS_MAX) refuse("ui_too_many_items", at);
      return value.rows.forEach((row) => { text(row.keys, at); text(row.meaning, at); });
    case "field": id(value.id, at); text(value.label, at); return text(value.value, at);
    case "switch": id(value.id, at); text(value.label, at); return optionalAction(value.change, at);
    case "select": case "segmented":
      id(value.id, at);
      text(value.label, at);
      choices(value.choices, value.selected, at);
      return optionalAction(value.change, at);
    case "radio_group":
      id(value.id, at);
      text(value.label, at);
      return choices(value.choices, value.selected ?? 0, at);
    case "tabs":
      id(value.id, at);
      items(value.labels.length, value.selected, at);
      value.labels.forEach((label) => text(label, at));
      return optionalAction(value.change, at);
    case "split":
      if (value.ratio < SPLIT_RATIO_MIN || value.ratio > SPLIT_RATIO_MAX) refuse("ui_bad_ratio", at);
      return;
    case "meter":
      if (value.percent > PERCENT_MAX) refuse("ui_bad_ratio", at);
      text(value.label, at);
      return text(value.text, at);
    case "table": return table(value.columns, value.rows, at);
    case "chart": return chart(value.title, value.series, value.bars, at);
    case "kv":
      if (value.rows.length > ITEMS_MAX) refuse("ui_too_many_items", at);
      return value.rows.forEach((row) => { text(row.key, at); text(row.value, at); });
    case "form": id(value.id, at); text(value.label, at); return action(value.submit, at);
    case "markdown": return text(value.text, at, MARKDOWN_BYTES_MAX);
    case "diff": return diff(value.path, value.lines, at);
    case "grid":
      if (value.columns === 0) refuse("ui_no_columns", at);
      if (value.columns > GRID_COLUMNS_MAX) refuse("ui_too_many_items", at);
      return;
    case "message":
      text(value.author, at);
      text(value.text, at);
      if (value.time !== undefined && value.time !== null) text(value.time, at);
      return;
  }
}

/** Checks a diff in the Rust checker's order: the path and each line text by the text rule
 * and with no line feed, then the line count, then the bytes over all line texts. Inputs: the
 * path, the lines and the node. */
function diff(path: string, lines: readonly DiffLine[], at: number): void {
  for (const value of [path, ...lines.map((line) => line.text)]) {
    text(value, at);
    if (value.includes("\n")) refuse("ui_text_control", at);
  }
  if (lines.length > DIFF_LINES_MAX) refuse("ui_too_many_items", at);
  const bytes = lines.reduce((sum, line) => sum + utf8Bytes(line.text), 0);
  invariant(bytes >= 0, "every checked line text is valid");
  if (bytes > DIFF_BYTES_MAX) refuse("ui_text_too_long", at);
  invariant(lines.length <= DIFF_LINES_MAX && bytes <= DIFF_BYTES_MAX, "a checked diff is bounded");
}

/** Checks a table, in the Rust checker's order: columns, then each column, then each row's
 * cell count, cells and action. Inputs: the columns, the rows and the node. */
function table(columns: readonly Column[], rows: readonly TableRow[], at: number): void {
  if (columns.length === 0) refuse("ui_no_columns", at);
  if (columns.length > TABLE_COLUMNS_MAX || rows.length > ITEMS_MAX) {
    refuse("ui_too_many_items", at);
  }
  for (const column of columns) {
    if (column.width === 0) refuse("ui_bad_width", at);
    text(column.label, at);
  }
  for (const row of rows) {
    if (row.cells.length !== columns.length) refuse("ui_table_cells", at);
    row.cells.forEach((cell) => text(cell, at));
    if (row.action !== undefined && row.action !== null) action(row.action, at);
  }
}

/** Checks a chart, in the Rust checker's order: the title, the series, then each bar's one
 * height and one text per series, label and texts. Inputs: the title, series, bars and node. */
function chart(title: string, series: readonly string[], bars: readonly ChartBar[], at: number): void {
  text(title, at);
  if (series.length === 0) refuse("ui_no_columns", at);
  if (series.length > CHART_SERIES_MAX || bars.length > ITEMS_MAX) refuse("ui_too_many_items", at);
  series.forEach((name) => text(name, at));
  for (const bar of bars) {
    if (bar.values.length !== series.length || bar.texts.length !== series.length) {
      refuse("ui_table_cells", at);
    }
    text(bar.label, at);
    bar.texts.forEach((value) => text(value, at));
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
  if (kind === "split" && below.length !== 2) refuse("ui_split_children", at);
  if (kind === "menu" && below.length > ITEMS_MAX) refuse("ui_too_many_items", at);
  for (const child of below) {
    const target = page.nodes[child];
    if (target === undefined) return refuse("ui_child_out_of_range", at);
    if (kind === "menu" && (target.component.kind !== "button" || target.component.needs)) {
      refuse("ui_menu_child_not_button", child);
    }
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

/** The actions a component runs: a button's, a row's or card's, a form's submit, an input's
 * change, or each table row's. Input: the component. Output: the actions, in row order for a table. */
function actionsOf(value: Component): Action[] {
  if (value.kind === "button") return [value.action];
  if (value.kind === "form") return [value.submit];
  if (value.kind === "list_row" || value.kind === "card") return value.action ? [value.action] : [];
  if (value.kind === "select" || value.kind === "segmented" || value.kind === "switch"
    || value.kind === "tabs") return value.change ? [value.change] : [];
  if (value.kind === "table") return value.rows.flatMap((row) => (row.action ? [row.action] : []));
  return [];
}

/** The input id of a component that holds a value, or null. Input: the component. */
function inputId(value: Component): string | null {
  return INPUTS.has(value.kind) && "id" in value ? value.id : null;
}

/** Checks that input and form ids are unique together, action ids are unique, and every action
 * input and every input a button needs names an input (a form id is not one). Input: the page. */
function ids(page: Page): void {
  const inputs = new Set<string>();
  const taken = new Set<string>();
  const actions = new Set<string>();
  page.nodes.forEach((node, at) => {
    const value = node.component;
    const input = inputId(value);
    const held = input ?? (value.kind === "form" ? value.id : null);
    if (held !== null) {
      if (taken.has(held)) refuse("ui_duplicate_id", at);
      taken.add(held);
    }
    if (input !== null) inputs.add(input);
    for (const act of actionsOf(value)) {
      if (actions.has(act.id)) refuse("ui_duplicate_action", at);
      actions.add(act.id);
    }
  });
  page.nodes.forEach((node, at) => {
    const needs = node.component.kind === "button" ? node.component.needs?.any ?? [] : [];
    const wanted = [...actionsOf(node.component).flatMap((act) => act.inputs ?? []), ...needs];
    if (wanted.some((input) => !inputs.has(input))) refuse("ui_unknown_input", at);
  });
  invariant(inputs.size <= taken.size && taken.size <= page.nodes.length, "one id per node");
}

/** Checks each form: no form under it, and its submit names exactly the field, select,
 * segmented, radio group and switch ids under it in drawing order (a tabs id is navigation, not data).
 * Input: a page that passed `tree`. */
function forms(page: Page): void {
  let walked = 0;
  page.nodes.forEach((node, at) => {
    if (node.component.kind !== "form") return;
    const held: string[] = [];
    const stack = [...(node.children ?? [])].reverse();
    for (let below = stack.pop(); below !== undefined; below = stack.pop()) {
      walked += 1;
      invariant(walked <= page.nodes.length, "each node is walked by one form at most");
      const child = page.nodes[below]!;
      if (child.component.kind === "form") refuse("ui_form_in_form", below);
      const input = inputId(child.component);
      if (input !== null && child.component.kind !== "tabs") held.push(input);
      stack.push(...[...(child.children ?? [])].reverse());
    }
    const named = node.component.submit.inputs ?? [];
    const same = named.length === held.length && named.every((input, index) => input === held[index]);
    if (held.length === 0 || !same) refuse("ui_form_inputs", at);
  });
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
  forms(value);
}

/** Refuses kept text that is not a string or is past KEEP_BYTES_MAX. Input: the text, if any. */
function kept(value: unknown): void {
  if (value === undefined || value === null) return;
  if (typeof value !== "string") refuse("ui_malformed");
  text(value, null, KEEP_BYTES_MAX);
}

/** Refuses a `go` that is not an id starting with `go:` and naming something after it. Input:
 * the id, if any. */
function goTo(value: string | null | undefined): void {
  if (value === undefined || value === null) return;
  if (!isId(value) || value.length <= 3 || !value.startsWith("go:")) refuse("ui_bad_go");
}

/** Whether a value is a well-formed route id: 1 to PAGE_ID_BYTES_MAX bytes of lowercase ASCII
 * letters, digits, `_` or `-`, starting with a letter or digit. Input: the value. Output: the
 * answer. */
function isPageId(value: unknown): boolean {
  return typeof value === "string" && value.length <= PAGE_ID_BYTES_MAX
    && /^[a-z0-9][a-z0-9_-]*$/.test(value);
}

/** Whether a value is a well-formed target: `none` alone, or `project` or `run` with an
 * identity of 1 to IDENTITY_BYTES_MAX bytes of ASCII letters, digits, `_`, `.`, `:` or `-`,
 * and no other key. Input: the value. Output: the answer. */
function isTarget(value: unknown): boolean {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const { kind, id, ...rest } = value as Record<string, unknown>;
  if (Object.keys(rest).length > 0) return false;
  if (kind === "none") return !("id" in value);
  if (kind !== "project" && kind !== "run") return false;
  return typeof id === "string" && id.length <= IDENTITY_BYTES_MAX && isId(id);
}

/** Checks what a host is about to hand a plugin's `render`, as the Rust `ui::check_input`
 * does, with the same text rules as a reply. Input: the input. Output: null, or the refusal
 * code: `ui_too_many_items`, `ui_bad_arrow` (0 or more than ARROW_CHARS_MAX characters),
 * `ui_bad_modifier`, `ui_bad_page`, `ui_bad_target`, or a text refusal. */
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
    if (!isPageId(input.page)) refuse("ui_bad_page");
    if (!isTarget(input.target)) refuse("ui_bad_target");
    kept(input.keep);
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

/** Checks a reply a plugin returned: the shape walk, which spends a work budget bounded by the
 * reply's compact JSON size (`ui_reply_too_large`; a reply Rust refuses as too large may pass
 * here, never the reverse), then the page, the kinds, `keep` and `go`. A duplicated JSON key cannot reach
 * here, since the value is already parsed. Input: the reply value. Output: the verdict. */
export function checkReply(value: unknown): Verdict {
  const shape = replyShape(value);
  if (shape === "too_large") return { ok: false, code: "ui_reply_too_large", node: null };
  if (shape === "malformed") return { ok: false, code: "ui_malformed", node: null };
  const reply = value as RenderReply;
  try {
    page(reply.page);
    if (reply.kinds.length > ITEMS_MAX) refuse("ui_too_many_items");
    if (reply.kinds.some((kind) => !isId(kind))) refuse("ui_bad_kind");
    kept(reply.keep);
    goTo(reply.go);
  } catch (error) {
    if (error instanceof Refused) return { ok: false, code: error.code, node: error.node };
    throw error;
  }
  invariant(reply.page.nodes.length <= NODES_MAX, "a checked page is within the node limit");
  invariant(reply.kinds.length <= ITEMS_MAX, "checked kinds are within the item limit");
  const { page: passed, kinds, keep, go } = reply;
  return { ok: true, reply: {
    page: passed as CheckedPage, kinds,
    ...(typeof keep === "string" ? { keep } : {}), ...(typeof go === "string" ? { go } : {}),
  } };
}

/** How the TUI draws a component. Input: the component. Output: nothing for an icon, the
 * desktop-only line for a chart, terminal, graph or editor, else drawn. */
export function tuiForm(value: Component): TuiForm {
  if (value.kind === "icon") return { form: "nothing" };
  if (value.kind === "desktop_only") return { form: "line", line: DESKTOP_ONLY_LINE };
  return { form: "drawn" };
}
