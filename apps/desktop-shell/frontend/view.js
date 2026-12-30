import { squeeze } from "./ask.js";
import { chart } from "./view-chart.js";
import {
  button, field, form, h, invariant, pressable, radioGroup, rowParts, segmented, select, tabs, toggle, waiting,
} from "./view-inputs.js";
import {
  CONTAINER_HOLD, diff, icon, markdown, message, newBudget, pageNotice,
} from "./view-rich.js";

export const DRAWN_KINDS = Object.freeze([
  "stack", "grid", "split", "list", "list_row", "card", "dialog", "drawer", "menu",
  "fold", "heading", "text",
  "status_chip", "notice", "empty", "loading", "load_error", "key_list", "table", "kv",
  "desktop_only", "button", "field", "select", "segmented", "radio_group", "switch", "tabs", "form", "markdown",
  "diff", "message", "icon", "chart", "meter",
]);

const NOTICE_ICONS = Object.freeze({ warn: "triangle-alert", info: "info", ok: "circle-check", danger: "circle-alert" });
const GAP_CLASS_MAX = 6;
const DEPTH_GUARD = 64;
const BUTTON_ICON = 15;
const NAME_WORDS = 64;
const NUMBER = /^(?:[$<~]*\d[\d.,]*\s?[KMBT%]?|None)$/u;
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

const ownId = (component) => component.id ?? component.action?.id
  ?? (component.kind === "diff" ? component.path : undefined);

/** What tells each node of a page from those beside it, by its place in the page: the first id
 * and the first words in it. Input: the checked page. Output: ids and words. */
function namesOf(page) {
  const ids = new Array(page.nodes.length);
  const words = new Array(page.nodes.length);
  const visit = (at, depth) => {
    invariant(depth < DEPTH_GUARD, "a checked page is shallow");
    const node = page.nodes[at];
    invariant(node !== undefined, "a child is in the page");
    const component = node.component;
    let id = ownId(component);
    let said = component.text ?? component.title ?? component.label ?? component.author;
    if (node.children !== undefined) {
      for (const child of node.children) {
        visit(child, depth + 1);
        id ??= ids[child];
        said ??= words[child];
      }
    }
    ids[at] = id;
    words[at] = said;
  };
  visit(page.root, 0);
  return { ids, words };
}

/** A key no sibling has: the name, with a count after it when siblings before had it. Inputs:
 * the keys given in this row of siblings, each with how often it was asked for, and the name.
 * Output: the key. */
function numbered(seen, name) {
  let count = seen.get(name);
  if (count === undefined) {
    seen.set(name, 0);
    return name;
  }
  let key;
  do {
    count += 1;
    key = `${name} ${count}`;
  } while (seen.has(key));
  seen.set(name, count);
  seen.set(key, 0);
  return key;
}

/** A node's key among its siblings: its kind with its id, else with the first id or words in
 * it, never its place. Inputs: the page's names, the component, its place in the page and the
 * counts of its siblings. Output: the key. */
