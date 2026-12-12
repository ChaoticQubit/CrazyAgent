import { linkTargetHost, parseMarkdown, pluginHref } from "./markdown.js";
import { SVG_NS, iconShapes } from "./icons.js";
import { h, invariant } from "./view-inputs.js";

const HIDDEN = /[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u00ad\u034f\u061c\u115f\u1160\u17b4\u17b5\u180b-\u180f\u200b-\u200f\u2028-\u202e\u2060-\u206f\u3164\ufe00-\ufe0f\ufeff\uffa0\ufff0-\ufffb\u{1bca0}-\u{1bca3}\u{1d173}-\u{1d17a}\u{e0000}-\u{e0fff}]/u;
const EMOJI_BASE = /^[\u00a9\u00ae\u203c\u2049\u2122\u2139\u2194-\u21aa\u231a-\u23ff\u24c2\u25aa-\u27bf\u2934\u2935\u2b05-\u2b55\u3030\u303d\u3297\u3299\u{1f000}-\u{1faff}]$/u;
const SELECTOR = /^[\ufe00-\ufe0f]$/u;

const NAVIGATING_TAGS = new Set([
  "a", "img", "iframe", "link", "script", "form", "object", "embed", "base", "meta", "area",
  "video", "audio", "source", "frame", "frameset",
]);
const NAVIGATING_ATTRS = new Set(["href", "src", "srcset", "action", "formaction", "style", "data"]);
/** Markdown source, in UTF-16 code units, one page draw may parse. */
export const MARKDOWN_TEXT_BUDGET = 2_097_152;
/** View nodes one page draw may emit, the shell notices included. */
export const PAGE_NODE_BUDGET = 50_000;
/** View nodes held back for the containers around the content and the shell notices. */
export const CONTAINER_HOLD = 4_096;
const NOTICE_NODES = 2;
const TEXT_NOTICE = "This text is too large to show.";
const PAGE_NOTICE = "Part of this page is too large to show.";
const DIFF_MARKS = Object.freeze({ hunk: "", context: " ", add: "+", remove: "-", no_newline: "\\" });

function emojiPart(chars, at) {
  const before = chars[at - 1] ?? "";
  const after = chars[at + 1] ?? "";
  if (chars[at] === "\ufe0e" || chars[at] === "\ufe0f") return EMOJI_BASE.test(before) && !SELECTOR.test(after);
  if (chars[at] !== "\u200d") return false;
  const base = before === "\ufe0f" ? chars[at - 2] ?? "" : before;
  return EMOJI_BASE.test(base) && EMOJI_BASE.test(after);
}

function escaped(value) {
  const point = value.codePointAt(0);
  return point > 0xffff ? `\\u{${point.toString(16)}}` : `\\u${point.toString(16).padStart(4, "0")}`;
}

/**
 * Makes untrusted text safe to show: control, direction-changing, zero-width, tag and other
 * invisible characters become visible escapes, and one emoji selector or joiner inside an
 * emoji stays. Input: the text. Output: the shown text.
 */
export function displayText(text) {
  if (!HIDDEN.test(text)) return text;
  const chars = Array.from(text);
  return chars.map((value, at) => HIDDEN.test(value) && !emojiPart(chars, at) ? escaped(value) : value).join("");
}

/**
 * One rich view node. A tag or attribute that navigates or loads is a broken belief, so no
 * page text can reach an element that follows a link or fetches. Inputs: as `h`.
 */
export function el(tag, key, cls, parts = {}) {
  invariant(!NAVIGATING_TAGS.has(tag), `${tag} is not drawn`);
  for (const name of Object.keys(parts.attrs ?? {})) {
    invariant(!NAVIGATING_ATTRS.has(name) && !name.startsWith("on"), `${name} is not drawn`);
  }
  return h(tag, key, cls, parts);
}

function linkHost(href, text) {
  const allowed = pluginHref(href);
  if (allowed === null) return linkTargetHost(text, href);
  const host = new URL(allowed).hostname;
  return text.trim().toLowerCase() === host ? null : host;
}

