/** The most nodes one page may hold. */
export const NODES_MAX = 2_048;
/** The most items one list inside a node, or the reply's kinds, may hold. */
export const ITEMS_MAX = 64;
/** The most columns one table may hold. */
export const TABLE_COLUMNS_MAX = 8;
/** The most lines one diff may hold. */
export const DIFF_LINES_MAX = 512;
/** The most bytes of text a page may ask its client to keep for it, as UTF-8. */
export const KEEP_BYTES_MAX = 1_024;
/** The icons a button or a list row may name: the 2.4.4 set, as the Rust `ui::ICON_NAMES`. */
export const ICON_NAMES: ReadonlySet<string> = new Set(`
arrow-left arrow-right blocks book-open bot boxes brain check chevron-down chevron-left
chevron-right circle-alert circle-check circle-dashed circle-pause circle-stop circle-x clock
copy cpu ellipsis external-link file file-code file-image file-spreadsheet file-text folder
folder-input folder-open folder-plus funnel git-branch globe hard-drive hourglass house inbox
info key-round layers layout-template lightbulb link list-checks loader-circle lock log-in
log-out message-square minus monitor moon palette pencil plug plus power-off puzzle
refresh-cw search send server settings shield-check sparkles square square-terminal sun
swords terminal trash trending-up triangle-alert upload user-round users wifi-off wrench x
zap
`.trim().split(/\s+/u));
/** The work one reply may cost to check, in units bounded by its compact JSON size. It is not
 * the Rust byte cap: this check may accept a reply Rust refuses as too large, never the reverse. */
export const REPLY_BYTES_MAX = 4_194_304;

type Spec =
  | "text" | "text?" | "id" | "u8" | "u8?" | "u16" | "u16?" | "bool" | "action" | "action?"
  | "bool?" | "look?" | "needs?" | "rows" | "choices" | "labels" | "columns" | "table_rows" | "kv_rows" | "diff_lines" | "bars"
  | readonly string[];

const LOOKS = ["primary", "quiet", "danger"] as const;
const TONES = ["normal", "muted", "accent", "success", "warning", "danger"] as const;
const DIFF_KINDS = ["hunk", "context", "add", "remove", "no_newline"] as const;
const SPECS: { readonly [kind: string]: { readonly [field: string]: Spec } } = {
  stack: { direction: ["row", "column"], gap: "u8" },
  heading: { text: "text" },
  text: { text: "text", tone: TONES },
  button: { label: "text", action: "action", key: "text?", look: "look?", icon: "text?", needs: "needs?" },
  list: { selectable: "bool" },
  list_row: { action: "action?", icon: "text?", current: "bool?" },
  card: { action: "action?" },
  key_list: { title: "text", rows: "rows", key_width: "u8?" },
  field: { id: "text", label: "text", value: "text", multiline: "bool", focus: "bool?" },
  select: { id: "text", label: "text", choices: "choices", selected: "u16", change: "action?" },
  segmented: { id: "text", label: "text", choices: "choices", selected: "u16", change: "action?" },
  radio_group: { id: "text", label: "text", choices: "choices", selected: "u16?" },
  switch: { id: "text", label: "text", on: "bool", change: "action?" },
  dialog: { title: "text", close: "text?" },
  drawer: { title: "text", close: "text?" },
  tabs: { id: "text", labels: "labels", selected: "u16", change: "action?" },
  status_chip: { text: "text", tone: TONES },
  notice: { text: "text", tone: TONES },
  empty: { text: "text" },
  loading: { text: "text" },
  load_error: { text: "text" },
  icon: { name: "text" },
  desktop_only: { feature: ["chart", "terminal", "graph", "editor"], title: "text", handle: "text?" },
  split: { direction: ["row", "column"], ratio: "u8", fill: "bool?" },
  table: { columns: "columns", rows: "table_rows" },
  kv: { rows: "kv_rows" },
  form: { id: "text", label: "text", submit: "action" },
  markdown: { text: "text" },
  diff: { path: "text", lines: "diff_lines" },
  grid: { columns: "u8" },
  message: { author: "text", tone: TONES, text: "text", time: "text?" },
  chart: { title: "text", series: "labels", bars: "bars" },
  meter: { label: "text", percent: "u8", text: "text", tone: TONES },
  menu: { label: "text" },
  fold: { title: "text", open: "bool" },
  owner_confirmation: {},
};

/** Throws when a belief the checker relies on is false. Inputs: the belief and its name. */
export function invariant(belief: boolean, name: string): asserts belief {
  if (!belief) {
    throw new Error(`ui invariant broken: ${name}`);
  }
}

type Bag = { readonly [key: string]: unknown };
type Budget = { left: number };