function nodeKey(names, component, at, seen) {
  const own = ownId(component);
  if (own !== undefined) return numbered(seen, `${component.kind} #${own}`);
  return numbered(seen, `${component.kind} ${names.ids[at] ?? (names.words[at] ?? "").slice(0, NAME_WORDS)}`);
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

/** The class of each table column: "num" when it has a number and holds nothing else, so its
 * digits line up. Input: the component. Output: the classes in column order. */
function columnClasses({ columns, rows }) {
  return columns.map((_, at) => {
    const cells = rows.map((row) => row.cells[at]);
    return cells.some((cell) => /\d/u.test(cell)) && cells.every((cell) => NUMBER.test(cell)) ? "num" : "";
  });
}

/** One share of a whole: its label and the words that say it over a bar that long, which a
 * screen reader skips since the words hold the same. Inputs: the key and the component. */
function meter(key, { label, percent, text, tone }) {
  invariant(percent >= 0 && percent <= 100, "a meter shows a share of at most a hundred");
  return h("div", key, "ui-meter", {
    kids: [
      h("span", "label", "ui-meter-label", { text: label }),
      h("span", "text", "ui-meter-text", { text }),
      h("span", "track", "ui-meter-track", {
        attrs: { "aria-hidden": "true" },
        kids: [h("i", "fill", `ui-meter-${badgeTone(tone)}`, { style: { width: `${percent}%` } })],
      }),
    ],
  });
}

function table(key, component) {
  const classes = columnClasses(component);
  const head = component.columns.map((column, at) => h("th", `th${at}`, classes[at], { text: column.label }));
  const seen = new Map();
  const rows = component.rows.map((row) => {
    const { cls, parts } = rowParts(row.action);
    const name = row.action ? `act #${row.action.id}` : `row ${row.cells[0]}`;
    return h("tr", numbered(seen, name), cls, {
      ...parts,
      loose: row.action ? null : "row",
      kids: row.cells.map((cell, cellAt) => h("td", `c${cellAt}`, classes[cellAt], { text: cell })),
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

/** A dialog or drawer as a modal over the page: the backdrop, which names the action id
 * that Esc and a press on it run, or none, and the titled panel holding the children. */
function overlay(key, component, kids) {
  const { kind, title } = component;
  const panel = h("section", "panel", kind, {
    attrs: { role: "dialog", "aria-modal": "true", "aria-label": title, tabindex: "-1" },
    kids: [
      h("div", "head", "dialog-head", { kids: [h("h2", "title", "", { text: title })] }),
      h("div", "body", "dialog-body", { kids }),
    ],
  });
  return h("div", key, `page-overlay page-${kind}`, {
    on: "overlay", arg: { close: component.close ?? null }, kids: [panel],
  });
}

function iconButton(key, component) {
  const drawn = button(key, component);
  if (!component.icon) return drawn;
  const words = h("span", "label", "", { text: drawn.text });
  return { ...drawn, text: null, kids: [icon("icon", component.icon, BUTTON_ICON), words] };
}

function iconRow(key, component, kids) {
  const drawn = pressable("list_row", key, component, kids);
  if (!component.icon) return drawn;
  const mark = icon("icon", component.icon);
  const spanned = { ...mark, style: { "grid-row": `1 / span ${Math.max(1, kids.length)}` } };
  return { ...drawn, cls: `${drawn.cls} ui-has-icon`, kids: [spanned, ...drawn.kids] };
}

const opens = (component) => component.kind === "menu" || component.kind === "fold";

/** What names the part of the page a node holds: the first id in it, else its first words. A
 * fold or menu has no name of its own, since its title may repeat. Inputs: the page's names, the
 * component and its place. Output: the name or undefined. */
function nearOf(names, component, at) {
  return names.ids[at] ?? (opens(component) ? undefined : names.words[at]);
}

/** A fold or menu. Its open state goes by a name that survives its moving in the page: its
 * kind, its title and what names the part of the page it is in. A leading space keeps that name
 * apart from every input id. */
function folded(key, component, kids, budget) {
  const menu = component.kind === "menu";
  const title = ` ${component.kind} ${menu ? component.label : component.title}`;
  const id = numbered(budget.folds, `${title} ${budget.near ?? ""}`);
  const parts = { on: "popup", arg: { id }, input: { id, kind: component.kind, title, first: String(component.open === true) } };
  const attrs = component.open === true ? { open: "" } : {};
  if (!menu) {
    const summary = h("summary", "title", "", { text: component.title });
    return h("details", key, "ui-fold", { ...parts, attrs, kids: [summary, ...kids] });
  }
  const summary = h("summary", "title", "btn icon-only", {
    attrs: { "aria-label": component.label, title: component.label, "aria-haspopup": "menu", "aria-expanded": "false" },
    kids: [icon("icon", "ellipsis")],
  });
  const items = kids.map((kid) => ({
    ...kid,
    cls: kid.cls.replace(/^btn/u, "menu-item"),
    attrs: { ...kid.attrs, role: "menuitem" },
  }));
  return h("details", key, "ui-menu", { ...parts, attrs, kids: [summary, h("div", "list", "menu-list", { kids: items })] });
}

function split(key, component, kids) {
  invariant(kids.length === 2, "a split holds two children");
  return h("div", key, `ui-split ui-${component.direction}${component.fill === true ? " ui-fill" : ""}`, {
    kids: [
      h("div", "side0", "ui-split-side", {
        style: { "flex-basis": `${component.ratio}%` },
        kids: [kids[0]],
      }),
      h("div", "side1", "ui-split-side ui-split-rest", { kids: [kids[1]] }),
    ],
  });
}

/** Keeps the words of a heading or text as the last printed. Inputs: the draw's state and
 * the node. Output: the node. */
function printed(budget, node) {
  budget.said = node.text;
  return node;
}

function drawComponent(component, key, kids, scope, budget) {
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
        kids: kids.map((kid) => h("li", `li:${kid.key}`, "", { loose: kid.loose, kids: [kid] })),
      });
    case "list_row": return iconRow(key, component, kids);
    case "card": return pressable(component.kind, key, component, kids);
    case "button": return waiting(iconButton(key, component), component, scope);
    case "field": return field(key, component, scope);
    case "select": return select(key, component, scope);
    case "segmented": return segmented(key, component, scope, budget.said);
    case "radio_group": return radioGroup(key, component, scope, budget.said);
    case "switch": return toggle(key, component, scope);
    case "tabs": return tabs(key, component, kids);
    case "form": return form(key, component, kids);
    case "dialog": case "drawer": return overlay(key, component, kids);
    case "menu": case "fold": return folded(key, component, kids, budget);
    case "heading": return printed(budget, h("h3", key, "ui-heading", { text: squeeze(component.text) }));
    case "text": return printed(budget, h("p", key, textClass(component.tone), { text: squeeze(component.text) }));
    case "status_chip": {
      const tone = badgeTone(component.tone);
      return h("span", key, tone === "neutral" ? "badge" : `badge tone-${tone}`, {
        attrs: WORKING.test(component.text) ? { "data-working": "" } : {},
        text: squeeze(component.text),
      });
    }
    case "notice": {
      const tone = noticeTone(component.tone);
      return h("div", key, tone === "warn" ? "notice" : `notice ${tone}`, {
        kids: [icon("icon", NOTICE_ICONS[tone], 14), h("div", "text", "", { text: squeeze(component.text) })],
      });
    }
    case "empty":
      return h("section", key, "empty-state compact", {
        attrs: { "aria-label": component.text },
        kids: [icon("icon", "inbox", 28), h("h2", "title", "", { text: squeeze(component.text) })],
      });
    case "loading":
      return h("p", key, "ui-text ui-tone-muted", { attrs: { role: "status" }, text: squeeze(component.text) });
    case "load_error":
      return h("section", key, "empty-state compact", {
        attrs: { role: "alert" },
        kids: [
          icon("icon", "circle-alert", 24),
          h("p", "text", "", { text: squeeze(component.text) }),
          h("button", "retry", "btn", { attrs: { type: "button" }, text: "Try again", on: "retry" }),
        ],
      });
    case "icon": return icon(key, component.name);
    case "markdown": return markdown(key, component, budget);
    case "diff": return diff(key, component);
    case "message": return message(key, component, textClass(component.tone));
    case "key_list": return keyList(key, component);
    case "table": return table(key, component);
    case "chart": return chart(key, component);
    case "kv": return kv(key, component);
    case "meter": return meter(key, component);
    case "desktop_only":
      if (component.feature === "editor") {
        return h("section", key, "editor-box", {
          attrs: { "aria-label": component.title, "data-run": component.handle ?? "" },
        });
      }
      if (component.feature === "terminal") {
        return h("section", key, "terminal-box", {
          attrs: { "aria-label": component.title, "data-run": component.handle ?? "" },
        });
      }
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

function ownCost(drawn, charged) {
  if (drawn.kids.length === 0) return 1;
  let cost = 0;
  const pending = [drawn];
  while (pending.length > 0) {
    const next = pending.pop();
    if (charged.has(next)) continue;
    cost += 1;
    for (const kid of next.kids) pending.push(kid);
  }
  return cost;
}

function arityBroken(component, kids) {
  if (component.kind === "split") return kids.length !== 2;
  return component.kind === "tabs" && kids.length !== component.labels.length;
}

function build(page, at, scope, budget, seen) {
  const node = page.nodes[at];
  if (budget.exhausted) return null;
  const near = budget.near;
  budget.near = nearOf(budget.names, node.component, at) ?? near;
  const kids = [];
  const children = node.children ?? [];
  const among = children.length > 0 ? new Map() : null;
  for (const child of children) {
    const kid = build(page, child, scope, budget, among);
    if (kid === null) break;
    kids.push(kid);
  }
  const key = nodeKey(budget.names, node.component, at, seen);
  const whole = kids.length === children.length;
  const drawn = whole || !arityBroken(node.component, kids)
    ? drawComponent(node.component, key, kids, scope, budget)
    : h("div", key, "ui-stack ui-column ui-gap-2", { kids });
  budget.near = near;
  if (ownId(node.component) === undefined) drawn.loose = node.component.kind;
  if (node.component.kind === "markdown" && budget.exhausted) return null;
  invariant(drawn.kids.length < 2 || new Set(drawn.kids.map((kid) => kid.key)).size === drawn.kids.length, "sibling keys differ");
  const container = children.length > 0;
  const cost = ownCost(drawn, budget.charged);
  if (cost > budget.nodes - (container ? 0 : CONTAINER_HOLD)) {
    budget.exhausted = true;
    return null;
  }
  budget.nodes -= cost;
  budget.charged.add(drawn);
  return drawn;
}

/** Turns a checked page into a view tree of plain data. A kind the view does not draw
 * throws ui_unsupported_component. A draw that passes the markdown or node budget stops
 * emitting and ends with a shell notice. Inputs: the checked page and the scope that prefixes
 * every DOM id. Output: the root view node. */
export function view(page, scope = "ui") {
  invariant(page.root < page.nodes.length, "the root is in the page");
  const budget = { ...newBudget(), charged: new WeakSet(), folds: new Map(), names: namesOf(page), near: undefined };
  const root = build(page, page.root, scope, budget, new Map());
  if (!budget.exhausted) return root;
  const kids = root === null ? [] : [root];
  return h("div", "page", "ui-stack ui-column ui-gap-2", { kids: [...kids, pageNotice("budget")] });
}
