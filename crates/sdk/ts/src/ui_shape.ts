import type { RenderReply } from "./ui.ts";

type Spec =
  | "text" | "text?" | "id" | "u8" | "u8?" | "u16" | "bool" | "action" | "action?"
  | "rows" | "choices" | "labels" | "columns" | "table_rows" | "kv_rows" | "diff_lines"
  | readonly string[];

const TONES = ["normal", "muted", "accent", "success", "warning", "danger"] as const;
const DIFF_KINDS = ["hunk", "context", "add", "remove", "no_newline"] as const;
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
  split: { direction: ["row", "column"], ratio: "u8" },
  table: { columns: "columns", rows: "table_rows" },
  kv: { rows: "kv_rows" },
  form: { id: "text", label: "text", submit: "action" },
  markdown: { text: "text" },
  diff: { path: "text", lines: "diff_lines" },
  grid: { columns: "u8" },
  message: { author: "text", tone: TONES, text: "text", time: "text?" },
  owner_confirmation: {},
};

/** Throws when a belief the checker relies on is false. Inputs: the belief and its name. */
export function invariant(belief: boolean, name: string): asserts belief {
  if (!belief) {
    throw new Error(`ui invariant broken: ${name}`);
  }
}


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
    case "columns": return isArrayOf(value, (column) => isBag(column)
      && hasKeys(column, ["label"], ["width"]) && isText(column.label)
      && (column.width === undefined || column.width === null || isUint(column.width, 0xff)));
    case "table_rows": return isArrayOf(value, (row) => isBag(row)
      && hasKeys(row, ["cells"], ["action"]) && isArrayOf(row.cells, isText)
      && (row.action === undefined || row.action === null || isAction(row.action)));
    case "kv_rows": return isArrayOf(value, (row) => isBag(row)
      && hasKeys(row, ["key", "value", "tone"], []) && isText(row.key) && isText(row.value)
      && fits(row.tone, TONES));
    case "diff_lines": return isArrayOf(value, (line) => isBag(line)
      && hasKeys(line, ["kind", "text", "clipped"], []) && fits(line.kind, DIFF_KINDS)
      && isText(line.text) && typeof line.clipped === "boolean");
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
export function isReply(value: unknown): value is RenderReply {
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
