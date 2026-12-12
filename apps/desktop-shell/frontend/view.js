import {
  button, field, form, h, invariant, pressable, rowParts, segmented, select, tabs, toggle,
} from "./view-inputs.js";
import { diff, icon, markdown, message } from "./view-rich.js";

export const DRAWN_KINDS = Object.freeze([
  "stack", "grid", "split", "list", "list_row", "card", "dialog", "drawer", "heading", "text",
  "status_chip", "notice", "empty", "loading", "load_error", "key_list", "table", "kv",
  "desktop_only", "button", "field", "select", "segmented", "switch", "tabs", "form", "markdown",
  "diff", "message", "icon",
]);

const NOTICE_ICONS = Object.freeze({ warn: "triangle-alert", info: "info", ok: "circle-check", danger: "circle-alert" });
const GAP_CLASS_MAX = 6;
const DEPTH_GUARD = 64;
const WORKING = /^(Running|Signing in\.\.\.|Starting|Thinking\.\.\.|Writing|Working|Installing|Reading|Downloading|Adding|Checking|Finishing|Deleting|Agent is updating|Agent is fixing conflicts with main)$/u;
const NOT_READY_BODY = "This part of CrazyAgent's engine isn't in this build yet. Nothing here is saved or shown until it is.";

function badgeTone(tone) {
  if (tone === "success") return "ok";
  if (tone === "warning") return "warn";
  if (tone === "danger") return "danger";
  return tone === "accent" ? "info" : "neutral";
}

function textClass(tone) {
  if (tone === "muted") return "ui-text ui-tone-muted";
  const badge = badgeTone(tone);
  return badge === "neutral" ? "ui-text" : `ui-text tone-${badge}`;
}

function noticeTone(tone) {
  const badge = badgeTone(tone);
  return badge === "neutral" ? "info" : badge;
}

function nodeKey(component, at) {
  const id = component.id ?? component.action?.id;
  return id === undefined ? `${at}` : `${at}:${id}`;
}

function keyList(key, component) {
  const rows = component.rows.map((row, at) => h("div", `row${at}`, "shortcut", {
    kids: [
      h("dt", "keys", "", { kids: [h("kbd", "kbd", "", { text: row.keys })] }),
      h("dd", "meaning", "", { text: row.meaning }),
    ],
  }));
  if (component.title === "") return h("dl", key, "shortcuts", { kids: rows });
  return h("section", key, "ui-keys", {
    kids: [
      h("h3", "title", "ui-heading", { text: component.title }),
      h("dl", "rows", "shortcuts", { kids: rows }),
    ],
  });
}

function table(key, component) {
  const head = component.columns.map((column, at) => h("th", `th${at}`, "", { text: column.label }));
  const rows = component.rows.map((row, at) => {
    const { cls, parts } = rowParts(row.action);
    return h("tr", `r${at}`, cls, {
      ...parts,
      kids: row.cells.map((cell, cellAt) => h("td", `c${cellAt}`, "", { text: cell })),
    });
  });
  return h("table", key, "ui-table", {
    kids: [
      h("thead", "head", "", { kids: [h("tr", "tr", "", { kids: head })] }),
      h("tbody", "body", "", { kids: rows }),
    ],
  });
}

function kv(key, component) {
  return h("dl", key, "ui-kv", {
    kids: component.rows.map((row, at) => h("div", `row${at}`, "ui-kv-row", {
      kids: [
        h("dt", "key", "ui-tone-muted", { text: row.key }),
        h("dd", "value", textClass(row.tone), { text: row.value }),
      ],
    })),
  });
}

function overlay(key, kind, title, kids) {
  return h("section", key, kind, {
    attrs: { role: "dialog", "aria-label": title },
    kids: [
      h("div", "head", "dialog-head", { kids: [h("h2", "title", "", { text: title })] }),
      h("div", "body", "dialog-body", { kids }),
    ],
  });
}

function split(key, component, kids) {
  invariant(kids.length === 2, "a split holds two children");
  return h("div", key, `ui-split ui-${component.direction}`, {
    kids: [
      h("div", "side0", "ui-split-side", {
        style: { "flex-basis": `${component.ratio}%` },
        kids: [kids[0]],
      }),
      h("div", "side1", "ui-split-side ui-split-rest", { kids: [kids[1]] }),
    ],
  });
}

