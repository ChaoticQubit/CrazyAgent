export const NODES_MAX = 2048;
export const DEPTH_MAX = 16;
export const ITEMS_MAX = 64;
export const TEXT_BYTES_MAX = 8192;
export const KIND_BYTES_MAX = 192;

const REFUSED_CONTROL = /[\u0000-\u0009\u000b-\u001f\u007f-\u009f]/u;
const BIDI_CONTROL = /[؜‎‏‪-‮⁦-⁩]/u;
const KINDS = ["dialog", "key_list"];

class Refused extends Error {
  constructor(code) {
    super(code);
    this.code = code;
  }
}

function refuse(code) {
  throw new Refused(code);
}

function isObject(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function text(value, bytesMax = TEXT_BYTES_MAX) {
  if (typeof value !== "string") refuse("ui_bad_shape");
  if (value.length > bytesMax) refuse("ui_text_too_long");
  if (new TextEncoder().encode(value).length > bytesMax) refuse("ui_text_too_long");
  if (REFUSED_CONTROL.test(value)) refuse("ui_text_control");
  if (BIDI_CONTROL.test(value)) refuse("ui_text_bidi");
  return value;
}

function component(value) {
  if (!isObject(value) || typeof value.kind !== "string") refuse("ui_bad_shape");
  if (!KINDS.includes(value.kind)) refuse("ui_unsupported_component");
  if (value.kind === "dialog") return { kind: "dialog", title: text(value.title) };
  if (!Array.isArray(value.rows)) refuse("ui_bad_shape");
  if (value.rows.length > ITEMS_MAX) refuse("ui_too_many_items");
  const rows = value.rows.map((row) => {
    if (!isObject(row)) refuse("ui_bad_shape");
    return { keys: text(row.keys), meaning: text(row.meaning) };
  });
  return { kind: "key_list", title: text(value.title), rows };
}

function build(nodes, index, depth, seen) {
  if (depth > DEPTH_MAX) refuse("ui_too_deep");
  if (!Number.isSafeInteger(index) || index < 0 || index >= nodes.length) {
    refuse("ui_child_out_of_range");
  }
  if (seen.has(index)) refuse("ui_node_reused");
  seen.add(index);
  const node = nodes[index];
  if (!isObject(node)) refuse("ui_bad_shape");
  const below = node.children === undefined ? [] : node.children;
  if (!Array.isArray(below) || below.length > ITEMS_MAX) refuse("ui_too_many_items");
  const shown = component(node.component);
  if (shown.kind !== "dialog" && below.length > 0) refuse("ui_leaf_has_children");
  const children = below.map((child) => build(nodes, child, depth + 1, seen));
  return { component: shown, children };
}

export function checkReply(reply) {
  try {
    if (!isObject(reply) || !isObject(reply.page)) refuse("ui_bad_shape");
    const { nodes, root } = reply.page;
    if (!Array.isArray(nodes) || nodes.length === 0) refuse("ui_bad_shape");
    if (nodes.length > NODES_MAX) refuse("ui_too_many_nodes");
    if (!Array.isArray(reply.kinds) || reply.kinds.length > ITEMS_MAX) refuse("ui_too_many_items");
    for (const kind of reply.kinds) text(kind, KIND_BYTES_MAX);
    const tree = build(nodes, root, 1, new Set());
    return { ok: true, tree };
  } catch (error) {
    if (error instanceof Refused) return { ok: false, code: error.code };
    return { ok: false, code: "ui_bad_shape" };
  }
}