function inlineText(nodes) {
  return nodes.map((node) => node.kind === "text" || node.kind === "code" ? node.text : inlineText(node.children)).join("");
}

function inline(nodes) {
  return nodes.map((node, at) => {
    const key = `i${at}`;
    switch (node.kind) {
      case "text": return el("span", key, "", { text: displayText(node.text) });
      case "code": return el("code", key, "", { text: displayText(node.text) });
      case "strong": return el("strong", key, "", { kids: inline(node.children) });
      case "em": return el("em", key, "", { kids: inline(node.children) });
      case "link": {
        const host = linkHost(node.href, inlineText(node.children));
        const kids = inline(node.children);
        if (host !== null) {
          kids.push(el("span", "host", "pj-small pj-muted", { text: ` (${displayText(host)})` }));
        }
        return el("span", key, "markdown-link-text", { kids });
      }
      default: throw new Error(`view invariant: ${node.kind} is an inline kind`);
    }
  });
}

function row(cells, tag, key) {
  return el("tr", key, "", { kids: cells.map((cell, at) => el(tag, `c${at}`, "", { kids: inline(cell) })) });
}

function block(item, at) {
  const key = `b${at}`;
  switch (item.kind) {
    case "heading": {
      const tag = `h${Math.min(6, item.level + 1)}`;
      return el("div", key, "markdown-heading", { kids: [el(tag, "title", "", { kids: inline(item.children) })] });
    }
    case "paragraph": return el("p", key, "", { kids: inline(item.children) });
    case "quote": return el("blockquote", key, "", { kids: inline(item.children) });
    case "rule": return el("hr", key, "");
    case "code": return el("pre", key, "", { kids: [el("code", "code", "", { text: displayText(item.text) })] });
    case "list": {
      const items = item.items.map((entry, index) => el("li", `li${index}`, "", { kids: inline(entry) }));
      return el(item.ordered ? "ol" : "ul", key, "", { kids: items });
    }
    case "table":
      return el("div", key, "markdown-table", {
        kids: [el("table", "table", "", {
          kids: [
            el("thead", "head", "", { kids: [row(item.header, "th", "r")] }),
            el("tbody", "body", "", { kids: item.rows.map((cells, index) => row(cells, "td", `r${index}`)) }),
          ],
        })],
      });
    default: throw new Error(`view invariant: ${item.kind} is a block kind`);
  }
}

function inlineCost(nodes) {
  let cost = 0;
  for (const node of nodes) {
    cost += 1;
    if (node.kind === "link") cost += 1;
    if (node.children !== undefined) cost += inlineCost(node.children);
  }
  return cost;
}

function rowCost(cells) {
  return 1 + cells.reduce((sum, cell) => sum + 1 + inlineCost(cell), 0);
}

function blockCost(item) {
  switch (item.kind) {
    case "heading": return 2 + inlineCost(item.children);
    case "paragraph": case "quote": return 1 + inlineCost(item.children);
    case "rule": return 1;
    case "code": return 2;
    case "list": return 1 + item.items.reduce((sum, entry) => sum + 1 + inlineCost(entry), 0);
    case "table": return 5 + rowCost(item.header) + item.rows.reduce((sum, cells) => sum + rowCost(cells), 0);
    default: throw new Error(`view invariant: ${item.kind} is a block kind`);
  }
}

/**
 * The room one page draw has left. Inputs: none. Output: the text left to parse, the nodes
 * left to emit, and whether the draw has stopped.
 */
export function newBudget() {
  return { text: MARKDOWN_TEXT_BUDGET, nodes: PAGE_NODE_BUDGET - NOTICE_NODES, exhausted: false };
}

/** A muted shell notice for a text left out. Input: the key. Output: the view node. */
export function textNotice(key) {
  return el("p", key, "ui-text ui-tone-muted", { attrs: { "data-notice": "text" }, text: TEXT_NOTICE });
}