/** Thrown inside the shape walk when the reply has cost its whole work budget. */
class Spent {}

/** Takes work off the budget and throws `Spent` when none is left. Inputs: the budget and the
 * work: one per value visited, a text's UTF-8 length, one per array index and one per bag key. */
function charge(budget: Budget, work: number): void {
  budget.left -= work;
  if (budget.left < 0) throw new Spent();
}

/** Whether a value is a plain JSON object: a prototype of `Object.prototype` or none, so a typed
 * array, map or string object is not one. Inputs: the value and the budget. Output: the answer. */
function isBag(value: unknown, budget: Budget): value is Bag {
  charge(budget, 1);
  if (typeof value !== "object" || value === null) return false;
  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}

/** Whether an object has exactly the wanted keys, the optional ones allowed to be missing.
 * Inputs: the object, the required keys, the optional keys and the budget. Output: the answer. */
function hasKeys(
  bag: Bag,
  required: readonly string[],
  optional: readonly string[],
  budget: Budget,
): boolean {
  const keys = Object.keys(bag);
  charge(budget, keys.length);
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

/** Whether a value is a string any Rust string can hold. A string is charged its UTF-16 length
 * before it is scanned, which never exceeds its UTF-8 length, so the scan stays in budget.
 * Inputs: the value and the budget. Output: the answer. */
function isText(value: unknown, budget: Budget): value is string {
  charge(budget, 1);
  if (typeof value !== "string") return false;
  charge(budget, value.length);
  const bytes = utf8Bytes(value);
  if (bytes < 0) return false;
  charge(budget, bytes - value.length);
  return true;
}

/** Whether a value is an integer in [0, max]. Inputs: the value, the max and the budget. Output:
 * the answer. */
function isUint(value: unknown, max: number, budget: Budget): value is number {
  charge(budget, 1);
  return typeof value === "number" && Number.isInteger(value) && value >= 0 && value <= max;
}

/** Whether a value is a missing or null one. Inputs: the value and the budget. */
function isAbsent(value: unknown, budget: Budget): boolean {
  charge(budget, 1);
  return value === undefined || value === null;
}

/** Whether a value is a plain array with every index present and no other key, all of whose
 * items pass a test. Each index is charged, holes included, so a sparse array costs at most
 * the budget; listing its keys is not charged. No method of the value is called. Inputs: the
 * value, the test and the budget. Output: the answer. */
function isArrayOf(
  value: unknown,
  item: (each: unknown) => boolean,
  budget: Budget,
): value is unknown[] {
  charge(budget, 1);
  if (!Array.isArray(value) || Object.getPrototypeOf(value) !== Array.prototype) return false;
  const length = value.length;
  for (let index = 0; index < length; index += 1) {
    charge(budget, 1);
    if (!Object.prototype.propertyIsEnumerable.call(value, index)) return false;
    if (!item(value[index])) return false;
  }
  return Object.keys(value).length === length;
}

/** Whether a value has the shape of an action. Inputs: the value and the budget. Output: the
 * answer. */
function isAction(value: unknown, budget: Budget): boolean {
  return isBag(value, budget) && hasKeys(value, ["id"], ["inputs"], budget)
    && isText(value.id, budget)
    && (value.inputs === undefined || isArrayOf(value.inputs, (each) => isText(each, budget), budget));
}

/** Whether a value has the shape of what a button waits for. Inputs: the value and the budget.
 * Output: the answer. */
function isNeeds(value: unknown, budget: Budget): boolean {
  return isBag(value, budget) && hasKeys(value, ["any", "why"], [], budget)
    && isArrayOf(value.any, (each) => isText(each, budget), budget) && isText(value.why, budget);
}

/** Whether one field value has the shape its spec names. Inputs: the value, the spec and the
 * budget. Output: the answer. */
function fits(value: unknown, spec: Spec, budget: Budget): boolean {
  if (typeof spec !== "string") {
    charge(budget, 1);
    return typeof value === "string" && spec.includes(value);
  }
  const text = (each: unknown): boolean => isText(each, budget);
  switch (spec) {
    case "text": case "id": return isText(value, budget);
    case "text?": return isAbsent(value, budget) || isText(value, budget);
    case "u8": return isUint(value, 0xff, budget);
    case "u8?": return isAbsent(value, budget) || isUint(value, 0xff, budget);
    case "u16": return isUint(value, 0xffff, budget);
    case "u16?": return isAbsent(value, budget) || isUint(value, 0xffff, budget);
    case "bool": charge(budget, 1); return typeof value === "boolean";
    case "bool?": return isAbsent(value, budget) || typeof value === "boolean";
    case "look?": return isAbsent(value, budget) || fits(value, LOOKS, budget);
    case "needs?": return isAbsent(value, budget) || isNeeds(value, budget);
    case "action": return isAction(value, budget);
    case "action?": return isAbsent(value, budget) || isAction(value, budget);
    case "labels": return isArrayOf(value, text, budget);
    case "rows": return isArrayOf(value, (row) => isBag(row, budget)
      && hasKeys(row, ["keys", "meaning"], [], budget) && text(row.keys) && text(row.meaning),
    budget);
    case "choices": return isArrayOf(value, (choice) => isBag(choice, budget)
      && hasKeys(choice, ["value", "label"], [], budget) && text(choice.value) && text(choice.label),
    budget);
    case "columns": return isArrayOf(value, (column) => isBag(column, budget)
      && hasKeys(column, ["label"], ["width"], budget) && text(column.label)
      && (column.width === undefined || isAbsent(column.width, budget)
        || isUint(column.width, 0xff, budget)),
    budget);
    case "table_rows": return isArrayOf(value, (row) => isBag(row, budget)
      && hasKeys(row, ["cells"], ["action"], budget)
      && isArrayOf(row.cells, text, budget)
      && (row.action === undefined || isAbsent(row.action, budget) || isAction(row.action, budget)),
    budget);
    case "kv_rows": return isArrayOf(value, (row) => isBag(row, budget)
      && hasKeys(row, ["key", "value", "tone"], [], budget) && text(row.key) && text(row.value)
      && fits(row.tone, TONES, budget),
    budget);
    case "bars": return isArrayOf(value, (bar) => isBag(bar, budget)
      && hasKeys(bar, ["label", "values", "texts"], [], budget) && text(bar.label)
      && isArrayOf(bar.values, (each) => isUint(each, 0xffff_ffff, budget), budget)
      && isArrayOf(bar.texts, text, budget),
    budget);
    case "diff_lines": return isArrayOf(value, (line) => isBag(line, budget)
      && hasKeys(line, ["kind", "text", "clipped"], [], budget) && fits(line.kind, DIFF_KINDS, budget)
      && text(line.text) && fits(line.clipped, "bool", budget),
    budget);
  }
}

/** Whether a value has the shape of a component: a known kind and exactly its fields.
 * Inputs: the value and the budget. Output: the answer. */
function isComponent(value: unknown, budget: Budget): boolean {
  if (!isBag(value, budget) || typeof value.kind !== "string" || !Object.hasOwn(SPECS, value.kind)) {
    return false;
  }
  const spec = SPECS[value.kind];
  invariant(spec !== undefined, "a known kind has a spec");
  const fields = Object.keys(spec);
  const optional = fields.filter((field) => {
    const each = spec[field];
    return typeof each === "string" && each.endsWith("?");
  });
  const required = ["kind", ...fields.filter((field) => !optional.includes(field))];
  return hasKeys(value, required, optional, budget)
    && fields.every((field) => fits(value[field], spec[field]!, budget));
}

/** Whether a value has the shape of a node. Inputs: the value and the budget. */
function isNode(node: unknown, budget: Budget): boolean {
  return isBag(node, budget)
    && hasKeys(node, ["component"], ["children", "width"], budget)
    && isComponent(node.component, budget)
    && (node.width === undefined || isAbsent(node.width, budget) || isUint(node.width, 0xffff, budget))
    && (node.children === undefined
      || isArrayOf(node.children, (at) => isUint(at, 0xffff, budget), budget));
}

/** How a reply's shape came out: malformed, fitting, or too costly to walk to its end. */
export type Shape = "malformed" | "fits" | "too_large";

/** Whether a value has the shape of a reply as the Rust decoder reads one, walking plain objects
 * and plain arrays only. Every visit and text byte is charged against REPLY_BYTES_MAX, shared
 * references on every visit, and the walk stops when it is spent. Item limits are left to the
 * page and kinds checks. Input: the value. Output: the shape. */
export function replyShape(value: unknown): Shape {
  const budget: Budget = { left: REPLY_BYTES_MAX };
  try {
    if (!isBag(value, budget) || !hasKeys(value, ["page", "kinds"], ["keep", "go"], budget)
      || ![value.keep, value.go].every((each) => isAbsent(each, budget) || isText(each, budget))) {
      return "malformed";
    }
    const page = value.page;
    if (!isBag(page, budget) || !hasKeys(page, ["nodes", "root"], [], budget)
      || !isUint(page.root, 0xffff, budget)) {
      return "malformed";
    }
    const nodes = isArrayOf(page.nodes, (node) => isNode(node, budget), budget);
    return nodes && isArrayOf(value.kinds, (kind) => isText(kind, budget), budget)
      ? "fits" : "malformed";
  } catch (error) {
    if (error instanceof Spent) return "too_large";
    throw error;
  }
}