function drawComponent(component, key, kids, scope) {
  switch (component.kind) {
    case "stack": {
      const gap = Math.min(component.gap, GAP_CLASS_MAX);
      return h("div", key, `ui-stack ui-${component.direction} ui-gap-${gap}`, { kids });
    }
    case "grid":
      return h("div", key, "ui-stack ui-gap-3 ui-grid", {
        style: { "grid-template-columns": `repeat(${component.columns}, minmax(0, 1fr))` },
        kids,
      });
    case "split": return split(key, component, kids);
    case "list":
      return h("ul", key, "ui-list", {
        kids: kids.map((kid) => h("li", `li:${kid.key}`, "", { kids: [kid] })),
      });
    case "list_row": case "card": return pressable(component.kind, key, component, kids);
    case "button": return button(key, component);
    case "field": return field(key, component, scope);
    case "select": return select(key, component, scope);
    case "segmented": return segmented(key, component);
    case "switch": return toggle(key, component, scope);
    case "tabs": return tabs(key, component, kids);
    case "form": return form(key, component, kids);
    case "dialog": case "drawer": return overlay(key, component.kind, component.title, kids);
    case "heading": return h("h3", key, "ui-heading", { text: component.text });
    case "text": return h("p", key, textClass(component.tone), { text: component.text });
    case "status_chip": {
      const tone = badgeTone(component.tone);
      return h("span", key, tone === "neutral" ? "badge" : `badge tone-${tone}`, {
        attrs: WORKING.test(component.text) ? { "data-working": "" } : {},
        text: component.text,
      });
    }
    case "notice": {
      const tone = noticeTone(component.tone);
      return h("div", key, tone === "warn" ? "notice" : `notice ${tone}`, {
        kids: [icon("icon", NOTICE_ICONS[tone], 14), h("div", "text", "", { text: component.text })],
      });
    }
    case "empty":
      return h("section", key, "empty-state compact", {
        attrs: { "aria-label": component.text },
        kids: [icon("icon", "inbox", 28), h("h2", "title", "", { text: component.text })],
      });
    case "loading":
      return h("p", key, "ui-text ui-tone-muted", { attrs: { role: "status" }, text: component.text });
    case "load_error":
      return h("section", key, "empty-state compact", {
        attrs: { role: "alert" },
        kids: [
          icon("icon", "circle-alert", 24),
          h("p", "text", "", { text: component.text }),
          h("button", "retry", "btn", { attrs: { type: "button" }, text: "Try again", on: "retry" }),
        ],
      });
    case "icon": return icon(key, component.name);
    case "markdown": return markdown(key, component);
    case "diff": return diff(key, component);
    case "message": return message(key, component, textClass(component.tone));
    case "key_list": return keyList(key, component);
    case "table": return table(key, component);
    case "kv": return kv(key, component);
    case "desktop_only":
      return h("section", key, "empty-state not-ready compact", {
        attrs: { "aria-label": "Not ready yet" },
        kids: [
          h("span", "badge", "badge", { text: "Not ready yet" }),
          h("h2", "title", "", { text: `${component.title} isn't ready yet` }),
          h("p", "body", "", { text: NOT_READY_BODY }),
        ],
      });
    default:
      throw new Error("ui_unsupported_component");
  }
}

function build(page, at, depth, scope) {
  invariant(depth < DEPTH_GUARD, "a checked page is shallow");
  const node = page.nodes[at];
  invariant(node !== undefined, "a child is in the page");
  const kids = (node.children ?? []).map((child) => build(page, child, depth + 1, scope));
  const drawn = drawComponent(node.component, nodeKey(node.component, at), kids, scope);
  invariant(new Set(drawn.kids.map((kid) => kid.key)).size === drawn.kids.length, "sibling keys differ");
  return drawn;
}

/** Turns a checked page into a view tree of plain data. A kind the view does not draw
 * throws ui_unsupported_component. Inputs: the checked page and the scope that prefixes
 * every DOM id. Output: the root view node. */
export function view(page, scope = "ui") {
  invariant(page.root < page.nodes.length, "the root is in the page");
  return build(page, page.root, 0, scope);
}