/** The muted shell notice that ends a page cut short. Input: the key. Output: the view node. */
export function pageNotice(key) {
  return el("p", key, "ui-text ui-tone-muted", {
    attrs: { "data-notice": "page", role: "status" },
    text: PAGE_NOTICE,
  });
}

/**
 * A plugin's Markdown as view nodes. Every text goes through `displayText` and every link is a
 * span that shows its host and follows nothing, until the shell can open one. A text over the
 * budget's text left draws a notice and is not parsed; a parse that would pass the nodes left
 * stops the draw. Inputs: the key, the markdown component and the budget. Output: the view node.
 */
export function markdown(key, component, budget = newBudget()) {
  if (component.text.length > budget.text) return textNotice(key);
  budget.text -= component.text.length;
  const blocks = parseMarkdown(component.text);
  const room = budget.nodes - CONTAINER_HOLD;
  let cost = 1;
  for (const item of blocks) {
    cost += blockCost(item);
    if (cost > room) {
      budget.exhausted = true;
      return el("div", key, "markdown");
    }
  }
  return el("div", key, "markdown", { kids: blocks.map(block) });
}

/**
 * A diff: its path, then one row per line with its mark, added and removed lines as ins and
 * del with a hidden label, and a clipped line ending in an ellipsis. Inputs: the key and the
 * diff component. Output: the view node.
 */
export function diff(key, component) {
  const rows = component.lines.map((line, at) => {
    invariant(Object.hasOwn(DIFF_MARKS, line.kind), `${line.kind} is a diff line kind`);
    const shown = `${DIFF_MARKS[line.kind]}${line.text}${line.clipped ? "\u2026" : ""}`;
    const rowKey = `l${at}`;
    if (line.kind === "add" || line.kind === "remove") {
      const added = line.kind === "add";
      return el(added ? "ins" : "del", rowKey, `ui-diff-row ${added ? "added" : "removed"}`, {
        kids: [
          el("span", "label", "visually-hidden", { text: added ? "Added: " : "Removed: " }),
          el("span", "text", "", { text: shown }),
        ],
      });
    }
    return el("span", rowKey, line.kind === "hunk" ? "ui-diff-row hunk" : "ui-diff-row", { text: shown });
  });
  return el("div", key, "ui-diff", {
    attrs: { role: "group", "aria-label": `Diff of ${component.path}`, tabindex: "0" },
    kids: [el("div", "path", "ui-diff-path", { text: component.path }), ...rows],
  });
}

/**
 * A message in a card: its author in its tone, its time muted beside it, then its text.
 * Inputs: the key, the message component and the text class of its tone. Output: the view node.
 */
export function message(key, component, toneClass) {
  const time = component.time ?? null;
  const head = [el("strong", "author", toneClass, { text: component.author })];
  if (time !== null) head.push(el("span", "time", "ui-text ui-tone-muted", { text: time }));
  return el("article", key, "ui-card", {
    kids: [
      el("header", "head", "ui-stack ui-row ui-gap-2", { kids: head }),
      el("p", "text", "ui-text", { text: component.text }),
    ],
  });
}

/**
 * A named line icon as an SVG node in the SVG namespace, its shapes from the fixed table. A
 * name the table does not own, a prototype key included, draws an empty hidden span. Inputs: the
 * key, the name and the pixel size. Output: the view node.
 */
export function icon(key, name, size = 16) {
  const shapes = iconShapes(name);
  if (shapes === null) return h("span", key, "icon-none", { attrs: { "aria-hidden": "true" } });
  const side = String(size);
  return h("svg", key, "icon", {
    ns: SVG_NS,
    attrs: {
      width: side, height: side, viewBox: "0 0 24 24", fill: "none", stroke: "currentColor",
      "stroke-width": "2", "stroke-linecap": "round", "stroke-linejoin": "round",
      focusable: "false", "aria-hidden": "true",
    },
    kids: shapes.map((part, at) => h(part.tag, `s${at}`, "", { ns: SVG_NS, attrs: { ...part.attrs } })),
  });
}
