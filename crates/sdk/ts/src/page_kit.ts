import type { Asks, Component, Look, Needs, Node, RenderReply, Tone } from "./ui.ts";

/** A component and the components under it, before it is laid out as a page. */
export type Tree = { readonly component: Component; readonly kids: readonly Tree[] };

const UNDRAWABLE = /[\p{Cc}\p{Cf}]/gu;
const ACTION_PART = /^[A-Za-z0-9_.-]{1,128}$/u;
const TEXT_MAX = 256;

/** A tree of one component. Inputs: the component and its children. Output: the tree. */
export function el(component: Component, ...kids: readonly Tree[]): Tree {
  return { component, kids };
}

export const stack = (...kids: readonly Tree[]): Tree => el({ kind: "stack", direction: "column", gap: 3 }, ...kids);
export const row = (...kids: readonly Tree[]): Tree => el({ kind: "stack", direction: "row", gap: 2 }, ...kids);
export const list = (...rows: readonly Tree[]): Tree => el({ kind: "list", selectable: false }, ...rows);
export const listRow = (icon: string | null, ...kids: readonly Tree[]): Tree => el({ kind: "list_row", action: null, icon }, ...kids);
export const icon = (name: string): Tree => el({ kind: "icon", name });
export const heading = (text: string): Tree => el({ kind: "heading", text });
export const text = (value: string, tone: Tone = "normal"): Tree => el({ kind: "text", text: value, tone });
export const button = (
  label: string, id: string, inputs: readonly string[] = [],
  drawn: { readonly look?: Look; readonly icon?: string; readonly needs?: Needs } = {},
): Tree => el({ kind: "button", label, action: { id, inputs }, ...drawn });

/** Text from a call made safe to draw: controls and direction marks become spaces and a long
 * value is cut. Input: the value. Output: the text. */
export function clean(value: string): string {
  const drawn = value.replace(UNDRAWABLE, " ");
  return [...drawn].length > TEXT_MAX ? `${[...drawn].slice(0, TEXT_MAX - 1).join("")}…` : drawn;
}

/** Whether an identity from a call may be part of an action id. Input: the identity. Output:
 * the answer. */
export function actionable(value: string): boolean {
  return ACTION_PART.test(value);
}

/** Lays a tree out as a reply, parents before children. Inputs: the root, the event kinds
 * that draw the page again, and what the page asks to keep or go to. Output: the reply. */
export function reply(root: Tree, kinds: readonly string[] = [], asks: Asks = {}): RenderReply {
  const nodes: Node[] = [];
  const place = (tree: Tree): number => {
    const at = nodes.length;
    nodes.push({ component: tree.component });
    const children = tree.kids.map(place);
    if (children.length > 0) nodes[at] = { component: tree.component, children };
    return at;
  };
  return { page: { root: place(root), nodes }, kinds, ...asks };
}
