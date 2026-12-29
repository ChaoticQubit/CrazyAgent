import assert from "node:assert/strict";
import test from "node:test";
import { createMount } from "../frontend/mount.js";
import { checkReply } from "../frontend/sdk/ui.js";
import { view } from "../frontend/view.js";

const chart = (extra = {}) => ({
  kind: "chart", title: "Tokens over time", series: ["input", "output"],
  bars: [{ label: "06:00", values: [30, 10], texts: ["30", "10"] }, { label: "08:00", values: [0, 0], texts: ["0", "0"] }],
  ...extra,
});
const verdict = (component) => checkReply({ page: { root: 0, nodes: [{ component }] }, kinds: [] });
const walk = (node, found = []) => {
  found.push(node);
  node.kids.forEach((kid) => walk(kid, found));
  return found;
};

test("a chart draws stacked bars, a legend and its numbers as the accessible name", () => {
  const checked = verdict(chart());
  assert.ok(checked.ok, JSON.stringify(checked));
  const nodes = walk(view(checked.reply.page, "t"));
  const rects = nodes.filter((node) => node.tag === "rect");
  assert.equal(rects.length, 4);
  assert.equal(Number(rects[0].attrs.height) > Number(rects[1].attrs.height), true);
  const plot = nodes.find((node) => node.tag === "svg");
  assert.equal(plot.attrs["aria-label"], "Tokens over time. 06:00: input 30, output 10. 08:00: input 0, output 0");
  assert.equal(nodes.filter((node) => node.tag === "i").length, 2);
});

test("long bar names are drawn as rows, each with its name, a bar of its share and its numbers", () => {
  const bars = [
    { label: "Work account, large-model", values: [60, 20], texts: ["6M", "2M"] },
    { label: "Side", values: [20, 0], texts: ["2M", "0"] },
  ];
  const checked = verdict(chart({ bars }));
  assert.ok(checked.ok, JSON.stringify(checked));
  const nodes = walk(view(checked.reply.page, "t"));
  assert.equal(nodes.some((node) => node.tag === "svg"), false);
  const rows = nodes.filter((node) => node.cls === "chart-row");
  assert.equal(nodes.find((node) => node.cls === "chart-rows").tag, "ul");
  assert.deepEqual(rows.map((row) => walk(row).filter((node) => node.text !== null).map((node) => node.text)), [
    ["Work account, large-model", "input 6M, output 2M"], ["Side", "input 2M, output 0"],
  ]);
  const shares = rows.map((row) => row.kids.find((kid) => kid.cls === "chart-track"));
  assert.deepEqual(shares.map((track) => track.attrs["aria-hidden"]), ["true", "true"]);
  assert.deepEqual(shares.map((track) => track.kids.map((part) => part.style.width)), [["75%", "25%"], ["25%", "0%"]]);
});

test("a chart of one series does not repeat the series name in its rows", () => {
  const bars = [{ label: "Work account, large-model", values: [0], texts: ["$0.00"] }];
  const nodes = walk(view(verdict(chart({ series: ["Dollars"], bars })).reply.page, "t"));
  assert.ok(nodes.some((node) => node.text === "$0.00"));
  assert.equal(nodes.find((node) => node.cls === "chart-track").kids[0].style.width, "0%");
});

test("a chart is refused without a series, past the bounds or with a bar of another width", () => {
  const bar = { label: "a", values: [1], texts: ["1"] };
  const cases = [
    [{ series: [] }, "ui_no_columns"],
    [{ series: ["a", "b", "c", "d"], bars: [] }, "ui_too_many_items"],
    [{ series: ["a"], bars: Array.from({ length: 65 }, () => bar) }, "ui_too_many_items"],
    [{ bars: [bar] }, "ui_table_cells"],
    [{ series: ["a"], bars: [{ ...bar, values: [-1] }] }, "ui_malformed"],
    [{ series: ["a"], bars: [{ ...bar, values: [2 ** 32] }] }, "ui_malformed"],
  ];
  for (const [extra, code] of cases) assert.equal(verdict(chart(extra)).code, code, JSON.stringify(extra).slice(0, 80));
});

/** The little of a DOM element that mounting a chart touches. */
class Element {
  childNodes = [];
  attrs = new Map();
  style = { setProperty() {}, removeProperty() {} };
  parentNode = null;
  own = "";
  constructor(tag) { this.tag = tag; }
  set textContent(value) { this.own = value; }
  set className(value) { this.attrs.set("class", value); }
  setAttribute(name, value) { this.attrs.set(name, value); }
  removeAttribute(name) { this.attrs.delete(name); }
  addEventListener() {}
  insertBefore(node, ref) {
    const at = ref === null ? this.childNodes.length : this.childNodes.indexOf(ref);
    this.childNodes.splice(at, 0, node);
    node.parentNode = this;
  }
  append(...nodes) { nodes.forEach((node) => this.insertBefore(node, null)); }
  get firstChild() { return this.childNodes[0] ?? null; }
  get nextSibling() { return this.parentNode?.childNodes[this.parentNode.childNodes.indexOf(this) + 1] ?? null; }
}

test("a chart mounts as SVG with its classes, bar titles and labels", () => {
  const doc = { activeElement: null, createElement: (tag) => new Element(tag), createElementNS: (_ns, tag) => new Element(tag) };
  const container = new Element("main");
  const checked = verdict(chart());
  createMount(doc, container, { retry() {}, act() {} }).update(view(checked.reply.page, "t"));
  const nodes = [];
  const collect = (node) => { nodes.push(node); node.childNodes.forEach(collect); };
  collect(container);
  const of = (tag) => nodes.filter((node) => node.tag === tag);
  assert.equal(of("svg")[0].attrs.get("class"), "chart-plot");
  assert.equal(of("rect")[0].attrs.get("class"), "s0");
  assert.equal(of("title")[0].own, "06:00: 30 input");
  assert.equal(of("text")[0].own, "06:00");
});
